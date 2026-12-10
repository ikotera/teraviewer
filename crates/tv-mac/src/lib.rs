//! teraviewer の macOS 固有の処理（PLAN §8.1）。S6 では HEIC・AVIF の復号（R-029）、S8a で OS のフォント、
//! S10 で iCloud Drive の項目の状態とダウンロード（[`cloud`]）・SMB のパスワードのキーチェーン（[`keychain`]）。
//!
//! - [`decode`] は ImageIO の `CGImageSourceCreateThumbnailAtIndex` で、表示の大きさに縮小しながら復号する
//!   （元の画像の全体を復号しないので、4K の HEIC でもメモリのピークが小さい）。向き（`irot`・EXIF）は ImageIO が当てる。
//! - 出力は tv-core と同じ RGBA 8 ビット（透明な所は白で塗る。色は sRGB に変換する）。
//! - macOS 以外では常に [`tv_core::Error::Unsupported`]（他 OS は libheif 等を将来検討。PLAN §6）。
//!
//! tv-core の [`tv_core::pages::PlatformDecoder`] の形なので、`ImageSource::new(book, Some(tv_mac::decode))`
//! のように渡す。

use tv_core::img::{DecodeOptions, DecodedImage};
use tv_core::{Error, Result};

pub mod cloud;
pub mod keychain;

/// この OS で使えるか（macOS なら `true`）。
pub const AVAILABLE: bool = cfg!(target_os = "macos");

/// HEIC・AVIF 等（ImageIO が読める形式）を、`opts` の大きさに収まるよう縮小しながら復号する。
pub fn decode(bytes: &[u8], opts: &DecodeOptions) -> Result<DecodedImage> {
    // 元の寸法（向きを当てた後）は tv-core が箱から読む。画素数の上限もここで確かめる
    let info = tv_core::img::probe(bytes).ok();
    if let Some(i) = info
        && i.pixels() > opts.max_pixels
    {
        return Err(Error::Limit(format!(
            "画素数 {}×{} が上限 {} を超えた",
            i.width, i.height, opts.max_pixels
        )));
    }
    let target = info.map(|i| opts.target_size(i.width, i.height));
    let max_side = match (target, opts.max_width, opts.max_height) {
        (Some((w, h)), _, _) => w.max(h),
        (None, Some(w), Some(h)) => w.max(h),
        (None, Some(v), None) | (None, None, Some(v)) => v,
        (None, None, None) => 16_384,
    };
    let (w, h, rgba) = imp::thumbnail(bytes, max_side.max(1))?;
    let (sw, sh) = info.map_or((w, h), |i| (i.width, i.height));
    Ok(DecodedImage {
        width: w,
        height: h,
        rgba,
        source_width: sw,
        source_height: sh,
    })
}

/// OS に入っているフォントのファミリー（S8a。R-048）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontFamily {
    /// ファミリー名（CSS の `font-family` にそのまま使える名前）。
    pub name: String,
    /// 日本語の文字（かな・漢字）を持つか（持たないフォントは、縦書きでは日本語の文字を別のフォントで出す）。
    /// 確かめられなかったときは `None`。
    pub japanese: Option<bool>,
}

/// OS に入っているフォントのファミリーの一覧（名前の順。`.` で始まる隠しフォントは除く）。時間がかかる
/// （数百のフォントを開く）ので、UI のスレッドでは呼ばない。macOS 以外は空。
pub fn font_families() -> Vec<FontFamily> {
    let mut v = fonts::families();
    v.retain(|f| !f.name.starts_with('.') && !f.name.trim().is_empty());
    v.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(a.name.cmp(&b.name))
    });
    v.dedup_by(|a, b| a.name == b.name);
    v
}

#[cfg(target_os = "macos")]
mod fonts {
    // Core Text の C の関数を呼ぶため、このモジュールだけ unsafe を許す。
    // 理由: objc2-core-text の束ねは、CTFontManagerCopyAvailableFontFamilyNames・CTFontCreateWithName・
    // CTFontGetGlyphsForCharacters を unsafe fn として公開している。渡すポインタは、この関数の中の配列だけ。
    #![allow(unsafe_code)]

    use std::ptr::NonNull;

    use objc2_core_foundation::{CFArray, CFRetained, CFString};
    use objc2_core_text::{CTFont, CTFontManagerCopyAvailableFontFamilyNames};

    use super::FontFamily;

