//! EPUB CFI（Canonical Fragment Identifier）の最小の型（R-006・R-028）。
//!
//! 読書位置とハイライトの範囲は CFI の文字列として保存し（ライブラリ・同期ファイル）、ここでは
//! 解析・正規の文字列への書き戻し・文書の中の前後の比較だけを行う。DOM をたどって位置を解決するのは
//! 画面（S7 の WebView の JavaScript）の役目。
//!
//! 対応する形（EPUB CFI 1.1 の主な部分）:
//!
//! ```text
//! epubcfi(/6/4[chap01]!/4[body01]/10[para05]/3:10)          位置（文字の位置つき）
//! epubcfi(/6/4!/4/10/3:10[前,後])                           文字の確認（text assertion）
//! epubcfi(/6/4!/4/2,/1:1,/3:4)                              範囲（共通の親・始め・終わり）
//! epubcfi(/6/4!/4/2~23.5@50:30)                             時間・空間の位置（読むだけ）
//! ```
//!
//! 確認（`[...]`）の中の `^` は次の 1 文字をそのまま表す（`^[`・`^]`・`^,`・`^;`・`^^` 等）。
//! 比較は [`Cfi::cmp_position`]（始めの位置で比べ、同じなら終わりで比べる）。確認の文字列は比較に使わない。

use std::cmp::Ordering;
use std::fmt;
use std::str::FromStr;

use crate::error::{Error, Result};

/// CFI の文字列の長さの上限（壊れた・悪意のある同期ファイルへの備え）。
pub const MAX_CFI_LEN: usize = 4096;
/// 段の数の上限。
const MAX_STEPS: usize = 256;

/// 1 段（`/N[id]`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CfiStep {
    /// 番号（偶数は要素、奇数は要素の間の文字のまとまり）。
    pub index: u32,
    /// 確認の id（`[chap01]`）。
    pub assertion: Option<String>,
}

/// 終わりの位置（文字・時間・空間）。
#[derive(Debug, Clone, PartialEq)]
pub enum CfiOffset {
    /// 文字の位置（`:10`）と、前後の文字の確認（`[前,後]`。書かれたまま）。
    Char {
        /// 文字の位置（UTF-16 の単位。EPUB CFI の決まり）。
        offset: u32,
        /// 確認の文字列（あれば）。
        assertion: Option<String>,
    },
    /// 時間（`~23.5`）と空間（`@50:30`）。
    Temporal {
        /// 秒。
        seconds: f64,
        /// 空間の位置（0〜100）。
        spatial: Option<(f64, f64)>,
    },
    /// 空間（`@50:30`）。
    Spatial(f64, f64),
}

/// 道筋（`!` で区切った段の並びと、終わりの位置）。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CfiPath {
    /// `!`（別の文書へ入る）で区切った段の並び。最初は package 文書の中。
    pub segments: Vec<Vec<CfiStep>>,
    /// 終わりの位置。
    pub offset: Option<CfiOffset>,
}

/// EPUB CFI（位置か範囲）。
#[derive(Debug, Clone, PartialEq)]
pub struct Cfi {
    /// 位置、または範囲の共通の親。
    pub path: CfiPath,
    /// 範囲なら（始め, 終わり）。どちらも `path` からの続き。
    pub range: Option<(CfiPath, CfiPath)>,
}

#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
enum Token {
    Step(u32),
    Indirect,
    Offset(f64),
}

impl CfiPath {
    fn tokens(&self, out: &mut Vec<Token>) {
        for (i, seg) in self.segments.iter().enumerate() {
            if i > 0 {
                out.push(Token::Indirect);
            }
            out.extend(seg.iter().map(|s| Token::Step(s.index)));
        }
        if let Some(o) = &self.offset {
            out.push(Token::Offset(match o {
                CfiOffset::Char { offset, .. } => f64::from(*offset),
                CfiOffset::Temporal { seconds, .. } => *seconds,
                CfiOffset::Spatial(x, y) => x * 1000.0 + y,
            }));
        }
    }

