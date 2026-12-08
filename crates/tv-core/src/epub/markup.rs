//! XML・HTML の読み取り（container.xml・encryption.xml・OPF・NCX・nav・本文の XHTML で共通）。
//!
//! - まず厳密な XML（`quick-xml`）として読み、読めなければ寛容な読み方（自前の字句解析。閉じ忘れ・
//!   裸の `&`・引用符の無い属性・`<br>` 等の HTML の書き方を受け入れる）に落とす。
//! - DTD は読み飛ばし、外部実体・DTD で宣言された実体を展開しない（XXE・billion laughs を防ぐ）。
//!   展開するのは XML の 5 つ、数値の文字参照、よく使う HTML の名前付き実体だけで、知らない実体は
//!   `&name;` のまま文字として残す。
//! - 大きさ・入れ子の深さ・節の数に上限を設ける（[`ParseLimits`]）。超えたら [`Error::Limit`]。
//! - 閉じタグの対応は HTML 風に直す（開いている要素の中から同じ名前を探して、その上を閉じる。
//!   無ければ閉じタグを無視する）。読み手（[`Sink`]）には必ず対応の取れた開始・終了が届く。

use std::borrow::Cow;

use quick_xml::events::Event;

use crate::error::{Error, Result};

/// 読み取りの上限。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ParseLimits {
    /// 入力の大きさ（バイト）。
    pub max_bytes: usize,
    /// 要素の入れ子の深さ。
    pub max_depth: usize,
    /// 要素と文字の節の数。
    pub max_nodes: usize,
}

/// どちらの読み方で読めたか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParseMode {
    /// 厳密な XML。
    Strict,
    /// 寛容な読み方（壊れた XML・HTML）。
    Lenient,
}

/// 読み取りの結果を受け取る側。開始・終了は必ず対応が取れた形で届く。
pub(crate) trait Sink {
    /// 要素の開始。`local` は名前空間の接頭辞を外した名前、`qname` は書かれたままの名前。
    fn start(&mut self, local: &str, qname: &str, attrs: &[(String, String)]);
    /// 要素の終了。
    fn end(&mut self, local: &str);
    /// 文字（実体は展開済み）。
    fn text(&mut self, s: &str);
    /// これ以上読まなくてよいとき真（文書の頭だけを見る読み手用）。
    fn done(&self) -> bool {
        false
    }
}

/// バイト列を文字列にする。UTF-8 の BOM を外し、UTF-16 の BOM があれば UTF-16 として読む。
/// それ以外は UTF-8 として読み、壊れた所は U+FFFD に置き換える（Shift_JIS 等は未対応）。
pub(crate) fn decode_text(bytes: &[u8]) -> Cow<'_, str> {
    if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
        return String::from_utf8_lossy(rest);
    }
    let utf16 = |rest: &[u8], le: bool| {
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|c| {
                if le {
                    u16::from_le_bytes([c[0], c[1]])
                } else {
                    u16::from_be_bytes([c[0], c[1]])
                }
            })
            .collect();
        Cow::Owned(String::from_utf16_lossy(&units))
    };
    if let Some(rest) = bytes.strip_prefix(b"\xFF\xFE") {
        return utf16(rest, true);
    }
    if let Some(rest) = bytes.strip_prefix(b"\xFE\xFF") {
        return utf16(rest, false);
    }
    String::from_utf8_lossy(bytes)
}

/// `a:b` の `b`。
pub(crate) fn local_name(qname: &str) -> &str {
    qname.rsplit(':').next().unwrap_or(qname)
}

/// HTML の空要素（閉じタグを持たない）。
fn is_void(local: &str) -> bool {
    const VOID: [&str; 14] = [
        "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param",
        "source", "track", "wbr",
    ];
    VOID.iter().any(|v| v.eq_ignore_ascii_case(local))
}

/// 中身を字句として読まない要素（HTML の script・style）。
fn is_raw_text(local: &str) -> bool {
    local.eq_ignore_ascii_case("script") || local.eq_ignore_ascii_case("style")
}

