//! 読書の記録の型: 読書位置（R-006）・本ごとの表示設定（R-004 の「本ごとに覚える」）・
//! ハイライト（R-028・R-042）。ライブラリ（SQLite）と同期ファイル（JSON）の両方でこの形を使う。
//!
//! どの記録も「更新時刻（UNIX 時間のミリ秒）と書いた端末の ID」を持ち、併合は「新しい方が勝つ」
//! （[`lww_cmp`]）。時計のずれに備え、手元で書くときの時刻は [`next_stamp`] で「自分の時計」と
//! 「前の記録の時刻 + 1 ms」の大きい方にする（遅れた時計の端末の更新も、前の記録より新しくなる）。
//!
//! 本のファイルには書かない（PLAN §4.1）。

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

use crate::cfi::{Cfi, MAX_CFI_LEN};
use crate::error::{Error, Result};

/// メモの長さの上限（文字）。
pub const MAX_NOTE_CHARS: usize = 20_000;
/// ハイライトの抜き書きの長さの上限（文字）。
pub const MAX_TEXT_CHARS: usize = 5_000;
/// PDF のハイライトの矩形の数の上限。
pub const MAX_RECTS: usize = 1_000;

/// 時刻と端末で、どちらが新しいかを比べる（時刻が同じなら端末 ID の大きい方を新しいとみなす）。
pub fn lww_cmp(a_time: i64, a_device: &str, b_time: i64, b_device: &str) -> Ordering {
    a_time.cmp(&b_time).then_with(|| a_device.cmp(b_device))
}

/// 手元で書くときの時刻: 自分の時計 `now` と、前の記録の時刻 + 1 ms の大きい方。
pub fn next_stamp(now: i64, previous: Option<i64>) -> i64 {
    match previous {
        Some(p) => now.max(p.saturating_add(1)),
        None => now,
    }
}

/// 本の中の位置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Locator {
    /// EPUB: CFI と章の番号（spine の位置、0 始まり）と、章の中の進み具合（0〜1）。
    Epub {
        /// EPUB CFI（`epubcfi(...)`）。
        cfi: String,
        /// 章（spine の位置、0 始まり）。
        chapter: u32,
        /// 章の中の進み具合（0〜1。分からなければ無し）。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        chapter_progress: Option<f64>,
    },
    /// PDF・画像: ページ（0 始まり）と、ページの中の位置（左上が 0、右下が 1 の割合）。
    Page {
        /// ページ（0 始まり）。
        page: u32,
        /// ページの中の横の位置（0〜1。連続スクロール・拡大のとき）。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        x: Option<f64>,
        /// ページの中の縦の位置（0〜1）。
        #[serde(default)]
        y: f64,
    },
}

/// 読書位置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReadingPosition {
    /// 本の中の位置。
    pub locator: Locator,
    /// 本の全体の進み具合（0〜1）。ライブラリの一覧に出す。
    pub progress: f64,
    /// 更新時刻（UNIX 時間のミリ秒）。
    pub updated_at: i64,
    /// 書いた端末の ID。
    pub device: String,
}

/// ページの並べ方。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PageLayout {
    /// 単ページ。
    Single,
    /// 見開き。
    Spread,
    /// 連続スクロール。
    Continuous,
}

/// ページの進む向き（開き）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadingDirection {
    /// 右開き（右から左へ進む。縦書きの日本語の本・漫画）。
    Rtl,
    /// 左開き（左から右へ進む）。
    Ltr,
}

/// EPUB の書字方向の上書き（R-016）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WritingModeOverride {
    /// 縦書き。
    Vertical,
    /// 横書き。
    Horizontal,
}

