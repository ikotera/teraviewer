//! 単体テストの素材をテストの中で作る道具（リポジトリに大きな素材を置かない）。
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// テスト用の一時フォルダ（`$TMPDIR` の下。落とすと消す）。
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(tag: &str) -> std::io::Result<Self> {
        static N: AtomicU64 = AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "tv-core-test-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p)?;
        Ok(Self(p))
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 模様入りの RGB の JPEG（`seed` で模様を変える）。
pub fn jpeg(w: u16, h: u16, seed: u8) -> Vec<u8> {
    jpeg_with(w, h, seed, None)
}

/// EXIF の Orientation を付けた JPEG。
pub fn jpeg_oriented(w: u16, h: u16, orientation: u16) -> Vec<u8> {
    jpeg_with(w, h, 0, Some(orientation))
}

fn jpeg_with(w: u16, h: u16, seed: u8, orientation: Option<u16>) -> Vec<u8> {
    let mut px = Vec::with_capacity(w as usize * h as usize * 3);
    for y in 0..h as u32 {
        for x in 0..w as u32 {
            px.extend_from_slice(&[
                (x * 3) as u8 ^ seed,
                (y * 5) as u8,
                ((x + y) as u8).wrapping_mul(seed | 1),
            ]);
        }
    }
    let mut out = Vec::new();
    let mut enc = jpeg_encoder::Encoder::new(&mut out, 85);
    if let Some(o) = orientation {
        let mut exif = b"Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01".to_vec();
        exif.extend_from_slice(&o.to_be_bytes());
        exif.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        enc.add_app_segment(1, exif).unwrap();
    }
    enc.encode(&px, w, h, jpeg_encoder::ColorType::Rgb).unwrap();
    out
}

/// 灰色の JPEG。
pub fn jpeg_gray(w: u16, h: u16) -> Vec<u8> {
    let px: Vec<u8> = (0..w as usize * h as usize)
        .map(|i| (i % 251) as u8)
        .collect();
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, 85)
        .encode(&px, w, h, jpeg_encoder::ColorType::Luma)
        .unwrap();
    out
}

/// 画素を関数で決める PNG。
pub fn png(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
    let img = image::RgbaImage::from_fn(w, h, |x, y| image::Rgba(f(x, y)));
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// 任意の形式（image が書ける形式）で単色に近い画像を作る。
pub fn encode(w: u32, h: u32, fmt: image::ImageFormat) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([x as u8, y as u8, 128]));
    let mut out = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut out, fmt)
        .unwrap();
    out.into_inner()
}

fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
    v.extend_from_slice(kind);
    v.extend_from_slice(body);
    v
}

/// 主画像（item 1、4032×3024、`irot`=rot）とサムネイル（item 2、320×240）を持つ最小の HEIC の骨組み
/// （画素のデータは持たない。判定と寸法の試験用）。
pub fn tiny_heic(rot: u8) -> Vec<u8> {
    let ftyp = bx(b"ftyp", b"heic\0\0\0\0mif1heic");
    let pitm = bx(b"pitm", &[0, 0, 0, 0, 0, 1]);
    let mut ispe1 = vec![0, 0, 0, 0];
    ispe1.extend_from_slice(&4032u32.to_be_bytes());
    ispe1.extend_from_slice(&3024u32.to_be_bytes());
    let mut ispe2 = vec![0, 0, 0, 0];
    ispe2.extend_from_slice(&320u32.to_be_bytes());
    ispe2.extend_from_slice(&240u32.to_be_bytes());
    let mut ipco_body = bx(b"ispe", &ispe2);
    ipco_body.extend(bx(b"ispe", &ispe1));
    ipco_body.extend(bx(b"irot", &[rot]));
    let ipco = bx(b"ipco", &ipco_body);
    // 版 0・フラグ 0: item 1 → 性質 2・3、item 2 → 性質 1
    let ipma_body = [0, 0, 0, 0, 0, 0, 0, 2, 0, 1, 2, 0x82, 0x03, 0, 2, 1, 0x01];
    let ipma = bx(b"ipma", &ipma_body);
    let mut iprp_body = ipco;
    iprp_body.extend(ipma);
    let iprp = bx(b"iprp", &iprp_body);
    let mut meta_body = vec![0, 0, 0, 0];
    meta_body.extend(pitm);
    meta_body.extend(iprp);
    let mut out = ftyp;
    out.extend(bx(b"meta", &meta_body));
    out
}

/// zip を作る（`deflate` が真なら Deflate、偽なら無圧縮）。名前はそのまま書く。
pub fn zip(entries: &[(&str, &[u8])], deflate: bool) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let method = if deflate {
        zip::CompressionMethod::Deflated
    } else {
        zip::CompressionMethod::Stored
    };
    let opts = zip::write::SimpleFileOptions::default().compression_method(method);
    for (name, data) in entries {
        if name.ends_with('/') {
            w.add_directory(name.trim_end_matches('/'), opts).unwrap();
        } else {
            w.start_file(*name, opts).unwrap();
            w.write_all(data).unwrap();
        }
    }
    w.finish().unwrap().into_inner()
}
