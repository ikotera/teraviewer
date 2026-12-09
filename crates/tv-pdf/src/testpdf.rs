//! テストと計測の素材の PDF をバイト列で書く（利用者の PDF には触れない。PLAN §8.9）。
//!
//! しおり・リンク・ページラベル・日本語の文字・注釈・回転・パスワード（標準のセキュリティ ハンドラーの
//! R2、RC4 の 40 ビット）を持つ PDF を作れる。製品のバイナリには入らない（`#[cfg(test)]` と
//! examples だけが `#[path]` で読み込む）。
//!
//! 日本語の文字は Type0 のフォント（`UniJIS-UCS2-H`、埋め込みなし）で書き、`ToUnicode` で
//! Unicode に戻せるようにする。暗号化した PDF ではストリームだけを暗号化するので、文字列（題名・
//! しおり・注釈の内容）を持たせない。

#![allow(dead_code)]

use std::collections::BTreeSet;
use std::fmt::Write as _;

/// 1 行の文字。
#[derive(Debug, Clone)]
pub struct Line {
    /// 左端（PDF の座標、点）。
    pub x: f32,
    /// ベースライン（PDF の座標。下が 0）。
    pub y: f32,
    /// 文字の大きさ（点）。
    pub size: f32,
    /// 文字（ASCII だけなら Helvetica、それ以外を含めば日本語のフォント）。
    pub text: String,
    /// 縦書き（`UniJIS-UCS2-V`。文字は (x, y) から下へ並ぶ。S8）。
    pub vertical: bool,
}

/// 1 ページ。
#[derive(Debug, Clone)]
pub struct Page {
    /// 幅（点）。
    pub width: f32,
    /// 高さ（点）。
    pub height: f32,
    /// `/Rotate`（0・90・180・270）。
    pub rotate: i32,
    /// MediaBox の左下（0, 0 以外を試す）。
    pub origin: (f32, f32),
    /// 文字。
    pub lines: Vec<Line>,
    /// 黒で塗る矩形（x, y, 幅, 高さ。PDF の座標）。
    pub fills: Vec<[f32; 4]>,
    /// 注釈の辞書（`<< … >>`）。`{page:N}` は N ページ目（0 始まり）への参照に置き換える。
    pub annots: Vec<String>,
}

impl Page {
    /// 文字も絵も無いページ。
    pub fn new(width: f32, height: f32) -> Self {
        Self {
            width,
            height,
            rotate: 0,
            origin: (0.0, 0.0),
            lines: Vec::new(),
            fills: Vec::new(),
            annots: Vec::new(),
        }
    }

    /// 文字の行を足す。
    pub fn text(mut self, x: f32, y: f32, size: f32, text: &str) -> Self {
        self.lines.push(Line {
            x,
            y,
            size,
            text: text.to_string(),
            vertical: false,
        });
        self
    }

    /// 縦書きの行（列）を足す（S8。(x, y) は列の上端の中央）。
    pub fn vtext(mut self, x: f32, y: f32, size: f32, text: &str) -> Self {
        self.lines.push(Line {
            x,
            y,
            size,
            text: text.to_string(),
            vertical: true,
        });
        self
    }
}

/// しおりの 1 項目。
#[derive(Debug, Clone)]
pub struct Outline {
    /// 題。
    pub title: String,
    /// 行き先のページ（0 始まり）。
    pub page: usize,
    /// 行き先の y（PDF の座標。`None` なら `/Fit`）。
    pub y: Option<f32>,
    /// 子。
    pub children: Vec<Outline>,
}

impl Outline {
    /// 子の無い項目。
    pub fn new(title: &str, page: usize, y: Option<f32>) -> Self {
        Self {
            title: title.to_string(),
            page,
            y,
            children: Vec::new(),
        }
    }
}