/// 本ごとの表示設定。各項目は `None` なら本の指定・アプリの既定に従う。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct BookSettings {
    /// 単ページ・見開き・連続。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<PageLayout>,
    /// 右開き・左開き。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<ReadingDirection>,
    /// 縦書き・横書きの上書き（EPUB）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writing_mode: Option<WritingModeOverride>,
    /// 余白の自動削除（画像・PDF）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop: Option<bool>,
    /// 見開きで最初のページ（表紙）を単独にするか（画像・PDF。S6 で足した。無ければ単独）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_single: Option<bool>,
    /// EPUB の本文の文字の設定の、この本だけの上書き（S8a。R-054。無い項目は言語ごとの既定・アプリの既定に従う）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<TextPrefs>,
    /// 余白の自動削除のときに中身の周りに足す白いパッド（S8b。R-058。画像・PDF）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop_pad: Option<CropPad>,
    /// 窓いっぱいに表示するか（S8b。R-056。連続スクロールは窓の幅、ページは 1〜2 ページの全体を窓に合わせる）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<bool>,
    /// 画像の色調補正とフィルター（S9。R-032・R-033。画像の本と PDF）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adjust: Option<crate::adjust::ImageAdjust>,
    /// 更新時刻。
    #[serde(default)]
    pub updated_at: i64,
    /// 書いた端末の ID。
    #[serde(default)]
    pub device: String,
}

/// EPUB の本文の文字の設定（S8a。R-048・R-052・R-054）。どの項目も `None` なら次の段（本ごと → 言語ごとの既定 →
/// アプリの既定）に従う。画面の CSS に入るので、外から来た値は [`TextPrefs::validate`] で形を確かめる。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct TextPrefs {
    /// 書体: `book`（本の指定）・`mincho`・`gothic`・`f:<OS のフォントのファミリー名>`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    /// 文字の大きさ（本の指定に対する百分率。50〜300）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u32>,
    /// 行間（0 は本の指定。1.0〜2.5）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<f64>,
    /// 余白（左右の CSS の画素。上下はこれに 8 を足す。0〜160）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin: Option<f64>,
}

/// 余白の自動削除のときに足す白いパッド（S8b。R-058）。中身（余白を除いた範囲）の幅・高さに対する割合で、
/// `x` は左右のそれぞれ、`y` は上下のそれぞれに足す（`0.05` なら幅の 5% ずつ）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub struct CropPad {
    /// 左右（それぞれ）。0〜[`MAX_CROP_PAD`]。
    #[serde(default)]
    pub x: f64,
    /// 上下（それぞれ）。0〜[`MAX_CROP_PAD`]。
    #[serde(default)]
    pub y: f64,
}

/// パッドの割合の上限（中身の 25%）。
pub const MAX_CROP_PAD: f64 = 0.25;

impl CropPad {
    /// 値を確かめる（0〜[`MAX_CROP_PAD`] の有限の数）。
    pub fn validate(&self) -> Result<()> {
        for (v, what) in [(self.x, "左右"), (self.y, "上下")] {
            if !(v.is_finite() && (0.0..=MAX_CROP_PAD).contains(&v)) {
                return Err(Error::Corrupt(format!("パッド（{what}）が範囲の外: {v}")));
            }
        }
        Ok(())
    }

    /// パッドが無いか。
    pub fn is_zero(&self) -> bool {
        self.x == 0.0 && self.y == 0.0
    }
}

/// フォントのファミリー名の長さの上限（文字）。
pub const MAX_FONT_NAME_CHARS: usize = 128;

/// 書体の指定の形が正しいか（CSS の文字列に入れても抜け出せない形か）。
pub fn is_valid_font(s: &str) -> bool {
    match s {
        "book" | "mincho" | "gothic" => true,
        _ => s.strip_prefix("f:").is_some_and(|name| {
            let n = name.chars().count();
            n > 0
                && n <= MAX_FONT_NAME_CHARS
                && name.trim() == name
                && !name.chars().any(|c| {
                    c.is_control() || matches!(c, '"' | '\\' | '<' | '>' | ';' | '{' | '}')
                })
        }),
    }
}

impl TextPrefs {
    /// 値を確かめる。
    pub fn validate(&self) -> Result<()> {
        if let Some(f) = &self.font
            && !is_valid_font(f)
        {
            return Err(Error::Corrupt(format!("書体の指定の形ではない: {f}")));
        }
        if let Some(s) = self.size
            && !(50..=300).contains(&s)
        {
            return Err(Error::Corrupt(format!("文字の大きさが範囲の外: {s}")));
        }
        if let Some(l) = self.line
            && !(l == 0.0 || (1.0..=2.5).contains(&l))
        {
            return Err(Error::Corrupt(format!("行間が範囲の外: {l}")));
        }
        if let Some(m) = self.margin
            && !(0.0..=160.0).contains(&m)
        {
            return Err(Error::Corrupt(format!("余白が範囲の外: {m}")));
        }
        Ok(())
    }

