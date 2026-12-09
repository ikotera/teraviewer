//! PDF の情報の型（PDFium の型を外に出さない）。
//!
//! 座標はすべて「表示の向きのページ」の点（1/72 インチ）で、左上が原点、x は右、y は下へ増える。
//! ページの `/Rotate` と MediaBox・CropBox の原点のずれは当てた後の値。画面では
//! `点 × (描画の幅 ÷ ページの幅)` で画素に直す。

use std::time::Duration;

use tv_core::crop::{CropOptions, Rect};
use tv_core::img::DecodedImage;

/// 矩形（点。左上が原点）。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RectF {
    /// 左端。
    pub x: f32,
    /// 上端。
    pub y: f32,
    /// 幅。
    pub width: f32,
    /// 高さ。
    pub height: f32,
}

impl RectF {
    /// 右端。
    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    /// 下端。
    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    /// 2 つを囲む矩形。
    pub fn union(&self, o: &RectF) -> RectF {
        let x = self.x.min(o.x);
        let y = self.y.min(o.y);
        RectF {
            x,
            y,
            width: self.right().max(o.right()) - x,
            height: self.bottom().max(o.bottom()) - y,
        }
    }

    /// 点を含むか。
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x <= self.right() && y >= self.y && y <= self.bottom()
    }

    /// 幅・高さが正か。
    pub fn is_empty(&self) -> bool {
        !(self.width > 0.0 && self.height > 0.0)
    }
}

/// ページの大きさ（点。表示の向き）。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PageSize {
    /// 幅。
    pub width: f32,
    /// 高さ。
    pub height: f32,
}

/// 文書の情報（開いたときに読む）。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DocInfo {
    /// ページの大きさ（ページ数はこの長さ）。
    pub pages: Vec<PageSize>,
    /// Info の `/Title`。
    pub title: Option<String>,
    /// Info の `/Author`。
    pub author: Option<String>,
    /// PDF の版（`1.7` 等。分からなければ空）。
    pub version: String,
    /// しおりがあるか。
    pub has_outline: bool,
}

/// 本の中の行き先。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Dest {
    /// ページ（0 始まり）。
    pub page: usize,
    /// 左端（点。指定が無ければ `None`）。
    pub x: Option<f32>,
    /// 上端（点。指定が無ければ `None`）。
    pub y: Option<f32>,
    /// 倍率（`/XYZ` の zoom。0 や指定なしは `None`）。
    pub zoom: Option<f32>,
}

/// しおり（目次）の 1 項目。EPUB の [`tv_core::epub::TocEntry`] と同じ形（名前・行き先・子）にした。
/// 行き先が「章のパスと断片」ではなく「ページと位置」なので型は分けた。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OutlineEntry {
    /// 名前。
    pub label: String,
    /// 本の中の行き先（無い・解決できないものは `None`）。
    pub dest: Option<Dest>,
    /// 外部の URL（`/URI` の動作）。
    pub uri: Option<String>,
    /// 子。
    pub children: Vec<OutlineEntry>,
}

impl OutlineEntry {
    /// 子孫を含めた項目の数。
    pub fn count(entries: &[OutlineEntry]) -> usize {
        entries.iter().map(|e| 1 + Self::count(&e.children)).sum()
    }
}

/// リンクの行き先。
#[derive(Debug, Clone, PartialEq)]
pub enum LinkTarget {
    /// 本の中。
    Dest(Dest),
    /// 外部の URL（開くかは画面が決める。http・https・mailto 以外は開かない想定）。
    Uri(String),
    /// 対応しない動作（別のファイル・プログラムの起動・JavaScript 等）。実行しない。
    Other(String),
}

/// ページの中のリンク。
#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    /// 押せる範囲。
    pub rect: RectF,
    /// 行き先。
    pub target: LinkTarget,
}

/// 注釈。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Annotation {
    /// 種類（PDF の `/Subtype`。`Text`・`Highlight`・`Square`・`Link` 等）。
    pub kind: String,
    /// 範囲。
    pub rect: RectF,
    /// 内容（`/Contents`）。
    pub contents: Option<String>,
    /// 作者（`/T`）。
    pub author: Option<String>,
    /// 更新日時（`/M`。PDF の日付の文字列のまま）。
    pub modified: Option<String>,
    /// 文字に付ける注釈（Highlight 等）の四辺形を囲む矩形。
    pub quads: Vec<RectF>,
    /// 色（`/C`。RGBA）。
    pub color: Option<[u8; 4]>,
    /// 隠す指定（`/F` の Hidden）。
    pub hidden: bool,
}

