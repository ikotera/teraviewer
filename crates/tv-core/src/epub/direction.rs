//! 書字方向の推定（R-016 の既定値）。
//!
//! 「縦書き／横書き」は本の CSS の `writing-mode`（`-epub-writing-mode`・`-webkit-writing-mode`・
//! `-ms-writing-mode` を含む）から、「右開き／左開き」は spine の `page-progression-direction`
//! から決める。CSS は、本文の文書の `<html>`・`<body>` に当たる規則（`html`・`body`・`:root`・`*`・
//! クラス・id の簡単なセレクター）と `style` 属性だけを見る（推測による簡略化。子孫の要素の指定・
//! 詳細度・`@import` は見ない）。複数の文書を見本にして多数決を取る。
//!
//! 利用者の縦書き↔横書きの切り替え（S7）は、画面側が [`override_css`] の CSS を本の CSS の後に
//! 足して上書きする方針（本のファイルは書き換えない。PLAN §4.1）。

use super::markup::{ParseLimits, Sink, parse_lenient};
use super::opf::PageProgression;

/// 書字方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WritingMode {
    /// 横書き。
    HorizontalTb,
    /// 縦書き（行は右から左。日本語の縦書き）。
    VerticalRl,
    /// 縦書き（行は左から右。モンゴル文字等）。
    VerticalLr,
}

impl WritingMode {
    /// CSS の値。
    pub fn css(self) -> &'static str {
        match self {
            WritingMode::HorizontalTb => "horizontal-tb",
            WritingMode::VerticalRl => "vertical-rl",
            WritingMode::VerticalLr => "vertical-lr",
        }
    }

    /// 縦書きか。
    pub fn is_vertical(self) -> bool {
        !matches!(self, WritingMode::HorizontalTb)
    }
}

/// 判定の根拠。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectionSource {
    /// 本の CSS（`writing-mode`）。
    Css,
    /// OPF の metadata（`primary-writing-mode`）。
    Metadata,
    /// spine の `page-progression-direction`。
    Spine,
    /// ほかの値からの推定（縦書きなら右開き 等）。
    Inferred,
    /// 手掛かりが無いので既定値（横書き・左開き）。
    Default,
}

impl DirectionSource {
    /// 表示用の名前。
    pub fn name(self) -> &'static str {
        match self {
            DirectionSource::Css => "CSS の writing-mode",
            DirectionSource::Metadata => "OPF の primary-writing-mode",
            DirectionSource::Spine => "spine の page-progression-direction",
            DirectionSource::Inferred => "推定",
            DirectionSource::Default => "既定値",
        }
    }
}

/// 書字方向とページの進む向き。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Direction {
    /// 書字方向。
    pub writing_mode: WritingMode,
    /// 書字方向の根拠。
    pub writing_mode_source: DirectionSource,
    /// ページの進む向き（右開き＝`Rtl`）。
    pub progression: PageProgression,
    /// ページの進む向きの根拠。
    pub progression_source: DirectionSource,
}

impl Direction {
    /// 「縦書き・右開き」のような表示用の文。
    pub fn describe(&self) -> String {
        let wm = if self.writing_mode.is_vertical() {
            "縦書き"
        } else {
            "横書き"
        };
        let pp = match self.progression {
            PageProgression::Rtl => "右開き",
            PageProgression::Ltr => "左開き",
        };
        format!(
            "{wm}（{}、{}）・{pp}（{}）",
            self.writing_mode.css(),
            self.writing_mode_source.name(),
            self.progression_source.name()
        )
    }
}

/// 利用者が書字方向を切り替えたときに、本の CSS の後ろに足す CSS（S7 で使う）。
///
/// 本の CSS が `html`・`body`・クラスで指定した書字方向を、`!important` で上書きする。
/// 縦中横（`text-combine-upright`）は横書きのときだけ外す。
pub fn override_css(mode: WritingMode) -> String {
    let v = mode.css();
    let mut css = format!(
        "html, body, body * {{ writing-mode: {v} !important; -webkit-writing-mode: {v} !important; -epub-writing-mode: {v} !important; }}\n"
    );
    if !mode.is_vertical() {
        css.push_str("body * { text-combine-upright: none !important; -webkit-text-combine: none !important; -epub-text-combine: none !important; }\n");
    }
    css
}

/// CSS の値を書字方向にする（古い `tb-rl` 等も受ける）。
fn mode_from_value(v: &str) -> Option<WritingMode> {
    let v = v
        .trim()
        .trim_end_matches("!important")
        .trim()
        .to_ascii_lowercase();
    match v.as_str() {
        "vertical-rl" | "tb-rl" | "tb" | "sideways-rl" => Some(WritingMode::VerticalRl),
        "vertical-lr" | "tb-lr" | "sideways-lr" => Some(WritingMode::VerticalLr),
        "horizontal-tb" | "lr-tb" | "lr" | "rl-tb" | "rl" => Some(WritingMode::HorizontalTb),
        _ => None,
    }
}

