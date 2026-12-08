//! 復号せずに寸法を読む。
//!
//! JPEG と HEIC（ISOBMFF）は自前の小さな解析で、ほかは `image` クレートの各形式の読み手で
//! ヘッダーだけを読む。先頭の一部（[`PROBE_PREFIX`]）だけで足りない場合（TIFF の IFD が後ろにある等）は
//! 呼ぶ側が全体を渡し直す。

use std::io::Cursor;

use image::ImageDecoder;
use image::metadata::Orientation;

use super::format::{ImageFormat, detect};
use crate::error::{Error, Result};

/// 寸法を読むために先に読む先頭の大きさ（EXIF のサムネイル込みの JPEG の APP1 等を含める）。
pub const PROBE_PREFIX: usize = 256 * 1024;

/// 画像の情報（復号せずに読める範囲）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageInfo {
    /// 形式。
    pub format: ImageFormat,
    /// 表示の幅（EXIF・`irot` の回転を当てた後）。
    pub width: u32,
    /// 表示の高さ（同上）。
    pub height: u32,
    /// 格納されている向き（EXIF の Orientation。HEIC は `irot` を同じ値に読み替える）。
    pub orientation: Orientation,
}

impl ImageInfo {
    fn new(format: ImageFormat, w: u32, h: u32, orientation: Orientation) -> Self {
        let (width, height) = if swaps_axes(orientation) {
            (h, w)
        } else {
            (w, h)
        };
        Self {
            format,
            width,
            height,
            orientation,
        }
    }

    /// 画素数（表示の寸法）。
    pub fn pixels(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }
}

/// 向きが縦横を入れ替えるか（90°・270° の回転を含む）。
pub fn swaps_axes(o: Orientation) -> bool {
    matches!(
        o,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    )
}

/// 先頭のバイト（または全体）から形式と寸法を読む。
pub fn probe(bytes: &[u8]) -> Result<ImageInfo> {
    let format =
        detect(bytes).ok_or_else(|| Error::Unsupported("画像の形式を判定できない".into()))?;
    let info = match format {
        ImageFormat::Jpeg => {
            let (w, h, o) = jpeg_dimensions(bytes)?;
            ImageInfo::new(format, w, h, o)
        }
        ImageFormat::Heic | ImageFormat::Avif => {
            let (w, h, o) = heif_dimensions(bytes)?;
            ImageInfo::new(format, w, h, o)
        }
        _ => {
            let fmt = to_image_format(format)?;
            let reader = image::ImageReader::with_format(Cursor::new(bytes), fmt);
            let mut dec = reader.into_decoder()?;
            let (w, h) = dec.dimensions();
            let o = dec.orientation().unwrap_or(Orientation::NoTransforms);
            ImageInfo::new(format, w, h, o)
        }
    };
    if info.width == 0 || info.height == 0 {
        return Err(Error::Corrupt("寸法が 0".into()));
    }
    Ok(info)
}

pub(crate) fn to_image_format(f: ImageFormat) -> Result<image::ImageFormat> {
    Ok(match f {
        ImageFormat::Jpeg => image::ImageFormat::Jpeg,
        ImageFormat::Png => image::ImageFormat::Png,
        ImageFormat::Gif => image::ImageFormat::Gif,
        ImageFormat::Bmp => image::ImageFormat::Bmp,
        ImageFormat::Tiff => image::ImageFormat::Tiff,
        ImageFormat::WebP => image::ImageFormat::WebP,
        ImageFormat::Heic | ImageFormat::Avif => {
            return Err(Error::Unsupported(format!(
                "{} の復号は tv-core では行わない",
                f.name()
            )));
        }
    })
}

