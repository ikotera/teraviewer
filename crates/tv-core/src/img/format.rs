//! 先頭のバイトでの画像の形式の判定と、名前（拡張子）での判定。

/// 画像の形式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImageFormat {
    /// JPEG。
    Jpeg,
    /// PNG。
    Png,
    /// GIF（最初のコマだけを扱う）。
    Gif,
    /// BMP。
    Bmp,
    /// TIFF。
    Tiff,
    /// WebP。
    WebP,
    /// HEIC・HEIF（判定と寸法まで。復号は tv-mac の ImageIO に回す）。
    Heic,
    /// AVIF（判定と寸法まで。復号は未対応）。
    Avif,
}

impl ImageFormat {
    /// 表示用の名前。
    pub fn name(self) -> &'static str {
        match self {
            ImageFormat::Jpeg => "JPEG",
            ImageFormat::Png => "PNG",
            ImageFormat::Gif => "GIF",
            ImageFormat::Bmp => "BMP",
            ImageFormat::Tiff => "TIFF",
            ImageFormat::WebP => "WebP",
            ImageFormat::Heic => "HEIC",
            ImageFormat::Avif => "AVIF",
        }
    }

    /// tv-core で復号できるか（HEIC・AVIF は不可）。
    pub fn decodable(self) -> bool {
        !matches!(self, ImageFormat::Heic | ImageFormat::Avif)
    }
}

/// 先頭のバイトから形式を判定する（16 バイトあれば足りる。ISOBMFF は最初の `ftyp` の箱を見る）。
pub fn detect(bytes: &[u8]) -> Option<ImageFormat> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(ImageFormat::Jpeg);
    }
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some(ImageFormat::Png);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(ImageFormat::Gif);
    }
    if bytes.len() >= 14 && bytes.starts_with(b"BM") {
        return Some(ImageFormat::Bmp);
    }
    if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        return Some(ImageFormat::Tiff);
    }
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return Some(ImageFormat::WebP);
    }
    detect_isobmff(bytes)
}

/// ISOBMFF（HEIC・AVIF）の `ftyp` の箱の主ブランドと互換ブランドを見る。
fn detect_isobmff(bytes: &[u8]) -> Option<ImageFormat> {
    if bytes.len() < 16 || &bytes[4..8] != b"ftyp" {
        return None;
    }
    let size = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let end = size.clamp(16, 4096).min(bytes.len());
    let major = &bytes[8..12];
    let mut brands = vec![major];
    let mut i = 16;
    while i + 4 <= end {
        brands.push(&bytes[i..i + 4]);
        i += 4;
    }
    const HEIC: [&[u8]; 8] = [
        b"heic", b"heix", b"hevc", b"hevx", b"heim", b"heis", b"mif1", b"msf1",
    ];
    // AVIF を先に見る（AVIF も互換ブランドに mif1 を持つ）
    if brands.iter().any(|b| *b == b"avif" || *b == b"avis") {
        return Some(ImageFormat::Avif);
    }
    if brands.iter().any(|b| HEIC.contains(b)) {
        return Some(ImageFormat::Heic);
    }
    None
}

/// 名前の拡張子から、画像らしいかを判定する（一覧の段階で使う。確定は [`detect`]）。
pub fn is_image_name(name: &str) -> bool {
    let Some((_, ext)) = name.rsplit_once('.') else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "jpg"
            | "jpeg"
            | "jpe"
            | "jfif"
            | "png"
            | "gif"
            | "bmp"
            | "tif"
            | "tiff"
            | "webp"
            | "heic"
            | "heif"
            | "avif"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_magic() {
        assert_eq!(
            detect(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0]),
            Some(ImageFormat::Jpeg)
        );
        assert_eq!(
            detect(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"),
            Some(ImageFormat::Png)
        );
        assert_eq!(detect(b"GIF89a\x01\0\x01\0"), Some(ImageFormat::Gif));
        assert_eq!(
            detect(b"BM\0\0\0\0\0\0\0\0\0\0\0\0\0\0"),
            Some(ImageFormat::Bmp)
        );
        assert_eq!(detect(b"II*\0\x08\0\0\0"), Some(ImageFormat::Tiff));
        assert_eq!(detect(b"MM\0*\0\0\0\x08"), Some(ImageFormat::Tiff));
        assert_eq!(detect(b"RIFF\0\0\0\0WEBPVP8 "), Some(ImageFormat::WebP));
        assert_eq!(
            detect(b"\0\0\0\x18ftypheic\0\0\0\0mif1heic"),
            Some(ImageFormat::Heic)
        );
        assert_eq!(
            detect(b"\0\0\0\x18ftypmif1\0\0\0\0mif1heic"),
            Some(ImageFormat::Heic)
        );
        assert_eq!(
            detect(b"\0\0\0\x1cftypavif\0\0\0\0avifmif1miaf"),
            Some(ImageFormat::Avif)
        );
        assert_eq!(detect(b"\0\0\0\x18ftypmp42\0\0\0\0isommp42"), None);
        assert_eq!(detect(b"PK\x03\x04"), None);
        assert_eq!(detect(b""), None);
        assert_eq!(detect(b"\xFF"), None);
        // ftyp の大きさが嘘でも panic しない
        assert_eq!(
            detect(b"\xFF\xFF\xFF\xFFftypheic\0\0\0\0"),
            Some(ImageFormat::Heic)
        );
    }

    #[test]
    fn image_names() {
        assert!(is_image_name("a/b/001.JPG"));
        assert!(is_image_name("x.heic"));
        assert!(!is_image_name("Thumbs.db"));
        assert!(!is_image_name("readme"));
        assert!(!is_image_name("a.txt"));
    }
}