/// 宣言の並び（`a: b; c: d`）から書字方向を読む（最後の指定を採る）。
pub(crate) fn declared_mode(decls: &str) -> Option<WritingMode> {
    let mut found = None;
    for d in decls.split(';') {
        let Some((name, value)) = d.split_once(':') else {
            continue;
        };
        let name = name.trim().to_ascii_lowercase();
        if matches!(
            name.as_str(),
            "writing-mode" | "-epub-writing-mode" | "-webkit-writing-mode" | "-ms-writing-mode"
        ) && let Some(m) = mode_from_value(value)
        {
            found = Some(m);
        }
    }
    found
}

/// 書字方向を指定した CSS の規則。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ModeRule {
    selectors: Vec<String>,
    mode: WritingMode,
}

fn strip_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(p) = rest.find("/*") {
        out.push_str(&rest[..p]);
        match rest[p + 2..].find("*/") {
            Some(q) => rest = &rest[p + 2 + q + 2..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

/// CSS から書字方向を指定した規則を集める（`@media`・`@supports` の中も見る）。
pub(crate) fn mode_rules(css: &str) -> Vec<ModeRule> {
    let css = strip_comments(css);
    let mut out = Vec::new();
    collect_rules(&css, &mut out, 0);
    out
}

fn collect_rules(css: &str, out: &mut Vec<ModeRule>, depth: usize) {
    let b = css.as_bytes();
    let mut i = 0;
    while let Some(open_rel) = css.get(i..).and_then(|s| s.find('{')) {
        let open = i + open_rel;
        // 対応する `}` を探す
        let mut level = 0usize;
        let mut close = b.len();
        for (k, c) in b.iter().enumerate().skip(open) {
            match c {
                b'{' => level += 1,
                b'}' => {
                    level -= 1;
                    if level == 0 {
                        close = k;
                        break;
                    }
                }
                _ => {}
            }
        }
        let prelude = &css[i..open];
        // `@charset "x";` 等の文が前に付いていたら、最後の `;` の後ろだけを見る
        let prelude = prelude.rsplit(';').next().unwrap_or(prelude).trim();
        let body = &css[open + 1..close.min(b.len())];
        if let Some(at) = prelude.strip_prefix('@') {
            let kw = at
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
                .next()
                .unwrap_or("");
            if matches!(kw, "media" | "supports" | "layer" | "document") && depth < 8 {
                collect_rules(body, out, depth + 1);
            }
        } else if let Some(mode) = declared_mode(body) {
            out.push(ModeRule {
                selectors: prelude
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect(),
                mode,
            });
        }
        i = close.saturating_add(1);
        if i >= b.len() {
            break;
        }
    }
}

/// `<html>`・`<body>` の情報。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RootElem {
    tag: String,
    id: Option<String>,
    classes: Vec<String>,
    style: Option<String>,
}

/// 文書の頭（`<body>` の開始タグまで）の情報。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct DocHead {
    pub html: Option<RootElem>,
    pub body: Option<RootElem>,
    /// `<style>` の中身。
    pub styles: Vec<String>,
    /// `<link rel="stylesheet">` の href（書かれたまま）。
    pub stylesheets: Vec<String>,
}

struct HeadSink {
    head: DocHead,
    in_style: bool,
    done: bool,
}

fn root_elem(local: &str, attrs: &[(String, String)]) -> RootElem {
    let get = |n: &str| {
        attrs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(n))
            .map(|(_, v)| v.clone())
    };
    RootElem {
        tag: local.to_ascii_lowercase(),
        id: get("id"),
        classes: get("class")
            .unwrap_or_default()
            .split_ascii_whitespace()
            .map(str::to_string)
            .collect(),
        style: get("style"),
    }
}

impl Sink for HeadSink {
    fn start(&mut self, local: &str, _q: &str, attrs: &[(String, String)]) {
        if local.eq_ignore_ascii_case("html") {
            self.head.html = Some(root_elem(local, attrs));
        } else if local.eq_ignore_ascii_case("body") {
            self.head.body = Some(root_elem(local, attrs));
            self.done = true;
        } else if local.eq_ignore_ascii_case("style") {
            self.in_style = true;
            self.head.styles.push(String::new());
        } else if local.eq_ignore_ascii_case("link") {
            let get = |n: &str| {
                attrs
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(n))
                    .map(|(_, v)| v.as_str())
            };
            let rel = get("rel").unwrap_or("").to_ascii_lowercase();
            if rel.split_ascii_whitespace().any(|r| r == "stylesheet")
                && !rel.contains("alternate")
                && let Some(h) = get("href")
            {
                self.head.stylesheets.push(h.trim().to_string());
            }
        }
    }
    fn end(&mut self, local: &str) {
        if local.eq_ignore_ascii_case("style") {
            self.in_style = false;
        }
    }
    fn text(&mut self, s: &str) {
        if self.in_style
            && let Some(last) = self.head.styles.last_mut()
        {
            last.push_str(s);
        }
    }
    fn done(&self) -> bool {
        self.done
    }
}

