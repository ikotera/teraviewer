//! 画面の文言の辞書（PLAN §9.2 Q10）。
//!
//! 文言は `ui/strings/<言語>.json` の 1 か所に置き、Rust のメニューと画面の JS の両方がそれを使う
//! （JS へは窓を作るときの初期化スクリプトで渡す）。いまは日本語だけ。英語・OS の言語に合わせるときは、
//! 辞書のファイルを足して [`LANGS`] に並べ、[`pick_lang`] の決め方を変える。

use std::collections::BTreeMap;

/// 使える言語（コードと辞書の中身）。最初のものが既定。
pub const LANGS: &[(&str, &str)] = &[("ja", include_str!("../../../ui/strings/ja.json"))];

/// 文言の辞書。
#[derive(Debug, Clone)]
pub struct Strings {
    lang: &'static str,
    map: BTreeMap<String, String>,
}

/// 使う言語を決める（指定 → 既定の順。知らない言語は既定にする）。
pub fn pick_lang(requested: Option<&str>) -> &'static str {
    let want = requested.map(|s| s.trim().to_ascii_lowercase());
    for (code, _) in LANGS {
        if let Some(w) = &want
            && (w == code
                || w.starts_with(&format!("{code}-"))
                || w.starts_with(&format!("{code}_")))
        {
            return code;
        }
    }
    LANGS[0].0
}

impl Strings {
    /// 言語の辞書を読む（`_` で始まるキーは注記なので除く）。
    pub fn load(lang: Option<&str>) -> Self {
        let code = pick_lang(lang);
        let src = LANGS
            .iter()
            .find(|(c, _)| *c == code)
            .map_or(LANGS[0].1, |(_, s)| *s);
        let map: BTreeMap<String, String> = serde_json::from_str(src).unwrap_or_default();
        let map = map
            .into_iter()
            .filter(|(k, _)| !k.starts_with('_'))
            .collect();
        Self { lang: code, map }
    }

    /// 言語のコード。
    pub fn lang(&self) -> &'static str {
        self.lang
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
    fn picks_known_language_or_default() {
        assert_eq!(pick_lang(None), "ja");
        assert_eq!(pick_lang(Some("ja-JP")), "ja");
        assert_eq!(pick_lang(Some("ja_JP")), "ja");
        assert_eq!(pick_lang(Some("xx")), "ja");
        assert_eq!(pick_lang(Some("jav")), "ja", "既定に落ちる");
    }

    #[test]
    fn formats_and_falls_back_to_key() {
        let s = Strings::load(None);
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
        let s = Strings::load(None);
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
