//! 「ページの画像を返すもの」（S6）。読書の画面（表示モード・ページ送り・拡大・全画面）は、この trait だけを
//! 通してページの画像を受け取る。画像の本（単体の画像・フォルダ・zip・rar）は [`ImageSource`]。S8 で PDF
//! （tv-pdf の描画）を同じ trait で差し込む。
//!
//! - [`PageSource::render`] は、表示の枠（装置の画素）に収まる大きさの RGBA を返す（元より大きくはしない）。
//! - 余白の自動削除（R-031）は [`render_page`] が trait の外で行う（形式に依らない）。最初は枠の 1.2 倍で描いて
//!   余白を検出し、見つけた中身の範囲（割合）を [`CropMemo`] に覚える。2 回目からは中身が枠に収まる大きさで描く。
//! - 画像の形式のうち tv-core で復号しないもの（HEIC・AVIF）は、`ImageSource` に渡す OS の復号
//!   （[`PlatformDecoder`]。macOS は tv-mac の ImageIO）に回す。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use crate::book::Container;
use crate::crop::{CropOptions, Rect, detect_content};
use crate::error::{Error, Result};
use crate::img::{self, DecodeOptions, DecodedImage, ImageFormat};
use crate::view::{MAX_DECODE_PIXELS, decode_size};

/// ページの画像を返すもの。複数のスレッドから同時に呼ばれる（中で必要な分だけ鍵を掛ける）。
pub trait PageSource: Send + Sync {
    /// ページ数。
    fn page_count(&self) -> usize;
    /// ページの寸法（元の画素。向きを当てた後）。復号しないで分かる範囲で。
    fn page_size(&self, index: usize) -> Result<(u32, u32)>;
    /// ページを `max_w`×`max_h`（装置の画素）に収まる大きさで描く（元より大きくはしない）。
    fn render(&self, index: usize, max_w: u32, max_h: u32) -> Result<DecodedImage>;

    /// 余白を自分で検出する（S8。PDF は小さく描いて検出する）。`None` なら [`render_page`] が描いた画像で検出する。
    fn detect_crop(&self, _index: usize) -> Option<Result<Option<FracRect>>> {
        None
    }

    /// ページ全体を `full_w`×`full_h` で描いたときの `region`（画素）だけを描く（S8。PDF は範囲だけを描け、
    /// ページ全体の大きさの画素を持たずに済む）。`None` なら全体を描いてから切り抜く。
    fn render_region(
        &self,
        _index: usize,
        _full_w: u32,
        _full_h: u32,
        _region: Rect,
    ) -> Option<Result<DecodedImage>> {
        None
    }
}

/// OS の復号（tv-core で復号しない形式に使う）。引数は画像のバイト列と、収める大きさ。
pub type PlatformDecoder = fn(&[u8], &DecodeOptions) -> Result<DecodedImage>;

/// 画像の本のページ。
pub struct ImageSource {
    book: Mutex<Box<dyn Container>>,
    count: usize,
    sizes: Mutex<HashMap<usize, (u32, u32)>>,
    platform: Option<PlatformDecoder>,
    prefer_platform: bool,
}

impl std::fmt::Debug for ImageSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageSource")
            .field("count", &self.count)
            .finish_non_exhaustive()
    }
}

impl ImageSource {
    /// 開いた本から作る。`platform` は HEIC・AVIF 等を復号する OS の仕組み（無ければその形式は読めない）。
    pub fn new(book: Box<dyn Container>, platform: Option<PlatformDecoder>) -> Self {
        let count = book.len();
        Self {
            book: Mutex::new(book),
            count,
            sizes: Mutex::new(HashMap::new()),
            platform,
            prefer_platform: false,
        }
    }

    /// OS の復号を、tv-core で読める形式（JPEG 等）にも先に使う（失敗したら tv-core で読む）。macOS の ImageIO は
    /// 4K の JPEG の縮小しながらの復号が jpeg-decoder の約 2.7 倍速かった（S6。docs/steps/S6.md）。
    pub fn prefer_platform(mut self, on: bool) -> Self {
        self.prefer_platform = on;
        self
    }