    pub fn families() -> Vec<FontFamily> {
        // SAFETY: 引数の無い関数。戻り値は CFString の配列（Core Text の文書による）
        let names = unsafe { CTFontManagerCopyAvailableFontFamilyNames() };
        // SAFETY: 中身は CFString（同上）
        let names: CFRetained<CFArray<CFString>> = unsafe { CFRetained::cast_unchecked(names) };
        let mut out = Vec::with_capacity(names.len());
        for i in 0..names.len() {
            let Some(n) = names.get(i) else { continue };
            let name = n.to_string();
            out.push(FontFamily {
                japanese: has_japanese(&n, &name),
                name,
            });
        }
        out
    }

    /// 「あ」「漢」の字形を持つか。名前で開いたフォントのファミリーが違えば（名前で見つからず代わりの
    /// フォントが開いた）分からない。
    fn has_japanese(n: &CFString, name: &str) -> Option<bool> {
        // SAFETY: n は生きている CFString、行列は無し（NULL を許す引数）
        let font = unsafe { CTFont::with_name(n, 12.0, std::ptr::null()) };
        // SAFETY: font は生きている CTFont
        let fam = unsafe { font.family_name() }.to_string();
        if fam != name {
            return None;
        }
        let mut chars: [u16; 2] = [0x3042, 0x6F22];
        let mut glyphs: [u16; 2] = [0, 0];
        // SAFETY: 2 つの要素の配列を、数 2 で渡す（配列はこの関数の中で生きている）
        let ok = unsafe {
            font.glyphs_for_characters(
                NonNull::new_unchecked(chars.as_mut_ptr()),
                NonNull::new_unchecked(glyphs.as_mut_ptr()),
                2,
            )
        };
        Some(ok && glyphs.iter().all(|g| *g != 0))
    }
}

#[cfg(not(target_os = "macos"))]
mod fonts {
    pub fn families() -> Vec<super::FontFamily> {
        Vec::new()
    }
}

/// 使い終わって空いている malloc の領域を OS に返す（`malloc_zone_pressure_relief`）。返したバイト数。
///
/// macOS の malloc は、数百 KB〜数 MB の大きさ（medium）の解放した領域を書き込み済みのまま持ち続け、
/// phys_footprint に数えられる。4K の画像の復号の作業領域（1 枚 数 MB × 数個）がこれに当たるので、
/// 復号が一段落したとき（列が空になったとき）に呼ぶ（S6。docs/steps/S6.md の計測）。macOS 以外は何もしない。
pub fn release_free_memory() -> usize {
    mem::relief()
}

/// malloc の全部のゾーンの統計（使っているバイト数, 確保しているバイト数）。計測用。macOS 以外は (0, 0)。
pub fn malloc_stats() -> (usize, usize) {
    mem::stats()
}

#[cfg(target_os = "macos")]
mod mem {
    // libSystem の malloc の関数を 1 つ呼ぶため、このモジュールだけ unsafe を許す。
    // 理由: Rust の標準には OS の malloc に空きを返させる手段が無い。引数は「全部のゾーン」（null）と「全部」（0）だけ。
    #![allow(unsafe_code)]
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Default)]
    struct MallocStatistics {
        blocks_in_use: u32,
        size_in_use: usize,
        max_size_in_use: usize,
        size_allocated: usize,
    }

    unsafe extern "C" {
        fn malloc_zone_pressure_relief(zone: *mut c_void, goal: usize) -> usize;
        fn malloc_zone_statistics(zone: *mut c_void, stats: *mut MallocStatistics);
    }

    pub fn stats() -> (usize, usize) {
        let mut st = MallocStatistics::default();
        // SAFETY: null は「全部のゾーン」。st はこの関数の中の値（C の malloc_statistics_t と同じ並び）
        unsafe { malloc_zone_statistics(std::ptr::null_mut(), &raw mut st) };
        (st.size_in_use, st.size_allocated)
    }

    pub fn relief() -> usize {
        // SAFETY: null は「全部のゾーン」の意味（malloc_zone_pressure_relief(3)）。ポインタは渡さない
        unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) }
    }
}

#[cfg(not(target_os = "macos"))]
mod mem {
    pub fn relief() -> usize {
        0
    }
    pub fn stats() -> (usize, usize) {
        (0, 0)
    }
}

#[cfg(target_os = "macos")]
mod imp {
    // ImageIO・Core Graphics の C の関数を呼ぶため、このモジュールだけ unsafe を許す。
    // 理由: objc2 系の束ねでも、CGImageSource の作成・縮小と CGBitmapContextCreate（自分のバッファーに描かせる）は
    // unsafe fn として公開されている。渡すポインタは、この関数の中で確保した Vec の先頭（大きさは行の長さ × 高さ）だけ。
    #![allow(unsafe_code)]