/// 文書。
#[derive(Debug, Clone, Default)]
pub struct Doc {
    /// ページ。
    pub pages: Vec<Page>,
    /// しおり。
    pub outline: Vec<Outline>,
    /// `/PageLabels` の `/Nums` の中身（例: `0 << /S /r >> 2 << /S /D >>`）。
    pub page_labels: Option<String>,
    /// 文書の題（Info の `/Title`）。
    pub title: Option<String>,
    /// パスワード（利用者, 所有者）。
    pub encrypt: Option<(String, String)>,
}

/// PDF の文字列（ASCII なら `( … )`、それ以外は UTF-16BE の 16 進）。
pub fn pdf_string(s: &str) -> String {
    if s.bytes().all(|b| (0x20..0x7f).contains(&b)) {
        let mut out = String::from("(");
        for c in s.chars() {
            if matches!(c, '(' | ')' | '\\') {
                out.push('\\');
            }
            out.push(c);
        }
        out.push(')');
        out
    } else {
        let mut out = String::from("<FEFF");
        for u in s.encode_utf16() {
            let _ = write!(out, "{u:04X}");
        }
        out.push('>');
        out
    }
}

enum Obj {
    Dict(String),
    Stream { dict: String, data: Vec<u8> },
}

/// 間接オブジェクトを並べて xref と trailer を付ける書き手。
struct Writer {
    objs: Vec<Option<Obj>>,
}

impl Writer {
    fn new() -> Self {
        Self { objs: Vec::new() }
    }

    fn reserve(&mut self) -> u32 {
        self.objs.push(None);
        self.objs.len() as u32
    }

    fn set(&mut self, id: u32, obj: Obj) {
        self.objs[id as usize - 1] = Some(obj);
    }

    fn add(&mut self, obj: Obj) -> u32 {
        let id = self.reserve();
        self.set(id, obj);
        id
    }

    fn finish(self, trailer: &str, key: Option<&[u8]>) -> Vec<u8> {
        let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
        let mut offsets = Vec::with_capacity(self.objs.len());
        for (i, o) in self.objs.into_iter().enumerate() {
            let n = i as u32 + 1;
            offsets.push(out.len());
            out.extend_from_slice(format!("{n} 0 obj\n").as_bytes());
            match o {
                Some(Obj::Dict(d)) => out.extend_from_slice(d.as_bytes()),
                Some(Obj::Stream { dict, data }) => {
                    let data = match key {
                        Some(k) => rc4(&object_key(k, n), &data),
                        None => data,
                    };
                    out.extend_from_slice(
                        format!("<< /Length {} {dict} >>\nstream\n", data.len()).as_bytes(),
                    );
                    out.extend_from_slice(&data);
                    out.extend_from_slice(b"\nendstream");
                }
                None => out.extend_from_slice(b"null"),
            }
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        let mut x = format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1);
        for o in &offsets {
            let _ = writeln!(x, "{o:010} 00000 n ");
        }
        let _ = write!(
            x,
            "trailer\n<< /Size {} {trailer} >>\nstartxref\n{xref}\n%%EOF\n",
            offsets.len() + 1
        );
        out.extend_from_slice(x.as_bytes());
        out
    }
}

fn fmt_num(v: f32) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-" {
        "0".into()
    } else {
        s.to_string()
    }
}

fn is_ascii_line(s: &str) -> bool {
    s.bytes().all(|b| (0x20..0x7f).contains(&b))
}

