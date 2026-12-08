//! 画面の大きさに縮小しながらの復号。
//!
//! - JPEG は `jpeg-decoder` の DCT の縮小（1/2・1/4・1/8）で、目標の大きさ以上の最小の段で復号し、
//!   残りを `image` の縮小（三角フィルター）で合わせる。4K を 1920 px 幅にするなら 1/2 の段で済む。
//! - ほかの形式は全体を復号してから縮小する（PNG・WebP 等に縮小しながらの復号は無い）。
//! - HEIC・AVIF は復号しない（[`Error::Unsupported`]。macOS では tv-mac の ImageIO に回す）。
//! - 復号の前に、ヘッダーの寸法で画素数の上限（[`DecodeOptions::max_pixels`]）を確かめる。
//! - 出力は常に RGBA 8 ビット（WebView の `ImageData` にそのまま渡せる形）。EXIF の向きを当てる。

use std::io::Cursor;

use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, RgbaImage};

use super::format::{ImageFormat, detect};
use super::probe::{jpeg_dimensions, swaps_axes, to_image_format};
use crate::error::{Error, Result};

/// 復号の設定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeOptions {
    /// 表示の幅の上限（これより大きければ縦横比を保って縮小する。拡大はしない）。
    pub max_width: Option<u32>,
    /// 表示の高さの上限（同上）。
    pub max_height: Option<u32>,
    /// 復号を許す画素数の上限（ヘッダーの寸法で判定）。既定は 1 億 2800 万画素（約 11,300 px 四方）。
    pub max_pixels: u64,
}

impl Default for DecodeOptions {
    fn default() -> Self {
        Self {
            max_width: None,
            max_height: None,
            max_pixels: 128 * 1000 * 1000,
        }
    }
}

impl DecodeOptions {
    /// 幅と高さの上限（画面の大きさ）を指定する。
    pub fn fit(max_width: u32, max_height: u32) -> Self {
        Self {
            max_width: Some(max_width),
            max_height: Some(max_height),
            ..Self::default()
        }
    }

    /// 元の寸法から、縮小後の寸法を求める（拡大はしない。最小 1 px）。
    pub fn target_size(&self, w: u32, h: u32) -> (u32, u32) {
        let mut scale = 1.0f64;
        if let Some(mw) = self.max_width
            && w > mw
        {
            scale = scale.min(f64::from(mw) / f64::from(w));
        }
        if let Some(mh) = self.max_height
            && h > mh
        {
            scale = scale.min(f64::from(mh) / f64::from(h));
        }
        if scale >= 1.0 {
            return (w, h);
        }
        let tw = ((f64::from(w) * scale).round() as u32).max(1);
        let th = ((f64::from(h) * scale).round() as u32).max(1);
        (tw, th)
    }
}

/// 復号済みの画像（RGBA 8 ビット）。
#[derive(Clone, PartialEq, Eq)]
pub struct DecodedImage {
    /// 幅。
    pub width: u32,
    /// 高さ。
    pub height: u32,
    /// 画素（行優先、1 画素 4 バイト）。
    pub rgba: Vec<u8>,
    /// 元の画像の表示の幅（縮小の前。向きを当てた後）。
    pub source_width: u32,
    /// 元の画像の表示の高さ。
    pub source_height: u32,
}

impl std::fmt::Debug for DecodedImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DecodedImage")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("source_width", &self.source_width)
            .field("source_height", &self.source_height)
            .finish_non_exhaustive()
    }
}

impl DecodedImage {
    /// 画素の占めるバイト数（キャッシュの上限の計算に使う）。
    pub fn byte_len(&self) -> usize {
        self.rgba.len()
    }

    /// `image` の画像に変える（複製せずに移す）。
    pub fn into_rgba_image(self) -> Result<RgbaImage> {
        RgbaImage::from_raw(self.width, self.height, self.rgba)
            .ok_or_else(|| Error::Corrupt("画素の数が寸法と合わない".into()))
    }