/// 実体の名前（`&` と `;` の間）を文字にする。知らない名前は `None`。
fn resolve_entity(name: &str) -> Option<char> {
    if let Some(num) = name.strip_prefix('#') {
        let v = if let Some(hex) = num.strip_prefix(['x', 'X']) {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            num.parse::<u32>().ok()?
        };
        return char::from_u32(v).filter(|c| *c != '\0');
    }
    let c = match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "ensp" => '\u{2002}',
        "emsp" => '\u{2003}',
        "thinsp" => '\u{2009}',
        "zwnj" => '\u{200c}',
        "zwj" => '\u{200d}',
        "lrm" => '\u{200e}',
        "rlm" => '\u{200f}',
        "shy" => '\u{ad}',
        "ndash" => '–',
        "mdash" => '—',
        "lsquo" => '‘',
        "rsquo" => '’',
        "sbquo" => '‚',
        "ldquo" => '“',
        "rdquo" => '”',
        "bdquo" => '„',
        "dagger" => '†',
        "Dagger" => '‡',
        "bull" => '•',
        "hellip" => '…',
        "permil" => '‰',
        "prime" => '′',
        "Prime" => '″',
        "lsaquo" => '‹',
        "rsaquo" => '›',
        "laquo" => '«',
        "raquo" => '»',
        "euro" => '€',
        "cent" => '¢',
        "pound" => '£',
        "yen" => '¥',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "times" => '×',
        "divide" => '÷',
        "middot" => '·',
        "deg" => '°',
        "plusmn" => '±',
        "sect" => '§',
        "para" => '¶',
        "micro" => 'µ',
        "iexcl" => '¡',
        "iquest" => '¿',
        "frac12" => '½',
        "frac14" => '¼',
        "frac34" => '¾',
        "sup1" => '¹',
        "sup2" => '²',
        "sup3" => '³',
        "larr" => '←',
        "uarr" => '↑',
        "rarr" => '→',
        "darr" => '↓',
        "harr" => '↔',
        _ => return None,
    };
    Some(c)
}

