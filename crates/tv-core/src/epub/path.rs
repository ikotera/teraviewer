//! 本の中のパスの解決と、資源の MIME 型・CSP（PLAN §5）。
//!
//! パスは本（EPUB の入れ物）の根からの相対パスで、区切りは `/`。href はパーセントエンコードを
//! 戻してから `.`・`..` を畳む。根より上へ出る `..` は [`Error::InvalidPath`]。

use crate::error::{Error, Result};

/// 本の XHTML・資源を返すときに付ける CSP（Content Security Policy）。
///
/// 本の中のスクリプトを止め（`script-src 'none'`）、外部（http/https）の資源を読まない。
/// 本の資源は同じ出どころ（S7 で作る Tauri のカスタム URL スキーム。`'self'`）と `data:` だけを許す。
/// 読書画面のページ割りの JavaScript はアプリ側の文書に置き、本の文書の中では動かさない前提（S7 で
/// iframe の構成を決めたら見直す。推測）。
pub const CONTENT_SECURITY_POLICY: &str = "default-src 'none'; \
script-src 'none'; \
object-src 'none'; \
style-src 'self' 'unsafe-inline' data:; \
img-src 'self' data:; \
font-src 'self' data:; \
media-src 'self' data:; \
frame-src 'none'; \
connect-src 'none'; \
form-action 'none'; \
base-uri 'self'";

/// href の解決結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Href {
    /// 本の中。
    Internal {
        /// 本の根からのパス（パーセントエンコードを戻した形）。
        path: String,
        /// `#` の後ろ（パーセントエンコードを戻した形）。
        fragment: Option<String>,
    },
    /// 本の外（`http:`・`mailto:` 等、スキームの付いたもの）。
    External(String),
}

/// `%XX` を戻す。`%` の後ろが 16 進でなければ `%` をそのまま残す。UTF-8 でなければ不正なパス。
pub fn percent_decode(s: &str) -> Result<String> {
    if !s.contains('%') {
        return Ok(s.to_string());
    }
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push(h * 16 + l);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).map_err(|_| Error::InvalidPath(s.to_string()))
}

fn hex(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// パスの `.`・`..`・空の部分を畳む。根より上へ出る `..`、NUL を含むものは不正。
pub fn normalize_path(path: &str) -> Result<String> {
    if path.contains('\0') {
        return Err(Error::InvalidPath(path.to_string()));
    }
    let mut parts: Vec<&str> = Vec::new();
    for p in path.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err(Error::InvalidPath(format!("本の外を指す: {path}")));
                }
            }
            p => parts.push(p),
        }
    }
    Ok(parts.join("/"))
}

/// パスのフォルダの部分（`a/b/c.xhtml` → `a/b`、`c.xhtml` → ``）。
pub fn parent_dir(path: &str) -> &str {
    path.rfind('/').map_or("", |i| &path[..i])
}

/// `a/b` と `c/d` をつなぐ。
pub fn join(dir: &str, rel: &str) -> String {
    if dir.is_empty() {
        rel.to_string()
    } else {
        format!("{dir}/{rel}")
    }
}

/// スキーム（`http:`・`mailto:` 等）が付いているか。
fn has_scheme(s: &str) -> bool {
    let Some(colon) = s.find(':') else {
        return false;
    };
    let scheme = &s[..colon];
    !scheme.is_empty()
        && scheme.as_bytes()[0].is_ascii_alphabetic()
        && scheme
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'.'))
        && !s[..colon].contains('/')
}

/// `base_file`（本の根からのパス）の中に書かれた `href` を解決する。
///
/// `#x` だけなら `base_file` 自身、`/` で始まるものは本の根から、`?` 以降は捨てる。
pub fn resolve_href(base_file: &str, href: &str) -> Result<Href> {
    let href = href.trim();
    if has_scheme(href) {
        return Ok(Href::External(href.to_string()));
    }
    let (rest, fragment) = match href.split_once('#') {
        Some((a, f)) => (a, Some(percent_decode(f)?)),
        None => (href, None),
    };
    let rest = rest.split('?').next().unwrap_or("");
    let path = if rest.is_empty() {
        base_file.to_string()
    } else {
        let decoded = percent_decode(rest)?;
        if let Some(abs) = decoded.strip_prefix('/') {
            normalize_path(abs)?
        } else {
            normalize_path(&join(parent_dir(base_file), &decoded))?
        }
    };
    Ok(Href::Internal {
        path,
        fragment: fragment.filter(|f| !f.is_empty()),
    })
}

/// URL のパスの部分（カスタム URL スキームの要求）を本の中のパスにする。
///
/// 先頭の `/` を外し、`?`・`#` 以降を捨て、パーセントエンコードを戻して畳む。
pub fn request_path(url_path: &str) -> Result<String> {
    let p = url_path.split(['?', '#']).next().unwrap_or("");
    let p = percent_decode(p.trim_start_matches('/'))?;
    let p = normalize_path(&p)?;
    if p.is_empty() {
        return Err(Error::InvalidPath(url_path.to_string()));
    }
    Ok(p)
}