/// PDF を作る。
pub fn build(doc: &Doc) -> Vec<u8> {
    let mut w = Writer::new();
    let catalog = w.reserve();
    let pages_id = w.reserve();
    let page_ids: Vec<u32> = doc.pages.iter().map(|_| w.reserve()).collect();
    let page_ref = |n: usize| format!("{} 0 R", page_ids[n.min(page_ids.len() - 1)]);

    // フォント
    let f1 = w.add(Obj::Dict(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".into(),
    ));
    let mut cjk_chars = BTreeSet::new();
    for p in &doc.pages {
        for l in &p.lines {
            if l.vertical || !is_ascii_line(&l.text) {
                cjk_chars.extend(l.text.encode_utf16());
            }
        }
    }
    let f2 = if cjk_chars.is_empty() {
        None
    } else {
        let mut cmap = String::from(
            "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
             /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
             /CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n\
             1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
        );
        let all: Vec<u16> = cjk_chars.into_iter().collect();
        for chunk in all.chunks(100) {
            let _ = writeln!(cmap, "{} beginbfchar", chunk.len());
            for u in chunk {
                let _ = writeln!(cmap, "<{u:04X}> <{u:04X}>");
            }
            cmap.push_str("endbfchar\n");
        }
        cmap.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
        let to_unicode = w.add(Obj::Stream {
            dict: String::new(),
            data: cmap.into_bytes(),
        });
        let desc = w.add(Obj::Dict(
            "<< /Type /FontDescriptor /FontName /HeiseiKakuGo-W5 /Flags 4 \
             /FontBBox [-92 -250 1010 922] /ItalicAngle 0 /Ascent 880 /Descent -120 \
             /CapHeight 700 /StemV 80 >>"
                .into(),
        ));
        let cid = w.add(Obj::Dict(format!(
            "<< /Type /Font /Subtype /CIDFontType0 /BaseFont /HeiseiKakuGo-W5 \
             /CIDSystemInfo << /Registry (Adobe) /Ordering (Japan1) /Supplement 2 >> \
             /FontDescriptor {desc} 0 R /DW 1000 >>"
        )));
        let h = w.add(Obj::Dict(format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /HeiseiKakuGo-W5 /Encoding /UniJIS-UCS2-H \
             /DescendantFonts [{cid} 0 R] /ToUnicode {to_unicode} 0 R >>"
        )));
        // 縦書きは同じ CID のフォントを縦の CMap で使う
        let v = w.add(Obj::Dict(format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /HeiseiKakuGo-W5 /Encoding /UniJIS-UCS2-V \
             /DescendantFonts [{cid} 0 R] /ToUnicode {to_unicode} 0 R >>"
        )));
        Some((h, v))
    };
    let fonts = match f2 {
        Some((f2, f3)) => format!("<< /F1 {f1} 0 R /F2 {f2} 0 R /F3 {f3} 0 R >>"),
        None => format!("<< /F1 {f1} 0 R >>"),
    };

    // ページ
    for (i, p) in doc.pages.iter().enumerate() {
        let mut content = String::new();
        for r in &p.fills {
            let _ = writeln!(
                content,
                "0 0 0 rg {} {} {} {} re f",
                fmt_num(r[0]),
                fmt_num(r[1]),
                fmt_num(r[2]),
                fmt_num(r[3])
            );
        }
        for l in &p.lines {
            let (font, s) = if l.vertical {
                let mut hex = String::from("<");
                for u in l.text.encode_utf16() {
                    let _ = write!(hex, "{u:04X}");
                }
                hex.push('>');
                ("/F3", hex)
            } else if is_ascii_line(&l.text) {
                ("/F1", pdf_string(&l.text))
            } else {
                let mut hex = String::from("<");
                for u in l.text.encode_utf16() {
                    let _ = write!(hex, "{u:04X}");
                }
                hex.push('>');
                ("/F2", hex)
            };
            let _ = writeln!(
                content,
                "BT {font} {} Tf {} {} Td {s} Tj ET",
                fmt_num(l.size),
                fmt_num(l.x),
                fmt_num(l.y)
            );
        }
        let content_id = w.add(Obj::Stream {
            dict: String::new(),
            data: content.into_bytes(),
        });
        let mut annot_refs = Vec::new();
        for a in &p.annots {
            let mut d = a.clone();
            while let Some(s) = d.find("{page:") {
                let Some(e) = d[s..].find('}') else { break };
                let n: usize = d[s + 6..s + e].parse().unwrap_or(0);
                d.replace_range(s..s + e + 1, &page_ref(n));
            }
            annot_refs.push(format!("{} 0 R", w.add(Obj::Dict(d))));
        }
        let (ox, oy) = p.origin;
        let mut dict = format!(
            "<< /Type /Page /Parent {pages_id} 0 R /MediaBox [{} {} {} {}] \
             /Resources << /Font {fonts} >> /Contents {content_id} 0 R",
            fmt_num(ox),
            fmt_num(oy),
            fmt_num(ox + p.width),
            fmt_num(oy + p.height)
        );
        if p.rotate != 0 {
            let _ = write!(dict, " /Rotate {}", p.rotate);
        }
        if !annot_refs.is_empty() {
            let _ = write!(dict, " /Annots [{}]", annot_refs.join(" "));
        }
        dict.push_str(" >>");
        w.set(page_ids[i], Obj::Dict(dict));
    }
    let kids: Vec<String> = page_ids.iter().map(|p| format!("{p} 0 R")).collect();
    w.set(
        pages_id,
        Obj::Dict(format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            page_ids.len()
        )),
    );

    // しおり
    let mut cat = format!("<< /Type /Catalog /Pages {pages_id} 0 R");
    if !doc.outline.is_empty() {
        let root = w.reserve();
        let (first, last, count) = write_outline(&mut w, &doc.outline, root, &page_ref);
        w.set(
            root,
            Obj::Dict(format!(
                "<< /Type /Outlines /First {first} 0 R /Last {last} 0 R /Count {count} >>"
            )),
        );
        let _ = write!(cat, " /Outlines {root} 0 R /PageMode /UseOutlines");
    }
    if let Some(nums) = &doc.page_labels {
        let _ = write!(cat, " /PageLabels << /Nums [{nums}] >>");
    }
    cat.push_str(" >>");
    w.set(catalog, Obj::Dict(cat));

    let mut trailer = format!("/Root {catalog} 0 R");
    if let Some(t) = &doc.title {
        let info = w.add(Obj::Dict(format!("<< /Title {} >>", pdf_string(t))));
        let _ = write!(trailer, " /Info {info} 0 R");
    }
    let id0: [u8; 16] = *b"teraviewer-test!";
    let id_hex: String = id0.iter().map(|b| format!("{b:02X}")).collect();
    let _ = write!(trailer, " /ID [<{id_hex}> <{id_hex}>]");
    let mut key = None;
    if let Some((user, owner)) = &doc.encrypt {
        let (o, u, k) = standard_security_r2(user.as_bytes(), owner.as_bytes(), -44, &id0);
        let hex = |v: &[u8]| v.iter().map(|b| format!("{b:02X}")).collect::<String>();
        let enc = w.add(Obj::Dict(format!(
            "<< /Filter /Standard /V 1 /R 2 /O <{}> /U <{}> /P -44 >>",
            hex(&o),
            hex(&u)
        )));
        let _ = write!(trailer, " /Encrypt {enc} 0 R");
        key = Some(k);
    }
    w.finish(&trailer, key.as_deref())
}

