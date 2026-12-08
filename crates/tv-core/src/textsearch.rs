//! 検索用の正規化と照合（EPUB・PDF で共通。R-026・R-040）。
//!
//! - NFKC に正規化して小文字にしてから比べる（大文字小文字・全角半角・合成済みの文字と結合文字の
//!   違いを同一視する）。ひらがなとカタカナは区別する。
//! - 基底の文字と後ろに続く結合文字（半角の濁点・半濁点を含む）をまとめて正規化する。1 文字ずつ
//!   正規化すると「ｶﾞ」（2 文字）が「ガ」に当たらない。
//! - 正規化した文字ごとに元の文字の位置（Unicode のスカラー値の数）を持ち、当たった所を元の位置に戻す。
//! - [`NormalizeOptions::fold_line_breaks`]（PDF 用）: 空白と改行の並びを 1 つの空白にまとめ、改行を
//!   含む並びの前後どちらかが漢字・かな等（CJK）なら何も無いものとして扱う。PDF の行の折り返しは
//!   文の途中に入るので、行をまたぐ語も当たるようにする。

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

/// 検索用の正規化（NFKC → 小文字）。
pub fn normalize_for_search(s: &str) -> String {
    s.nfkc().flat_map(char::to_lowercase).collect()
}

/// 漢字・かな・ハングル・全角の記号等（行の折り返しを詰めてよい文字）か。
pub fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x11FF       // ハングル字母
        | 0x2E80..=0x2FDF     // CJK 部首
        | 0x3000..=0x303F     // CJK の記号と句読点
        | 0x3040..=0x30FF     // ひらがな・カタカナ
        | 0x3100..=0x31FF     // 注音・カタカナ拡張等
        | 0x3200..=0x9FFF     // 囲みCJK・CJK 統合漢字等
        | 0xAC00..=0xD7AF     // ハングル音節
        | 0xF900..=0xFAFF     // CJK 互換漢字
        | 0xFE30..=0xFE4F     // CJK 互換形
        | 0xFF00..=0xFFEF     // 全角・半角形
        | 0x20000..=0x3FFFF) // CJK 統合漢字の拡張
}

fn is_joiner(c: char) -> bool {
    // 半角の濁点・半濁点（NFKC で結合文字になる）も前の文字とまとめる
    is_combining_mark(c) || c == '\u{FF9E}' || c == '\u{FF9F}'
}

/// 正規化の設定。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NormalizeOptions {
    /// 空白と改行の並びをまとめ、CJK の間の改行を詰める（PDF 用）。
    pub fold_line_breaks: bool,
}

/// 検索用に正規化した文字列と、元の位置への対応表。
#[derive(Debug, Clone, Default)]
pub struct NormalizedText {
    norm: String,
    /// 正規化した文字ごと: (正規化した文字列の中のバイト位置, 元の文字の位置の始め, 終わり)
    map: Vec<(u32, u32, u32)>,
}

impl NormalizedText {
    /// 既定の設定で正規化する。
    pub fn new(text: &str) -> Self {
        Self::with_options(text, NormalizeOptions::default())
    }

    /// 設定を指定して正規化する。
    pub fn with_options(text: &str, opts: NormalizeOptions) -> Self {
        let mut norm = String::with_capacity(text.len());
        let mut map = Vec::with_capacity(text.len() / 2);
        let chars: Vec<char> = text.chars().collect();
        let mut i = 0usize;
        let mut cluster = String::new();
        while i < chars.len() {
            let start = i;
            if opts.fold_line_breaks && chars[i].is_whitespace() {
                let mut newline = false;
                while i < chars.len() && chars[i].is_whitespace() {
                    newline |= matches!(chars[i], '\n' | '\r');
                    i += 1;
                }
                let prev = start.checked_sub(1).map(|p| chars[p]);
                let next = chars.get(i).copied();
                let joins_cjk = prev.is_some_and(is_cjk) || next.is_some_and(is_cjk);
                if !(newline && joins_cjk) && prev.is_some() && next.is_some() {
                    map.push((norm.len() as u32, start as u32, i as u32));
                    norm.push(' ');
                }
                continue;
            }
            // 基底の文字と、後ろに続く結合文字をまとめて正規化する
            i += 1;
            while i < chars.len() && is_joiner(chars[i]) {
                i += 1;
            }
            cluster.clear();
            cluster.extend(&chars[start..i]);
            for c in cluster.nfkc().flat_map(char::to_lowercase) {
                map.push((norm.len() as u32, start as u32, i as u32));
                norm.push(c);
            }
        }
        Self { norm, map }
    }

    /// 正規化した文字列。
    pub fn as_str(&self) -> &str {
        &self.norm
    }

