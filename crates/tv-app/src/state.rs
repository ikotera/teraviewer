//! 画面の状態の記憶（窓の位置と大きさ・表示モード・並べ方・外観・選んでいたサイドバーの項目）と、
//! 確認・計測用の環境変数。
//!
//! - 状態は `<データの場所>/app-state.json`（1 行の JSON）。壊れていれば既定に戻す（読めない値の項目だけ既定）。
//! - 書き込みは裏のスレッドで、変化が 0.3 秒止まってからまとめて行う（窓を動かしている間に何度も書かない）。
//! - 環境変数の指定（`TERAVIEWER_VIEW` 等）は初期状態の上書きで、状態のファイルには書かない。

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
pub use tv_core::record::TextPrefs;

/// 状態のファイルの名前（データの場所の中）。
pub const STATE_FILE: &str = "app-state.json";
/// 窓の大きさの下限（論理画素）。
pub const MIN_W: f64 = 640.0;
/// 窓の大きさの下限（論理画素）。
pub const MIN_H: f64 = 420.0;
/// 既定の窓の大きさ（論理画素）。
pub const DEFAULT_W: f64 = 1100.0;
/// 既定の窓の大きさ（論理画素）。
pub const DEFAULT_H: f64 = 720.0;

/// 表示モード。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ViewMode {
    /// 表紙のグリッド（R-008）。
    #[default]
    Grid,
    /// リスト（R-009）。
    List,
}

/// 外観（R-010）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    /// OS に合わせる（上書きしない。画面は CSS の prefers-color-scheme に任せる）。
    #[default]
    System,
    /// ライト。
    Light,
    /// ダーク。
    Dark,
}

impl ThemeMode {
    /// 名前から。
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "system" | "auto" => ThemeMode::System,
            "light" => ThemeMode::Light,
            "dark" => ThemeMode::Dark,
            _ => return None,
        })
    }

    /// 名前。
    pub fn as_str(self) -> &'static str {
        match self {
            ThemeMode::System => "system",
            ThemeMode::Light => "light",
            ThemeMode::Dark => "dark",
        }
    }
}

/// 並べ方のキー（リストの列と同じ）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SortKey {
    /// 題名（自然順）。
    #[default]
    Title,
    /// 著者。
    Author,
    /// 種類。
    Kind,
    /// 大きさ（小さい順）。
    Size,
    /// 追加日（新しい順）。
    Added,
    /// 最後に開いた日（新しい順）。
    Opened,
}

impl SortKey {
    /// すべて（メニューの並び）。
    pub const ALL: [SortKey; 6] = [
        SortKey::Title,
        SortKey::Author,
        SortKey::Kind,
        SortKey::Size,
        SortKey::Added,
        SortKey::Opened,
    ];

    /// 名前。
    pub fn as_str(self) -> &'static str {
        match self {
            SortKey::Title => "title",
            SortKey::Author => "author",
            SortKey::Kind => "kind",
            SortKey::Size => "size",
            SortKey::Added => "added",
            SortKey::Opened => "opened",
        }
    }

    /// 名前から。
    pub fn parse(s: &str) -> Option<Self> {
        SortKey::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

/// 窓の位置と大きさ（論理画素。位置は外枠の左上、大きさは中身）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WindowGeom {
    /// 左。
    pub x: f64,
    /// 上。
    pub y: f64,
    /// 幅。
    pub w: f64,
    /// 高さ。
    pub h: f64,
}

/// 画面（モニター）の範囲（論理画素）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Screen {
    /// 左。
    pub x: f64,
    /// 上。
    pub y: f64,
    /// 幅。
    pub w: f64,
    /// 高さ。
    pub h: f64,
}