    /// 範囲の外・形の違う項目を捨てたもの（外から来た値を、その項目だけ無かったことにする）。
    pub fn sanitized(self) -> Self {
        let keep = |p: &TextPrefs| p.validate().is_ok();
        TextPrefs {
            font: self.font.filter(|f| is_valid_font(f)),
            size: self.size.filter(|s| {
                keep(&TextPrefs {
                    size: Some(*s),
                    ..Default::default()
                })
            }),
            line: self.line.filter(|l| {
                keep(&TextPrefs {
                    line: Some(*l),
                    ..Default::default()
                })
            }),
            margin: self.margin.filter(|m| {
                keep(&TextPrefs {
                    margin: Some(*m),
                    ..Default::default()
                })
            }),
        }
    }

    /// 項目が 1 つも無いか。
    pub fn is_empty(&self) -> bool {
        self.font.is_none() && self.size.is_none() && self.line.is_none() && self.margin.is_none()
    }

    /// `patch` の `Some` の項目で上書きしたもの。
    pub fn merged(&self, patch: &TextPrefs) -> TextPrefs {
        TextPrefs {
            font: patch.font.clone().or_else(|| self.font.clone()),
            size: patch.size.or(self.size),
            line: patch.line.or(self.line),
            margin: patch.margin.or(self.margin),
        }
    }
}

/// ハイライトの範囲。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HighlightAnchor {
    /// EPUB: CFI の範囲（`epubcfi(親,始め,終わり)`）。
    Epub {
        /// EPUB CFI の範囲。
        cfi: String,
    },
    /// PDF: ページ（0 始まり）と、ページの文字の位置の範囲（`[start, end)`。tv-pdf の `PageText` の文字の番号）
    /// と、表示の座標の矩形（点。`[x, y, 幅, 高さ]`。PDFium の版が変わって文字の番号がずれたときの予備）。
    Pdf {
        /// ページ（0 始まり）。
        page: u32,
        /// 始めの文字の番号。
        start: u32,
        /// 終わりの文字の番号（含まない）。
        end: u32,
        /// 矩形（点。行ごと）。
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        rects: Vec<[f32; 4]>,
    },
}

/// ハイライト。削除は記録を消さず `deleted` の印（tombstone）にする（同期で復活させないため）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Highlight {
    /// ID（端末をまたいで一意。乱数の 16 進 32 桁）。
    pub id: String,
    /// 範囲。
    pub anchor: HighlightAnchor,
    /// 色（`yellow`・`green`・`blue`・`pink`・`purple`・`underline`、または `#rrggbb`）。
    pub color: String,
    /// メモ。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// 抜き書き（一覧に出す文字）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// 作った時刻。
    pub created_at: i64,
    /// 更新時刻（削除の時刻を含む）。
    pub updated_at: i64,
    /// 書いた端末の ID。
    pub device: String,
    /// 削除の印。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
}

/// 色の名前（`#rrggbb` のほかに使えるもの）。
pub const HIGHLIGHT_COLORS: [&str; 6] = ["yellow", "green", "blue", "pink", "purple", "underline"];

fn check_unit(v: f64, what: &str) -> Result<()> {
    if v.is_finite() && (0.0..=1.0).contains(&v) {
        Ok(())
    } else {
        Err(Error::Corrupt(format!("{what} は 0〜1: {v}")))
    }
}

/// 端末 ID の形（英小文字・数字・`-`、1〜64 文字）か。ファイル名に使うので厳しく確かめる。
pub fn is_valid_device_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

impl Locator {
    /// 値を確かめる（同期ファイル等の外から来た値に使う）。
    pub fn validate(&self) -> Result<()> {
        match self {
            Locator::Epub {
                cfi,
                chapter_progress,
                ..
            } => {
                Cfi::parse(cfi)?;
                if let Some(p) = chapter_progress {
                    check_unit(*p, "章の進み具合")?;
                }
            }
            Locator::Page { x, y, .. } => {
                check_unit(*y, "ページの中の縦の位置")?;
                if let Some(x) = x {
                    check_unit(*x, "ページの中の横の位置")?;
                }
            }
        }
        Ok(())
    }
}