/// 実体を展開する（知らない実体・`;` の無い `&` はそのまま残す）。
pub(crate) fn unescape(s: &str) -> Cow<'_, str> {
    if !s.contains('&') {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(p) = rest.find('&') {
        out.push_str(&rest[..p]);
        let after = &rest[p + 1..];
        let semi = after.bytes().take(32).position(|c| c == b';');
        match semi.and_then(|k| resolve_entity(&after[..k]).map(|c| (k, c))) {
            Some((k, c)) => {
                out.push(c);
                rest = &after[k + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// 開いている要素を管理し、対応の取れた出来事を読み手に渡す。
struct Driver<'s, S: Sink> {
    sink: &'s mut S,
    stack: Vec<String>,
    nodes: usize,
    limits: ParseLimits,
    html: bool,
    /// HTML の省略できる閉じタグを補う（寛容な読み方のときだけ）。
    imply_ends: bool,
}

/// 開くと、開いている `p` を閉じる要素（HTML の規則の一部）。
fn closes_p(local: &str) -> bool {
    const C: [&str; 26] = [
        "address",
        "article",
        "aside",
        "blockquote",
        "div",
        "dl",
        "fieldset",
        "figure",
        "footer",
        "form",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "header",
        "hr",
        "main",
        "nav",
        "ol",
        "p",
        "pre",
        "section",
        "table",
        "ul",
    ];
    C.iter().any(|c| c.eq_ignore_ascii_case(local))
}

impl<S: Sink> Driver<'_, S> {
    /// 省略された閉じタグを補う（`<p>a<p>b` の最初の p、`<li>a<li>b` の最初の li 等）。
    fn imply_end_before(&mut self, local: &str) {
        let top_is = |d: &Self, n: &str| d.stack.last().is_some_and(|t| t.eq_ignore_ascii_case(n));
        if closes_p(local) && top_is(self, "p") {
            self.end("p");
        }
        let siblings: &[&str] = if local.eq_ignore_ascii_case("li") {
            &["li"]
        } else if local.eq_ignore_ascii_case("dt") || local.eq_ignore_ascii_case("dd") {
            &["dt", "dd"]
        } else if local.eq_ignore_ascii_case("tr") {
            &["tr", "td", "th"]
        } else if local.eq_ignore_ascii_case("td") || local.eq_ignore_ascii_case("th") {
            &["td", "th"]
        } else if local.eq_ignore_ascii_case("rt") || local.eq_ignore_ascii_case("rp") {
            &["rt", "rp"]
        } else {
            &[]
        };
        if let Some(top) = self.stack.last()
            && siblings.iter().any(|s| top.eq_ignore_ascii_case(s))
        {
            let top = top.clone();
            self.end(&top);
        }
    }

    fn count(&mut self) -> Result<()> {
        self.nodes += 1;
        if self.nodes > self.limits.max_nodes {
            return Err(Error::Limit(format!(
                "文書の節の数が {} を超えた",
                self.limits.max_nodes
            )));
        }
        Ok(())
    }

    /// 開始。返り値は「閉じタグを待つ要素として開いたか」。
    fn start(&mut self, qname: &str, attrs: &[(String, String)], empty: bool) -> Result<bool> {
        self.count()?;
        let local = local_name(qname);
        if self.imply_ends {
            self.imply_end_before(local);
        }
        let void = self.html && is_void(local);
        if !empty && !void && self.stack.len() >= self.limits.max_depth {
            return Err(Error::Limit(format!(
                "要素の入れ子が {} 段を超えた",
                self.limits.max_depth
            )));
        }
        self.sink.start(local, qname, attrs);
        if empty || void {
            self.sink.end(local);
            Ok(false)
        } else {
            self.stack.push(local.to_string());
            Ok(true)
        }
    }

    fn end(&mut self, qname: &str) {
        let local = local_name(qname.trim());
        if let Some(pos) = self
            .stack
            .iter()
            .rposition(|n| n.eq_ignore_ascii_case(local))
        {
            while self.stack.len() > pos {
                if let Some(n) = self.stack.pop() {
                    self.sink.end(&n);
                }
            }
        }
    }

    fn text(&mut self, s: &str) -> Result<()> {
        if s.is_empty() {
            return Ok(());
        }
        self.count()?;
        self.sink.text(s);
        Ok(())
    }

    fn finish(&mut self) {
        while let Some(n) = self.stack.pop() {
            self.sink.end(&n);
        }
    }
}

/// 読む。`html` が真なら HTML の空要素（`<br>` 等）を閉じタグ無しで扱う。
///
/// 厳密な XML で読めなければ、新しい読み手（`make`）で寛容な読み方をやり直す。
pub(crate) fn parse<S: Sink>(
    src: &str,
    html: bool,
    limits: ParseLimits,
    make: impl Fn() -> S,
) -> Result<(S, ParseMode)> {
    if src.len() > limits.max_bytes {
        return Err(Error::Limit(format!(
            "文書の大きさ {} バイトが上限 {} を超えた",
            src.len(),
            limits.max_bytes
        )));
    }
    let mut sink = make();
    if run_strict(src, html, limits, &mut sink)? {
        return Ok((sink, ParseMode::Strict));
    }
    let mut sink = make();
    run_lenient(src, html, limits, &mut sink)?;
    Ok((sink, ParseMode::Lenient))
}

/// 寛容な読み方だけで読む（文書の頭だけを見るとき。途中で切れた入力でもよい）。
pub(crate) fn parse_lenient<S: Sink>(
    src: &str,
    html: bool,
    limits: ParseLimits,
    sink: &mut S,
) -> Result<()> {
    run_lenient(src, html, limits, sink)
}

/// 厳密な XML として読む。`Ok(false)` は「XML として壊れている」（寛容な読み方に落とす）。
fn run_strict<S: Sink>(src: &str, html: bool, limits: ParseLimits, sink: &mut S) -> Result<bool> {
    let mut d = Driver {
        sink,
        stack: Vec::new(),
        nodes: 0,
        limits,
        html,
        imply_ends: false,
    };
    let mut r = quick_xml::Reader::from_str(src);
    {
        let c = r.config_mut();
        c.check_end_names = true;
        c.check_comments = false;
        c.allow_dangling_amp = false;
        c.expand_empty_elements = false;
    }
    let mut attrs: Vec<(String, String)> = Vec::new();
    loop {
        if d.sink.done() {
            break;
        }
        let ev = match r.read_event() {
            Ok(ev) => ev,
            Err(_) => return Ok(false),
        };
        match ev {
            Event::Start(e) => {
                if !collect_attrs(&e, &mut attrs) {
                    return Ok(false);
                }
                let name = e.name();
                d.start(name.as_ref(), &attrs, false)?;
            }
            Event::Empty(e) => {
                if !collect_attrs(&e, &mut attrs) {
                    return Ok(false);
                }
                let name = e.name();
                d.start(name.as_ref(), &attrs, true)?;
            }
            Event::End(e) => {
                let name = e.name();
                d.end(name.as_ref());
            }
            Event::Text(t) => d.text(&t)?,
            Event::CData(t) => d.text(&t)?,
            Event::GeneralRef(g) => match g.resolve_char_ref() {
                Ok(Some(c)) => {
                    let mut b = [0u8; 4];
                    d.text(c.encode_utf8(&mut b))?;
                }
                Ok(None) => match resolve_entity(&g) {
                    Some(c) => {
                        let mut b = [0u8; 4];
                        d.text(c.encode_utf8(&mut b))?;
                    }
                    // 知らない実体（DTD で宣言されたもの等）は展開せず文字のまま残す
                    None => d.text(&format!("&{};", &*g))?,
                },
                Err(_) => return Ok(false),
            },
            Event::Eof => break,
            // DTD・処理命令・注釈・XML 宣言は読み飛ばす（実体を展開しない）
            _ => {}
        }
    }
    d.finish();
    Ok(true)
}

/// 属性を集める（厳密な読み方。壊れていれば偽）。
fn collect_attrs(e: &quick_xml::events::BytesStart<'_>, out: &mut Vec<(String, String)>) -> bool {
    out.clear();
    for a in e.attributes() {
        let Ok(a) = a else { return false };
        let key: &str = a.key.as_ref();
        out.push((key.to_string(), unescape(&a.value).into_owned()));
    }
    true
}

fn find_byte(b: &[u8], from: usize, c: u8) -> Option<usize> {
    b.get(from..)?
        .iter()
        .position(|x| *x == c)
        .map(|p| p + from)
}

fn find_str(s: &str, from: usize, pat: &str) -> Option<usize> {
    s.get(from..)?.find(pat).map(|p| p + from)
}

/// 大文字小文字を区別せずに ASCII の並びを探す。
fn find_ci(b: &[u8], from: usize, pat: &[u8]) -> Option<usize> {
    if pat.is_empty() || b.len() < pat.len() {
        return None;
    }
    (from..=b.len() - pat.len()).find(|&i| b[i..i + pat.len()].eq_ignore_ascii_case(pat))
}

fn is_name_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_' || c == b':' || c >= 0x80
}

/// 寛容な読み方（自前の字句解析）。どんな入力でも止まらずに終わる。
fn run_lenient<S: Sink>(src: &str, html: bool, limits: ParseLimits, sink: &mut S) -> Result<()> {
    let mut d = Driver {
        sink,
        stack: Vec::new(),
        nodes: 0,
        limits,
        html,
        imply_ends: html,
    };
    let b = src.as_bytes();
    let len = b.len();
    let mut i = 0usize;
    let mut attrs: Vec<(String, String)> = Vec::new();
    while i < len {
        if d.sink.done() {
            break;
        }
        if b[i] != b'<' {
            let j = find_byte(b, i, b'<').unwrap_or(len);
            d.text(&unescape(&src[i..j]))?;
            i = j;
            continue;
        }
        let rest = &b[i..];
        if rest.starts_with(b"<!--") {
            i = find_str(src, i + 4, "-->").map_or(len, |k| k + 3);
            continue;
        }
        if rest.starts_with(b"<![CDATA[") {
            let end = find_str(src, i + 9, "]]>");
            d.text(&src[i + 9..end.unwrap_or(len)])?;
            i = end.map_or(len, |k| k + 3);
            continue;
        }
        if rest.starts_with(b"<!") || rest.starts_with(b"<?") {
            i = find_byte(b, i, b'>').map_or(len, |k| k + 1);
            continue;
        }
        if rest.starts_with(b"</") {
            let j = find_byte(b, i, b'>').unwrap_or(len);
            let inner = &src[i + 2..j];
            let name = inner
                .split(|c: char| c.is_ascii_whitespace())
                .next()
                .unwrap_or("");
            d.end(name);
            i = (j + 1).min(len);
            continue;
        }
        if !rest.get(1).is_some_and(|c| is_name_start(*c)) {
            d.text("<")?;
            i += 1;
            continue;
        }
        // 開始タグ
        let name_start = i + 1;
        let mut k = name_start;
        while k < len && !b[k].is_ascii_whitespace() && b[k] != b'>' && b[k] != b'/' {
            k += 1;
        }
        let qname = &src[name_start..k];
        attrs.clear();
        let mut self_closing = false;
        loop {
            while k < len && b[k].is_ascii_whitespace() {
                k += 1;
            }
            if k >= len {
                break;
            }
            if b[k] == b'>' {
                k += 1;
                break;
            }
            if b[k] == b'/' {
                if b.get(k + 1) == Some(&b'>') {
                    self_closing = true;
                    k += 2;
                    break;
                }
                k += 1;
                continue;
            }
            let an_start = k;
            while k < len
                && !b[k].is_ascii_whitespace()
                && b[k] != b'='
                && b[k] != b'>'
                && b[k] != b'/'
            {
                k += 1;
            }
            let aname = &src[an_start..k];
            if aname.is_empty() {
                // `=` が先に来た等。1 文字進めて続ける
                k += 1;
                continue;
            }
            while k < len && b[k].is_ascii_whitespace() {
                k += 1;
            }
            let mut value = String::new();
            if k < len && b[k] == b'=' {
                k += 1;
                while k < len && b[k].is_ascii_whitespace() {
                    k += 1;
                }
                if k < len && (b[k] == b'"' || b[k] == b'\'') {
                    let q = b[k];
                    let v_end = find_byte(b, k + 1, q).unwrap_or(len);
                    value = unescape(&src[k + 1..v_end]).into_owned();
                    k = (v_end + 1).min(len);
                } else {
                    let v_start = k;
                    while k < len && !b[k].is_ascii_whitespace() && b[k] != b'>' {
                        k += 1;
                    }
                    value = unescape(&src[v_start..k]).into_owned();
                }
            }
            attrs.push((aname.to_string(), value));
        }
        i = k;
        let opened = d.start(qname, &attrs, self_closing)?;
        let local = local_name(qname);
        if opened && html && is_raw_text(local) {
            // script・style の中身はタグとして読まない
            let mut pat = b"</".to_vec();
            pat.extend_from_slice(local.as_bytes());
            let end = find_ci(b, i, &pat).unwrap_or(len);
            d.text(&src[i..end])?;
            d.end(local);
            i = find_byte(b, end, b'>').map_or(len, |x| x + 1);
        }
    }
    d.finish();
    Ok(())
}

// ---------------------------------------------------------------------------
// 木

/// 要素（木の節）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Element {
    /// 名前空間の接頭辞を外した名前（書かれたままの大文字小文字）。
    pub name: String,
    /// 書かれたままの名前。
    pub qname: String,
    /// 属性（書かれたままの名前と、実体を展開した値）。
    pub attrs: Vec<(String, String)>,
    /// 子。
    pub children: Vec<Node>,
}

/// 木の節。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Node {
    Element(Element),
    Text(String),
}