/// 拡張子から MIME 型を決める。知らない拡張子は `None`。
pub fn mime_from_extension(path: &str) -> Option<&'static str> {
    let ext = path
        .rsplit('/')
        .next()?
        .rsplit_once('.')?
        .1
        .to_ascii_lowercase();
    Some(match ext.as_str() {
        "xhtml" | "xht" => "application/xhtml+xml",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "svg" => "image/svg+xml",
        "jpg" | "jpeg" | "jpe" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "heic" => "image/heic",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "ogg" | "oga" => "audio/ogg",
        "opus" => "audio/opus",
        "wav" => "audio/wav",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "ncx" => "application/x-dtbncx+xml",
        "opf" => "application/oebps-package+xml",
        "smil" => "application/smil+xml",
        "pls" => "application/pls+xml",
        "xml" => "application/xml",
        "txt" => "text/plain",
        "json" => "application/json",
        _ => return None,
    })
}

/// 資源の MIME 型。拡張子を優先し、知らない拡張子なら manifest の値（知っている型に限る）、
/// それも無ければ `application/octet-stream`。
///
/// manifest の値を先に信じない理由: 悪意のある本が画像を `text/html` と申告して、HTML として
/// 解釈させることを防ぐ（CSP でスクリプトは止まるが、念のため）。
pub fn mime_for(path: &str, manifest_type: Option<&str>) -> String {
    if let Some(m) = mime_from_extension(path) {
        return m.to_string();
    }
    if let Some(t) = manifest_type {
        let t = t.trim().to_ascii_lowercase();
        let known = t.starts_with("image/")
            || t.starts_with("font/")
            || t.starts_with("audio/")
            || t.starts_with("video/")
            || matches!(
                t.as_str(),
                "application/xhtml+xml"
                    | "text/css"
                    | "application/x-dtbncx+xml"
                    | "application/vnd.ms-opentype"
                    | "application/font-woff"
                    | "application/x-font-ttf"
                    | "application/x-font-otf"
                    | "application/smil+xml"
                    | "text/plain"
            );
        if known {
            return t;
        }
    }
    "application/octet-stream".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_and_normalize() -> Result<()> {
        assert_eq!(percent_decode("a%20b%E3%81%82")?, "a bあ");
        assert_eq!(percent_decode("100%")?, "100%");
        assert_eq!(percent_decode("%zz")?, "%zz");
        assert!(percent_decode("%FF").is_err());
        assert_eq!(normalize_path("a/./b/../c")?, "a/c");
        assert!(normalize_path("../a").is_err());
        assert!(normalize_path("a/../../b").is_err());
        assert!(normalize_path("a\0b").is_err());
        Ok(())
    }

    #[test]
    fn resolve_hrefs() -> Result<()> {
        let base = "OEBPS/text/ch1.xhtml";
        assert_eq!(
            resolve_href(base, "../images/a%20b.jpg")?,
            Href::Internal {
                path: "OEBPS/images/a b.jpg".into(),
                fragment: None
            }
        );
        assert_eq!(
            resolve_href(base, "ch2.xhtml#p%E3%81%82")?,
            Href::Internal {
                path: "OEBPS/text/ch2.xhtml".into(),
                fragment: Some("pあ".into())
            }
        );
        assert_eq!(
            resolve_href(base, "#note1")?,
            Href::Internal {
                path: base.into(),
                fragment: Some("note1".into())
            }
        );
        assert_eq!(
            resolve_href(base, "/OEBPS/x.css?v=1")?,
            Href::Internal {
                path: "OEBPS/x.css".into(),
                fragment: None
            }
        );
        assert!(matches!(
            resolve_href(base, "https://example.com/x")?,
            Href::External(_)
        ));
        assert!(matches!(
            resolve_href(base, "mailto:a@b")?,
            Href::External(_)
        ));
        assert!(resolve_href(base, "../../../etc/passwd").is_err());
        assert!(resolve_href(base, "..%2F..%2F..%2Fetc").is_err());
        Ok(())
    }

    #[test]
    fn request_paths() -> Result<()> {
        assert_eq!(request_path("/OEBPS/a%20b.xhtml?x#y")?, "OEBPS/a b.xhtml");
        assert!(request_path("/../x").is_err());
        assert!(request_path("/").is_err());
        Ok(())
    }

    #[test]
    fn mimes() {
        assert_eq!(mime_for("a/B.XHTML", None), "application/xhtml+xml");
        assert_eq!(mime_for("a/b", Some("image/png")), "image/png");
        // 拡張子が画像なら、manifest の申告（text/html）より拡張子を信じる
        assert_eq!(mime_for("a/b.jpg", Some("text/html")), "image/jpeg");
        assert_eq!(
            mime_for("a/b", Some("text/html")),
            "application/octet-stream"
        );
        assert!(CONTENT_SECURITY_POLICY.contains("script-src 'none'"));
    }
}