    /// 1 ページのバイト列（本の読み出しは 1 本ずつ。復号は鍵の外で並行に）。
    fn read(&self, index: usize) -> Result<Vec<u8>> {
        let mut b = self.book.lock().unwrap_or_else(PoisonError::into_inner);
        b.read_page(index)
    }
}

/// 画像のバイト列を、`opts` に収まる大きさで復号する（tv-core で復号しない形式は `platform` へ）。
pub fn decode_with(
    bytes: &[u8],
    opts: &DecodeOptions,
    platform: Option<PlatformDecoder>,
) -> Result<DecodedImage> {
    match (img::detect(bytes), platform) {
        (Some(ImageFormat::Heic | ImageFormat::Avif), Some(p)) => p(bytes, opts),
        _ => img::decode(bytes, opts),
    }
}

impl PageSource for ImageSource {
    fn page_count(&self) -> usize {
        self.count
    }

    fn page_size(&self, index: usize) -> Result<(u32, u32)> {
        if index >= self.count {
            return Err(Error::OutOfRange {
                index,
                len: self.count,
            });
        }
        if let Some(s) = self
            .sizes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&index)
        {
            return Ok(*s);
        }
        let info = {
            let mut b = self.book.lock().unwrap_or_else(PoisonError::into_inner);
            img::probe_page(b.as_mut(), index)?
        };
        let s = (info.width, info.height);
        self.sizes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(index, s);
        Ok(s)
    }

    fn render(&self, index: usize, max_w: u32, max_h: u32) -> Result<DecodedImage> {
        if index >= self.count {
            return Err(Error::OutOfRange {
                index,
                len: self.count,
            });
        }
        let bytes = self.read(index)?;
        let opts = DecodeOptions::fit(max_w.max(1), max_h.max(1));
        let img = match (self.prefer_platform, self.platform) {
            (true, Some(p)) => match p(&bytes, &opts) {
                Ok(i) => i,
                Err(_) => decode_with(&bytes, &opts, None)?,
            },
            _ => decode_with(&bytes, &opts, self.platform)?,
        };
        self.sizes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(index)
            .or_insert((img.source_width, img.source_height));
        Ok(img)
    }
}

/// 余白を除いた中身の範囲（元の画像に対する割合。0〜1）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FracRect {
    /// 左端。
    pub x: f64,
    /// 上端。
    pub y: f64,
    /// 幅。
    pub w: f64,
    /// 高さ。
    pub h: f64,
}

impl FracRect {
    /// 全体（余白なし）。
    pub const FULL: FracRect = FracRect {
        x: 0.0,
        y: 0.0,
        w: 1.0,
        h: 1.0,
    };

    fn of(r: Rect, w: u32, h: u32) -> Self {
        let (w, h) = (f64::from(w.max(1)), f64::from(h.max(1)));
        Self {
            x: f64::from(r.x) / w,
            y: f64::from(r.y) / h,
            w: f64::from(r.width) / w,
            h: f64::from(r.height) / h,
        }
    }

    /// `w`×`h` の画像の中の画素の矩形にする（画像の内側に収める。最小 1 画素）。
    pub fn to_rect(self, w: u32, h: u32) -> Rect {
        let fx =
            |v: f64, n: u32| ((v * f64::from(n)).round().max(0.0) as u32).min(n.saturating_sub(1));
        let x = fx(self.x, w);
        let y = fx(self.y, h);
        let rw = ((self.w * f64::from(w)).round() as u32).clamp(1, w - x);
        let rh = ((self.h * f64::from(h)).round() as u32).clamp(1, h - y);
        Rect {
            x,
            y,
            width: rw,
            height: rh,
        }
    }
}

/// ページごとの余白の検出の結果（`None` は余白なし）。本を開いている間だけ持つ。
#[derive(Debug, Default)]
pub struct CropMemo {
    map: Mutex<HashMap<usize, Option<FracRect>>>,
}

