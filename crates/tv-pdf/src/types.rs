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

impl PageText {
    /// 文字の範囲（始め, 終わり。文字の数）を、行ごとにまとめた矩形にする（ハイライト・検索結果用）。
    pub fn rects_for(&self, start: usize, end: usize) -> Vec<RectF> {
        let mut out: Vec<RectF> = Vec::new();
        let end = end.min(self.chars.len());
        for c in self.chars.get(start..end).unwrap_or(&[]) {
            if c.rect.is_empty() {
                continue;
            }
            if let Some(last) = out.last_mut() {
                // 縦の重なりが半分以上なら同じ行とみなす
                let top = last.y.max(c.rect.y);
                let bottom = last.bottom().min(c.rect.bottom());
                let h = last.height.min(c.rect.height);
                if h > 0.0 && bottom - top >= h * 0.5 {
                    *last = last.union(&c.rect);
                    continue;
                }
            }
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