/// しおりの兄弟を書き、(最初, 最後, 見えている子孫の数) を返す。
fn write_outline(
    w: &mut Writer,
    items: &[Outline],
    parent: u32,
    page_ref: &dyn Fn(usize) -> String,
) -> (u32, u32, usize) {
    let ids: Vec<u32> = items.iter().map(|_| w.reserve()).collect();
    let mut total = 0usize;
    for (i, it) in items.iter().enumerate() {
        let dest = match it.y {
            Some(y) => format!("[{} /XYZ 0 {} 0]", page_ref(it.page), fmt_num(y)),
            None => format!("[{} /Fit]", page_ref(it.page)),
        };
        let mut d = format!(
            "<< /Title {} /Parent {parent} 0 R /Dest {dest}",
            pdf_string(&it.title)
        );
        if i > 0 {
            let _ = write!(d, " /Prev {} 0 R", ids[i - 1]);
        }
        if i + 1 < ids.len() {
            let _ = write!(d, " /Next {} 0 R", ids[i + 1]);
        }
        let mut sub = 0;
        if !it.children.is_empty() {
            let (f, l, c) = write_outline(w, &it.children, ids[i], page_ref);
            let _ = write!(d, " /First {f} 0 R /Last {l} 0 R /Count {c}");
            sub = c;
        }
        d.push_str(" >>");
        w.set(ids[i], Obj::Dict(d));
        total += 1 + sub;
    }
    (ids[0], ids[ids.len() - 1], total)
}