    /// PNG に符号化する（CLI・試験用）。
    pub fn to_png(&self) -> Result<Vec<u8>> {
        let img = RgbaImage::from_raw(self.width, self.height, self.rgba.clone())
            .ok_or_else(|| Error::Corrupt("画素の数が寸法と合わない".into()))?;
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png)?;
        Ok(out.into_inner())
    }

    fn from_rgba(img: RgbaImage, source_width: u32, source_height: u32) -> Self {
        let (width, height) = img.dimensions();
        Self {
            width,
            height,
            rgba: img.into_raw(),
            source_width,
            source_height,
        }
    }

    /// 矩形で切り抜いた新しい画像を返す（矩形は画像の内側に収める）。
    pub fn crop(&self, rect: crate::crop::Rect) -> DecodedImage {
        let x0 = rect.x.min(self.width);
        let y0 = rect.y.min(self.height);
        let w = rect.width.min(self.width - x0);
        let h = rect.height.min(self.height - y0);
        let mut out = Vec::with_capacity(w as usize * h as usize * 4);
        for y in y0..y0 + h {
            let start = (y as usize * self.width as usize + x0 as usize) * 4;
            out.extend_from_slice(&self.rgba[start..start + w as usize * 4]);
        }
        DecodedImage {
            width: w,
            height: h,
            rgba: out,
            source_width: self.source_width,
            source_height: self.source_height,
        }
    }
}

/// 画像のバイト列を復号し、`opts` の大きさに縮小して返す。
pub fn decode(bytes: &[u8], opts: &DecodeOptions) -> Result<DecodedImage> {
    let format =
        detect(bytes).ok_or_else(|| Error::Unsupported("画像の形式を判定できない".into()))?;
    match format {
        ImageFormat::Jpeg => decode_jpeg(bytes, opts),
        ImageFormat::Heic | ImageFormat::Avif => Err(Error::Unsupported(format!(
            "{} の復号は tv-core では行わない（macOS では ImageIO で復号する予定）",
            format.name()
        ))),
        _ => decode_generic(bytes, format, opts),
    }
}

fn check_pixels(w: u32, h: u32, opts: &DecodeOptions) -> Result<()> {
    let px = u64::from(w) * u64::from(h);
    if px > opts.max_pixels {
        return Err(Error::Limit(format!(
            "画素数 {w}×{h} が上限 {} を超えた",
            opts.max_pixels
        )));
    }
    if w == 0 || h == 0 {
        return Err(Error::Corrupt("寸法が 0".into()));
    }
    Ok(())
}

fn decode_jpeg(bytes: &[u8], opts: &DecodeOptions) -> Result<DecodedImage> {
    // 向き（EXIF）を先に読む。寸法の上限もここで確かめる
    let (sw, sh, orientation) = jpeg_dimensions(bytes)?;
    check_pixels(sw, sh, opts)?;
    let (disp_w, disp_h) = if swaps_axes(orientation) {
        (sh, sw)
    } else {
        (sw, sh)
    };
    let (tw, th) = opts.target_size(disp_w, disp_h);
    // 格納の向きでの目標
    let (req_w, req_h) = if swaps_axes(orientation) {
        (th, tw)
    } else {
        (tw, th)
    };

    let mut dec = jpeg_decoder::Decoder::new(Cursor::new(bytes));
    dec.read_info()?;
    let clamp16 = |v: u32| u16::try_from(v).unwrap_or(u16::MAX).max(1);
    let (out_w, out_h) = if (req_w, req_h) != (sw, sh) {
        dec.scale(clamp16(req_w), clamp16(req_h))?
    } else {
        let info = dec
            .info()
            .ok_or_else(|| Error::Corrupt("JPEG の情報が読めない".into()))?;
        (info.width, info.height)
    };
    let pixels = dec.decode()?;
    let info = dec
        .info()
        .ok_or_else(|| Error::Corrupt("JPEG の情報が読めない".into()))?;
    let (w, h) = (u32::from(out_w), u32::from(out_h));
    let rgba = jpeg_to_rgba(&pixels, info.pixel_format, w, h)?;
    let img = RgbaImage::from_raw(w, h, rgba)
        .ok_or_else(|| Error::Corrupt("JPEG の画素の数が合わない".into()))?;
    let mut dynimg = DynamicImage::ImageRgba8(img);
    dynimg.apply_orientation(orientation);
    Ok(finish(dynimg.into_rgba8(), tw, th, disp_w, disp_h))
}

