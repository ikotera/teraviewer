//! 画面の文言の辞書（PLAN §9.1 Q10）。Rust のメニューと WebView で共有する。

use std::{collections::BTreeMap, sync::OnceLock};
use tv_core::Error;

/// GUI にコアや OS のローカライズ済みの詳細を漏らさず、型で表示を選ぶ。
pub fn core_error(e: Error) -> String {
    let key = match &e {
        Error::Io(_) => "error.io",
        Error::NotFound(_) => "error.notFound",
        Error::InvalidPath(_) => "error.invalidPath",
        Error::Unsupported(_) => "error.unsupported",
        Error::Corrupt(_) => "error.corrupt",
        Error::Limit(_) => "error.limit",
        Error::Empty => "error.empty",
        Error::OutOfRange { .. } => "error.outOfRange",
        Error::Cancelled => "error.cancelled",
        Error::Drm(_) => "error.drm",
        Error::Password(_) => "error.password",
        Error::Timeout(_) => "error.timeout",
        Error::Library(_) => "error.library",
        Error::Database(_) => "error.database",
        Error::Auth(_) => "error.auth",
        Error::Network(_) => "error.network",
        Error::Offline(_) => "error.offline",
    };
    Strings::english().t(key)
}

/// 文言の辞書。
#[derive(Debug)]
pub struct Strings {
    map: BTreeMap<String, String>,
}

impl Strings {
    /// 英語の辞書（`_` で始まるキーは注記なので除く）。
    pub fn english() -> &'static Self {
        static DICTIONARY: OnceLock<Strings> = OnceLock::new();
        DICTIONARY.get_or_init(|| {
            let src = include_str!("../../../ui/strings/en.json");
            let map: BTreeMap<String, String> = serde_json::from_str(src).unwrap_or_default();
            Self {
                map: map
                    .into_iter()
                    .filter(|(k, _)| !k.starts_with('_'))
                    .collect(),
            }
        })
    }

    /// 文言（無ければキーそのもの。抜けが画面で分かるように）。
    pub fn t(&self, key: &str) -> String {
        self.map
            .get(key)
            .cloned()
            .unwrap_or_else(|| key.to_string())
    }

    /// `{名前}` を置き換えた文言。
    pub fn fmt(&self, key: &str, args: &[(&str, &str)]) -> String {
        let mut s = self.t(key);
        for (k, v) in args {
            s = s.replace(&format!("{{{k}}}"), v);
        }
        s
    }

    /// キーがあるか。
    pub fn has(&self, key: &str) -> bool {
        self.map.contains_key(key)
    }

    /// 画面の JS に渡す JSON。
    pub fn to_json(&self) -> String {
        serde_json::to_string(&self.map).unwrap_or_else(|_| "{}".into())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn gui_error_uses_the_variant_and_not_the_diagnostic() {
        assert_eq!(
            core_error(Error::NotFound("日本語のパス".into())),
            "The requested item could not be found."
        );
        assert_eq!(
            core_error(Error::Io(std::io::Error::other("入出力の詳細"))),
            "Could not read or write a file."
        );
        assert_eq!(core_error(Error::Empty), "This book has no pages.");
    }

    #[test]
    fn formats_and_falls_back_to_key() {
        let s = Strings::english();
        assert_eq!(
            s.fmt("app.version", &[("version", "1.2.3")]),
            "teraviewer v1.2.3"
        );
        assert_eq!(s.t("no.such.key"), "no.such.key");
        assert!(!s.has("_comment"), "注記は辞書に入れない");
    }

    /// 画面の JS・HTML が使うキー（`t('…')`・`fmt('…'`・`data-t="…"`）が全部辞書にある。
    #[test]
    fn every_key_used_by_ui_exists() {
        let s = Strings::english();
        let ui = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ui");
        let mut missing = Vec::new();
        let mut n = 0;
        for e in std::fs::read_dir(ui).unwrap() {
            let p = e.unwrap().path();
            let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("");
            if ext != "js" && ext != "html" {
                continue;
            }
            let src = std::fs::read_to_string(&p).unwrap();
            for pat in [
                "t('",
                "fmt('",
                "data-t=\"",
                "data-t-title=\"",
                "data-t-aria-label=\"",
                "data-t-placeholder=\"",
            ] {
                let close = if pat.ends_with('"') { '"' } else { '\'' };
                for (i, _) in src.match_indices(pat) {
                    // 識別子の途中（例: `set('`）は除く
                    if pat.starts_with('t')
                        && i > 0
                        && src[..i]
                            .chars()
                            .last()
                            .is_some_and(|c| c.is_alphanumeric() || c == '_')
                    {
                        continue;
                    }
                    let rest = &src[i + pat.len()..];
                    let Some(end) = rest.find(close) else {
                        continue;
                    };
                    let key = &rest[..end];
                    if key.contains('$') || key.contains('{') || key.ends_with('.') {
                        continue; // 組み立てるキー（`kind.${…}` 等）は下で別に確かめる
                    }
                    n += 1;
                    if !s.has(key) {
                        missing.push(format!("{}: {key}", p.display()));
                    }
                }
            }
        }
        assert!(n > 20, "キーを拾えていない（{n}）");
        assert!(missing.is_empty(), "辞書に無いキー: {missing:?}");
        // 組み立てるキー
        for k in ["epub", "pdf", "zip", "rar", "folder", "image"] {
            assert!(s.has(&format!("kind.{k}")), "kind.{k}");
        }
        for k in ["title", "author", "kind", "size", "added", "opened"] {
            assert!(
                s.has(&format!("sort.{k}")) && s.has(&format!("column.{k}")),
                "{k}"
            );
        }
        for k in ["system", "light", "dark"] {
            assert!(s.has(&format!("theme.{k}")), "{k}");
        }
    }
}