/// JPEG のマーカーをたどって SOF の寸法と、APP1（Exif）の向きを読む。
pub(crate) fn jpeg_dimensions(b: &[u8]) -> Result<(u32, u32, Orientation)> {
    let short = || Error::Corrupt("JPEG のヘッダーが途中で切れている".into());
    if !b.starts_with(&[0xFF, 0xD8]) {
        return Err(Error::Corrupt("JPEG の SOI が無い".into()));
    }
    let mut i = 2;
    let mut orientation = Orientation::NoTransforms;
    loop {
        // 詰め物の 0xFF を飛ばす
        while i < b.len() && b[i] == 0xFF && b.get(i + 1) == Some(&0xFF) {
            i += 1;
        }
        if i + 4 > b.len() {
            return Err(short());
        }
        if b[i] != 0xFF {
            return Err(Error::Corrupt("JPEG のマーカーが壊れている".into()));
        }
        let marker = b[i + 1];
        // 長さを持たないマーカー
        if marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            i += 2;
            continue;
        }
        if marker == 0xD9 || marker == 0xDA {
            // EOI・SOS まで来ても SOF が無い
            return Err(Error::Corrupt("JPEG に SOF が無い".into()));
        }
        let len = usize::from(u16::from_be_bytes([b[i + 2], b[i + 3]]));
        if len < 2 {
            return Err(Error::Corrupt("JPEG のセグメントの長さが不正".into()));
        }
        let seg_start = i + 4;
        let seg_end = i + 2 + len;
        let is_sof = matches!(marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF);
        if is_sof {
            if seg_start + 5 > b.len() {
                return Err(short());
            }
            let h = u32::from(u16::from_be_bytes([b[seg_start + 1], b[seg_start + 2]]));
            let w = u32::from(u16::from_be_bytes([b[seg_start + 3], b[seg_start + 4]]));
            if h == 0 {
                // 高さ 0 は DNL で後から決まる形式。対応しない
                return Err(Error::Unsupported(
                    "JPEG の高さが DNL で指定されている".into(),
                ));
            }
            return Ok((w, h, orientation));
        }
        if marker == 0xE1 && seg_end <= b.len() {
            let seg = &b[seg_start..seg_end];
            if let Some(rest) = seg.strip_prefix(b"Exif\0\0")
                && let Some(o) = Orientation::from_exif_chunk(rest)
            {
                orientation = o;
            }
        }
        i = seg_end;
    }
}

/// ISOBMFF の箱の見出し（型・中身の範囲）。
struct BoxRef<'a> {
    kind: [u8; 4],
    body: &'a [u8],
}

/// `data` の中の箱を順に返す。壊れた箱で止まる。
fn boxes(data: &[u8]) -> impl Iterator<Item = BoxRef<'_>> {
    let mut i = 0usize;
    std::iter::from_fn(move || {
        if i + 8 > data.len() {
            return None;
        }
        let size32 = u32::from_be_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]) as u64;
        let kind = [data[i + 4], data[i + 5], data[i + 6], data[i + 7]];
        let (header, size) = match size32 {
            0 => (8u64, (data.len() - i) as u64),
            1 => {
                if i + 16 > data.len() {
                    return None;
                }
                let mut s = [0u8; 8];
                s.copy_from_slice(&data[i + 8..i + 16]);
                (16, u64::from_be_bytes(s))
            }
            n => (8, n),
        };
        if size < header || i as u64 + size > data.len() as u64 {
            return None;
        }
        let body = &data[i + header as usize..i + size as usize];
        i += size as usize;
        Some(BoxRef { kind, body })
    })
}

fn find_box<'a>(data: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(data).find(|b| &b.kind == kind).map(|b| b.body)
}

fn be_u16(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]))
}
fn be_u32(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_be_bytes([
        *b.get(i)?,
        *b.get(i + 1)?,
        *b.get(i + 2)?,
        *b.get(i + 3)?,
    ]))
}