impl ReadingPosition {
    /// 値を確かめる。
    pub fn validate(&self) -> Result<()> {
        self.locator.validate()?;
        check_unit(self.progress, "進み具合")?;
        if !is_valid_device_id(&self.device) {
            return Err(Error::Corrupt(format!(
                "端末 ID の形ではない: {}",
                self.device
            )));
        }
        Ok(())
    }

    /// `other` より新しいか（[`lww_cmp`]）。
    pub fn is_newer_than(&self, other: &Self) -> bool {
        lww_cmp(
            self.updated_at,
            &self.device,
            other.updated_at,
            &other.device,
        ) == Ordering::Greater
    }
}

impl BookSettings {
    /// 値を確かめる。
    pub fn validate(&self) -> Result<()> {
        if !is_valid_device_id(&self.device) {
            return Err(Error::Corrupt(format!(
                "端末 ID の形ではない: {}",
                self.device
            )));
        }
        if let Some(t) = &self.text {
            t.validate()?;
        }
        if let Some(p) = &self.crop_pad {
            p.validate()?;
        }
        if let Some(a) = &self.adjust {
            a.validate()?;
        }
        Ok(())
    }

    /// `other` より新しいか。
    pub fn is_newer_than(&self, other: &Self) -> bool {
        lww_cmp(
            self.updated_at,
            &self.device,
            other.updated_at,
            &other.device,
        ) == Ordering::Greater
    }

    /// 表示に関わる項目が同じか（時刻・端末を除く）。
    pub fn same_values(&self, other: &Self) -> bool {
        self.layout == other.layout
            && self.direction == other.direction
            && self.writing_mode == other.writing_mode
            && self.crop == other.crop
            && self.cover_single == other.cover_single
            && self.text == other.text
            && self.crop_pad == other.crop_pad
            && self.fill == other.fill
            && self.adjust == other.adjust
    }
}

impl Highlight {
    /// 値を確かめる。
    pub fn validate(&self) -> Result<()> {
        let id_ok = !self.id.is_empty()
            && self.id.len() <= 64
            && self
                .id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-');
        if !id_ok {
            return Err(Error::Corrupt(format!(
                "ハイライトの ID の形ではない: {}",
                self.id
            )));
        }
        if !is_valid_device_id(&self.device) {
            return Err(Error::Corrupt(format!(
                "端末 ID の形ではない: {}",
                self.device
            )));
        }
        if !is_valid_color(&self.color) {
            return Err(Error::Corrupt(format!("色の形ではない: {}", self.color)));
        }
        if self
            .note
            .as_ref()
            .is_some_and(|n| n.chars().count() > MAX_NOTE_CHARS)
        {
            return Err(Error::Limit("メモが長すぎる".into()));
        }
        if self
            .text
            .as_ref()
            .is_some_and(|n| n.chars().count() > MAX_TEXT_CHARS)
        {
            return Err(Error::Limit("抜き書きが長すぎる".into()));
        }
        match &self.anchor {
            HighlightAnchor::Epub { cfi } => {
                if cfi.len() > MAX_CFI_LEN || !Cfi::parse(cfi)?.is_range() {
                    return Err(Error::Corrupt("ハイライトの CFI は範囲".into()));
                }
            }
            HighlightAnchor::Pdf {
                start, end, rects, ..
            } => {
                if start > end {
                    return Err(Error::Corrupt("ハイライトの始めが終わりより後".into()));
                }
                if rects.len() > MAX_RECTS || rects.iter().flatten().any(|v| !v.is_finite()) {
                    return Err(Error::Corrupt("ハイライトの矩形が不正".into()));
                }
            }
        }
        Ok(())
    }