    /// 続きの道筋をつなぐ（範囲の親＋始め・終わり）。
    fn join(&self, rest: &CfiPath) -> CfiPath {
        let mut segments = self.segments.clone();
        for (i, seg) in rest.segments.iter().enumerate() {
            if i == 0 {
                match segments.last_mut() {
                    Some(last) => last.extend(seg.iter().cloned()),
                    None => segments.push(seg.clone()),
                }
            } else {
                segments.push(seg.clone());
            }
        }
        CfiPath {
            segments,
            offset: rest.offset.clone().or_else(|| self.offset.clone()),
        }
    }
}

impl Cfi {
    /// 解析する。`epubcfi(...)` の外側は無くてもよい。
    pub fn parse(s: &str) -> Result<Self> {
        if s.len() > MAX_CFI_LEN {
            return Err(bad(s, "長すぎる"));
        }
        let t = s.trim();
        let inner = match t.strip_prefix("epubcfi(") {
            Some(rest) => rest
                .strip_suffix(')')
                .ok_or_else(|| bad(s, "閉じ括弧が無い"))?,
            None => t,
        };
        let parts = split_top(inner, ',');
        let mut p = Parser { src: s, steps: 0 };
        match parts.as_slice() {
            [one] => {
                let path = p.path(one, true)?;
                Ok(Self { path, range: None })
            }
            [parent, start, end] => {
                let path = p.path(parent, true)?;
                let start = p.path(start, false)?;
                let end = p.path(end, false)?;
                if path.offset.is_some() {
                    return Err(bad(s, "範囲の親に位置がある"));
                }
                Ok(Self {
                    path,
                    range: Some((start, end)),
                })
            }
            _ => Err(bad(s, "範囲は 3 つの部分（親・始め・終わり）")),
        }
    }

    /// 範囲か。
    pub fn is_range(&self) -> bool {
        self.range.is_some()
    }

    /// 始めの位置（範囲でなければ位置そのもの）。
    pub fn start(&self) -> CfiPath {
        match &self.range {
            Some((s, _)) => self.path.join(s),
            None => self.path.clone(),
        }
    }

    /// 終わりの位置（範囲でなければ位置そのもの）。
    pub fn end(&self) -> CfiPath {
        match &self.range {
            Some((_, e)) => self.path.join(e),
            None => self.path.clone(),
        }
    }

    /// spine の位置（0 始まり）。最初の段が `/6/N`（package の spine の N 番目の itemref）のときだけ。
    pub fn spine_index(&self) -> Option<usize> {
        let first = self.path.segments.first()?;
        match first.as_slice() {
            [a, b, ..] if a.index == 6 && b.index >= 2 && b.index % 2 == 0 => {
                Some(b.index as usize / 2 - 1)
            }
            _ => None,
        }
    }

    /// 章（spine の位置）と、章の文書の中の段（S2 の `TextAnchor::steps`）・文字の位置から位置を作る。
    pub fn for_chapter(
        spine_index: usize,
        idref: Option<&str>,
        steps: &[u32],
        char_offset: Option<u32>,
    ) -> Self {
        let item = CfiStep {
            index: u32::try_from((spine_index + 1) * 2).unwrap_or(u32::MAX),
            assertion: idref.map(str::to_string),
        };
        let doc = steps
            .iter()
            .map(|&index| CfiStep {
                index,
                assertion: None,
            })
            .collect();
        Self {
            path: CfiPath {
                segments: vec![
                    vec![
                        CfiStep {
                            index: 6,
                            assertion: None,
                        },
                        item,
                    ],
                    doc,
                ],
                offset: char_offset.map(|offset| CfiOffset::Char {
                    offset,
                    assertion: None,
                }),
            },
            range: None,
        }
    }

    /// 文書の中の前後で比べる（始め、同じなら終わり）。確認の文字列は見ない。
    ///
    /// 祖先は子孫より前、`!` の先（別の文書の中）は同じ段の並びの続きより後に並べる。
    pub fn cmp_position(&self, other: &Cfi) -> Ordering {
        cmp_paths(&self.start(), &other.start()).then_with(|| cmp_paths(&self.end(), &other.end()))
    }
}