/// 文書の頭を寛容な読み方で読む（途中で切れた入力でもよい）。
pub(crate) fn scan_head(src: &str, limits: ParseLimits) -> DocHead {
    let mut sink = HeadSink {
        head: DocHead::default(),
        in_style: false,
        done: false,
    };
    // 上限を超えたら、そこまでに読めた分を使う
    let _ = parse_lenient(src, true, limits, &mut sink);
    sink.head
}

/// セレクターの最後の部分（複合セレクター）が要素に当たるか。疑わしいものは当たらないとする。
fn selector_matches(sel: &str, el: &RootElem) -> bool {
    let Some(last) = sel
        .rsplit(|c: char| c.is_ascii_whitespace() || c == '>' || c == '+' || c == '~')
        .find(|s| !s.is_empty())
    else {
        return false;
    };
    // 名前空間の接頭辞（`html|body`）は外す
    let last = last.rsplit('|').next().unwrap_or(last);
    let split = last.find(['.', '#', ':', '[']).unwrap_or(last.len());
    let tag = &last[..split];
    if !tag.is_empty() && tag != "*" && !tag.eq_ignore_ascii_case(&el.tag) {
        return false;
    }
    let mut rest = &last[split..];
    while let Some(c) = rest.chars().next() {
        let body = &rest[1..];
        let end = body.find(['.', '#', ':', '[']).unwrap_or(body.len());
        let name = &body[..end];
        match c {
            '.' => {
                if !el.classes.iter().any(|x| x == name) {
                    return false;
                }
            }
            '#' => {
                if el.id.as_deref() != Some(name) {
                    return false;
                }
            }
            ':' => {
                if !(name.eq_ignore_ascii_case("root") && el.tag == "html") {
                    return false;
                }
            }
            _ => return false,
        }
        rest = &body[end..];
    }
    true
}

fn elem_mode(el: &RootElem, rules: &[ModeRule]) -> Option<WritingMode> {
    if let Some(m) = el.style.as_deref().and_then(declared_mode) {
        return Some(m);
    }
    rules
        .iter()
        .filter(|r| r.selectors.iter().any(|s| selector_matches(s, el)))
        .map(|r| r.mode)
        .next_back()
}

/// 文書の本文の書字方向（`<body>` の指定、無ければ `<html>` の指定）。
pub(crate) fn doc_mode(head: &DocHead, rules: &[ModeRule]) -> Option<WritingMode> {
    head.body
        .as_ref()
        .and_then(|b| elem_mode(b, rules))
        .or_else(|| head.html.as_ref().and_then(|h| elem_mode(h, rules)))
}

fn meta_mode(v: &str) -> Option<WritingMode> {
    let v = v.trim().to_ascii_lowercase();
    if v.starts_with("vertical-rl") {
        Some(WritingMode::VerticalRl)
    } else if v.starts_with("vertical-lr") {
        Some(WritingMode::VerticalLr)
    } else if v.starts_with("horizontal") {
        Some(WritingMode::HorizontalTb)
    } else {
        None
    }
}