fn jpeg_to_rgba(px: &[u8], fmt: jpeg_decoder::PixelFormat, w: u32, h: u32) -> Result<Vec<u8>> {
    use jpeg_decoder::PixelFormat;
    let n = w as usize * h as usize;
    let need = n * fmt.pixel_bytes();
    if px.len() < need {
        return Err(Error::Corrupt("JPEG の画素が足りない".into()));
    }
    let mut out = Vec::with_capacity(n * 4);
    match fmt {
        PixelFormat::L8 => {
            for &l in &px[..n] {
                out.extend_from_slice(&[l, l, l, 255]);
            }
        }
        PixelFormat::L16 => {
            // jpeg-decoder の L16 はビッグエンディアン。上位のバイトだけを使う
            for c in px[..n * 2].chunks_exact(2) {
                out.extend_from_slice(&[c[0], c[0], c[0], 255]);
            }
        }
        PixelFormat::RGB24 => {
            for c in px[..n * 3].chunks_exact(3) {
                out.extend_from_slice(&[c[0], c[1], c[2], 255]);
            }
        }
        PixelFormat::CMYK32 => {
            // image 0.24（jpeg-decoder を使っていた頃）と同じ素朴な変換
            for c in px[..n * 4].chunks_exact(4) {
                let k = f32::from(c[3]) / 255.0;
                let conv = |v: u8| {
                    let v = f32::from(v) / 255.0;
                    let v = v * (1.0 - k) + k;
                    ((1.0 - v) * 255.0).round().clamp(0.0, 255.0) as u8
                };
                out.extend_from_slice(&[conv(c[0]), conv(c[1]), conv(c[2]), 255]);
            }
        }
    }
    Ok(out)
}

fn decode_generic(bytes: &[u8], format: ImageFormat, opts: &DecodeOptions) -> Result<DecodedImage> {
    let fmt = to_image_format(format)?;
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), fmt);
    let mut limits = image::Limits::default();
    // RGBA 8 ビットで上限の画素数ぶん＋作業用
    limits.max_alloc = Some(opts.max_pixels.saturating_mul(8));
    reader.limits(limits);
    let mut dec = reader.into_decoder()?;
    let (sw, sh) = dec.dimensions();
    check_pixels(sw, sh, opts)?;
    let orientation = dec.orientation().unwrap_or(Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(dec)?;
    img.apply_orientation(orientation);
    let (disp_w, disp_h) = (img.width(), img.height());
    let (tw, th) = opts.target_size(disp_w, disp_h);
    Ok(finish(img.into_rgba8(), tw, th, disp_w, disp_h))
}