fn cmp_paths(a: &CfiPath, b: &CfiPath) -> Ordering {
    let (mut ta, mut tb) = (Vec::new(), Vec::new());
    a.tokens(&mut ta);
    b.tokens(&mut tb);
    for (x, y) in ta.iter().zip(tb.iter()) {
        let o = match (x, y) {
            (Token::Step(p), Token::Step(q)) => p.cmp(q),
            (Token::Offset(p), Token::Offset(q)) => p.partial_cmp(q).unwrap_or(Ordering::Equal),
            // 文字の位置は、さらに深い段より前（その要素の頭の位置）
            (Token::Offset(_), _) => Ordering::Less,
            (_, Token::Offset(_)) => Ordering::Greater,
            (Token::Indirect, Token::Step(_)) => Ordering::Greater,
            (Token::Step(_), Token::Indirect) => Ordering::Less,
            (Token::Indirect, Token::Indirect) => Ordering::Equal,
        };
        if o != Ordering::Equal {
            return o;
        }
    }
    ta.len().cmp(&tb.len())
}

fn bad(s: &str, why: &str) -> Error {
    let shown: String = s.chars().take(80).collect();
    Error::Corrupt(format!("EPUB CFI を読めない（{why}）: {shown}"))
}

/// `^` の逃がしと `[...]` の中を考えて、最上位の `sep` で分ける。
fn split_top(s: &str, sep: char) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut escaped = false;
    let mut start = 0;
    for (i, c) in s.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '^' => escaped = true,
            '[' => depth += 1,
            ']' => depth = depth.saturating_sub(1),
            c if c == sep && depth == 0 => {
                out.push(&s[start..i]);
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

struct Parser<'a> {
    src: &'a str,
    steps: usize,
}

impl Parser<'_> {
    /// 道筋を読む。`need_step` なら 1 段以上を求める（範囲の始め・終わりは位置だけでもよい）。
    fn path(&mut self, s: &str, need_step: bool) -> Result<CfiPath> {
        let b = s.as_bytes();
        let mut i = 0;
        let mut segments: Vec<Vec<CfiStep>> = vec![Vec::new()];
        let mut offset = None;
        while i < b.len() {
            match b[i] {
                b'/' => {
                    i += 1;
                    let (n, ni) = self.int(s, i)?;
                    i = ni;
                    let assertion = if b.get(i) == Some(&b'[') {
                        let (a, ni) = self.assertion(s, i)?;
                        i = ni;
                        Some(a)
                    } else {
                        None
                    };
                    self.steps += 1;
                    if self.steps > MAX_STEPS {
                        return Err(bad(self.src, "段が多すぎる"));
                    }
                    if let Some(seg) = segments.last_mut() {
                        seg.push(CfiStep {
                            index: n,
                            assertion,
                        });
                    }
                }
                b'!' => {
                    if segments.last().is_none_or(Vec::is_empty) {
                        return Err(bad(self.src, "`!` の前に段が無い"));
                    }
                    segments.push(Vec::new());
                    i += 1;
                }
                b':' => {
                    let (n, ni) = self.int(s, i + 1)?;
                    i = ni;
                    let assertion = if b.get(i) == Some(&b'[') {
                        let (a, ni) = self.assertion(s, i)?;
                        i = ni;
                        Some(a)
                    } else {
                        None
                    };
                    offset = Some(CfiOffset::Char {
                        offset: n,
                        assertion,
                    });
                    break;
                }
                b'~' => {
                    let (t, ni) = self.num(s, i + 1)?;
                    i = ni;
                    let spatial = if b.get(i) == Some(&b'@') {
                        let (xy, ni) = self.spatial(s, i + 1)?;
                        i = ni;
                        Some(xy)
                    } else {
                        None
                    };
                    offset = Some(CfiOffset::Temporal {
                        seconds: t,
                        spatial,
                    });
                    break;
                }
                b'@' => {
                    let ((x, y), ni) = self.spatial(s, i + 1)?;
                    i = ni;
                    offset = Some(CfiOffset::Spatial(x, y));
                    break;
                }
                _ => return Err(bad(self.src, "知らない文字")),
            }
        }
        // 終わりの位置の後ろに続くのは、確認（読み飛ばし済み）だけ
        if i < b.len() {
            return Err(bad(self.src, "位置の後ろに余計な文字"));
        }
        if segments.last().is_some_and(Vec::is_empty) && segments.len() > 1 {
            return Err(bad(self.src, "`!` の後に段が無い"));
        }
        if need_step && segments.iter().all(Vec::is_empty) {
            return Err(bad(self.src, "段が無い"));
        }
        if segments.len() == 1 && segments[0].is_empty() {
            segments.clear();
        }
        Ok(CfiPath { segments, offset })
    }

    fn int(&self, s: &str, i: usize) -> Result<(u32, usize)> {
        let b = s.as_bytes();
        let mut j = i;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if j == i {
            return Err(bad(self.src, "数が無い"));
        }
        let n = s[i..j]
            .parse::<u32>()
            .map_err(|_| bad(self.src, "数が大きすぎる"))?;
        Ok((n, j))
    }

    fn num(&self, s: &str, i: usize) -> Result<(f64, usize)> {
        let b = s.as_bytes();
        let mut j = i;
        while j < b.len() && (b[j].is_ascii_digit() || b[j] == b'.') {
            j += 1;
        }
        let v = s[i..j]
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .ok_or_else(|| bad(self.src, "数が無い"))?;
        Ok((v, j))
    }

    fn spatial(&self, s: &str, i: usize) -> Result<((f64, f64), usize)> {
        let (x, j) = self.num(s, i)?;
        if s.as_bytes().get(j) != Some(&b':') {
            return Err(bad(self.src, "空間の位置は x:y"));
        }
        let (y, k) = self.num(s, j + 1)?;
        Ok(((x, y), k))
    }

    /// `[` から対応する `]` までを読み、逃がしを戻した中身を返す。
    fn assertion(&self, s: &str, i: usize) -> Result<(String, usize)> {
        let mut out = String::new();
        let mut escaped = false;
        for (k, c) in s[i + 1..].char_indices() {
            if escaped {
                out.push(c);
                escaped = false;
                continue;
            }
            match c {
                '^' => escaped = true,
                ']' => return Ok((out, i + 1 + k + 1)),
                '[' => return Err(bad(self.src, "確認の中に `[`")),
                c => out.push(c),
            }
        }
        Err(bad(self.src, "確認の `]` が無い"))
    }
}