impl Element {
    /// 名前が `local` か（大文字小文字を区別しない）。
    pub fn is(&self, local: &str) -> bool {
        self.name.eq_ignore_ascii_case(local)
    }

    /// 属性。書かれたままの名前で探し、無ければ接頭辞を外した名前で探す。
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .or_else(|| self.attrs.iter().find(|(k, _)| local_name(k) == name))
            .map(|(_, v)| v.as_str())
    }

    /// 接頭辞の付いた属性（`epub:type` 等）。接頭辞の名前は問わない。
    pub fn attr_prefixed(&self, local: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k.contains(':') && local_name(k) == local)
            .map(|(_, v)| v.as_str())
    }

    /// 子の要素。
    pub fn elements(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(|n| match n {
            Node::Element(e) => Some(e),
            Node::Text(_) => None,
        })
    }

    /// 名前が `local` の最初の子。
    pub fn child(&self, local: &str) -> Option<&Element> {
        self.elements().find(|e| e.is(local))
    }

    /// 名前が `local` の子。
    pub fn children_named<'a>(&'a self, local: &'a str) -> impl Iterator<Item = &'a Element> {
        self.elements().filter(move |e| e.is(local))
    }

    /// 名前が `local` の子孫（文書の順）。
    pub fn descendants<'a>(&'a self, local: &str, out: &mut Vec<&'a Element>) {
        for e in self.elements() {
            if e.is(local) {
                out.push(e);
            }
            e.descendants(local, out);
        }
    }

    /// 名前が `local` の最初の子孫。
    pub fn find(&self, local: &str) -> Option<&Element> {
        for e in self.elements() {
            if e.is(local) {
                return Some(e);
            }
            if let Some(f) = e.find(local) {
                return Some(f);
            }
        }
        None
    }

    /// 中の文字（ルビの rt・rp と script・style を除き、空白をまとめて前後を詰める）。
    pub fn text(&self) -> String {
        let mut raw = String::new();
        self.collect_text(&mut raw);
        collapse_ws(&raw)
    }

    fn collect_text(&self, out: &mut String) {
        for n in &self.children {
            match n {
                Node::Text(t) => out.push_str(t),
                Node::Element(e) => {
                    if e.is("rt") || e.is("rp") || e.is("script") || e.is("style") {
                        continue;
                    }
                    e.collect_text(out);
                }
            }
        }
    }
}

