//! 本の言語の組（S8a。R-054）。表示の設定の既定を「日本語の本」と「それ以外（英語ほか）」で分けるために使う。
//!
//! - OPF の `dc:language`（最初のもの）があればそれで決める（`ja`・`ja-JP` 等なら日本語、それ以外は英語ほか）。
//! - 無ければ本文の文字から推定する: かな（平仮名・片仮名）が一定の量あれば日本語。漢字だけ（中国語）・
//!   ラテン文字は英語ほか。

/// 言語の組。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LangGroup {
    /// 日本語の本。
    Japanese,
    /// 英語とその他の言語の本。
    Other,
}

impl LangGroup {
    /// 画面・設定に使う名前（`ja`・`en`）。
    pub fn key(self) -> &'static str {
        match self {
            LangGroup::Japanese => "ja",
            LangGroup::Other => "en",
        }
    }
}

/// どこから決めたか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LangSource {
    /// OPF の `dc:language`。
    Opf,
    /// 本文の文字から推定した。
    Text,
    /// 手掛かりが無かった（英語ほかにした）。
    Default,
}

impl LangSource {
    /// 名前。
    pub fn name(self) -> &'static str {
        match self {
            LangSource::Opf => "opf",
            LangSource::Text => "text",
            LangSource::Default => "default",
        }
    }
}

/// BCP 47 の言語タグから（空・壊れた値は `None`）。
pub fn from_tag(tag: &str) -> Option<LangGroup> {
    let t = tag.trim();
    let primary = t
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if primary.is_empty() || !primary.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    Some(if primary == "ja" || primary == "jpn" {
        LangGroup::Japanese
    } else {
        LangGroup::Other
    })
}

/// 本文の文字から推定する（数えた文字が少なすぎれば `None`）。
pub fn from_text(text: &str) -> Option<LangGroup> {
    let (mut kana, mut letters) = (0usize, 0usize);
    for c in text.chars() {
        let u = c as u32;
        let is_kana = (0x3041..=0x309F).contains(&u)
            || (0x30A0..=0x30FF).contains(&u)
            || (0x31F0..=0x31FF).contains(&u);
        if is_kana {
            kana += 1;
        }
        if c.is_alphabetic() {
            letters += 1;
        }
    }
    if letters < 20 {
        return None;
    }
    // 日本語の文は、かなが文字の 2 割以上になるのが普通。漢字の多い文・ルビの無い文でも 5% は超える
    Some(if kana >= 10 && kana * 20 >= letters {
        LangGroup::Japanese
    } else {
        LangGroup::Other
    })
}

/// 言語のタグ（最初の `dc:language`）と、無いときに本文を読む関数から決める。
pub fn decide(tag: Option<&str>, sample: impl FnOnce() -> String) -> (LangGroup, LangSource) {
    if let Some(g) = tag.and_then(from_tag) {
        return (g, LangSource::Opf);
    }
    match from_text(&sample()) {
        Some(g) => (g, LangSource::Text),
        None => (LangGroup::Other, LangSource::Default),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_and_text_decide_the_group() {
        assert_eq!(from_tag("ja"), Some(LangGroup::Japanese));
        assert_eq!(from_tag(" ja-JP "), Some(LangGroup::Japanese));
        assert_eq!(from_tag("JA_jp"), Some(LangGroup::Japanese));
        assert_eq!(from_tag("en-US"), Some(LangGroup::Other));
        assert_eq!(from_tag("zh-Hant"), Some(LangGroup::Other));
        assert_eq!(from_tag(""), None);
        assert_eq!(from_tag("日本語"), None);
        assert_eq!(
            from_text("ある日の暮方の事である。一人の下人が、羅生門の下で雨やみを待っていた。"),
            Some(LangGroup::Japanese)
        );
        assert_eq!(
            from_text("It was a dark and stormy night; the rain fell in torrents."),
            Some(LangGroup::Other)
        );
        // 漢字だけの文（中国語）は英語ほか
        assert_eq!(
            from_text("天地玄黃宇宙洪荒日月盈昃辰宿列張寒來暑往秋收冬藏閏餘成歲律呂調陽"),
            Some(LangGroup::Other)
        );
        assert_eq!(from_text("短い"), None);
        // タグがあれば本文は読まない
        let (g, s) = decide(Some("ja"), || unreachable!());
        assert_eq!((g, s), (LangGroup::Japanese, LangSource::Opf));
        let (g, s) = decide(None, || {
            "ある日の暮方の事である。一人の下人が、羅生門の下で雨やみを待っていた。".into()
        });
        assert_eq!((g, s), (LangGroup::Japanese, LangSource::Text));
        assert_eq!(
            decide(Some(""), String::new),
            (LangGroup::Other, LangSource::Default)
        );
        assert_eq!(
            (LangGroup::Japanese.key(), LangGroup::Other.key()),
            ("ja", "en")
        );
    }
}