fn escape(s: &str, keep_comma: bool, out: &mut String) {
    for c in s.chars() {
        if matches!(c, '^' | '[' | ']' | '(' | ')' | ';' | '=') || (c == ',' && !keep_comma) {
            out.push('^');
        }
        out.push(c);
    }
}

impl fmt::Display for CfiPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut s = String::new();
        for (i, seg) in self.segments.iter().enumerate() {
            if i > 0 {
                s.push('!');
            }
            for st in seg {
                s.push('/');
                s.push_str(&st.index.to_string());
                if let Some(a) = &st.assertion {
                    s.push('[');
                    escape(a, false, &mut s);
                    s.push(']');
                }
            }
        }
        match &self.offset {
            Some(CfiOffset::Char { offset, assertion }) => {
                s.push(':');
                s.push_str(&offset.to_string());
                if let Some(a) = assertion {
                    s.push('[');
                    // 文字の確認の `,`（前,後）は区切りなのでそのまま書く
                    escape(a, true, &mut s);
                    s.push(']');
                }
            }
            Some(CfiOffset::Temporal { seconds, spatial }) => {
                s.push('~');
                s.push_str(&seconds.to_string());
                if let Some((x, y)) = spatial {
                    s.push_str(&format!("@{x}:{y}"));
                }
            }
            Some(CfiOffset::Spatial(x, y)) => s.push_str(&format!("@{x}:{y}")),
            None => {}
        }
        f.write_str(&s)
    }
}

impl fmt::Display for Cfi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.range {
            None => write!(f, "epubcfi({})", self.path),
            Some((s, e)) => write!(f, "epubcfi({},{s},{e})", self.path),
        }
    }
}

impl FromStr for Cfi {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Cfi {
        Cfi::parse(s).expect(s)
    }