/// 覚えていた窓を今の画面に合わせる。大きさは下限と画面の大きさの間に収め、
/// タイトルバーが 80×40 以上どの画面にも見えないなら位置を捨てる（`None` の位置＝中央に出す）。
pub fn fit_geometry(g: WindowGeom, screens: &[Screen]) -> (Option<(f64, f64)>, (f64, f64)) {
    let finite = [g.x, g.y, g.w, g.h].iter().all(|v| v.is_finite());
    if !finite {
        return (None, (DEFAULT_W, DEFAULT_H));
    }
    let max_w = screens.iter().map(|s| s.w).fold(0.0, f64::max);
    let max_h = screens.iter().map(|s| s.h).fold(0.0, f64::max);
    let clamp = |v: f64, lo: f64, hi: f64| if hi > lo { v.clamp(lo, hi) } else { v.max(lo) };
    let w = clamp(g.w, MIN_W, if max_w > 0.0 { max_w } else { 100_000.0 });
    let h = clamp(g.h, MIN_H, if max_h > 0.0 { max_h } else { 100_000.0 });
    let visible = screens.iter().any(|s| {
        let ix = (g.x + w).min(s.x + s.w) - g.x.max(s.x);
        // タイトルバー（上端の 28 画素）が見えるか
        let iy = (g.y + 28.0).min(s.y + s.h) - g.y.max(s.y);
        ix >= 80.0 && iy >= 20.0
    });
    (visible.then_some((g.x, g.y)), (w, h))
}

/// 覚える状態。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiState {
    /// ファイルの形式の版。
    pub format: u32,
    /// ライブラリの窓。
    pub window: Option<WindowGeom>,
    /// 表示モード。
    pub view: ViewMode,
    /// 外観。
    pub theme: ThemeMode,
    /// 並べ方。
    pub sort: SortKey,
    /// 逆順。
    pub reverse: bool,
    /// 選んでいたサイドバーの項目（`all`・`recent`・`folder:<番号>`）。
    pub section: String,
    /// サイドバーを隠している。
    pub sidebar_hidden: bool,
    /// EPUB の本文の表示の好み（S7。配色・時計・本の CSS・ルビのコピーは全部の本に共通。書体・大きさ・行間・
    /// 余白はアプリの既定で、S8a から言語ごとの既定・本ごとの上書きが優先する。docs/steps/S8a.md）。
    pub reader: ReaderPrefs,
    /// 日本語の本の既定の文字の設定（S8a。R-054。「Save as Default for Japanese Books」で書く）。
    pub reader_ja: Option<TextPrefs>,
    /// 英語とその他の言語の本の既定の文字の設定（同上）。
    pub reader_en: Option<TextPrefs>,
    /// 端末間の同期を入れている（S11。R-006。既定は入）。
    pub sync: bool,
    /// 最後にうまくいった同期の時刻（S11。設定の窓に出す）。
    pub sync_last: Option<i64>,
    /// どこでもポップアップ辞書にマウスの下の単語を渡す（S12。R-007。既定は入）。
    pub dict_link: bool,
}

/// EPUB の本文の表示の好み（S7。R-010・R-018・R-022・R-023・R-025・R-027）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReaderPrefs {
    /// 書体: `book`（本の指定）・`mincho`・`gothic`・`f:<OS のフォントのファミリー名>`（S8a）。
    pub font: String,
    /// 文字の大きさ（本の指定に対する百分率。50〜300）。
    pub size: u32,
    /// 行間（0 は本の指定。1.0〜2.5。S8a でスライダーにした）。
    pub line: f64,
    /// 余白（左右の CSS の画素。上下は 8 を足す。0〜160。S8a でスライダーにした。S7 の `s`・`m`・`l` は
    /// 20・40・72 として読む）。
    #[serde(deserialize_with = "de_margin")]
    pub margin: f64,
    /// 本文の配色: `auto`（アプリの外観に合わせる）・`light`・`sepia`・`dark`。
    pub theme: String,
    /// 本の CSS を使う（R-022）。
    pub book_css: bool,
    /// 時計を出す（R-025）。
    pub clock: bool,
    /// コピーにルビを含める（R-027。既定は含めない）。
    pub copy_ruby: bool,
}

/// 余白の既定（左右の CSS の画素。S7 の「標準」）。
pub const DEFAULT_MARGIN: f64 = 40.0;

/// 余白を数（S8a）か S7 の名前（`s`・`m`・`l`）から読む。
fn de_margin<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(match &v {
        serde_json::Value::Number(n) => n
            .as_f64()
            .filter(|x| x.is_finite())
            .unwrap_or(DEFAULT_MARGIN),
        serde_json::Value::String(s) => match s.as_str() {
            "s" => 20.0,
            "l" => 72.0,
            _ => DEFAULT_MARGIN,
        },
        _ => DEFAULT_MARGIN,
    })
}

impl ReaderPrefs {
    /// アプリの既定の文字の設定（書体・大きさ・行間・余白。言語ごとの既定・本ごとの上書きの下の段）。
    pub fn text(&self) -> TextPrefs {
        TextPrefs {
            font: Some(self.font.clone()),
            size: Some(self.size),
            line: Some(self.line),
            margin: Some(self.margin),
        }
    }
}