    /// `other`（同じ ID）より新しいか。時刻と端末が同じなら、消していない方を新しいとみなす
    /// （併合は消さない方向に倒す。PLAN §5）。
    pub fn is_newer_than(&self, other: &Self) -> bool {
        match self.updated_at.cmp(&other.updated_at) {
            Ordering::Equal => match (self.deleted, other.deleted) {
                (false, true) => true,
                (true, false) => false,
                _ => self.device > other.device,
            },
            o => o == Ordering::Greater,
        }
    }

    /// 削除の印にする（メモ・抜き書きは消す。範囲は残す）。
    pub fn tombstone(&mut self, now: i64, device: &str) {
        self.deleted = true;
        self.note = None;
        self.text = None;
        self.updated_at = next_stamp(now, Some(self.updated_at));
        self.device = device.to_string();
    }
}

/// 色の形か。
pub fn is_valid_color(c: &str) -> bool {
    HIGHLIGHT_COLORS.contains(&c)
        || (c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hl(id: &str, t: i64, dev: &str, deleted: bool) -> Highlight {
        Highlight {
            id: id.into(),
            anchor: HighlightAnchor::Epub {
                cfi: "epubcfi(/6/4!/4/2,/1:1,/1:5)".into(),
            },
            color: "yellow".into(),
            note: None,
            text: None,
            created_at: 1,
            updated_at: t,
            device: dev.into(),
            deleted,
        }
    }

    #[test]
    fn text_prefs_are_validated_merged_and_old_records_still_read() {
        assert!(
            is_valid_font("book")
                && is_valid_font("f:Hiragino Mincho ProN")
                && is_valid_font("f:游明朝")
        );
        for bad in [
            "",
            "f:",
            "f: x",
            "comic",
            "f:a\"b",
            "f:a;}body{",
            "f:a\\b",
            "f:a\nb",
            "f:<x>",
        ] {
            assert!(!is_valid_font(bad), "{bad:?}");
        }
        assert!(!is_valid_font(&format!(
            "f:{}",
            "あ".repeat(MAX_FONT_NAME_CHARS + 1)
        )));
        let ok = TextPrefs {
            font: Some("f:Avenir Next".into()),
            size: Some(120),
            line: Some(1.65),
            margin: Some(36.0),
        };
        assert!(ok.validate().is_ok());
        for bad in [
            TextPrefs {
                size: Some(20),
                ..Default::default()
            },
            TextPrefs {
                line: Some(0.5),
                ..Default::default()
            },
            TextPrefs {
                line: Some(f64::NAN),
                ..Default::default()
            },
            TextPrefs {
                margin: Some(-1.0),
                ..Default::default()
            },
            TextPrefs {
                font: Some("f:x}".into()),
                ..Default::default()
            },
        ] {
            assert!(bad.validate().is_err(), "{bad:?}");
        }
        // 項目ごとに捨てる
        let s = TextPrefs {
            size: Some(9999),
            line: Some(1.5),
            ..Default::default()
        }
        .sanitized();
        assert_eq!((s.size, s.line), (None, Some(1.5)));
        // 上書き
        let m = TextPrefs {
            size: Some(110),
            ..Default::default()
        }
        .merged(&TextPrefs {
            line: Some(2.0),
            ..Default::default()
        });
        assert_eq!(
            (m.size, m.line, m.font.clone()),
            (Some(110), Some(2.0), None)
        );
        assert!(TextPrefs::default().is_empty() && !m.is_empty());
        // 本ごとの設定に入れても、前の版の記録（text が無い）はそのまま読める。壊れた text は確かめで落ちる
        let old: BookSettings = serde_json::from_str(
            r#"{"writing_mode":"vertical","updated_at":5,"device":"0123456789abcdef"}"#,
        )
        .expect("json");
        assert!(old.text.is_none() && old.validate().is_ok());
        let bad: BookSettings = serde_json::from_str(
            r#"{"text":{"size":1},"updated_at":5,"device":"0123456789abcdef"}"#,
        )
        .expect("json");
        assert!(bad.validate().is_err());
        let mut a = old.clone();
        a.text = Some(ok);
        assert!(!a.same_values(&old));
    }

    #[test]
    fn stamps_never_go_backwards() {
        assert_eq!(next_stamp(100, None), 100);
        assert_eq!(next_stamp(100, Some(50)), 100);
        // 自分の時計が遅れていても、前の記録より 1 ms 新しくする
        assert_eq!(next_stamp(100, Some(5_000)), 5_001);
        assert_eq!(lww_cmp(5, "a", 5, "b"), Ordering::Less);
        assert_eq!(lww_cmp(6, "a", 5, "b"), Ordering::Greater);
    }

    #[test]
    fn highlight_tie_prefers_kept_over_deleted() {
        let kept = hl("h1", 10, "aaaa", false);
        let gone = hl("h1", 10, "bbbb", true);
        assert!(kept.is_newer_than(&gone));
        assert!(!gone.is_newer_than(&kept));
        let later_delete = hl("h1", 11, "aaaa", true);
        assert!(later_delete.is_newer_than(&kept));
    }

    #[test]
    fn validates_outside_values() {
        let mut h = hl("h1", 10, "aaaa", false);
        assert!(h.validate().is_ok());
        h.color = "red; drop".into();
        assert!(h.validate().is_err());
        h.color = "#ffcc00".into();
        assert!(h.validate().is_ok());
        h.anchor = HighlightAnchor::Epub {
            cfi: "epubcfi(/6/4!/4/2/1:1)".into(),
        };
        assert!(h.validate().is_err(), "範囲でない CFI");
        h.anchor = HighlightAnchor::Pdf {
            page: 0,
            start: 5,
            end: 3,
            rects: vec![],
        };
        assert!(h.validate().is_err());
        h.anchor = HighlightAnchor::Pdf {
            page: 0,
            start: 3,
            end: 5,
            rects: vec![[1.0, 2.0, 3.0, 4.0]],
        };
        assert!(h.validate().is_ok());
        h.device = "../x".into();
        assert!(h.validate().is_err());

        let p = ReadingPosition {
            locator: Locator::Page {
                page: 3,
                x: None,
                y: 1.5,
            },
            progress: 0.5,
            updated_at: 1,
            device: "abcd".into(),
        };
        assert!(p.validate().is_err());
        let json = r#"{"locator":{"kind":"epub","cfi":"epubcfi(/6/4!/4/2/1:3)","chapter":1},"progress":0.25,"updated_at":7,"device":"abcd"}"#;
        let q: ReadingPosition = serde_json::from_str(json).expect("json");
        assert!(q.validate().is_ok());
        assert_eq!(serde_json::to_string(&q).expect("json"), json);
    }

    #[test]
    fn crop_pad_and_fill_round_trip_and_validate() {
        // S8b: 前の版の記録（パッド・窓いっぱいが無い）も読め、足した項目は書き戻せる
        let old = r#"{"crop":true,"updated_at":3,"device":"abcd"}"#;
        let s: BookSettings = serde_json::from_str(old).expect("json");
        assert_eq!(s.crop_pad, None);
        assert_eq!(s.fill, None);
        assert_eq!(serde_json::to_string(&s).expect("json"), old);
        let mut s2 = s.clone();
        s2.crop_pad = Some(CropPad { x: 0.05, y: 0.1 });
        s2.fill = Some(true);
        assert!(s2.validate().is_ok());
        assert!(!s2.same_values(&s));
        let back: BookSettings =
            serde_json::from_str(&serde_json::to_string(&s2).expect("json")).expect("json");
        assert_eq!(back, s2);
        for bad in [-0.01, 0.26, f64::NAN, f64::INFINITY] {
            s2.crop_pad = Some(CropPad { x: bad, y: 0.0 });
            assert!(s2.validate().is_err(), "x={bad}");
            s2.crop_pad = Some(CropPad { x: 0.0, y: bad });
            assert!(s2.validate().is_err(), "y={bad}");
        }
        assert!(CropPad::default().is_zero());
    }

    #[test]
    fn tombstone_clears_text_and_advances_time() {
        let mut h = hl("h1", 10, "aaaa", false);
        h.note = Some("メモ".into());
        h.text = Some("抜き書き".into());
        h.tombstone(5, "bbbb");
        assert!(h.deleted);
        assert_eq!(h.note, None);
        assert_eq!(h.text, None);
        assert_eq!(h.updated_at, 11);
        assert_eq!(h.device, "bbbb");
    }
}