    #[test]
    fn parses_spec_examples_and_round_trips() {
        for s in [
            "epubcfi(/6/4[chap01ref]!/4[body01]/10[para05]/3:10)",
            "epubcfi(/6/4!/4/10/3:10[xx,y])",
            "epubcfi(/6/4[chap01ref]!/4[body01]/10[para05],/2/1:1,/3:4)",
            "epubcfi(/6/4!/4/2~23.5@50:30)",
            "epubcfi(/6/4!/4/2@50:30)",
            "epubcfi(/6/14[chap05ref]!/4[body01]/10/2/1:3[2^[1^]])",
        ] {
            let c = p(s);
            assert_eq!(c.to_string(), s, "書き戻し");
            assert_eq!(p(&c.to_string()), c);
        }
        let c = p("epubcfi(/6/4[chap01ref]!/4[body01]/10[para05]/3:10)");
        assert_eq!(c.spine_index(), Some(1));
        assert_eq!(c.path.segments.len(), 2);
        assert_eq!(
            c.path.segments[0][1].assertion.as_deref(),
            Some("chap01ref")
        );
        assert_eq!(
            c.path.offset,
            Some(CfiOffset::Char {
                offset: 10,
                assertion: None
            })
        );
        // 逃がした `[` `]` を戻す
        let e = p("epubcfi(/6/14[chap05ref]!/4[body01]/10/2/1:3[2^[1^]])");
        assert_eq!(
            e.path.offset,
            Some(CfiOffset::Char {
                offset: 3,
                assertion: Some("2[1]".into())
            })
        );
        // 外側の epubcfi() は無くてもよい
        assert_eq!(p("/6/2!/4/1:0").spine_index(), Some(0));
    }

    #[test]
    fn rejects_broken_input() {
        for s in [
            "",
            "epubcfi(",
            "epubcfi()",
            "epubcfi(/6/a)",
            "epubcfi(/6/4!)",
            "epubcfi(!/4)",
            "epubcfi(/6/4[abc)",
            "epubcfi(/6/4:3/2)",
            "epubcfi(/6/4,/2)",
            "epubcfi(/6/4:1,/2,/3)",
            "epubcfi(/6/99999999999)",
            "epubcfi(/6/4@50)",
        ] {
            assert!(Cfi::parse(s).is_err(), "{s}");
        }
        let long = format!("epubcfi({})", "/2".repeat(3000));
        assert!(Cfi::parse(&long).is_err());
        let many = format!("epubcfi({})", "/2".repeat(300));
        assert!(Cfi::parse(&many).is_err());
    }

    #[test]
    fn compares_positions_in_reading_order() {
        let ordered = [
            "epubcfi(/6/2!/4/2/1:0)",
            "epubcfi(/6/4!/4/2)",
            "epubcfi(/6/4!/4/2/1:0)",
            "epubcfi(/6/4!/4/2/1:5)",
            "epubcfi(/6/4!/4/2/1:12)",
            "epubcfi(/6/4!/4/2/3:0)",
            "epubcfi(/6/4!/4/10/1:0)",
            "epubcfi(/6/6!/4/2/1:0)",
            "epubcfi(/6/10!/2)",
        ];
        for w in ordered.windows(2) {
            assert_eq!(p(w[0]).cmp_position(&p(w[1])), Ordering::Less, "{w:?}");
            assert_eq!(p(w[1]).cmp_position(&p(w[0])), Ordering::Greater, "{w:?}");
        }
        // 確認の文字列は比べない
        assert_eq!(
            p("epubcfi(/6/4[a]!/4/2/1:5)").cmp_position(&p("epubcfi(/6/4[b]!/4/2/1:5)")),
            Ordering::Equal
        );
        // 範囲: 始めで比べ、同じなら終わり
        let r1 = p("epubcfi(/6/4!/4/2,/1:1,/1:4)");
        let r2 = p("epubcfi(/6/4!/4/2,/1:1,/3:0)");
        let r3 = p("epubcfi(/6/4!/4/2,/1:2,/1:3)");
        assert!(r1.is_range());
        assert_eq!(r1.cmp_position(&r2), Ordering::Less);
        assert_eq!(r2.cmp_position(&r3), Ordering::Less);
        assert_eq!(r1.start().to_string(), "/6/4!/4/2/1:1");
        assert_eq!(r2.end().to_string(), "/6/4!/4/2/3:0");
    }

    #[test]
    fn builds_from_chapter_and_text_anchor_steps() {
        let c = Cfi::for_chapter(2, Some("ch3"), &[4, 2, 6], Some(17));
        assert_eq!(c.to_string(), "epubcfi(/6/6[ch3]!/4/2/6:17)");
        assert_eq!(c.spine_index(), Some(2));
        let c0 = Cfi::for_chapter(0, None, &[4], None);
        assert_eq!(c0.to_string(), "epubcfi(/6/2!/4)");
    }
}