impl Default for ReaderPrefs {
    fn default() -> Self {
        Self {
            font: "book".into(),
            size: 100,
            line: 0.0,
            margin: DEFAULT_MARGIN,
            theme: "auto".into(),
            book_css: true,
            clock: false,
            copy_ruby: false,
        }
    }
}

impl ReaderPrefs {
    /// 外から来た値を確かめ、範囲の外・知らない値は既定に戻す。
    pub fn sanitized(mut self) -> Self {
        let d = Self::default();
        if !tv_core::record::is_valid_font(&self.font) {
            self.font = d.font;
        }
        self.size = self.size.clamp(50, 300);
        if !(self.line == 0.0 || (1.0..=2.5).contains(&self.line)) {
            self.line = d.line;
        }
        if !(0.0..=160.0).contains(&self.margin) {
            self.margin = d.margin;
        }
        if !matches!(self.theme.as_str(), "auto" | "light" | "sepia" | "dark") {
            self.theme = d.theme;
        }
        self
    }
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            format: 1,
            window: None,
            view: ViewMode::Grid,
            theme: ThemeMode::System,
            sort: SortKey::Title,
            reverse: false,
            section: "all".into(),
            sidebar_hidden: false,
            reader: ReaderPrefs::default(),
            reader_ja: None,
            reader_en: None,
            sync: true,
            sync_last: None,
            dict_link: true,
        }
    }
}

impl UiState {
    /// JSON から読む。全体が読めなければ既定、項目ごとに読めない値はその項目だけ既定にする。
    pub fn from_json(s: &str) -> Self {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(s) else {
            return Self::default();
        };
        let Some(obj) = v.as_object() else {
            return Self::default();
        };
        let mut out = Self::default();
        let get = |k: &str| obj.get(k).cloned();
        macro_rules! field {
            ($name:ident) => {
                if let Some(x) = get(stringify!($name)).and_then(|x| serde_json::from_value(x).ok())
                {
                    out.$name = x;
                }
            };
        }
        field!(window);
        field!(view);
        field!(theme);
        field!(sort);
        field!(reverse);
        field!(section);
        field!(sidebar_hidden);
        field!(reader);
        field!(reader_ja);
        field!(reader_en);
        field!(sync);
        field!(sync_last);
        field!(dict_link);
        out.reader = out.reader.sanitized();
        out.reader_ja = out
            .reader_ja
            .map(TextPrefs::sanitized)
            .filter(|t| !t.is_empty());
        out.reader_en = out
            .reader_en
            .map(TextPrefs::sanitized)
            .filter(|t| !t.is_empty());
        if !is_valid_section(&out.section) {
            out.section = "all".into();
        }
        out
    }
}

/// サイドバーの項目の名前が正しいか。
/// サイドバーの項目がフォルダなら、その番号（S10a）。
pub fn section_folder(s: &str) -> Option<i64> {
    s.strip_prefix("folder:")
        .and_then(|n| n.parse::<i64>().ok())
        .filter(|n| *n > 0)
}

pub fn is_valid_section(s: &str) -> bool {
    s == "all"
        || s == "recent"
        || s.strip_prefix("folder:")
            .is_some_and(|n| n.parse::<i64>().is_ok_and(|n| n > 0))
}

/// 状態を持ち、変化を裏のスレッドで書く。
#[derive(Debug, Clone)]
pub struct StateStore {
    inner: Arc<StoreInner>,
}

#[derive(Debug)]
struct StoreInner {
    path: PathBuf,
    state: Mutex<UiState>,
    tx: Mutex<Option<Sender<()>>>,
}