/// HEIC・AVIF の主画像の寸法（`meta` → `pitm`・`iprp/ipco` の `ispe`・`irot`、`ipma` の対応）。
///
/// 主画像の対応が読めないときは、`ispe` のうち面積の最大のものを使う（タイル・サムネイルより大きい）。
pub(crate) fn heif_dimensions(b: &[u8]) -> Result<(u32, u32, Orientation)> {
    let not_found = || Error::Corrupt("HEIF の寸法（ispe）が見つからない".into());
    let meta = find_box(b, b"meta").ok_or_else(not_found)?;
    // meta は FullBox（版・フラグの 4 バイト）
    let meta = meta.get(4..).ok_or_else(not_found)?;
    let primary = find_box(meta, b"pitm").and_then(|p| {
        let version = *p.first()?;
        if version == 0 {
            be_u16(p, 4).map(u32::from)
        } else {
            be_u32(p, 4)
        }
    });
    let iprp = find_box(meta, b"iprp").ok_or_else(not_found)?;
    let ipco = find_box(iprp, b"ipco").ok_or_else(not_found)?;
    // 性質（1 始まりの番号）
    let props: Vec<BoxRef<'_>> = boxes(ipco).collect();
    let ispe_of = |p: &BoxRef<'_>| -> Option<(u32, u32)> {
        if &p.kind != b"ispe" {
            return None;
        }
        Some((be_u32(p.body, 4)?, be_u32(p.body, 8)?))
    };
    // 主画像に対応する性質の番号
    let mut assoc: Vec<usize> = Vec::new();
    if let (Some(primary), Some(ipma)) = (primary, find_box(iprp, b"ipma")) {
        let version = ipma.first().copied().unwrap_or(0);
        let flags = be_u32(ipma, 0).unwrap_or(0) & 0x00FF_FFFF;
        let mut i = 4;
        let count = be_u32(ipma, i).unwrap_or(0);
        i += 4;
        for _ in 0..count.min(100_000) {
            let item = if version < 1 {
                let v = be_u16(ipma, i).map(u32::from);
                i += 2;
                v
            } else {
                let v = be_u32(ipma, i);
                i += 4;
                v
            };
            let Some(item) = item else { break };
            let Some(&n) = ipma.get(i) else { break };
            i += 1;
            for _ in 0..n {
                let idx = if flags & 1 == 1 {
                    let v = be_u16(ipma, i).map(|v| usize::from(v & 0x7FFF));
                    i += 2;
                    v
                } else {
                    let v = ipma.get(i).map(|v| usize::from(v & 0x7F));
                    i += 1;
                    v
                };
                let Some(idx) = idx else { break };
                if item == primary {
                    assoc.push(idx);
                }
            }
        }
    }
    let mut dims = None;
    let mut orientation = Orientation::NoTransforms;
    for idx in &assoc {
        let Some(p) = idx.checked_sub(1).and_then(|k| props.get(k)) else {
            continue;
        };
        if let Some(d) = ispe_of(p) {
            dims = Some(d);
        }
        if &p.kind == b"irot"
            && let Some(&r) = p.body.first()
        {
            // irot は反時計回りの角度（×90°）。EXIF の向き（表示のために時計回りに回す量）に読み替える
            orientation = match r & 0x03 {
                1 => Orientation::Rotate270,
                2 => Orientation::Rotate180,
                3 => Orientation::Rotate90,
                _ => Orientation::NoTransforms,
            };
        }
    }
    let (w, h) = match dims {
        Some(d) => d,
        None => props
            .iter()
            .filter_map(ispe_of)
            .max_by_key(|(w, h)| u64::from(*w) * u64::from(*h))
            .ok_or_else(not_found)?,
    };
    Ok((w, h, orientation))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heic_primary_dimensions_and_rotation() -> Result<()> {
        let info = probe(&crate::testutil::tiny_heic(0))?;
        assert_eq!(info.format, ImageFormat::Heic);
        assert_eq!((info.width, info.height), (4032, 3024));
        let info = probe(&crate::testutil::tiny_heic(1))?;
        assert_eq!((info.width, info.height), (3024, 4032));
        Ok(())
    }

    #[test]
    fn heic_truncated_is_error_not_panic() {
        let full = crate::testutil::tiny_heic(0);
        for n in 0..full.len() {
            let _ = probe(&full[..n]);
        }
    }

    #[test]
    fn jpeg_truncated_is_error_not_panic() {
        let jpeg = crate::testutil::jpeg(64, 48, 3);
        assert!(matches!(
            probe(&jpeg),
            Ok(ImageInfo {
                width: 64,
                height: 48,
                ..
            })
        ));
        for n in 0..jpeg.len().min(700) {
            let _ = probe(&jpeg[..n]);
        }
        assert!(probe(&[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x01]).is_err());
    }

    #[test]
    fn png_and_others_dimensions() -> Result<()> {
        let png = crate::testutil::png(33, 17, |_, _| [1, 2, 3, 255]);
        let info = probe(&png)?;
        assert_eq!(
            (info.format, info.width, info.height),
            (ImageFormat::Png, 33, 17)
        );
        let bmp = crate::testutil::encode(33, 17, image::ImageFormat::Bmp);
        assert_eq!(probe(&bmp)?.width, 33);
        let gif = crate::testutil::encode(33, 17, image::ImageFormat::Gif);
        assert_eq!(probe(&gif)?.height, 17);
        let tiff = crate::testutil::encode(33, 17, image::ImageFormat::Tiff);
        assert_eq!(probe(&tiff)?.width, 33);
        assert!(probe(b"not an image").is_err());
        Ok(())
    }
}