    use std::ffi::c_void;

    use objc2_core_foundation::{
        CFBoolean, CFData, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect,
        CGSize,
    };
    use objc2_core_graphics::{
        CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo,
    };
    use objc2_image_io::{
        CGImageSource, kCGImageSourceCreateThumbnailFromImageAlways,
        kCGImageSourceCreateThumbnailWithTransform, kCGImageSourceShouldCache,
        kCGImageSourceThumbnailMaxPixelSize,
    };
    use tv_core::{Error, Result};

    /// 長い辺を `max_side` 以下にした画像を RGBA で返す（幅・高さ・画素）。
    pub fn thumbnail(bytes: &[u8], max_side: u32) -> Result<(u32, u32, Vec<u8>)> {
        let data = CFData::from_bytes(bytes);
        let no_cache: &CFType = CFBoolean::new(false).as_ref();
        let yes: &CFType = CFBoolean::new(true).as_ref();
        let size = CFNumber::new_i64(i64::from(max_side));
        let size: &CFType = size.as_ref();
        // SAFETY: 定数は ImageIO が持つ静的な CFString（読むだけ）
        let (k_cache, k_always, k_transform, k_max) = unsafe {
            (
                kCGImageSourceShouldCache,
                kCGImageSourceCreateThumbnailFromImageAlways,
                kCGImageSourceCreateThumbnailWithTransform,
                kCGImageSourceThumbnailMaxPixelSize,
            )
        };
        let src_opts: CFRetained<CFDictionary<CFString, CFType>> =
            CFDictionary::from_slices(&[k_cache], &[no_cache]);
        // SAFETY: data・辞書は生きている CF の値
        let source: CFRetained<CGImageSource> =
            unsafe { CGImageSource::with_data(&data, Some(src_opts.as_opaque())) }
                .ok_or_else(|| Error::Corrupt("ImageIO が画像を開けない".into()))?;
        let thumb_opts: CFRetained<CFDictionary<CFString, CFType>> = CFDictionary::from_slices(
            &[k_always, k_transform, k_max, k_cache],
            &[yes, yes, size, no_cache],
        );
        // SAFETY: source・辞書は生きている CF の値。0 番目の画像（HEIC の主画像）
        let image: CFRetained<CGImage> =
            unsafe { source.thumbnail_at_index(0, Some(thumb_opts.as_opaque())) }
                .ok_or_else(|| Error::Corrupt("ImageIO が画像を復号できない".into()))?;
        let w = CGImage::width(Some(&image));
        let h = CGImage::height(Some(&image));
        if w == 0 || h == 0 || w > 65_535 || h > 65_535 {
            return Err(Error::Corrupt(format!(
                "ImageIO の結果の寸法が不正: {w}×{h}"
            )));
        }
        let stride = w * 4;
        // 透明な所は白にする（RGBX に描く前に白で埋める）
        let mut buf = vec![255u8; stride * h];
        // SAFETY: 定数は Core Graphics の静的な CFString
        let srgb = CGColorSpace::with_name(Some(unsafe { objc2_core_graphics::kCGColorSpaceSRGB }))
            .ok_or_else(|| Error::Corrupt("sRGB の色空間を作れない".into()))?;
        // RGBX（4 バイト目は使わない）、メモリの並びは R, G, B, X（既定のバイト順）
        let info = CGImageAlphaInfo::NoneSkipLast.0;
        // SAFETY: buf は stride × h バイトで、ctx より長く生きる（ctx はこの関数の中で捨てる）
        let ctx: CFRetained<CGContext> = unsafe {
            CGBitmapContextCreate(
                buf.as_mut_ptr().cast::<c_void>(),
                w,
                h,
                8,
                stride,
                Some(&srgb),
                info,
            )
        }
        .ok_or_else(|| Error::Corrupt("描画先を作れない".into()))?;
        let rect = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(w as f64, h as f64));
        CGContext::draw_image(Some(&ctx), rect, Some(&image));
        drop(ctx);
        for px in buf.chunks_exact_mut(4) {
            px[3] = 255;
        }
        Ok((w as u32, h as u32, buf))
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use tv_core::{Error, Result};