impl StateStore {
    /// `data_dir` の状態を読む（無ければ既定）。書き込みのスレッドは最初の変化のときに立てる。
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join(STATE_FILE);
        let state = std::fs::read_to_string(&path)
            .map(|s| UiState::from_json(&s))
            .unwrap_or_default();
        Self {
            inner: Arc::new(StoreInner {
                path,
                state: Mutex::new(state),
                tx: Mutex::new(None),
            }),
        }
    }

    /// 今の状態。
    pub fn get(&self) -> UiState {
        self.inner
            .state
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// 状態を変える（変わったときだけ書き込みを予約する）。
    pub fn update(&self, f: impl FnOnce(&mut UiState)) {
        let changed = match self.inner.state.lock() {
            Ok(mut g) => {
                let before = g.clone();
                f(&mut g);
                *g != before
            }
            Err(_) => false,
        };
        if changed {
            self.schedule();
        }
    }

    fn schedule(&self) {
        let Ok(mut tx) = self.inner.tx.lock() else {
            return;
        };
        if tx.as_ref().is_none_or(|t| t.send(()).is_err()) {
            let (t, rx) = mpsc::channel::<()>();
            let inner = Arc::clone(&self.inner);
            let spawned = std::thread::Builder::new()
                .name("state-writer".into())
                .spawn(move || {
                    // 変化が 0.3 秒止まるまで待ってから書く
                    while rx.recv().is_ok() {
                        loop {
                            match rx.recv_timeout(Duration::from_millis(300)) {
                                Ok(()) => continue,
                                Err(RecvTimeoutError::Timeout) => break,
                                Err(RecvTimeoutError::Disconnected) => break,
                            }
                        }
                        let _ = write_state(&inner);
                    }
                });
            if spawned.is_ok() {
                let _ = t.send(());
                *tx = Some(t);
            }
        }
    }

    /// すぐに書く（終了の前）。
    pub fn flush(&self) -> std::io::Result<()> {
        write_state(&self.inner)
    }

    /// ファイルの場所。
    pub fn path(&self) -> &Path {
        &self.inner.path
    }
}

fn write_state(inner: &StoreInner) -> std::io::Result<()> {
    let s = inner
        .state
        .lock()
        .map(|g| g.clone())
        .map_err(|_| std::io::Error::other("State lock is poisoned"))?;
    let json = serde_json::to_string(&s).map_err(std::io::Error::other)?;
    if let Some(dir) = inner.path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    tv_core::fsutil::write_atomic(&inner.path, json.as_bytes())
        .map_err(|e| std::io::Error::other(e.to_string()))
}