/// ASCII の空白の並びを 1 つの空白にまとめ、前後を詰める（全角の空白は残す）。
pub(crate) fn collapse_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars() {
        if c.is_ascii_whitespace() {
            space = true;
        } else {
            if space && !out.is_empty() {
                out.push(' ');
            }
            space = false;
            out.push(c);
        }
    }
    out
}

struct TreeSink {
    stack: Vec<Element>,
}

impl Sink for TreeSink {
    fn start(&mut self, local: &str, qname: &str, attrs: &[(String, String)]) {
        self.stack.push(Element {
            name: local.to_string(),
            qname: qname.to_string(),
            attrs: attrs.to_vec(),
            children: Vec::new(),
        });
    }
    fn end(&mut self, _local: &str) {
        if self.stack.len() > 1
            && let Some(e) = self.stack.pop()
            && let Some(parent) = self.stack.last_mut()
        {
            parent.children.push(Node::Element(e));
        }
    }
    fn text(&mut self, s: &str) {
        if let Some(top) = self.stack.last_mut() {
            if let Some(Node::Text(t)) = top.children.last_mut() {
                t.push_str(s);
            } else {
                top.children.push(Node::Text(s.to_string()));
            }
        }
    }
}

/// 木として読む。返すのは文書全体を表す名前の無い要素（子に根の要素がある）。
pub(crate) fn parse_tree(
    src: &str,
    html: bool,
    limits: ParseLimits,
) -> Result<(Element, ParseMode)> {
    let (mut sink, mode) = parse(src, html, limits, || TreeSink {
        stack: vec![Element::default()],
    })?;
    let doc = sink.stack.drain(..).next().unwrap_or_default();
    Ok((doc, mode))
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
    fn unescape_known_and_unknown() {
        assert_eq!(unescape("a &amp; b &lt;c&gt;"), "a & b <c>");
        assert_eq!(unescape("&#x3042;&#12354;&nbsp;"), "ああ\u{a0}");
        assert_eq!(unescape("AT&T &xxe; &#0; &"), "AT&T &xxe; &#0; &");
    }

    #[test]
    fn strict_tree() -> Result<()> {
        let (doc, mode) = parse_tree(
            r#"<?xml version="1.0"?><a:root xmlns:a="x" a:k="v&amp;w"><b>t<![CDATA[<c>]]>&amp;</b><e/></a:root>"#,
            false,
            L,
        )?;
        assert_eq!(mode, ParseMode::Strict);
        let root = doc.child("root").ok_or(Error::Empty)?;
        assert_eq!(root.attr("k"), Some("v&w"));
        assert_eq!(root.attr_prefixed("k"), Some("v&w"));
        assert_eq!(root.child("b").map(Element::text).as_deref(), Some("t<c>&"));
        assert!(root.child("e").is_some());
        Ok(())
    }

    #[test]
    fn dtd_entities_are_not_expanded() -> Result<()> {
        // billion laughs と外部実体（XXE）。展開せずに文字のまま残す
        let src = r#"<?xml version="1.0"?>
<!DOCTYPE lolz [<!ENTITY lol "lol"><!ENTITY lol2 "&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;">
<!ENTITY xxe SYSTEM "file:///etc/passwd">]>
<lolz>&lol2;&xxe;</lolz>"#;
        let (doc, _) = parse_tree(src, false, L)?;
        let t = doc.child("lolz").map(Element::text).unwrap_or_default();
        assert_eq!(t, "&lol2;&xxe;");
        Ok(())
    }

    #[test]
    fn lenient_html() -> Result<()> {
        let src = "<!DOCTYPE html><html><body><p class=x>a &amp; b &c<br>c<p>d</b></p><script>if (a<b) x()</script></body>";
        let (doc, mode) = parse_tree(src, true, L)?;
        assert_eq!(mode, ParseMode::Lenient);
        let body = doc.find("body").ok_or(Error::Empty)?;
        let ps: Vec<&Element> = body.children_named("p").collect();
        // 閉じていない最初の p は、次の p の前で閉じる
        assert_eq!(ps.len(), 2);
        assert_eq!(ps[0].attr("class"), Some("x"));
        assert_eq!(body.text(), "a & b &ccd");
        let mut scripts = Vec::new();
        doc.descendants("script", &mut scripts);
        assert_eq!(scripts.len(), 1);
        Ok(())
    }

    #[test]
    fn limits_depth_nodes_bytes() {
        let deep = "<a>".repeat(100);
        assert!(matches!(parse_tree(&deep, false, L), Err(Error::Limit(_))));
        let many = "<a/>".repeat(20_000);
        assert!(matches!(
            parse_tree(&format!("<r>{many}</r>"), false, L),
            Err(Error::Limit(_))
        ));
        let big = "x".repeat(2 << 20);
        assert!(matches!(parse_tree(&big, false, L), Err(Error::Limit(_))));
    }

    #[test]
    fn garbage_does_not_panic() {
        let inputs = [
            "",
            "<",
            "<<<>>>",
            "</",
            "<a",
            "<a b='",
            "<a b=\"x",
            "<!--",
            "<![CDATA[",
            "<?x",
            "<a></b></a></a>",
            "&",
            "&#xFFFFFFFF;",
            "<a =x>",
            "<\u{3042}>本文</\u{3042}>",
            "<script>",
            "<style>a{",
            "<a b c=d e='f' g=\"h\"/>",
        ];
        for s in inputs {
            let _ = parse_tree(s, true, L);
            let _ = parse_tree(s, false, L);
        }
    }

    #[test]
    fn decode_boms() {
        assert_eq!(decode_text(b"\xEF\xBB\xBFabc"), "abc");
        assert_eq!(decode_text(b"\xFF\xFEa\0b\0"), "ab");
        assert_eq!(decode_text(b"\xFE\xFF\0a\0b"), "ab");
        assert_eq!(decode_text(b"a\xFFb"), "a\u{fffd}b");
    }
}