    /// 対応表の大きさ（バイト。メモリの見積もり用）。
    pub fn heap_bytes(&self) -> usize {
        self.norm.capacity() + self.map.capacity() * std::mem::size_of::<(u32, u32, u32)>()
    }

    /// 正規化済みの語（[`normalize_for_search`] の結果）を探し、元の文字の範囲（始め, 終わり）を返す。
    /// `max` 件で打ち切る。
    pub fn find(&self, normalized_query: &str, max: usize) -> Vec<(usize, usize)> {
        let mut found = Vec::new();
        if normalized_query.is_empty() || max == 0 {
            return found;
        }
        for (pos, m) in self.norm.match_indices(normalized_query) {
            let first = self.map.partition_point(|e| (e.0 as usize) < pos);
            let last = self.map.partition_point(|e| (e.0 as usize) < pos + m.len());
            let (Some(a), Some(b)) = (
                self.map.get(first),
                last.checked_sub(1).and_then(|l| self.map.get(l)),
            ) else {
                continue;
            };
            found.push((a.1 as usize, b.2 as usize));
            if found.len() >= max {
                break;
            }
        }
        found
    }
}

/// 文字の位置（Unicode のスカラー値の数）からバイト位置を引く表。当たりの前後の切り出しに使う。
pub struct CharOffsets<'a> {
    text: &'a str,
    offs: Vec<usize>,
}

impl<'a> CharOffsets<'a> {
    /// 表を作る。
    pub fn new(text: &'a str) -> Self {
        let offs = text
            .char_indices()
            .map(|(b, _)| b)
            .chain(std::iter::once(text.len()))
            .collect();
        Self { text, offs }
    }

    /// 文字の数。
    pub fn char_len(&self) -> usize {
        self.offs.len() - 1
    }

    fn byte(&self, c: usize) -> usize {
        self.offs[c.min(self.offs.len() - 1)]
    }

    /// 文字の範囲の部分文字列。
    pub fn slice(&self, start: usize, end: usize) -> &'a str {
        let (s, e) = (self.byte(start), self.byte(end.max(start)));
        &self.text[s..e]
    }

    /// 当たった所の前・当たった所・後ろ（前後は `context` 文字ずつ。改行は空白に置き換える）。
    pub fn snippet(&self, start: usize, end: usize, context: usize) -> (String, String, String) {
        let clean = |s: &str| s.replace(['\n', '\r'], " ");
        let bs = start.saturating_sub(context);
        let ae = (end + context).min(self.char_len());
        (
            clean(self.slice(bs, start)),
            clean(self.slice(start, end)),
            clean(self.slice(end, ae)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hits(text: &str, q: &str, opts: NormalizeOptions) -> Vec<String> {
        let n = NormalizedText::with_options(text, opts);
        let offs = CharOffsets::new(text);
        n.find(&normalize_for_search(q), 100)
            .into_iter()
            .map(|(s, e)| offs.slice(s, e).to_string())
            .collect()
    }

    #[test]
    fn nfkc_and_combining() {
        let t = "ＡＢＣ abc ｶﾞｷﾞ が\nか\u{3099}行";
        let d = NormalizeOptions::default();
        assert_eq!(hits(t, "abc", d), vec!["ＡＢＣ", "abc"]);
        assert_eq!(hits(t, "ガギ", d), vec!["ｶﾞｷﾞ"]);
        assert_eq!(hits(t, "が", d), vec!["が", "か\u{3099}"]);
        assert!(hits(t, "", d).is_empty());
    }

    #[test]
    fn fold_line_breaks_for_pdf() {
        let f = NormalizeOptions {
            fold_line_breaks: true,
        };
        // 日本語の行の折り返しは詰め、英語の改行は空白 1 つにする
        let t = "吾輩は猫で\r\nある。名前は  まだ無い。\nquick  brown\r\n fox";
        assert_eq!(hits(t, "猫である", f), vec!["猫で\r\nある"]);
        assert_eq!(hits(t, "brown fox", f), vec!["brown\r\n fox"]);
        assert_eq!(hits(t, "quick brown", f), vec!["quick  brown"]);
        // 既定（EPUB）では詰めない
        assert!(hits(t, "猫である", NormalizeOptions::default()).is_empty());
        // 先頭・末尾の空白は落とす
        let n = NormalizedText::with_options("  a \n", f);
        assert_eq!(n.as_str(), "a");
    }

    #[test]
    fn snippet_and_slice() {
        let t = "あいう\nえお";
        let o = CharOffsets::new(t);
        assert_eq!(o.char_len(), 6);
        let (b, m, a) = o.snippet(2, 4, 1);
        assert_eq!((b.as_str(), m.as_str(), a.as_str()), ("い", "う ", "え"));
        assert_eq!(o.slice(5, 99), "お");
        assert!(is_cjk('猫') && is_cjk('ア') && is_cjk('。') && !is_cjk('a'));
    }
}