/// 確認・計測用の環境変数（初期状態の上書き。状態のファイルには書かない）。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct EnvOverrides {
    /// データの場所（`TERAVIEWER_DATA_DIR`）。
    #[serde(skip)]
    pub data_dir: Option<PathBuf>,
    /// 表示モード（`TERAVIEWER_VIEW=grid|list`）。
    pub view: Option<ViewMode>,
    /// 外観（`TERAVIEWER_THEME=system|light|dark`）。
    pub theme: Option<ThemeMode>,
    /// サイドバーの項目（`TERAVIEWER_SECTION=all|recent|folder:<番号>`）。
    pub section: Option<String>,
    /// 選ぶ本の位置（`TERAVIEWER_SELECT=<0 始まり>`）。
    pub select: Option<usize>,
    /// 検索欄の語（`TERAVIEWER_SEARCH`）。
    pub search: Option<String>,
    /// 並べ方（`TERAVIEWER_SORT=title|author|kind|size|added|opened`、`TERAVIEWER_REVERSE=1`）。
    pub sort: Option<SortKey>,
    /// 逆順。
    pub reverse: Option<bool>,
    /// 計測（`TERAVIEWER_MEASURE`。UNIX 時間のミリ秒なら起動の時刻、`1` 等ならプロセスの開始から）。
    pub measure: bool,
    /// 起動の時刻（UNIX 時間のミリ秒）。
    pub measure_start_ms: Option<f64>,
    /// 自動スクロールのフレーム数（`TERAVIEWER_AUTOSCROLL`。0 なら無し）。
    pub autoscroll: u32,
    /// 自動スクロールを始めるまでの時間（`TERAVIEWER_AUTOSCROLL_DELAY_MS`、既定 1000）。
    pub autoscroll_delay_ms: u32,
    /// 1 フレームのスクロールの量（`TERAVIEWER_AUTOSCROLL_PX`、既定 12）。
    pub autoscroll_px: u32,
    /// 文字と背景のコントラスト比を計算して出す（`TERAVIEWER_CONTRAST=1`）。
    pub contrast: bool,
    /// 前面に出さない・フォーカスを奪わない（`TERAVIEWER_BACKGROUND=1`。確認・計測用）。
    pub background: bool,
    /// 窓の大きさ（`TERAVIEWER_WIN_W`・`TERAVIEWER_WIN_H`）。
    pub win_w: Option<f64>,
    /// 窓の大きさ。
    pub win_h: Option<f64>,
    /// 窓の位置（`TERAVIEWER_WIN_X`・`TERAVIEWER_WIN_Y`）。
    pub win_x: Option<f64>,
    /// 窓の位置。
    pub win_y: Option<f64>,
    /// 起動の後に開く本の位置（`TERAVIEWER_OPEN=<0 始まり>`。読書の窓の確認）。
    pub open: Option<usize>,
    /// 起動の後に設定の窓を開く（`TERAVIEWER_SETTINGS=1`）。
    pub settings: bool,
    /// 起動の走査をしない（`TERAVIEWER_NO_SCAN=1`）。
    pub no_scan: bool,
    /// 読書の窓で自動でめくる回数（`TERAVIEWER_AUTOFLIP`。アプリ内のタイマー。0 なら無し）。
    pub autoflip: u32,
    /// 自動でめくり始めるまでの時間（`TERAVIEWER_AUTOFLIP_DELAY_MS`、既定 15000。無操作の計測の後に始める）。
    pub autoflip_delay_ms: u32,
    /// 自動でめくる間隔（`TERAVIEWER_AUTOFLIP_INTERVAL_MS`、既定 150）。
    pub autoflip_interval_ms: u32,
    /// 読書の窓の画像の渡し方（`TERAVIEWER_WIRE=rgba|bmp|png|jpeg`。計測で比べる用。既定は画面の既定）。
    pub wire: Option<String>,
    /// 読書の窓の並べ方の上書き（`TERAVIEWER_LAYOUT=single|spread|continuous|auto`。確認用）。
    pub layout: Option<String>,
    /// 読書の窓の余白の削除の上書き（`TERAVIEWER_CROP=1|0`。確認用）。
    pub crop: Option<bool>,
    /// 読書の窓でサムネイルを出す（`TERAVIEWER_THUMBS=1`。確認用）。
    pub thumbs: bool,
    /// 読書の窓の拡大（`TERAVIEWER_ZOOM=fit|width|actual|<倍率>`。確認用）。
    pub zoom: Option<String>,
    /// 読書の窓を全画面の見た目で出す（`TERAVIEWER_FULLSCREEN_UI=1`。確認用。窓は全画面にしない）。
    pub fullscreen_ui: bool,
    /// 読書の窓の最初のページを描いた後に WebView を撮る先（`TERAVIEWER_SNAPSHOT=<出力.png>`。確認用）。
    #[serde(skip)]
    pub snapshot: Option<PathBuf>,
    /// 撮るまでの待ち（`TERAVIEWER_SNAPSHOT_DELAY_MS`、既定 1500）。
    pub snapshot_delay_ms: u32,
    /// 撮る前にめくる回数（`TERAVIEWER_SNAPSHOT_STEPS`。確認用）。
    pub snapshot_steps: u32,
    /// 読書の窓で最初に出すページ（`TERAVIEWER_PAGE=<0 始まり>`。読書位置より優先。確認・計測用）。
    pub page: Option<usize>,
    /// EPUB の読書の窓の確認用の指定（`TERAVIEWER_EPUB=theme=dark,chapter=2,toc=1,search=語,…`。画面の JS が読む。
    /// 確認・計測用。docs/steps/S7.md）。
    pub epub: Option<String>,
    /// PDF の読書の窓の確認用の指定（`TERAVIEWER_PDF=toc=1,search=語,hit=0,sel=0:3:15,annot=1,link=1,goto=iv,pw=…`。
    /// 画面の JS（ui/pdf.js）が読む。確認・計測用。docs/steps/S8.md）。
    pub pdf: Option<String>,
    /// 画像・PDF の読書の窓の確認用の指定（`TERAVIEWER_READER=fill=1,pad=5:10,padpop=1,shift=1,uitest=1`。
    /// 画面の JS（ui/reader.js）が読む。確認用。docs/steps/S8b.md）。
    pub reader: Option<String>,
    /// 起動の後に「Connect to Server」の窓を開き、アドレスを入れておく（`TERAVIEWER_CONNECT=<URL>`、`1` なら空。
    /// 確認用。S10）。
    pub connect: Option<String>,
    /// 「Connect to Server」の窓のアドレスの初期値（画面の JS が読む。`connect` から作る）。
    pub connect_url: Option<String>,
    /// ライブラリの窓の確認用の指定（`TERAVIEWER_LIBRARY=menu=<番号|all>,remove=<番号>,refresh=<番号>,menu_item=<ID>`。画面の JS
    /// （ui/library.js の libraryCheck）が読む。合成の OS の操作を送らずに、右クリックのメニュー・外す確認・フォルダの
    /// 再読み込みを本物の経路で起こす。確認用。S10a）。
    pub library: Option<String>,
    /// 同期の知らせの帯への答え（`TERAVIEWER_SYNC_ANSWER=go|stay`。帯が出たら画面の JS がそのボタンを click する。
    /// 合成の OS の操作を送らずに「Go」「Not Now」の後の処理を確かめる。確認用。S11）。
    pub sync_answer: Option<String>,
}

