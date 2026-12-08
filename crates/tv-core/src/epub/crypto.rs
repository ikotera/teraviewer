//! `META-INF/encryption.xml` の解析と、難読化されたフォントの復号（R-018）。
//!
//! - IDPF 方式（`http://www.idpf.org/2008/embedding`）: 一意の識別子から空白（U+0020・U+0009・
//!   U+000D・U+000A）を除いた文字列の SHA-1（20 バイト）を鍵に、先頭 1040 バイトを XOR する。
//! - Adobe 方式（`http://ns.adobe.com/pdf/enc#RC`）: 識別子の UUID の 16 バイトを鍵に、先頭
//!   1024 バイトを XOR する。
//! - それ以外の暗号化（AES 等）が 1 つでもあれば DRM 付きとみなし、本を開かない（PLAN §2 対象外）。

use std::collections::HashMap;

use sha1::{Digest, Sha1};

use super::markup::Element;
use super::path::{normalize_path, percent_decode};

/// IDPF 方式の難読化のアルゴリズムの URI。
pub const IDPF_OBFUSCATION: &str = "http://www.idpf.org/2008/embedding";
/// Adobe 方式の難読化のアルゴリズムの URI。
pub const ADOBE_OBFUSCATION: &str = "http://ns.adobe.com/pdf/enc#RC";

/// 難読化の方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Obfuscation {
    /// IDPF 方式（EPUB 3 の標準）。
    Idpf,
    /// Adobe 方式（古い Adobe の制作ツール）。
    Adobe,
}

impl Obfuscation {
    /// 表示用の名前。
    pub fn name(self) -> &'static str {
        match self {
            Obfuscation::Idpf => "IDPF",
            Obfuscation::Adobe => "Adobe",
        }
    }
}

/// encryption.xml の中身。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Encryption {
    /// 難読化された資源（本の根からのパス → 方式）。
    pub obfuscated: HashMap<String, Obfuscation>,
    /// DRM と判断した暗号化（アルゴリズムの URI と資源のパス）。
    pub drm: Vec<(String, String)>,
    /// `EncryptedKey` があるか（鍵の配布は DRM の印）。
    pub has_encrypted_key: bool,
}

impl Encryption {
    /// DRM 付きか。
    pub fn is_drm(&self) -> bool {
        !self.drm.is_empty()
    }
}

/// encryption.xml の木を解析する。
pub(crate) fn parse_encryption(doc: &Element) -> Encryption {
    let mut enc = Encryption::default();
    let mut keys = Vec::new();
    doc.descendants("EncryptedKey", &mut keys);
    enc.has_encrypted_key = !keys.is_empty();
    let mut datas = Vec::new();
    doc.descendants("EncryptedData", &mut datas);
    for d in datas {
        let alg = d
            .child("EncryptionMethod")
            .and_then(|m| m.attr("Algorithm"))
            .unwrap_or("")
            .trim()
            .to_string();
        let uri = d
            .child("CipherData")
            .and_then(|c| c.child("CipherReference"))
            .and_then(|r| r.attr("URI"))
            .unwrap_or("")
            .trim();
        // URI は本の根からの相対パス（OCF）
        let path = percent_decode(uri)
            .ok()
            .and_then(|p| normalize_path(p.trim_start_matches('/')).ok())
            .unwrap_or_else(|| uri.to_string());
        match alg.as_str() {
            IDPF_OBFUSCATION => {
                enc.obfuscated.insert(path, Obfuscation::Idpf);
            }
            ADOBE_OBFUSCATION => {
                enc.obfuscated.insert(path, Obfuscation::Adobe);
            }
            _ => enc.drm.push((alg, path)),
        }
    }
    enc
}

/// IDPF 方式の鍵（一意の識別子から空白を除いた文字列の SHA-1）。
pub fn idpf_key(unique_identifier: &str) -> [u8; 20] {
    let cleaned: String = unique_identifier
        .chars()
        .filter(|c| !matches!(c, ' ' | '\t' | '\r' | '\n'))
        .collect();
    let digest = Sha1::digest(cleaned.as_bytes());
    let mut key = [0u8; 20];
    key.copy_from_slice(digest.as_slice());
    key
}