/// 目標の大きさに合わせる（既に同じなら何もしない）。
fn finish(img: RgbaImage, tw: u32, th: u32, src_w: u32, src_h: u32) -> DecodedImage {
    let img = if img.dimensions() == (tw, th) {
        img
    } else {
        image::imageops::resize(&img, tw, th, FilterType::Triangle)
    };
    DecodedImage::from_rgba(img, src_w, src_h)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil;

    #[test]
    fn target_size_keeps_aspect_and_never_enlarges() {
        let o = DecodeOptions::fit(1920, 1080);
        assert_eq!(o.target_size(3840, 2160), (1920, 1080));
        assert_eq!(o.target_size(1000, 3000), (360, 1080));
        assert_eq!(o.target_size(800, 600), (800, 600));
        let o = DecodeOptions {
            max_width: Some(1920),
            ..DecodeOptions::default()
        };
        assert_eq!(o.target_size(3840, 5000), (1920, 2500));
        assert_eq!(o.target_size(100_000, 1), (1920, 1));
    }

    #[test]
    fn jpeg_scaled_decode() -> Result<()> {
        let jpeg = testutil::jpeg(800, 600, 1);
        let img = decode(
            &jpeg,
            &DecodeOptions {
                max_width: Some(200),
                ..DecodeOptions::default()
            },
        )?;
        assert_eq!((img.width, img.height), (200, 150));
        assert_eq!((img.source_width, img.source_height), (800, 600));
        assert_eq!(img.rgba.len(), 200 * 150 * 4);
        // 原寸
        let img = decode(&jpeg, &DecodeOptions::default())?;
        assert_eq!((img.width, img.height), (800, 600));
        // 中間の大きさ（1/2 の段で復号してから縮小）
        let img = decode(
            &jpeg,
            &DecodeOptions {
                max_width: Some(300),
                ..DecodeOptions::default()
            },
        )?;
        assert_eq!((img.width, img.height), (300, 225));
        Ok(())
    }

    #[test]
    fn jpeg_exif_orientation_is_applied() -> Result<()> {
        // 格納は 80×40、Orientation=6（時計回りに 90° 回して表示）→ 表示は 40×80
        let jpeg = testutil::jpeg_oriented(80, 40, 6);
        let info = crate::img::probe::probe(&jpeg)?;
        assert_eq!((info.width, info.height), (40, 80));
        let img = decode(&jpeg, &DecodeOptions::default())?;
        assert_eq!((img.width, img.height), (40, 80));
        let img = decode(
            &jpeg,
            &DecodeOptions {
                max_height: Some(40),
                ..DecodeOptions::default()
            },
        )?;
        assert_eq!((img.width, img.height), (20, 40));
        Ok(())
    }

    #[test]
    fn jpeg_grayscale() -> Result<()> {
        let jpeg = testutil::jpeg_gray(64, 32);
        let img = decode(&jpeg, &DecodeOptions::default())?;
        assert_eq!((img.width, img.height), (64, 32));
        Ok(())
    }

    #[test]
    fn png_decode_and_resize() -> Result<()> {
        let png = testutil::png(100, 50, |x, _| {
            if x < 50 {
                [255, 0, 0, 255]
            } else {
                [0, 0, 255, 255]
            }
        });
        let img = decode(&png, &DecodeOptions::fit(50, 50))?;
        assert_eq!((img.width, img.height), (50, 25));
        assert_eq!(&img.rgba[..4], &[255, 0, 0, 255]);
        Ok(())
    }

    #[test]
    fn pixel_limit() {
        let png = testutil::png(100, 100, |_, _| [0, 0, 0, 255]);
        let opts = DecodeOptions {
            max_pixels: 9_999,
            ..DecodeOptions::default()
        };
        assert!(matches!(decode(&png, &opts), Err(Error::Limit(_))));
        let jpeg = testutil::jpeg(100, 100, 0);
        assert!(matches!(decode(&jpeg, &opts), Err(Error::Limit(_))));
    }

    #[test]
    fn heic_is_unsupported() {
        let heic = crate::testutil::tiny_heic(0);
        assert!(matches!(
            decode(&heic, &DecodeOptions::default()),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn broken_images_are_errors() {
        let jpeg = testutil::jpeg(64, 64, 2);
        let png = testutil::png(64, 64, |x, y| [x as u8, y as u8, 0, 255]);
        for data in [&jpeg, &png] {
            // 途中で切れたもの
            for n in [0, 4, 20, data.len() / 3, data.len() / 2, data.len() - 1] {
                let r = decode(&data[..n], &DecodeOptions::default());
                // 切れた JPEG は jpeg-decoder が残りを灰色で埋めて成功することがある。panic しないことだけを見る
                let _ = r;
            }
            // 中身を壊したもの
            let mut bad = data.clone();
            for b in bad.iter_mut().skip(30).step_by(7) {
                *b ^= 0x5A;
            }
            let _ = decode(&bad, &DecodeOptions::default());
        }
        assert!(decode(b"garbage", &DecodeOptions::default()).is_err());
    }

    #[test]
    fn crop_copies_rect() -> Result<()> {
        let png = testutil::png(10, 10, |x, y| [x as u8, y as u8, 0, 255]);
        let img = decode(&png, &DecodeOptions::default())?;
        let c = img.crop(crate::crop::Rect {
            x: 2,
            y: 3,
            width: 4,
            height: 5,
        });
        assert_eq!((c.width, c.height), (4, 5));
        assert_eq!(&c.rgba[..4], &[2, 3, 0, 255]);
        // はみ出す矩形は内側に収める
        let c = img.crop(crate::crop::Rect {
            x: 8,
            y: 8,
            width: 10,
            height: 10,
        });
        assert_eq!((c.width, c.height), (2, 2));
        Ok(())
    }
}