impl EnvOverrides {
    /// 環境変数から。
    pub fn from_env() -> Self {
        Self::from_fn(|k| std::env::var(k).ok())
    }

    /// 名前から値を引く関数から（テスト用に分けた）。
    pub fn from_fn(get: impl Fn(&str) -> Option<String>) -> Self {
        let s = |k: &str| {
            get(k)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let num = |k: &str| {
            s(k).and_then(|v| v.parse::<f64>().ok())
                .filter(|v| v.is_finite())
        };
        let flag = |k: &str| s(k).is_some_and(|v| v != "0" && v != "false");
        let measure_raw = s("TERAVIEWER_MEASURE");
        let measure_start_ms = measure_raw
            .as_deref()
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| *v > 1.0e12);
        Self {
            data_dir: s("TERAVIEWER_DATA_DIR").map(PathBuf::from),
            view: s("TERAVIEWER_VIEW").and_then(|v| match v.as_str() {
                "grid" => Some(ViewMode::Grid),
                "list" => Some(ViewMode::List),
                _ => None,
            }),
            theme: s("TERAVIEWER_THEME").and_then(|v| ThemeMode::parse(&v)),
            section: s("TERAVIEWER_SECTION").filter(|v| is_valid_section(v)),
            select: num("TERAVIEWER_SELECT")
                .filter(|v| *v >= 0.0)
                .map(|v| v as usize),
            search: s("TERAVIEWER_SEARCH"),
            sort: s("TERAVIEWER_SORT").and_then(|v| SortKey::parse(&v)),
            reverse: s("TERAVIEWER_REVERSE").map(|v| v != "0" && v != "false"),
            measure: measure_raw.is_some_and(|v| v != "0"),
            measure_start_ms,
            autoscroll: num("TERAVIEWER_AUTOSCROLL").map_or(0, |v| v.clamp(0.0, 100_000.0) as u32),
            autoscroll_delay_ms: num("TERAVIEWER_AUTOSCROLL_DELAY_MS")
                .map_or(1000, |v| v.clamp(0.0, 600_000.0) as u32),
            autoscroll_px: num("TERAVIEWER_AUTOSCROLL_PX")
                .map_or(12, |v| v.clamp(1.0, 2000.0) as u32),
            contrast: flag("TERAVIEWER_CONTRAST"),
            background: flag("TERAVIEWER_BACKGROUND"),
            win_w: num("TERAVIEWER_WIN_W"),
            win_h: num("TERAVIEWER_WIN_H"),
            win_x: num("TERAVIEWER_WIN_X"),
            win_y: num("TERAVIEWER_WIN_Y"),
            open: num("TERAVIEWER_OPEN")
                .filter(|v| *v >= 0.0)
                .map(|v| v as usize),
            settings: flag("TERAVIEWER_SETTINGS"),
            connect: s("TERAVIEWER_CONNECT"),
            connect_url: s("TERAVIEWER_CONNECT").filter(|v| tv_core::remote::is_remote(v)),
            no_scan: flag("TERAVIEWER_NO_SCAN"),
            autoflip: num("TERAVIEWER_AUTOFLIP").map_or(0, |v| v.clamp(0.0, 100_000.0) as u32),
            autoflip_delay_ms: num("TERAVIEWER_AUTOFLIP_DELAY_MS")
                .map_or(15_000, |v| v.clamp(0.0, 600_000.0) as u32),
            autoflip_interval_ms: num("TERAVIEWER_AUTOFLIP_INTERVAL_MS")
                .map_or(150, |v| v.clamp(0.0, 60_000.0) as u32),
            wire: s("TERAVIEWER_WIRE")
                .filter(|v| matches!(v.as_str(), "rgba" | "bmp" | "png" | "jpeg")),
            layout: s("TERAVIEWER_LAYOUT")
                .filter(|v| matches!(v.as_str(), "single" | "spread" | "continuous" | "auto")),
            crop: s("TERAVIEWER_CROP").map(|v| v != "0" && v != "false"),
            thumbs: flag("TERAVIEWER_THUMBS"),
            zoom: s("TERAVIEWER_ZOOM"),
            fullscreen_ui: flag("TERAVIEWER_FULLSCREEN_UI"),
            snapshot: s("TERAVIEWER_SNAPSHOT").map(PathBuf::from),
            snapshot_delay_ms: num("TERAVIEWER_SNAPSHOT_DELAY_MS")
                .map_or(1500, |v| v.clamp(0.0, 60_000.0) as u32),
            snapshot_steps: num("TERAVIEWER_SNAPSHOT_STEPS")
                .map_or(0, |v| v.clamp(0.0, 10_000.0) as u32),
            page: num("TERAVIEWER_PAGE")
                .filter(|v| *v >= 0.0)
                .map(|v| v as usize),
            epub: s("TERAVIEWER_EPUB"),
            pdf: s("TERAVIEWER_PDF"),
            reader: s("TERAVIEWER_READER"),
            library: s("TERAVIEWER_LIBRARY"),
            sync_answer: s("TERAVIEWER_SYNC_ANSWER").filter(|v| v == "go" || v == "stay"),
        }
    }