/// 見本の文書ごとの判定（`votes`）と、OPF の手掛かりから決める。
pub(crate) fn decide(
    votes: &[WritingMode],
    primary_writing_mode: Option<&str>,
    progression: Option<PageProgression>,
    language: Option<&str>,
) -> Direction {
    let majority = [
        WritingMode::VerticalRl,
        WritingMode::HorizontalTb,
        WritingMode::VerticalLr,
    ]
    .into_iter()
    .map(|m| (m, votes.iter().filter(|v| **v == m).count()))
    .filter(|(_, n)| *n > 0)
    // 同数なら先に並べたもの（縦書き）を採る
    .fold(None::<(WritingMode, usize)>, |best, cur| match best {
        Some(b) if b.1 >= cur.1 => Some(b),
        _ => Some(cur),
    })
    .map(|(m, _)| m);
    let cjk = language.is_some_and(|l| {
        let l = l.to_ascii_lowercase();
        l.starts_with("ja") || l.starts_with("zh") || l.starts_with("ko")
    });
    let (writing_mode, writing_mode_source) = if let Some(m) = majority {
        (m, DirectionSource::Css)
    } else if let Some(m) = primary_writing_mode.and_then(meta_mode) {
        (m, DirectionSource::Metadata)
    } else if progression == Some(PageProgression::Rtl) && cjk {
        (WritingMode::VerticalRl, DirectionSource::Inferred)
    } else {
        (WritingMode::HorizontalTb, DirectionSource::Default)
    };
    let meta_rtl =
        primary_writing_mode.is_some_and(|v| v.trim().eq_ignore_ascii_case("horizontal-rl"));
    let (progression, progression_source) = if let Some(p) = progression {
        (p, DirectionSource::Spine)
    } else if meta_rtl {
        (PageProgression::Rtl, DirectionSource::Metadata)
    } else if writing_mode_source == DirectionSource::Default {
        (PageProgression::Ltr, DirectionSource::Default)
    } else if writing_mode == WritingMode::VerticalRl {
        (PageProgression::Rtl, DirectionSource::Inferred)
    } else {
        (PageProgression::Ltr, DirectionSource::Inferred)
    };
    Direction {
        writing_mode,
        writing_mode_source,
        progression,
        progression_source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const L: ParseLimits = ParseLimits {
        max_bytes: 1 << 20,
        max_depth: 64,
        max_nodes: 10_000,
    };

    #[test]
    fn css_rules_and_matching() {
        let css = r#"@charset "UTF-8";
/* comment { writing-mode: horizontal-tb } */
html { -epub-writing-mode: vertical-rl; }
@media screen { .hltr { writing-mode: horizontal-tb !important } }
@font-face { font-family: x; src: url(a.otf) }
p.x { -webkit-writing-mode: tb-rl }
"#;
        let rules = mode_rules(css);
        assert_eq!(rules.len(), 3);
        let head = scan_head(
            r#"<?xml version="1.0"?><!DOCTYPE html><html class="hltr"><head><link rel="stylesheet" href="a.css"/><style>body{}</style></head><body><p>x</p></body></html>"#,
            L,
        );
        assert_eq!(head.stylesheets, vec!["a.css"]);
        // html に当たる規則が 2 つ（html と .hltr）。後のもの（横書き）が勝つ
        assert_eq!(doc_mode(&head, &rules), Some(WritingMode::HorizontalTb));
        let head2 = scan_head("<html><body style='writing-mode:vertical-rl'>", L);
        assert_eq!(doc_mode(&head2, &[]), Some(WritingMode::VerticalRl));
        let head3 = scan_head("<html class=vrtl><body>", L);
        let r3 = mode_rules(
            ".vrtl { writing-mode: vertical-rl } :root .x { writing-mode: horizontal-tb }",
        );
        assert_eq!(doc_mode(&head3, &r3), Some(WritingMode::VerticalRl));
        assert_eq!(doc_mode(&scan_head("<html><body>", L), &r3), None);
    }

    #[test]
    fn decide_rules() {
        let d = decide(&[WritingMode::VerticalRl], None, None, Some("ja"));
        assert_eq!(
            (d.writing_mode, d.progression, d.progression_source),
            (
                WritingMode::VerticalRl,
                PageProgression::Rtl,
                DirectionSource::Inferred
            )
        );
        let d = decide(&[], None, Some(PageProgression::Rtl), Some("ja"));
        assert_eq!(
            (d.writing_mode, d.writing_mode_source),
            (WritingMode::VerticalRl, DirectionSource::Inferred)
        );
        let d = decide(&[], None, None, Some("en"));
        assert_eq!(
            (d.writing_mode, d.progression, d.writing_mode_source),
            (
                WritingMode::HorizontalTb,
                PageProgression::Ltr,
                DirectionSource::Default
            )
        );
        let d = decide(&[], Some("horizontal-rl"), None, Some("ja"));
        assert_eq!(
            (d.writing_mode, d.progression),
            (WritingMode::HorizontalTb, PageProgression::Rtl)
        );
        let d = decide(
            &[
                WritingMode::HorizontalTb,
                WritingMode::VerticalRl,
                WritingMode::VerticalRl,
            ],
            None,
            Some(PageProgression::Ltr),
            None,
        );
        assert_eq!(
            (d.writing_mode, d.progression),
            (WritingMode::VerticalRl, PageProgression::Ltr)
        );
        assert!(override_css(WritingMode::HorizontalTb).contains("horizontal-tb !important"));
    }

    #[test]
    fn broken_css_does_not_panic() {
        for css in [
            "{",
            "}",
            "a{",
            "@media{",
            "a{writing-mode:}",
            "/*",
            "}}}{{{",
            "@media screen { a { writing-mode: tb-rl }",
        ] {
            let _ = mode_rules(css);
        }
    }
}