    pub fn thumbnail(_bytes: &[u8], _max_side: u32) -> Result<(u32, u32, Vec<u8>)> {
        Err(Error::Unsupported(
            "この OS では HEIC を復号できない".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    #[test]
    #[cfg(target_os = "macos")]
    fn font_families_include_hiragino_with_japanese_glyphs() {
        let t = std::time::Instant::now();
        let v = super::font_families();
        eprintln!("font families: {} in {:?}", v.len(), t.elapsed());
        assert!(v.len() > 20);
        assert!(v.iter().all(|f| !f.name.starts_with('.')));
        let hira = v
            .iter()
            .find(|f| f.name.starts_with("Hiragino"))
            .expect("Hiragino");
        assert_eq!(hira.japanese, Some(true), "{hira:?}");
        if let Some(h) = v.iter().find(|f| f.name == "Helvetica") {
            assert_eq!(h.japanese, Some(false));
        }
    }
    use super::*;

    /// 左半分が赤・右半分が青の無圧縮の BMP（sips に渡して HEIC にする）。
    fn bmp(w: u32, h: u32) -> Vec<u8> {
        let row = w * 3;
        let pad = (4 - row % 4) % 4;
        let size = 54 + (row + pad) * h;
        let mut b = Vec::with_capacity(size as usize);
        b.extend_from_slice(b"BM");
        b.extend_from_slice(&size.to_le_bytes());
        b.extend_from_slice(&[0, 0, 0, 0]);
        b.extend_from_slice(&54u32.to_le_bytes());
        b.extend_from_slice(&40u32.to_le_bytes());
        b.extend_from_slice(&(w as i32).to_le_bytes());
        b.extend_from_slice(&(h as i32).to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&24u16.to_le_bytes());
        b.extend_from_slice(&[0; 24]);
        for _y in 0..h {
            for x in 0..w {
                // BGR
                if x < w / 2 {
                    b.extend_from_slice(&[0, 0, 255]);
                } else {
                    b.extend_from_slice(&[255, 0, 0]);
                }
            }
            b.extend(std::iter::repeat_n(0, pad as usize));
        }
        b
    }

    /// `sips`（macOS の標準のコマンド）で HEIC の見本を作る。作れなければ `None`。
    fn make_heic(w: u32, h: u32) -> Option<Vec<u8>> {
        let dir = std::env::temp_dir().join(format!("tv-mac-{}-{w}x{h}", std::process::id()));
        std::fs::create_dir_all(&dir).ok()?;
        let src = dir.join("a.bmp");
        let heic = dir.join("a.heic");
        std::fs::write(&src, bmp(w, h)).ok()?;
        let ok = std::process::Command::new("sips")
            .args(["-s", "format", "heic"])
            .arg(&src)
            .arg("--out")
            .arg(&heic)
            .output()
            .ok()?
            .status
            .success();
        let r = if ok { std::fs::read(&heic).ok() } else { None };
        let _ = std::fs::remove_dir_all(&dir);
        r
    }

    #[test]
    fn decodes_heic_scaled_down() {
        if !AVAILABLE {
            return;
        }
        let Some(heic) = make_heic(1600, 1200) else {
            eprintln!("sips で HEIC を作れないので飛ばす");
            return;
        };
        assert_eq!(
            tv_core::img::detect(&heic),
            Some(tv_core::img::ImageFormat::Heic)
        );
        let img = decode(&heic, &DecodeOptions::fit(400, 400)).unwrap();
        assert_eq!((img.width, img.height), (400, 300));
        assert_eq!((img.source_width, img.source_height), (1600, 1200));
        assert_eq!(img.rgba.len(), 400 * 300 * 4);
        // 左は赤、右は青（HEIC の非可逆の圧縮の分は許す）
        let px = |x: usize, y: usize| img.rgba[(y * 400 + x) * 4..(y * 400 + x) * 4 + 4].to_vec();
        let l = px(50, 150);
        let r = px(350, 150);
        assert!(l[0] > 180 && l[2] < 80 && l[3] == 255, "{l:?}");
        assert!(r[2] > 180 && r[0] < 80, "{r:?}");
        // 画素数の上限
        let small = DecodeOptions {
            max_pixels: 1000,
            ..DecodeOptions::fit(400, 400)
        };
        assert!(matches!(decode(&heic, &small), Err(Error::Limit(_))));
    }

    #[test]
    fn broken_input_is_an_error() {
        if !AVAILABLE {
            return;
        }
        let mut junk = vec![0, 0, 0, 24];
        junk.extend_from_slice(b"ftypheic\0\0\0\0mif1heic");
        junk.extend_from_slice(&[0xAB; 100]);
        assert!(decode(&junk, &DecodeOptions::fit(100, 100)).is_err());
        assert!(decode(b"", &DecodeOptions::fit(100, 100)).is_err());
    }
}