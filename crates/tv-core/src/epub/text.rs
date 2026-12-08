//! 本文の文字の抽出と検索（R-026）。
//!
//! - spine の XHTML から文字を取り出す。ルビの `rt`・`rp`、`script`・`style`・`head` の中は外す
//!   （「羅生門」を「らしょうもん」込みで検索させない）。
//! - 段落等のブロック要素の境目に改行を入れ、ASCII の空白の並びは 1 つにまとめる（全角の空白は残す）。
//! - 位置の手掛かり（[`TextAnchor`]）: ブロック要素ごとに、文字の位置（Unicode のスカラー値の数）と、
//!   `<html>` からの要素の道筋（EPUB CFI の偶数の番号。`/4/2/6` → `[4, 2, 6]`）と id を持つ。
//!   S4（CFI での読書位置）・S7（検索結果へ移動）で使う。寛容な読み方をした壊れた文書では、
//!   ブラウザーが作る DOM と道筋がずれうる（推測）。
//! - 検索は NFKC に正規化して小文字にしてから比べる（大文字小文字・全角半角・合成済みの文字と
//!   結合文字の違いを同一視する）。ひらがなとカタカナは区別する。

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use super::markup::{ParseLimits, ParseMode, Sink, parse};
use crate::error::Result;

/// 位置の手掛かり。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextAnchor {
    /// 章の文字列の中の位置（Unicode のスカラー値の数）。
    pub char_offset: usize,
    /// `<html>` からの要素の道筋（EPUB CFI の偶数の番号）。
    pub steps: Vec<u32>,
    /// 要素の id。
    pub id: Option<String>,
}

/// 1 章（spine の 1 項目）の文字。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChapterText {
    /// spine の位置（0 始まり）。
    pub spine_index: usize,
    /// 文書のパス。
    pub path: String,
    /// 文字（段落の境目は改行）。
    pub text: String,
    /// 文字の数（Unicode のスカラー値）。
    pub char_len: usize,
    /// ブロック要素ごとの位置の手掛かり（`char_offset` の昇順）。
    pub anchors: Vec<TextAnchor>,
    /// 寛容な読み方で読んだか（XML として壊れていた）。
    pub lenient: bool,
}

impl ChapterText {
    /// `char_offset` を含むブロックの手掛かり。
    pub fn anchor_at(&self, char_offset: usize) -> Option<&TextAnchor> {
        let i = self
            .anchors
            .partition_point(|a| a.char_offset <= char_offset);
        i.checked_sub(1).and_then(|i| self.anchors.get(i))
    }
}

fn is_block(local: &str) -> bool {
    const BLOCK: [&str; 33] = [
        "p",
        "div",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "li",
        "ul",
        "ol",
        "dl",
        "dt",
        "dd",
        "blockquote",
        "pre",
        "section",
        "article",
        "aside",
        "header",
        "footer",
        "nav",
        "figure",
        "figcaption",
        "table",
        "tr",
        "td",
        "th",
        "caption",
        "hr",
        "address",
        "main",
        "body",
    ];
    BLOCK.iter().any(|b| b.eq_ignore_ascii_case(local))
}

fn is_skipped(local: &str) -> bool {
    const SKIP: [&str; 8] = [
        "rt", "rp", "script", "style", "head", "template", "noscript", "title",
    ];
    SKIP.iter().any(|b| b.eq_ignore_ascii_case(local))
}

struct TextSink {
    text: String,
    nchars: usize,
    pending_space: bool,
    skip: usize,
    /// 開いている要素ごと: (外す要素か, ブロック要素か)
    open: Vec<(bool, bool)>,
    /// 各階層で、これまでに見た子の要素の数。
    counts: Vec<u32>,
    anchors: Vec<TextAnchor>,
}

impl TextSink {
    fn new() -> Self {
        Self {
            text: String::new(),
            nchars: 0,
            pending_space: false,
            skip: 0,
            open: Vec::new(),
            counts: vec![0],
            anchors: Vec::new(),
        }
    }

    fn newline(&mut self) {
        self.pending_space = false;
        if !self.text.is_empty() && !self.text.ends_with('\n') {
            self.text.push('\n');
            self.nchars += 1;
        }
    }
}

impl Sink for TextSink {
    fn start(&mut self, local: &str, _q: &str, attrs: &[(String, String)]) {
        if let Some(c) = self.counts.last_mut() {
            *c += 1;
        }
        let skipped = is_skipped(local);
        let block = is_block(local);
        if skipped {
            self.skip += 1;
        }
        if self.skip == 0 {
            if local.eq_ignore_ascii_case("br") {
                self.newline();
            } else if block {
                self.newline();
                // 道筋: counts[1..]（文書の直下＝html は含めない）を偶数の番号にする
                let steps: Vec<u32> = self.counts.iter().skip(1).map(|c| c * 2).collect();
                let id = attrs
                    .iter()
                    .find(|(k, _)| k == "id" || k == "xml:id")
                    .map(|(_, v)| v.clone());
                // 同じ位置の手掛かりは内側（後に来たもの）で置き換える
                if self
                    .anchors
                    .last()
                    .is_some_and(|a| a.char_offset == self.nchars)
                {
                    self.anchors.pop();
                }
                self.anchors.push(TextAnchor {
                    char_offset: self.nchars,
                    steps,
                    id,
                });
            }
        }
        self.open.push((skipped, block));
        self.counts.push(0);
    }