/// ページの 1 文字。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CharBox {
    /// 文字の範囲（行の高さを含む広めの矩形。選択・ハイライトに使う）。
    pub rect: RectF,
    /// PDFium が補った文字（語の間の空白・行末の改行）。
    pub generated: bool,
}

/// ページの文字と、文字ごとの矩形。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PageText {
    /// ページ（0 始まり）。
    pub page: usize,
    /// 文字（行の終わりは `\n`）。
    pub text: String,
    /// 文字ごとの矩形（`text` の文字と同じ数・同じ順）。
    pub chars: Vec<CharBox>,
}

/// 行の向き（矩形をまとめるとき）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flow {
    /// まだ 1 文字（向きが決まっていない）。
    Unknown,
    /// 横書きの行（文字が右へ並ぶ）。
    Horizontal,
    /// 縦書きの行（文字が下へ並ぶ）。
    Vertical,
}

/// 2 つの矩形の、縦の重なりと横の重なりの割合（小さい方の高さ・幅に対して）。
fn overlaps(a: &RectF, b: &RectF) -> (f32, f32) {
    let v = a.bottom().min(b.bottom()) - a.y.max(b.y);
    let h = a.right().min(b.right()) - a.x.max(b.x);
    let mh = a.height.min(b.height);
    let mw = a.width.min(b.width);
    (
        if mh > 0.0 { (v / mh).max(0.0) } else { 0.0 },
        if mw > 0.0 { (h / mw).max(0.0) } else { 0.0 },
    )
}

/// マウスの位置の文字と、その前後の文字列（S12 の辞書の連携の下準備。EPUB の `EpubCore.textAtPoint` と同じ形）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextAt {
    /// 点の下の文字の番号（[`PageText::text`] の文字の数）。
    pub index: usize,
    /// 点の下の文字。
    pub ch: char,
    /// 前後の文字列（行の終わりの改行を含む）。
    pub context: String,
    /// `context` の中での、点の下の文字の位置（文字の数）。
    pub offset: usize,
}

/// 1 行（改行で区切った文字の並び）の向き。2 文字以上の並びの動きで決める。
fn line_flow(chars: &[CharBox]) -> Flow {
    let pts: Vec<&RectF> = chars
        .iter()
        .filter(|c| !c.generated && !c.rect.is_empty())
        .map(|c| &c.rect)
        .collect();
    let (mut v, mut h) = (0usize, 0usize);
    for w in pts.windows(2) {
        let dx = (w[1].x + w[1].width / 2.0) - (w[0].x + w[0].width / 2.0);
        let dy = (w[1].y + w[1].height / 2.0) - (w[0].y + w[0].height / 2.0);
        if dy.abs() > dx.abs() && dy > 0.0 {
            v += 1;
        } else if dx.abs() > 0.0 {
            h += 1;
        }
    }
    match (v, h) {
        (0, 0) => Flow::Unknown,
        _ if v > h => Flow::Vertical,
        _ => Flow::Horizontal,
    }
}