impl CropMemo {
    /// 覚えた結果（まだ検出していなければ `None`）。
    pub fn get(&self, index: usize) -> Option<Option<FracRect>> {
        self.map
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&index)
            .copied()
    }

    fn put(&self, index: usize, v: Option<FracRect>) {
        self.map
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(index, v);
    }
}

/// 中身の範囲を見つける前に、枠より大きめに描く割合（余白を切った後も枠をほぼ埋めるため）。
pub const CROP_OVERSAMPLE: f64 = 1.2;

/// ページを描く（`crop` なら余白を除く）。描く大きさは [`decode_size`]（枠の刻みへの切り上げ・元より大きくしない・
/// 画素数の上限）で決める。余白を除くときは、中身が枠に収まる大きさで描いてから切り抜く。
pub fn render_page(
    src: &dyn PageSource,
    index: usize,
    box_px: (u32, u32),
    crop: bool,
    memo: &CropMemo,
) -> Result<DecodedImage> {
    let size = src.page_size(index).ok();
    if !crop {
        let (w, h) = match size {
            Some(s) => decode_size(s, box_px, MAX_DECODE_PIXELS),
            None => box_px,
        };
        return src.render(index, w, h);
    }
    let mut known = memo.get(index);
    // 自分で余白を検出できるもの（PDF）は、先に検出して覚える
    if known.is_none()
        && let Some(r) = src.detect_crop(index)
    {
        let f = r?;
        memo.put(index, f);
        known = Some(f);
    }
    // 中身の範囲だけを描けるもの（PDF）は、切り抜いた後が枠に収まる倍率で、その範囲だけを描く
    if let Some(Some(f)) = known {
        let big = (
            (f64::from(box_px.0) / f.w.max(0.05)).ceil() as u32,
            (f64::from(box_px.1) / f.h.max(0.05)).ceil() as u32,
        );
        let (w, h) = match size {
            Some(s) => decode_size(s, big, MAX_DECODE_PIXELS),
            None => big,
        };
        if let Some(r) = src.render_region(index, w, h, f.to_rect(w, h)) {
            return r;
        }
    }
    // 中身の割合（分かっていればそれ、無ければ仮に大きめ）で、全体を描く枠を広げる
    let (fw, fh) = match known {
        Some(Some(f)) => (f.w.max(0.05), f.h.max(0.05)),
        Some(None) => (1.0, 1.0),
        None => (1.0 / CROP_OVERSAMPLE, 1.0 / CROP_OVERSAMPLE),
    };
    let big = (
        (f64::from(box_px.0) / fw).ceil() as u32,
        (f64::from(box_px.1) / fh).ceil() as u32,
    );
    let (w, h) = match size {
        Some(s) => decode_size(s, big, MAX_DECODE_PIXELS),
        None => big,
    };
    let img = src.render(index, w, h)?;
    let frac = match known {
        Some(f) => f,
        None => {
            let f = detect_content(&img.rgba, img.width, img.height, &CropOptions::default())
                .map(|r| FracRect::of(r, img.width, img.height));
            memo.put(index, f);
            f
        }
    };
    Ok(match frac {
        Some(f) => img.crop(f.to_rect(img.width, img.height)),
        None => img,
    })
}

/// 読書の窓ごとに 1 つ持つ、共有の「ページの画像を返すもの」。
pub type SharedSource = Arc<dyn PageSource>;

/// 画面（WebView）に渡す画像の形式。どれが速いかは S6 で計測して決めた（docs/steps/S6.md）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireFormat {
    /// 無圧縮の RGBA（先頭 16 バイトの見出し `TVPG`・幅・高さ・予備（u32 LE）に続けて画素）。画面は `ImageData` にする。
    Rgba,
    /// 無圧縮の BMP（32 ビット BGRX、上から下）。
    Bmp,
    /// PNG（速い圧縮・フィルターなし）。
    Png,
    /// JPEG（品質 90。サムネイルは呼ぶ側が小さく描く）。
    Jpeg,
}