    fn end(&mut self, _local: &str) {
        self.counts.pop();
        if let Some((skipped, block)) = self.open.pop() {
            if skipped {
                self.skip = self.skip.saturating_sub(1);
            }
            if block && self.skip == 0 {
                self.newline();
            }
        }
    }

    fn text(&mut self, s: &str) {
        if self.skip > 0 {
            return;
        }
        for c in s.chars() {
            if c.is_ascii_whitespace() {
                self.pending_space = true;
                continue;
            }
            if self.pending_space && !self.text.is_empty() && !self.text.ends_with('\n') {
                self.text.push(' ');
                self.nchars += 1;
            }
            self.pending_space = false;
            self.text.push(c);
            self.nchars += 1;
        }
    }
}

/// XHTML から文字を取り出す。
pub(crate) fn extract(
    src: &str,
    spine_index: usize,
    path: &str,
    limits: ParseLimits,
) -> Result<ChapterText> {
    let (mut sink, mode) = parse(src, true, limits, TextSink::new)?;
    // 末尾の改行は落とす
    while sink.text.ends_with('\n') {
        sink.text.pop();
        sink.nchars -= 1;
    }
    let n = sink.nchars;
    sink.anchors.retain(|a| a.char_offset <= n);
    Ok(ChapterText {
        spine_index,
        path: path.to_string(),
        text: sink.text,
        char_len: n,
        anchors: sink.anchors,
        lenient: mode == ParseMode::Lenient,
    })
}

// ---------------------------------------------------------------------------
// 検索

/// 正規化した章（検索用）。
#[derive(Debug, Clone)]
struct NormChapter {
    norm: String,
    /// 正規化した文字ごと: (正規化した文字列の中のバイト位置, 元の文字の位置の始め, 終わり)
    map: Vec<(u32, u32, u32)>,
}

fn is_joiner(c: char) -> bool {
    // 半角の濁点・半濁点（NFKC で結合文字になる）も前の文字とまとめる
    is_combining_mark(c) || c == '\u{FF9E}' || c == '\u{FF9F}'
}

/// 検索用の正規化（NFKC → 小文字）。
pub fn normalize_for_search(s: &str) -> String {
    s.nfkc().flat_map(char::to_lowercase).collect()
}

fn normalize_chapter(text: &str) -> NormChapter {
    let mut norm = String::with_capacity(text.len());
    let mut map = Vec::with_capacity(text.len() / 2);
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0usize;
    let mut cluster = String::new();
    while i < chars.len() {
        // 基底の文字と、後ろに続く結合文字をまとめて正規化する
        let start = i;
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
    NormChapter { norm, map }
}

/// 検索の 1 件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    /// spine の位置（0 始まり）。
    pub spine_index: usize,
    /// 章の文字列の中の位置（Unicode のスカラー値の数）。
    pub char_offset: usize,
    /// 当たった部分の長さ（元の文字の数）。
    pub char_len: usize,
    /// 当たった部分の前後（改行は空白に置き換え）。
    pub before: String,
    /// 当たった部分（元の文字）。
    pub matched: String,
    /// 後ろ。
    pub after: String,
    /// 含むブロックの手掛かり。
    pub anchor: Option<TextAnchor>,
}

/// 本の文字の索引（章ごとの文字と、検索用に正規化した文字）。メモリに置くだけで、ディスクには書かない。
#[derive(Debug, Clone)]
pub struct TextIndex {
    /// 章ごとの文字（spine の順。本文でない項目は空）。
    pub chapters: Vec<ChapterText>,
    /// 読めなかった章（spine の位置と理由）。
    pub errors: Vec<(usize, String)>,
    norm: Vec<NormChapter>,
}

impl TextIndex {
    pub(crate) fn new(chapters: Vec<ChapterText>, errors: Vec<(usize, String)>) -> Self {
        let norm = chapters
            .iter()
            .map(|c| normalize_chapter(&c.text))
            .collect();
        Self {
            chapters,
            errors,
            norm,
        }
    }

    /// 全体の文字の数。
    pub fn char_len(&self) -> usize {
        self.chapters.iter().map(|c| c.char_len).sum()
    }