/// Adobe 方式の鍵（識別子の UUID の 16 バイト）。UUID でなければ `None`。
pub fn adobe_key(identifier: &str) -> Option<[u8; 16]> {
    let s = identifier.trim();
    let s = s
        .strip_prefix("urn:uuid:")
        .or_else(|| s.strip_prefix("uuid:"))
        .unwrap_or(s);
    let hex: Vec<u8> = s.bytes().filter(|c| *c != b'-' && *c != b':').collect();
    if hex.len() != 32 {
        return None;
    }
    let mut key = [0u8; 16];
    for (i, k) in key.iter_mut().enumerate() {
        let pair = std::str::from_utf8(&hex[i * 2..i * 2 + 2]).ok()?;
        *k = u8::from_str_radix(pair, 16).ok()?;
    }
    Some(key)
}

/// 先頭 `len` バイトを鍵で XOR する（難読化と復号は同じ操作）。
pub fn xor_prefix(data: &mut [u8], key: &[u8], len: usize) {
    if key.is_empty() {
        return;
    }
    for (i, b) in data.iter_mut().take(len).enumerate() {
        *b ^= key[i % key.len()];
    }
}

/// 難読化を戻す。IDPF は一意の識別子、Adobe は識別子の並び（UUID のものを使う）が要る。
/// 鍵が作れなければ偽を返す（中身は変えない）。
pub fn deobfuscate(
    data: &mut [u8],
    method: Obfuscation,
    unique_identifier: Option<&str>,
    identifiers: &[String],
) -> bool {
    match method {
        Obfuscation::Idpf => {
            let Some(uid) = unique_identifier else {
                return false;
            };
            xor_prefix(data, &idpf_key(uid), 1040);
            true
        }
        Obfuscation::Adobe => {
            let key = unique_identifier
                .and_then(adobe_key)
                .or_else(|| identifiers.iter().find_map(|i| adobe_key(i)));
            let Some(key) = key else { return false };
            xor_prefix(data, &key, 1024);
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        // 空白は鍵に入れない
        assert_eq!(idpf_key("urn:uuid:1 2\n"), idpf_key("urn:uuid:12"));
        assert_eq!(
            adobe_key("urn:uuid:01234567-89ab-cdef-0123-456789ABCDEF"),
            Some([
                0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x01, 0x23, 0x45, 0x67, 0x89, 0xab,
                0xcd, 0xef
            ])
        );
        assert_eq!(adobe_key("isbn:9784000000000"), None);
        assert_eq!(
            adobe_key("urn:uuid:zz234567-89ab-cdef-0123-456789abcdef"),
            None
        );
    }

    #[test]
    fn xor_roundtrip() {
        let orig: Vec<u8> = (0..3000u32).map(|i| (i * 7) as u8).collect();
        let mut d = orig.clone();
        let ids = vec!["urn:uuid:01234567-89ab-cdef-0123-456789abcdef".to_string()];
        assert!(deobfuscate(&mut d, Obfuscation::Idpf, Some("abc"), &ids));
        assert_ne!(d[..1040], orig[..1040]);
        assert_eq!(d[1040..], orig[1040..]);
        assert!(deobfuscate(&mut d, Obfuscation::Idpf, Some("abc"), &ids));
        assert_eq!(d, orig);
        assert!(deobfuscate(
            &mut d,
            Obfuscation::Adobe,
            Some("isbn:1"),
            &ids
        ));
        assert_eq!(d[1024..], orig[1024..]);
        assert!(!deobfuscate(&mut d, Obfuscation::Adobe, None, &[]));
        // 1040 バイトより短いファイルも壊さない
        let mut short = vec![1u8; 10];
        assert!(deobfuscate(&mut short, Obfuscation::Idpf, Some("x"), &[]));
        assert_eq!(short.len(), 10);
    }
}