// ---------------------------------------------------------------------------
// 標準のセキュリティ ハンドラー（R2）。PDF 1.7 の仕様の Algorithm 2〜4

const PAD: [u8; 32] = [
    0x28, 0xBF, 0x4E, 0x5E, 0x4E, 0x75, 0x8A, 0x41, 0x64, 0x00, 0x4E, 0x56, 0xFF, 0xFA, 0x01, 0x08,
    0x2E, 0x2E, 0x00, 0xB6, 0xD0, 0x68, 0x3E, 0x80, 0x2F, 0x0C, 0xA9, 0xFE, 0x64, 0x53, 0x69, 0x7A,
];

fn padded(pw: &[u8]) -> Vec<u8> {
    let mut v: Vec<u8> = pw.iter().copied().take(32).collect();
    v.extend_from_slice(&PAD[..32 - v.len()]);
    v
}

/// (O, U, 文書の鍵) を作る。
fn standard_security_r2(
    user: &[u8],
    owner: &[u8],
    p: i32,
    id0: &[u8],
) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let owner_key = &md5(&padded(owner))[..5];
    let o = rc4(owner_key, &padded(user));
    let mut buf = padded(user);
    buf.extend_from_slice(&o);
    buf.extend_from_slice(&p.to_le_bytes());
    buf.extend_from_slice(id0);
    let key = md5(&buf)[..5].to_vec();
    let u = rc4(&key, &PAD);
    (o, u, key)
}

fn object_key(key: &[u8], n: u32) -> Vec<u8> {
    let mut buf = key.to_vec();
    buf.extend_from_slice(&n.to_le_bytes()[..3]);
    buf.extend_from_slice(&[0, 0]);
    let n = (key.len() + 5).min(16);
    md5(&buf)[..n].to_vec()
}

/// RC4。
pub fn rc4(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut s: [u8; 256] = std::array::from_fn(|i| i as u8);
    let mut j = 0u8;
    for i in 0..256 {
        j = j.wrapping_add(s[i]).wrapping_add(key[i % key.len()]);
        s.swap(i, j as usize);
    }
    let (mut i, mut j) = (0u8, 0u8);
    data.iter()
        .map(|b| {
            i = i.wrapping_add(1);
            j = j.wrapping_add(s[i as usize]);
            s.swap(i as usize, j as usize);
            b ^ s[s[i as usize].wrapping_add(s[j as usize]) as usize]
        })
        .collect()
}

/// MD5（RFC 1321）。PDF の暗号化の素材を作るためだけに使う。
pub fn md5(data: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    let k: [u32; 64] =
        std::array::from_fn(|i| ((i as f64 + 1.0).sin().abs() * 4_294_967_296.0) as u32);
    let (mut a0, mut b0, mut c0, mut d0) = (
        0x6745_2301u32,
        0xefcd_ab89u32,
        0x98ba_dcfeu32,
        0x1032_5476u32,
    );
    let mut msg = data.to_vec();
    let bits = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bits.to_le_bytes());
    for chunk in msg.chunks(64) {
        let m: [u32; 16] = std::array::from_fn(|i| {
            u32::from_le_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ])
        });
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(k[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut out = [0u8; 16];
    for (i, v) in [a0, b0, c0, d0].iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    out
}