    /// 探す。`max_hits` 件で打ち切る。前後の文字は `context` 文字ずつ。
    pub fn search(&self, query: &str, max_hits: usize, context: usize) -> Vec<SearchHit> {
        let q = normalize_for_search(query.trim());
        let mut hits = Vec::new();
        if q.is_empty() {
            return hits;
        }
        for (ch, nc) in self.chapters.iter().zip(&self.norm) {
            let mut found: Vec<(usize, usize)> = Vec::new();
            for (pos, m) in nc.norm.match_indices(&q) {
                let first = nc.map.partition_point(|e| (e.0 as usize) < pos);
                let last = nc.map.partition_point(|e| (e.0 as usize) < pos + m.len());
                let (Some(a), Some(b)) = (
                    nc.map.get(first),
                    last.checked_sub(1).and_then(|l| nc.map.get(l)),
                ) else {
                    continue;
                };
                found.push((a.1 as usize, b.2 as usize));
                if hits.len() + found.len() >= max_hits {
                    break;
                }
            }
            if found.is_empty() {
                continue;
            }
            // 元の文字の位置 → バイト位置（当たりのある章だけで作る）
            let offs: Vec<usize> = ch
                .text
                .char_indices()
                .map(|(b, _)| b)
                .chain(std::iter::once(ch.text.len()))
                .collect();
            let byte = |c: usize| offs[c.min(offs.len() - 1)];
            let clean = |s: &str| s.replace('\n', " ");
            for (s, e) in found {
                let bs = s.saturating_sub(context);
                let ae = (e + context).min(ch.char_len);
                hits.push(SearchHit {
                    spine_index: ch.spine_index,
                    char_offset: s,
                    char_len: e - s,
                    before: clean(&ch.text[byte(bs)..byte(s)]),
                    matched: clean(&ch.text[byte(s)..byte(e)]),
                    after: clean(&ch.text[byte(e)..byte(ae)]),
                    anchor: ch.anchor_at(s).cloned(),
                });
            }
            if hits.len() >= max_hits {
                break;
            }
        }
        hits
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const L: ParseLimits = ParseLimits {
        max_bytes: 1 << 20,
        max_depth: 64,
        max_nodes: 100_000,
    };

    #[test]
    fn extract_skips_ruby_and_marks_blocks() -> Result<()> {
        let src = r#"<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE html>
<html xmlns="http://www.w3.org/1999/xhtml"><head><title>題</title><style>p{}</style></head>
<body><h1 id="t">羅生門</h1>
<p>ある日の<ruby>暮方<rp>(</rp><rt>くれがた</rt><rp>)</rp></ruby>の事である。</p>
<p id="p2">  Hello
   World<br/>次の行</p><script>alert(1)</script></body></html>"#;
        let c = extract(src, 3, "a.xhtml", L)?;
        assert!(!c.lenient);
        assert_eq!(
            c.text,
            "羅生門\nある日の暮方の事である。\nHello World\n次の行"
        );
        assert_eq!(c.char_len, c.text.chars().count());
        let a = c.anchor_at(5).ok_or(crate::Error::Empty)?;
        assert_eq!(a.char_offset, 4);
        assert_eq!(a.steps, vec![4, 4]);
        let a = c.anchor_at(1).ok_or(crate::Error::Empty)?;
        assert_eq!((a.steps.clone(), a.id.as_deref()), (vec![4, 2], Some("t")));
        Ok(())
    }

    #[test]
    fn extract_broken_html() -> Result<()> {
        let src = "<html><body><p>壊れた&nbsp;HTML<p>二つ目 & 三<ruby>字<rt>じ</ruby></body>";
        let c = extract(src, 0, "x.html", L)?;
        assert!(c.lenient);
        assert_eq!(c.text, "壊れた\u{a0}HTML\n二つ目 & 三字");
        Ok(())
    }

    #[test]
    fn search_nfkc_case_and_mapping() -> Result<()> {
        let ch = ChapterText {
            spine_index: 0,
            path: "a".into(),
            text: "ＡＢＣ abc ｶﾞｷﾞ が\nか\u{3099}行".into(),
            char_len: 0,
            anchors: vec![],
            lenient: false,
        };
        let ch = ChapterText {
            char_len: ch.text.chars().count(),
            ..ch
        };
        let idx = TextIndex::new(vec![ch], vec![]);
        let h = idx.search("abc", 10, 2);
        assert_eq!(h.len(), 2);
        assert_eq!((h[0].char_offset, h[0].matched.as_str()), (0, "ＡＢＣ"));
        assert_eq!((h[1].char_offset, h[1].matched.as_str()), (4, "abc"));
        // 半角カナの濁点（2 文字）→「ガ」
        let h = idx.search("ガギ", 10, 3);
        assert_eq!(h.len(), 1);
        assert_eq!((h[0].matched.as_str(), h[0].char_len), ("ｶﾞｷﾞ", 4));
        // 合成済み「が」と結合文字の「か＋゛」の両方に当たる
        let h = idx.search("が", 10, 3);
        assert_eq!(h.len(), 2);
        assert_eq!(h[1].matched, "か\u{3099}");
        assert_eq!(h[1].before, " が ");
        assert!(idx.search("", 10, 3).is_empty());
        assert_eq!(idx.search("abc", 1, 0).len(), 1);
        Ok(())
    }
}