    /// 状態に上書きを当てたもの（画面の初期状態）。
    pub fn apply(&self, st: &UiState) -> UiState {
        let mut out = st.clone();
        if let Some(v) = self.view {
            out.view = v;
        }
        if let Some(t) = self.theme {
            out.theme = t;
        }
        if let Some(s) = &self.section {
            out.section = s.clone();
        }
        if let Some(k) = self.sort {
            out.sort = k;
        }
        if let Some(r) = self.reverse {
            out.reverse = r;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "tv-app-{name}-{}-{}",
            std::process::id(),
            tv_core::fsutil::random_hex(4)
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn legacy_language_does_not_affect_other_settings() {
        let state = UiState::from_json(r#"{"lang":"ja","view":"list","theme":"dark"}"#);
        assert!(matches!(state.view, ViewMode::List));
        assert!(matches!(state.theme, ThemeMode::Dark));
        assert!(serde_json::to_value(state).unwrap().get("lang").is_none());
    }

    #[test]
    fn state_roundtrip_and_broken_values() {
        let st = UiState {
            window: Some(WindowGeom {
                x: 10.0,
                y: 20.0,
                w: 900.0,
                h: 600.0,
            }),
            view: ViewMode::List,
            theme: ThemeMode::Dark,
            sort: SortKey::Size,
            reverse: true,
            section: "folder:3".into(),
            ..UiState::default()
        };
        let json = serde_json::to_string(&st).unwrap();
        assert_eq!(UiState::from_json(&json), st);
        // 壊れたファイル → 既定
        assert_eq!(UiState::from_json("{not json"), UiState::default());
        assert_eq!(UiState::from_json("[1,2]"), UiState::default());
        // 項目ごとに読めない値は既定、読める値は残す
        let partial = UiState::from_json(
            r#"{"view":"list","theme":"purple","sort":42,"section":"folder:-1","window":{"x":"a"}}"#,
        );
        assert_eq!(partial.view, ViewMode::List);
        assert_eq!(partial.theme, ThemeMode::System);
        assert_eq!(partial.sort, SortKey::Title);
        assert_eq!(partial.section, "all");
        assert_eq!(partial.window, None);
    }

    #[test]
    fn sections_are_validated() {
        assert!(
            is_valid_section("all") && is_valid_section("recent") && is_valid_section("folder:12")
        );
        for bad in ["", "folder:", "folder:0", "folder:x", "folder:../1", "ALL"] {
            assert!(!is_valid_section(bad), "{bad}");
        }
    }

    #[test]
    fn geometry_is_fitted_to_screens() {
        let screens = [Screen {
            x: 0.0,
            y: 0.0,
            w: 1440.0,
            h: 900.0,
        }];
        // 画面の中ならそのまま
        let g = WindowGeom {
            x: 100.0,
            y: 80.0,
            w: 900.0,
            h: 600.0,
        };
        assert_eq!(
            fit_geometry(g, &screens),
            (Some((100.0, 80.0)), (900.0, 600.0))
        );
        // 外した外部の画面の上にあった → 位置を捨てる
        let off = WindowGeom {
            x: 3000.0,
            y: 100.0,
            w: 900.0,
            h: 600.0,
        };
        assert_eq!(fit_geometry(off, &screens).0, None);
        // タイトルバーが上に隠れている → 捨てる
        let above = WindowGeom {
            x: 100.0,
            y: -500.0,
            w: 900.0,
            h: 400.0,
        };
        assert_eq!(fit_geometry(above, &screens).0, None);
        // 大きすぎる・小さすぎる → 画面と下限に収める
        let big = WindowGeom {
            x: 0.0,
            y: 0.0,
            w: 5000.0,
            h: 100.0,
        };
        assert_eq!(fit_geometry(big, &screens).1, (1440.0, MIN_H));
        // NaN → 既定
        let nan = WindowGeom {
            x: f64::NAN,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        };
        assert_eq!(fit_geometry(nan, &screens), (None, (DEFAULT_W, DEFAULT_H)));
        // 2 枚目の画面（左にある）の上
        let two = [
            screens[0],
            Screen {
                x: -1920.0,
                y: 0.0,
                w: 1920.0,
                h: 1080.0,
            },
        ];
        let left = WindowGeom {
            x: -1500.0,
            y: 50.0,
            w: 800.0,
            h: 600.0,
        };
        assert_eq!(fit_geometry(left, &two).0, Some((-1500.0, 50.0)));
    }

    #[test]
    fn store_writes_after_changes_and_reloads() {
        let d = tmp("store");
        let s = StateStore::load(&d);
        assert_eq!(s.get(), UiState::default());
        s.update(|st| st.view = ViewMode::List);
        s.update(|st| st.theme = ThemeMode::Light);
        // 0.3 秒の待ちの後に書く
        let t = std::time::Instant::now();
        while !s.path().exists() && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(50));
        }
        std::thread::sleep(Duration::from_millis(100));
        let again = StateStore::load(&d);
        assert_eq!(again.get().view, ViewMode::List);
        assert_eq!(again.get().theme, ThemeMode::Light);
        // flush はすぐ書く
        s.update(|st| st.reverse = true);
        s.flush().unwrap();
        assert!(StateStore::load(&d).get().reverse);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn env_overrides_are_parsed_and_applied() {
        let env = [
            ("TERAVIEWER_VIEW", "list"),
            ("TERAVIEWER_THEME", "dark"),
            ("TERAVIEWER_SECTION", "recent"),
            ("TERAVIEWER_SELECT", "3"),
            ("TERAVIEWER_MEASURE", "1796759768999.5"),
            ("TERAVIEWER_AUTOSCROLL", "600"),
            ("TERAVIEWER_SORT", "size"),
            ("TERAVIEWER_BACKGROUND", "1"),
            ("TERAVIEWER_CONTRAST", "0"),
        ];
        let o = EnvOverrides::from_fn(|k| {
            env.iter()
                .find(|(a, _)| *a == k)
                .map(|(_, v)| v.to_string())
        });
        assert_eq!(o.view, Some(ViewMode::List));
        assert_eq!(o.theme, Some(ThemeMode::Dark));
        assert_eq!(o.section.as_deref(), Some("recent"));
        assert_eq!(o.select, Some(3));
        assert!(o.measure);
        assert_eq!(o.measure_start_ms, Some(1796759768999.5));
        assert_eq!(o.autoscroll, 600);
        assert!(o.background && !o.contrast);
        let st = o.apply(&UiState::default());
        assert_eq!(
            (st.view, st.theme, st.sort),
            (ViewMode::List, ThemeMode::Dark, SortKey::Size)
        );
        // 計測は 1 でもよい（起動の時刻は無し）。知らない値は無視
        let o = EnvOverrides::from_fn(|k| match k {
            "TERAVIEWER_MEASURE" => Some("1".into()),
            "TERAVIEWER_VIEW" => Some("cards".into()),
            "TERAVIEWER_SECTION" => Some("folder:x".into()),
            _ => None,
        });
        assert!(o.measure && o.measure_start_ms.is_none());
        assert_eq!((o.view, o.section), (None, None));
        assert_eq!(
            EnvOverrides::from_fn(|_| None),
            EnvOverrides {
                autoscroll_delay_ms: 1000,
                autoscroll_px: 12,
                autoflip_delay_ms: 15_000,
                autoflip_interval_ms: 150,
                snapshot_delay_ms: 1500,
                ..Default::default()
            }
        );
    }
}