impl PageText {
    /// 縦書きの列を読む順（段は上から下、段の中の列は右から左）に並べ直す（S8）。PDFium は縦書きの列を
    /// 左から右の順に返すことがある（S8 で確認: 「吾輩は猫／である」の 2 列が「である\n吾輩は猫」）。
    /// 横書きの行と、向きの分からない 1 文字の行はそのままの位置に置き、続いた縦書きの行の中だけを並べ直す。
    /// 文字と矩形の数は変えない（行の区切りの改行は PDFium が補ったものとして付け直す）。
    pub fn into_reading_order(self) -> PageText {
        // 行に分ける（改行を含めない範囲）。区切りの改行の位置も覚える
        let mut lines: Vec<(usize, usize)> = Vec::new();
        let mut start = 0;
        let chars: Vec<char> = self.text.chars().collect();
        if chars.len() != self.chars.len() {
            return self;
        }
        for (i, c) in chars.iter().enumerate() {
            if *c == '\n' {
                lines.push((start, i));
                start = i + 1;
            }
        }
        let trailing_nl = start == chars.len() && !chars.is_empty();
        if start < chars.len() {
            lines.push((start, chars.len()));
        }
        let flows: Vec<Flow> = lines
            .iter()
            .map(|&(s, e)| line_flow(&self.chars[s..e]))
            .collect();
        if !flows.contains(&Flow::Vertical) {
            return self;
        }
        let bounds = |&(s, e): &(usize, usize)| -> Option<RectF> {
            self.chars[s..e]
                .iter()
                .filter(|c| !c.generated && !c.rect.is_empty())
                .map(|c| c.rect)
                .reduce(|a, b| a.union(&b))
        };
        let mut order: Vec<usize> = Vec::with_capacity(lines.len());
        let mut k = 0;
        while k < lines.len() {
            if flows[k] != Flow::Vertical {
                order.push(k);
                k += 1;
                continue;
            }
            // 続いた縦書きの行（1 文字の行も含める）
            let mut run = Vec::new();
            while k < lines.len() && flows[k] != Flow::Horizontal {
                run.push(k);
                k += 1;
            }
            // 段（縦の範囲が重なる列のまとまり）を上から、段の中は右の列から
            let mut items: Vec<(usize, RectF)> = run
                .iter()
                .filter_map(|&i| bounds(&lines[i]).map(|r| (i, r)))
                .collect();
            let empty: Vec<usize> = run
                .iter()
                .copied()
                .filter(|i| bounds(&lines[*i]).is_none())
                .collect();
            items.sort_by(|a, b| a.1.y.total_cmp(&b.1.y));
            let mut bands: Vec<(RectF, Vec<(usize, RectF)>)> = Vec::new();
            for it in items {
                let joined = bands.iter_mut().find(|(br, _)| {
                    let ov = br.bottom().min(it.1.bottom()) - br.y.max(it.1.y);
                    ov >= 0.5 * br.height.min(it.1.height)
                });
                match joined {
                    Some((br, v)) => {
                        *br = br.union(&it.1);
                        v.push(it);
                    }
                    None => bands.push((it.1, vec![it])),
                }
            }
            for (_, mut v) in bands {
                v.sort_by(|a, b| b.1.right().total_cmp(&a.1.right()));
                order.extend(v.iter().map(|(i, _)| *i));
            }
            order.extend(empty);
        }
        if order.iter().copied().eq(0..lines.len()) {
            return self;
        }
        let mut text = String::with_capacity(self.text.len());
        let mut boxes = Vec::with_capacity(self.chars.len());
        for (n, &li) in order.iter().enumerate() {
            let (s, e) = lines[li];
            text.extend(&chars[s..e]);
            boxes.extend_from_slice(&self.chars[s..e]);
            if n + 1 < order.len() || trailing_nl {
                text.push('\n');
                boxes.push(CharBox {
                    rect: RectF::default(),
                    generated: true,
                });
            }
        }
        PageText {
            page: self.page,
            text,
            chars: boxes,
        }
    }

    /// 文字の範囲（始め, 終わり。文字の数）を、行ごとにまとめた矩形にする（ハイライト・検索結果・選択用）。
    /// 横書きの行は横に、縦書きの行（文字が下へ並ぶ）は縦にまとめる（S8）。
    pub fn rects_for(&self, start: usize, end: usize) -> Vec<RectF> {
        let mut out: Vec<RectF> = Vec::new();
        let mut flow = Flow::Unknown;
        let end = end.min(self.chars.len());
        for c in self.chars.get(start.min(end)..end).unwrap_or(&[]) {
            if c.rect.is_empty() {
                continue;
            }
            if let Some(last) = out.last_mut() {
                let (v, h) = overlaps(last, &c.rect);
                let merge = match flow {
                    // 1 文字目との比べ: 横に重なり縦に離れていれば縦書き、縦に重なれば横書き
                    Flow::Unknown => {
                        if h >= 0.5 && v < 0.5 {
                            flow = Flow::Vertical;
                            true
                        } else if v >= 0.5 {
                            flow = Flow::Horizontal;
                            true
                        } else {
                            false
                        }
                    }
                    Flow::Horizontal => v >= 0.5,
                    Flow::Vertical => h >= 0.5,
                };
                if merge {
                    *last = last.union(&c.rect);
                    continue;
                }
            }
            flow = Flow::Unknown;
            out.push(c.rect);
        }
        out
    }

    /// 点（ページの点）にある文字の位置。
    pub fn char_at(&self, x: f32, y: f32) -> Option<usize> {
        self.chars
            .iter()
            .position(|c| !c.generated && c.rect.contains(x, y))
    }

    /// 文字の範囲（`[start, end)`）の文字列。
    pub fn slice(&self, start: usize, end: usize) -> String {
        self.text
            .chars()
            .skip(start)
            .take(end.saturating_sub(start))
            .collect()
    }