impl WireFormat {
    /// URL の値から。
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "rgba" => Self::Rgba,
            "bmp" => Self::Bmp,
            "png" => Self::Png,
            "jpeg" | "jpg" => Self::Jpeg,
            _ => return None,
        })
    }

    /// MIME の種類。
    pub fn mime(self) -> &'static str {
        match self {
            Self::Rgba => "application/octet-stream",
            Self::Bmp => "image/bmp",
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
        }
    }
}

/// 無圧縮の RGBA の見出しの印。
pub const RGBA_MAGIC: &[u8; 4] = b"TVPG";

/// 画像を画面に渡す形式に書き出す。
pub fn encode_wire(img: &DecodedImage, fmt: WireFormat) -> Result<Vec<u8>> {
    let (w, h) = (img.width, img.height);
    let px = w as usize * h as usize;
    if img.rgba.len() < px * 4 {
        return Err(Error::Corrupt("画素の数が寸法と合わない".into()));
    }
    match fmt {
        WireFormat::Rgba => {
            let mut out = Vec::with_capacity(16 + px * 4);
            out.extend_from_slice(RGBA_MAGIC);
            out.extend_from_slice(&w.to_le_bytes());
            out.extend_from_slice(&h.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&img.rgba[..px * 4]);
            Ok(out)
        }
        WireFormat::Bmp => {
            let data = px * 4;
            let total = 54 + data;
            let mut out = Vec::with_capacity(total);
            out.extend_from_slice(b"BM");
            out.extend_from_slice(&u32::try_from(total).unwrap_or(u32::MAX).to_le_bytes());
            out.extend_from_slice(&[0, 0, 0, 0]);
            out.extend_from_slice(&54u32.to_le_bytes());
            out.extend_from_slice(&40u32.to_le_bytes());
            out.extend_from_slice(&i32::try_from(w).unwrap_or(i32::MAX).to_le_bytes());
            // 高さを負にすると上から下の並び
            out.extend_from_slice(&(-i32::try_from(h).unwrap_or(i32::MAX)).to_le_bytes());
            out.extend_from_slice(&1u16.to_le_bytes());
            out.extend_from_slice(&32u16.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
            out.extend_from_slice(&u32::try_from(data).unwrap_or(u32::MAX).to_le_bytes());
            out.extend_from_slice(&[0; 16]);
            for p in img.rgba[..px * 4].chunks_exact(4) {
                out.extend_from_slice(&[p[2], p[1], p[0], 255]);
            }
            Ok(out)
        }
        WireFormat::Png => {
            use image::ImageEncoder;
            use image::codecs::png::{CompressionType, FilterType, PngEncoder};
            let mut out = Vec::with_capacity(px * 2);
            PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::NoFilter)
                .write_image(&img.rgba[..px * 4], w, h, image::ExtendedColorType::Rgba8)?;
            Ok(out)
        }
        WireFormat::Jpeg => {
            let (jw, jh) = (
                u16::try_from(w).map_err(|_| Error::Limit("JPEG の幅は 65535 まで".into()))?,
                u16::try_from(h).map_err(|_| Error::Limit("JPEG の高さは 65535 まで".into()))?,
            );
            let mut out = Vec::with_capacity(px / 4);
            jpeg_encoder::Encoder::new(&mut out, 90)
                .encode(&img.rgba[..px * 4], jw, jh, jpeg_encoder::ColorType::Rgba)
                .map_err(|e| Error::Corrupt(format!("JPEG の書き出し: {e}")))?;
            Ok(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{BookKind, PageInfo};
    use crate::testutil::png;

    /// テスト用の本: 1200×1800 の白い紙の中央に 600×900 の赤い四角（上下左右の余白が 25% ずつ）。
    struct Paper {
        pages: Vec<PageInfo>,
    }

    impl Container for Paper {
        fn kind(&self) -> BookKind {
            BookKind::Folder
        }
        fn pages(&self) -> &[PageInfo] {
            &self.pages
        }
        fn read_page(&mut self, index: usize) -> Result<Vec<u8>> {
            if index >= self.pages.len() {
                return Err(Error::OutOfRange {
                    index,
                    len: self.pages.len(),
                });
            }
            Ok(png(1200, 1800, |x, y| {
                if (300..900).contains(&x) && (450..1350).contains(&y) {
                    [200, 40, 40, 255]
                } else {
                    [255, 255, 255, 255]
                }
            }))
        }
    }

    fn source(n: usize) -> ImageSource {
        let pages = (0..n)
            .map(|i| PageInfo {
                name: format!("{i}.png"),
                size: 0,
            })
            .collect();
        ImageSource::new(Box::new(Paper { pages }), None)
    }

    #[test]
    fn renders_to_fit_box_and_never_enlarges() -> Result<()> {
        let s = source(2);
        assert_eq!(s.page_count(), 2);
        assert_eq!(s.page_size(1)?, (1200, 1800));
        let memo = CropMemo::default();
        let img = render_page(&s, 0, (400, 400), false, &memo)?;
        // 枠 400 → 刻み 448 に切り上げ、縦で決まる
        assert_eq!((img.width, img.height), (299, 448));
        let img = render_page(&s, 0, (5000, 5000), false, &memo)?;
        assert_eq!((img.width, img.height), (1200, 1800));
        assert!(matches!(
            render_page(&s, 9, (100, 100), false, &memo),
            Err(Error::OutOfRange { .. })
        ));
        Ok(())
    }

    #[test]
    fn crop_removes_margins_and_fills_box_the_second_time() -> Result<()> {
        let s = source(1);
        let memo = CropMemo::default();
        // 1 回目: 枠の 1.2 倍で描いて検出（中身は全体の 50%）
        let a = render_page(&s, 0, (448, 640), true, &memo)?;
        let f = memo.get(0).flatten().ok_or(Error::Empty)?;
        assert!(
            (f.w - 0.5).abs() < 0.02 && (f.h - 0.5).abs() < 0.02,
            "{f:?}"
        );
        assert!((a.width as f64 / a.height as f64 - 600.0 / 900.0).abs() < 0.02);
        // 切り抜いた後に白（余白）は残らない（縁の 1 画素は縮小で灰色に混ざりうる）
        assert!(a.rgba.chunks_exact(4).all(|p| p[1] < 230));
        // 2 回目: 中身が枠（640 の高さ）をほぼ埋める大きさで描く
        let b = render_page(&s, 0, (448, 640), true, &memo)?;
        assert!(
            b.height >= 600 && b.height <= 704,
            "{}×{}",
            b.width,
            b.height
        );
        assert!(b.height > a.height);
        Ok(())
    }

    /// 余白の検出と範囲の描画を自分で行う本（S8 の PDF の形）。描いた範囲を覚える。
    struct Vector {
        regions: Mutex<Vec<(u32, u32, Rect)>>,
    }

    impl PageSource for Vector {
        fn page_count(&self) -> usize {
            1
        }
        fn page_size(&self, _index: usize) -> Result<(u32, u32)> {
            Ok((8000, 12000))
        }
        fn render(&self, _index: usize, w: u32, h: u32) -> Result<DecodedImage> {
            Ok(DecodedImage {
                width: w,
                height: h,
                rgba: vec![255; w as usize * h as usize * 4],
                source_width: 8000,
                source_height: 12000,
            })
        }
        fn detect_crop(&self, _index: usize) -> Option<Result<Option<FracRect>>> {
            Some(Ok(Some(FracRect {
                x: 0.25,
                y: 0.25,
                w: 0.5,
                h: 0.5,
            })))
        }
        fn render_region(
            &self,
            _index: usize,
            full_w: u32,
            full_h: u32,
            region: Rect,
        ) -> Option<Result<DecodedImage>> {
            self.regions
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((full_w, full_h, region));
            Some(Ok(DecodedImage {
                width: region.width,
                height: region.height,
                rgba: vec![0; region.width as usize * region.height as usize * 4],
                source_width: 8000,
                source_height: 12000,
            }))
        }
    }

    #[test]
    fn vector_sources_detect_and_render_only_the_content() -> Result<()> {
        let v = Vector {
            regions: Mutex::new(Vec::new()),
        };
        let memo = CropMemo::default();
        let img = render_page(&v, 0, (400, 600), true, &memo)?;
        // 1 回目から検出を使い、中身（半分）が枠を埋める大きさで、その範囲だけを描く
        assert!(memo.get(0).flatten().is_some());
        let r = v.regions.lock().unwrap_or_else(PoisonError::into_inner)[0];
        assert!(r.0 >= 800 && r.1 >= 1200, "{r:?}");
        assert_eq!((img.width, img.height), (r.2.width, r.2.height));
        assert!(img.height >= 600 && img.height <= 664, "{}", img.height);
        // 余白を切らないときは全体を描く（範囲の描画は使わない）
        let full = render_page(&v, 0, (400, 600), false, &memo)?;
        assert_eq!(full.height, 640);
        assert_eq!(
            v.regions
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .len(),
            1
        );
        Ok(())
    }

    #[test]
    fn frac_rect_stays_inside() {
        let r = FracRect {
            x: 0.99,
            y: -0.1,
            w: 5.0,
            h: 0.0,
        }
        .to_rect(100, 50);
        assert!(r.x + r.width <= 100 && r.y + r.height <= 50 && r.width >= 1 && r.height >= 1);
        assert_eq!(
            FracRect::FULL.to_rect(30, 20),
            Rect {
                x: 0,
                y: 0,
                width: 30,
                height: 20
            }
        );
    }

    #[test]
    fn wire_formats_round_trip() -> Result<()> {
        let s = source(1);
        let img = s.render(0, 60, 90)?;
        assert_eq!((img.width, img.height), (60, 90));
        let raw = encode_wire(&img, WireFormat::Rgba)?;
        assert_eq!(&raw[..4], RGBA_MAGIC);
        assert_eq!(u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]), 60);
        assert_eq!(u32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]), 90);
        assert_eq!(&raw[16..], &img.rgba[..]);
        // BMP・PNG・JPEG は tv-core の復号で読み戻せる（同じ寸法）
        for f in [WireFormat::Bmp, WireFormat::Png, WireFormat::Jpeg] {
            let b = encode_wire(&img, f)?;
            let back = img::decode(&b, &DecodeOptions::default())?;
            assert_eq!((back.width, back.height), (60, 90), "{f:?}");
            // 中央は赤い四角
            let c = &back.rgba[((45 * 60) + 30) * 4..((45 * 60) + 30) * 4 + 3];
            assert!(c[0] > 150 && c[1] < 90, "{f:?} {c:?}");
        }
        assert_eq!(WireFormat::parse("jpg"), Some(WireFormat::Jpeg));
        assert_eq!(WireFormat::parse("gif"), None);
        let bad = DecodedImage {
            width: 10,
            height: 10,
            rgba: vec![0; 4],
            source_width: 10,
            source_height: 10,
        };
        assert!(encode_wire(&bad, WireFormat::Rgba).is_err());
        Ok(())
    }

    #[test]
    fn platform_decoder_handles_heic() -> Result<()> {
        fn fake(_: &[u8], o: &DecodeOptions) -> Result<DecodedImage> {
            let (w, h) = (o.max_width.unwrap_or(1), o.max_height.unwrap_or(1));
            Ok(DecodedImage {
                width: w,
                height: h,
                rgba: vec![7; w as usize * h as usize * 4],
                source_width: w,
                source_height: h,
            })
        }
        // ftyp heic の箱だけの見本（形式の判定に足りる）
        let mut heic = vec![0, 0, 0, 24];
        heic.extend_from_slice(b"ftypheic\0\0\0\0mif1heic");
        assert!(matches!(
            decode_with(&heic, &DecodeOptions::fit(4, 4), None),
            Err(Error::Unsupported(_))
        ));
        let img = decode_with(&heic, &DecodeOptions::fit(4, 3), Some(fake))?;
        assert_eq!((img.width, img.height, img.rgba[0]), (4, 3, 7));
        Ok(())
    }
}