    /// 選択範囲（文字の番号の `[start, end)`）から、ハイライトの範囲（ページ＋文字の範囲＋行ごとの矩形）を作る
    /// （S9 の下準備。PLAN §4.3 の `{"kind":"pdf","page","start","end","rects"}`）。空の範囲は `None`。
    pub fn anchor(&self, start: usize, end: usize) -> Option<tv_core::record::HighlightAnchor> {
        let n = self.chars.len();
        let (s, e) = (start.min(n), end.min(n));
        if s >= e {
            return None;
        }
        let rects = self
            .rects_for(s, e)
            .iter()
            .take(tv_core::record::MAX_RECTS)
            .map(|r| [r.x, r.y, r.width, r.height])
            .collect();
        Some(tv_core::record::HighlightAnchor::Pdf {
            page: u32::try_from(self.page).unwrap_or(u32::MAX),
            start: u32::try_from(s).unwrap_or(u32::MAX),
            end: u32::try_from(e).unwrap_or(u32::MAX),
            rects,
        })
    }

    /// 点（ページの点）の下の文字と、前後 `radius` 文字の文字列（S12 の辞書の連携の下準備）。
    /// 語の切り出し（日本語の分かち書き）は画面の `Intl.Segmenter` が行う（EPUB と同じ）。
    pub fn text_at(&self, x: f32, y: f32, radius: usize) -> Option<TextAt> {
        let index = self.char_at(x, y)?;
        let chars: Vec<char> = self.text.chars().collect();
        let ch = *chars.get(index)?;
        let lo = index.saturating_sub(radius);
        let hi = (index + 1 + radius).min(chars.len());
        Some(TextAt {
            index,
            ch,
            context: chars[lo..hi].iter().collect(),
            offset: index - lo,
        })
    }
}

/// 描画の設定。
#[derive(Debug, Clone, PartialEq)]
pub struct RenderOptions {
    /// 幅（画素）。`height` と両方あれば、その枠に収まる大きさ。両方無ければ 72 dpi（1 点 = 1 画素）。
    pub width: Option<u32>,
    /// 高さ（画素）。
    pub height: Option<u32>,
    /// 注釈（とフォームの値）を描くか。既定は描く（プレビューと同じ）。
    pub annotations: bool,
    /// 余白を検出して切り抜き、切り抜いた後が指定の大きさになるように描く（R-043）。
    pub crop: Option<CropOptions>,
    /// 画素数の上限（既定 6400 万画素 = RGBA で 256 MiB）。超えたら [`tv_core::Error::Limit`]。
    pub max_pixels: u64,
    /// 待つ時間の上限（既定 10 秒）。超えたら [`tv_core::Error::Timeout`]。
    pub timeout: Duration,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            width: None,
            height: None,
            annotations: true,
            crop: None,
            max_pixels: 64_000_000,
            timeout: Duration::from_secs(10),
        }
    }
}

impl RenderOptions {
    /// 幅を指定する。
    pub fn width(w: u32) -> Self {
        Self {
            width: Some(w),
            ..Self::default()
        }
    }
}

/// 余白の切り抜きの結果。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContentCrop {
    /// 中身の範囲（ページの点）。
    pub rect: RectF,
    /// 切り抜く前の描画の中の範囲（画素）。
    pub pixels: Rect,
}

/// 描画の結果。
#[derive(Debug, Clone)]
pub struct RenderedPage {
    /// 画素（RGBA。`source_width`・`source_height` はページ全体の描画の大きさ）。
    pub image: DecodedImage,
    /// 1 点あたりの画素。
    pub scale: f32,
    /// ページの大きさ（点）。
    pub page_size: PageSize,
    /// 余白を切り抜いたとき、その範囲。
    pub crop: Option<ContentCrop>,
}

/// 検索の 1 件。
#[derive(Debug, Clone, PartialEq)]
pub struct PdfSearchHit {
    /// ページ（0 始まり）。
    pub page: usize,
    /// ページの文字の中の位置（Unicode のスカラー値の数）。
    pub char_offset: usize,
    /// 当たった部分の長さ（元の文字の数）。
    pub char_len: usize,
    /// 前。
    pub before: String,
    /// 当たった部分。
    pub matched: String,
    /// 後ろ。
    pub after: String,
    /// 当たった部分の矩形（行ごと。[`crate::PdfDoc::search`] で付ける）。
    pub rects: Vec<RectF>,
}
