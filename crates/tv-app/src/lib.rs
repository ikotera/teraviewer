//! teraviewer のアプリ（Tauri 2。S5: ライブラリの窓・読書の窓の骨格。PLAN §8.11、docs/steps/S5.md）。
//!
//! - 画面は `ui/`（バンドラ無しの素の HTML/JS/CSS）。文言の辞書・状態・確認用の指定は、窓を作るときの
//!   初期化スクリプト（`window.__TV__`）で渡し、起動の時の往復を減らす。
//! - 重い処理（一覧の問い合わせ・走査・表紙・窓の状態の書き込み）は UI のスレッドでしない。
//!   コマンドは `async` にして裏のスレッドで実行し、表紙は URL スキーム `tvcover` が裏のスレッドで返す。
//! - 外観（R-010）は窓の外観（NSAppearance）を上書きするだけで、画面の CSS は prefers-color-scheme に従う。
//! - 版はワークスペースの `Cargo.toml` が唯一の正本（`env!("CARGO_PKG_VERSION")`）。

pub mod books;
pub mod core;
pub mod covers;
#[cfg(unix)]
pub mod dict_link;
pub mod epub;
pub mod menu;
pub mod pdf;
pub mod reader;
pub mod remote;
pub mod scan;
pub mod snapshot;
pub mod state;
pub mod strings;
pub mod sync_svc;

#[cfg(test)]
mod epub_tests;
#[cfg(test)]
mod pdf_tests;
#[cfg(test)]
mod sync_tests;
#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::http::{Response, StatusCode};
use tauri::{
    AppHandle, Emitter, LogicalPosition, Manager, RunEvent, Theme, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, Wry,
};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogResult};

use crate::books::{FolderDto, ListQuery, ListResult};
use crate::core::{AppCore, ReaderBoot, SettingsPatch};
use crate::covers::CoverResponse;
use crate::menu::{
    EpubChecks, EpubMenuState, MenuChecks, MenuSet, ReaderChecks, ReaderMenuState, ids,
};
use crate::reader::{EffectiveSettings, LayoutDto, PageResponse};
use crate::scan::{ScanEvent, ScanTarget};
use crate::state::{EnvOverrides, Screen, SortKey, ThemeMode, UiState, ViewMode, WindowGeom};
use crate::strings::Strings;
use tv_core::record::{Highlight, HighlightAnchor};

/// 版（ワークスペースの `Cargo.toml` が正本）。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// ライブラリの窓のラベル。
pub const LIBRARY: &str = "library";
/// 設定の窓のラベル。
pub const SETTINGS: &str = "settings";
/// 「Connect to Server」の窓のラベル（S10）。
pub const CONNECT: &str = "connect";

static PROCESS_START: OnceLock<Instant> = OnceLock::new();

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

/// アプリの共有の状態（Tauri の `manage`）。
pub struct Shared {
    core: Arc<AppCore>,
    strings: &'static Strings,
    menu: Mutex<Option<MenuChecks<Wry>>>,
    menus: Mutex<Option<Menus>>,
    /// 前面の窓のラベル（読書の窓のメニューの項目を送る先）。
    focused: Mutex<Option<String>>,
    /// 読書の窓ごとのサムネイルの表示（メニューのチェック）。
    thumbs: Mutex<std::collections::HashMap<String, bool>>,
    /// PDF の窓ごとのサイドバーの中身（`thumbs`・`toc`・`search`。S8。メニューのチェック）。
    sides: Mutex<std::collections::HashMap<String, String>>,
    /// iCloud Drive の本のダウンロードの中止の印（行ごと。S10）。
    downloads: Mutex<std::collections::HashMap<i64, Arc<std::sync::atomic::AtomicBool>>>,
    /// どこでもポップアップ辞書への受け渡しの口（S12。起動の setup で作る）。
    #[cfg(unix)]
    dict: std::sync::OnceLock<dict_link::DictLink>,
}

/// メニューの種類（前面の窓に合わせて切り替える）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuKind {
    Library,
    Reader,
    Epub,
}

/// ライブラリの窓と読書の窓（画像・EPUB）のメニュー（前面の窓に合わせて切り替える）。
struct Menus {
    library: MenuSet<Wry>,
    reader: MenuSet<Wry>,
    reader_checks: ReaderChecks<Wry>,
    epub: MenuSet<Wry>,
    epub_checks: EpubChecks<Wry>,
    active: MenuKind,
}

type St<'a> = tauri::State<'a, Arc<Shared>>;

impl Shared {
    /// 計測の行を標準エラーに出す（`TERAVIEWER_MEASURE` のときだけ）。時刻は起動からのミリ秒。
    fn measure(&self, line: &str) {
        if !self.core.env.measure {
            return;
        }
        let t = match self.core.env.measure_start_ms {
            Some(s) => now_ms() - s,
            None => PROCESS_START
                .get()
                .map_or(0.0, |s| s.elapsed().as_secs_f64() * 1000.0),
        };
        eprintln!("TV_MEASURE {line} t_ms={t:.1}");
    }
}

fn unexpected(_: impl std::fmt::Display) -> String {
    Strings::english().t("error.unexpected")
}

use strings::core_error;

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(unexpected)?
}

// ---------------------------------------------------------------- コマンド

#[tauri::command]
async fn list_books(st: St<'_>, query: ListQuery) -> Result<ListResult, String> {
    let core = Arc::clone(&st.core);
    blocking(move || core.list_books(&query).map_err(core_error)).await
}

#[tauri::command]
async fn folders(st: St<'_>) -> Result<Vec<FolderDto>, String> {
    let core = Arc::clone(&st.core);
    blocking(move || core.folders().map_err(core_error)).await
}

#[tauri::command]
async fn add_folder_dialog(app: AppHandle, st: St<'_>) -> Result<(), String> {
    pick_folders(&app, &st);
    Ok(())
}

#[tauri::command]
async fn add_folders(
    app: AppHandle,
    st: St<'_>,
    paths: Vec<String>,
) -> Result<Vec<FolderDto>, String> {
    let paths = paths.into_iter().map(PathBuf::from).collect();
    add_paths(&app, Arc::clone(&st), paths).await
}

/// フォルダを外す（確認なし。確認の窓は `confirm_remove_folder`）。パスワードは残す。
#[tauri::command]
async fn remove_folder(app: AppHandle, st: St<'_>, id: i64) -> Result<bool, String> {
    let core = Arc::clone(&st.core);
    let r = blocking(move || core.remove_folder(id, false).map_err(core_error)).await?;
    let _ = app.emit("library-changed", ());
    Ok(r.removed)
}

/// フォルダを外す前に確認の窓を出す（S10a。R-061。右クリック・File メニュー・確認用の指定から）。
#[tauri::command]
async fn confirm_remove_folder(app: AppHandle, st: St<'_>, id: i64) -> Result<(), String> {
    let st2: Arc<Shared> = Arc::clone(&st);
    blocking(move || {
        confirm_remove(&app, &st2, id);
        Ok(())
    })
    .await
}

/// 確認用（`TERAVIEWER_LIBRARY=…,menu_item=<ID>` のときだけ）: メニューの項目を押したときと同じ処理を呼ぶ（S10a。
/// 合成のキー（⌘R）を送らずに、メニューの経路を確かめる）。
#[tauri::command]
async fn debug_menu(app: AppHandle, st: St<'_>, id: String) -> Result<(), String> {
    if st.core.env.library.is_none() {
        return Err(unexpected("TERAVIEWER_LIBRARY is unset"));
    }
    st.measure(&format!("debug_menu id={id}"));
    let app2 = app.clone();
    app.run_on_main_thread(move || on_menu(&app2, &id))
        .map_err(unexpected)
}

/// 1 つのフォルダを読み直す（S10a。R-063 の右クリックの「Refresh Folder」と同じ）。
#[tauri::command]
async fn refresh_folder(app: AppHandle, st: St<'_>, id: i64) -> Result<bool, String> {
    Ok(start_scan_target(&app, &st, ScanTarget::folder(id)))
}

/// サイドバーの項目の右クリックのメニューを出す（S10a。R-061・R-063）。WebKit の既定のメニュー（Reload）の代わり。
/// 位置は窓の左上からの CSS の画素。メニューが開いている間は主スレッドが待つので、裏のスレッドから出す
/// （ロックは持たない。v0.10.2）。押された項目は `on_menu` が受ける。
#[tauri::command]
async fn folder_menu(
    window: WebviewWindow,
    st: St<'_>,
    id: Option<i64>,
    x: Option<f64>,
    y: Option<f64>,
) -> Result<(), String> {
    let strings = st.strings;
    st.measure(&format!(
        "folder_menu id={}",
        id.map_or_else(|| "all".to_string(), |i| i.to_string())
    ));
    blocking(move || {
        let app = window.app_handle().clone();
        let m = menu::folder_context(&app, strings, id).map_err(unexpected)?;
        match (x, y) {
            (Some(x), Some(y)) if x.is_finite() && y.is_finite() => {
                window.popup_menu_at(&m, tauri::LogicalPosition::new(x, y))
            }
            _ => window.popup_menu(&m),
        }
        .map_err(unexpected)
    })
    .await
}

/// 「Connect to Server」（S10）: SMB の共有のフォルダにつなぎ、ライブラリに加えて走査を始める。失敗は英語の文言で返す。
/// パスワードはログ・計測の行に出さない。
#[tauri::command]
async fn smb_connect(
    app: AppHandle,
    st: St<'_>,
    req: remote::ConnectRequest,
) -> Result<FolderDto, String> {
    let core = Arc::clone(&st.core);
    let strings = st.strings;
    st.measure("smb_connect_start");
    let r = blocking(move || core.connect_server(&req).map_err(|f| strings.t(f.key()))).await;
    st.measure(&format!("smb_connect_end ok={}", r.is_ok()));
    let f = r?;
    if let Some(w) = app.get_webview_window(CONNECT) {
        let _ = w.close();
    }
    let _ = app.emit("folders-added", vec![f.clone()]);
    let _ = app.emit("library-changed", ());
    let st2: Arc<Shared> = Arc::clone(&st);
    start_scan(&app, &st2);
    Ok(f)
}

/// 「Connect to Server」の窓を出す（S10。ライブラリのサイドバーのボタン）。
#[tauri::command]
async fn open_connect(app: AppHandle, st: St<'_>) -> Result<(), String> {
    let st2: Arc<Shared> = Arc::clone(&st);
    show_connect(&app, &st2).map_err(unexpected)
}

/// 「Connect to Server」の窓を閉じる（S10。Cancel・Esc）。
#[tauri::command]
async fn close_connect(app: AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window(CONNECT) {
        let _ = w.close();
    }
    Ok(())
}

/// iCloud のダウンロードを待つのをやめる（S10。OS のダウンロードは裏で続くことがある）。
#[tauri::command]
async fn cancel_download(st: St<'_>, row: i64) -> Result<(), String> {
    if let Ok(m) = st.downloads.lock()
        && let Some(c) = m.get(&row)
    {
        c.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    Ok(())
}

#[tauri::command]
async fn rescan(app: AppHandle, st: St<'_>) -> Result<bool, String> {
    Ok(start_scan(&app, &st))
}

#[tauri::command]
async fn cancel_scan(st: St<'_>) -> Result<(), String> {
    st.core.scan.cancel();
    Ok(())
}

#[tauri::command]
async fn scan_running(st: St<'_>) -> Result<bool, String> {
    Ok(st.core.scan.is_running())
}

#[tauri::command]
async fn open_book(app: AppHandle, st: St<'_>, row: i64) -> Result<(), String> {
    open_reader(&app, Arc::clone(&st), row).await
}

/// 画面が変えた状態（変えた項目だけ）。
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct UiPatch {
    view: Option<ViewMode>,
    sort: Option<SortKey>,
    reverse: Option<bool>,
    section: Option<String>,
    sidebar_hidden: Option<bool>,
}

#[tauri::command]
async fn save_ui(st: St<'_>, patch: UiPatch) -> Result<(), String> {
    st.core.state.update(|s| {
        if let Some(v) = patch.view {
            s.view = v;
        }
        if let Some(k) = patch.sort {
            s.sort = k;
        }
        if let Some(r) = patch.reverse {
            s.reverse = r;
        }
        if let Some(sec) = patch.section.filter(|x| state::is_valid_section(x)) {
            s.section = sec;
        }
        if let Some(h) = patch.sidebar_hidden {
            s.sidebar_hidden = h;
        }
    });
    sync_menu(&st);
    Ok(())
}

#[tauri::command]
async fn set_theme(app: AppHandle, st: St<'_>, mode: String) -> Result<(), String> {
    let mode = ThemeMode::parse(&mode).ok_or_else(|| st.strings.t("error.theme"))?;
    apply_theme_change(&app, &st, mode);
    Ok(())
}

#[tauri::command]
async fn open_settings(app: AppHandle, st: St<'_>) -> Result<(), String> {
    show_settings(&app, &st).map_err(unexpected)
}

// ------------------------------------------------------------ 端末間の同期（S11。R-006）

/// 同期の状態（設定の窓）。
#[tauri::command]
async fn sync_status(st: St<'_>) -> Result<sync_svc::SyncStatus, String> {
    Ok(st.core.sync.status())
}

/// 同期を入れる・切る（設定の窓）。切ると本のフォルダの `.teraviewer/` を読み書きしない。
#[tauri::command]
async fn sync_set_enabled(st: St<'_>, on: bool) -> Result<(), String> {
    st.core.state.update(|s| s.sync = on);
    st.core.sync.set_enabled(on);
    st.measure(&format!("sync_enabled on={on}"));
    Ok(())
}

/// 今すぐ全部のフォルダを同期する（設定の窓の「Sync Now」）。
#[tauri::command]
async fn sync_now(st: St<'_>) -> Result<(), String> {
    st.core
        .sync
        .request_all(sync_svc::Reason::Manual, std::time::Duration::ZERO);
    Ok(())
}

/// 窓の準備ができる前に来た「ほかの端末の新しい位置」の知らせを取り出す（読書の窓）。
#[tauri::command]
async fn sync_take_notice(
    window: WebviewWindow,
    st: St<'_>,
) -> Result<sync_svc::PendingNotices, String> {
    Ok(st.core.sync.take_notice(window.label()))
}

// ------------------------------------------------------------ どこでもポップアップ辞書との連携（S12。R-007）

/// 連携を入れる・切る（設定の窓）。切るとソケットを消し、辞書のアプリは今までどおり OCR で読む。
#[tauri::command]
async fn dict_link_set_enabled(st: St<'_>, on: bool) -> Result<(), String> {
    st.core.state.update(|s| s.dict_link = on);
    #[cfg(unix)]
    if let Some(l) = st.dict.get() {
        l.set_enabled(on);
    }
    st.measure(&format!("dict_link_enabled on={on}"));
    Ok(())
}

/// 受け渡しの口を作る（macOS）。ソケットは利用者の一時フォルダの `teraviewer-dict/<pid>.sock`。
#[cfg(target_os = "macos")]
fn start_dict_link(app: &AppHandle, st: &Arc<Shared>) {
    let Some(base) = dict_link::base_dir() else {
        return;
    };
    let on = st.core.state.get().dict_link;
    let log: Option<dict_link::Log> = if st.core.env.measure {
        let st2 = Arc::clone(st);
        Some(Arc::new(move |l: &str| st2.measure(l)))
    } else {
        None
    };
    let resolver = Arc::new(dict_link::mac::MacResolver {
        app: app.clone(),
        measure: st.core.env.measure,
    });
    let link = dict_link::DictLink::new(base.join(dict_link::DIR_NAME), resolver, on, log);
    st.measure(&format!(
        "dict_link on={on} socket={}",
        link.socket_path()
            .map(|p| p.display().to_string())
            .unwrap_or_default()
    ));
    let _ = st.dict.set(link);
}

/// 同期の知らせを画面へ送る（ロックを持たずに呼ばれる）。最後に同期した時刻は状態に覚える。
fn sync_emitter(app: &AppHandle, state: crate::state::StateStore) -> sync_svc::Emit {
    let app = app.clone();
    Arc::new(move |ev: sync_svc::SyncEvent| match ev {
        sync_svc::SyncEvent::Position { label, notice } => {
            let _ = app.emit_to(label.as_str(), "sync-position", &notice);
        }
        sync_svc::SyncEvent::Highlights { label } => {
            let _ = app.emit_to(label.as_str(), "sync-highlights", ());
        }
        sync_svc::SyncEvent::LibraryChanged => {
            let _ = app.emit("library-changed", ());
        }
        sync_svc::SyncEvent::Status(s) => {
            if s.last.is_some() {
                state.update(|u| u.sync_last = s.last);
            }
            let _ = app.emit("sync-status", &s);
        }
    })
}

/// 並べ方を計算する（読書の窓。窓の大きさは CSS の画素）。
#[tauri::command]
async fn reader_layout(
    st: St<'_>,
    sid: u64,
    width: f64,
    height: f64,
    page_bytes: usize,
    align: Option<usize>,
) -> Result<LayoutDto, String> {
    let core = Arc::clone(&st.core);
    blocking(move || {
        core.reader_layout(sid, width, height, page_bytes, align)
            .map_err(core_error)
    })
    .await
}

/// 分かっている寸法（全ページ分）と、読み終えたか。
#[tauri::command]
async fn reader_dims(st: St<'_>, sid: u64) -> Result<(Vec<tv_core::view::PageDims>, bool), String> {
    let s = st
        .core
        .reader
        .session(sid)
        .ok_or_else(|| st.strings.t("error.reader"))?;
    Ok((s.dims(), s.probed()))
}

/// 読書位置を書く。
#[tauri::command]
async fn reader_save_position(st: St<'_>, sid: u64, page: usize, y: f64) -> Result<(), String> {
    let core = Arc::clone(&st.core);
    blocking(move || core.save_position(sid, page, y).map_err(core_error)).await
}

/// 表示設定を変えて書く。
#[tauri::command]
async fn reader_save_settings(
    window: WebviewWindow,
    st: St<'_>,
    sid: u64,
    patch: SettingsPatch,
) -> Result<EffectiveSettings, String> {
    let core = Arc::clone(&st.core);
    let eff = blocking(move || core.save_settings(sid, &patch).map_err(core_error)).await?;
    sync_reader_menu(&st, window.label());
    Ok(eff)
}

/// サムネイルの表示を変えた（メニューのチェック）。PDF はサイドバーの中身（`side`: thumbs・toc・search）も。
#[tauri::command]
async fn reader_thumbs(
    window: WebviewWindow,
    st: St<'_>,
    shown: bool,
    side: Option<String>,
) -> Result<(), String> {
    if let Ok(mut m) = st.thumbs.lock() {
        m.insert(window.label().to_string(), shown);
    }
    if let Ok(mut m) = st.sides.lock() {
        let v = if shown {
            side.unwrap_or_default()
        } else {
            String::new()
        };
        m.insert(window.label().to_string(), v);
    }
    sync_reader_menu(&st, window.label());
    Ok(())
}

// ---------------------------------------------------------------- PDF（S8）

/// しおり（目次。R-036）。
#[tauri::command]
async fn pdf_outline(st: St<'_>, sid: u64) -> Result<Vec<pdf::OutlineDto>, String> {
    let core = Arc::clone(&st.core);
    blocking(move || {
        core.pdf_book(sid)
            .and_then(|b| b.outline())
            .map_err(core_error)
    })
    .await
}

/// ページのリンクと注釈（R-037・R-038）。
#[tauri::command]
async fn pdf_page_info(st: St<'_>, sid: u64, page: usize) -> Result<pdf::PageInfoDto, String> {
    let core = Arc::clone(&st.core);
    blocking(move || {
        core.pdf_book(sid)
            .and_then(|b| b.page_info(page))
            .map_err(core_error)
    })
    .await
}

/// ページの文字と文字ごとの矩形（R-041）。
#[tauri::command]
async fn pdf_page_text(st: St<'_>, sid: u64, page: usize) -> Result<pdf::PageTextDto, String> {
    let core = Arc::clone(&st.core);
    blocking(move || {
        core.pdf_book(sid)
            .and_then(|b| b.page_text(page))
            .map_err(core_error)
    })
    .await
}

/// 分かっているページラベルと、読み終えたか（R-039）。
#[tauri::command]
async fn pdf_labels(st: St<'_>, sid: u64) -> Result<(Vec<Option<String>>, bool), String> {
    let b = st.core.pdf_book(sid).map_err(core_error)?;
    Ok(b.labels())
}

/// 探す（R-040）。最初の検索で索引を裏で作り始め、進み具合を `pdf-index` で知らせる。
#[tauri::command]
async fn pdf_search(
    window: WebviewWindow,
    st: St<'_>,
    sid: u64,
    query: String,
    max: usize,
) -> Result<pdf::SearchDto, String> {
    let book = st.core.pdf_book(sid).map_err(core_error)?;
    let st2 = Arc::clone(&st);
    let w = window.clone();
    let t0 = Instant::now();
    let progress: pdf::Progress = Arc::new(move |done, total| {
        let _ = w.emit_to(w.label(), "pdf-index", (sid, done, total));
        if done == total {
            st2.measure(&format!(
                "pdf_index_done sid={sid} pages={total} index_ms={:.1}",
                t0.elapsed().as_secs_f64() * 1000.0
            ));
        }
    });
    book.start_index(progress);
    let r = blocking(move || Ok(book.search(&query, max))).await?;
    st.measure(&format!(
        "pdf_search sid={sid} hits={} indexed={}/{} search_ms={:.2}",
        r.hits.len(),
        r.indexed,
        r.total,
        r.search_ms
    ));
    Ok(r)
}

/// 選択範囲からハイライトの範囲を作る（S9 の下準備）。
#[tauri::command]
async fn pdf_anchor(
    st: St<'_>,
    sid: u64,
    page: usize,
    start: usize,
    end: usize,
) -> Result<Option<pdf::AnchorDto>, String> {
    let core = Arc::clone(&st.core);
    blocking(move || {
        core.pdf_book(sid)
            .and_then(|b| b.anchor(page, start, end))
            .map_err(core_error)
    })
    .await
}

// ---------------------------------------------------------------- ハイライトとメモ（S9。R-028・R-042）

/// 窓の本のハイライト（`kind` は `epub`・`pdf`）。
#[tauri::command]
async fn hl_list(st: St<'_>, kind: String, sid: u64) -> Result<Vec<Highlight>, String> {
    let core = Arc::clone(&st.core);
    blocking(move || core.highlights(&kind, sid).map_err(core_error)).await
}

/// ハイライトを足す。
#[tauri::command]
async fn hl_add(
    st: St<'_>,
    kind: String,
    sid: u64,
    anchor: HighlightAnchor,
    color: String,
    note: Option<String>,
    text: Option<String>,
) -> Result<Highlight, String> {
    let core = Arc::clone(&st.core);
    blocking(move || {
        core.add_highlight(&kind, sid, anchor, &color, note.as_deref(), text.as_deref())
            .map_err(core_error)
    })
    .await
}

/// ハイライトの色・メモを変える（`note` の空文字はメモを消す）。
#[tauri::command]
async fn hl_update(
    st: St<'_>,
    kind: String,
    sid: u64,
    id: String,
    color: Option<String>,
    note: Option<String>,
) -> Result<Highlight, String> {
    let core = Arc::clone(&st.core);
    blocking(move || {
        core.update_highlight(&kind, sid, &id, color.as_deref(), note.as_deref())
            .map_err(core_error)
    })
    .await
}

/// ハイライトを消す（削除の印）。
#[tauri::command]
async fn hl_delete(st: St<'_>, kind: String, sid: u64, id: String) -> Result<Highlight, String> {
    let core = Arc::clone(&st.core);
    blocking(move || core.delete_highlight(&kind, sid, &id).map_err(core_error)).await
}

/// 注釈を描くかを変える（R-037）。
#[tauri::command]
async fn pdf_annotations(
    window: WebviewWindow,
    st: St<'_>,
    sid: u64,
    shown: bool,
) -> Result<(), String> {
    st.core
        .pdf_book(sid)
        .map_err(core_error)?
        .source
        .set_annotations(shown);
    sync_reader_menu(&st, window.label());
    Ok(())
}

/// パスワードを入れて PDF を開き直す（パスワードは保存しない）。
#[tauri::command]
async fn pdf_unlock(
    window: WebviewWindow,
    st: St<'_>,
    password: String,
) -> Result<ReaderBoot, String> {
    let row = window
        .label()
        .strip_prefix("reader-")
        .and_then(|r| r.parse::<i64>().ok())
        .ok_or_else(|| st.strings.t("error.readerWindow"))?;
    let core = Arc::clone(&st.core);
    let boot = blocking(move || core.unlock_pdf(row, &password).map_err(core_error)).await?;
    if let Some(sid) = boot.sid {
        start_reader_background(&st, &window, sid);
        sync_reader_menu(&st, window.label());
    }
    Ok(boot)
}

/// EPUB の読書位置を書く（S7）。本全体の進み具合を返す。
#[tauri::command]
async fn epub_save_position(
    st: St<'_>,
    sid: u64,
    cfi: String,
    chapter: usize,
    chapter_progress: f64,
) -> Result<f64, String> {
    let core = Arc::clone(&st.core);
    blocking(move || {
        core.save_epub_position(sid, &cfi, chapter, chapter_progress)
            .map_err(core_error)
    })
    .await
}

/// EPUB の本ごとの表示設定を変えて書く（S7）。
#[tauri::command]
async fn epub_save_settings(
    window: WebviewWindow,
    st: St<'_>,
    sid: u64,
    patch: epub::EpubSettingsPatch,
) -> Result<epub::EpubSettings, String> {
    let core = Arc::clone(&st.core);
    let eff = blocking(move || core.save_epub_settings(sid, &patch).map_err(core_error)).await?;
    sync_reader_menu(&st, window.label());
    Ok(eff)
}

/// EPUB の本文を探す（S7。R-026）。
#[tauri::command]
async fn epub_search(
    st: St<'_>,
    sid: u64,
    query: String,
    max: usize,
) -> Result<epub::SearchResult, String> {
    let core = Arc::clone(&st.core);
    let st2 = Arc::clone(&st);
    let r = blocking(move || core.search_epub(sid, &query, max).map_err(core_error)).await?;
    st2.measure(&format!(
        "epub_search sid={sid} hits={} truncated={} index_ms={} search_ms={:.2}",
        r.hits.len(),
        r.truncated,
        r.index_ms.map_or("-".into(), |v| format!("{v:.1}")),
        r.search_ms
    ));
    Ok(r)
}

/// EPUB の本文の表示の好みを変える（全部の本に共通。S7）。変えた後の好みを全部の窓に知らせる。
#[tauri::command]
async fn reader_prefs(
    app: AppHandle,
    st: St<'_>,
    prefs: state::ReaderPrefs,
) -> Result<state::ReaderPrefs, String> {
    let p = prefs.sanitized();
    st.core.state.update(|s| s.reader = p.clone());
    let _ = app.emit("reader-prefs", &p);
    sync_menu(&st);
    Ok(p)
}

/// 言語ごとの既定の文字の設定を書く（S8a。R-054。`lang` は `ja`・`en`、`prefs` が `None` なら消す）。
/// 変えた後の両方の既定を全部の窓に知らせる（`reader-lang-defaults`）。
#[tauri::command]
async fn reader_lang_default(
    app: AppHandle,
    st: St<'_>,
    lang: String,
    prefs: Option<state::TextPrefs>,
) -> Result<LangDefaults, String> {
    if let Some(p) = &prefs {
        p.validate().map_err(core_error)?;
    }
    let prefs = prefs.filter(|p| !p.is_empty());
    match lang.as_str() {
        "ja" => st.core.state.update(|s| s.reader_ja = prefs),
        "en" => st.core.state.update(|s| s.reader_en = prefs),
        _ => return Err(unexpected(lang)),
    }
    let s = st.core.state.get();
    let out = LangDefaults {
        ja: s.reader_ja,
        en: s.reader_en,
    };
    let _ = app.emit("reader-lang-defaults", &out);
    Ok(out)
}

/// 言語ごとの既定の文字の設定（S8a）。
#[derive(Debug, Clone, Serialize)]
struct LangDefaults {
    ja: Option<state::TextPrefs>,
    en: Option<state::TextPrefs>,
}

/// OS のフォントのファミリー（S8a。R-048。画面に渡す形）。
#[derive(Debug, Clone, Serialize)]
struct FontDto {
    /// ファミリー名。
    name: String,
    /// 日本語の文字を持つか（分からなければ `None`）。
    ja: Option<bool>,
}

/// OS のフォントの一覧（最初の 1 回だけ Core Text に聞いて、アプリが終わるまで覚える）。
static SYSTEM_FONTS: OnceLock<Vec<FontDto>> = OnceLock::new();

/// OS に入っているフォントのファミリーの一覧（S8a。R-048。裏のスレッドで作る）。
#[tauri::command]
async fn system_fonts(st: St<'_>) -> Result<Vec<FontDto>, String> {
    let st2 = Arc::clone(&st);
    blocking(move || {
        let t = Instant::now();
        let first = SYSTEM_FONTS.get().is_none();
        let v = SYSTEM_FONTS.get_or_init(|| {
            tv_mac::font_families()
                .into_iter()
                // CSS の文字列に入れられない名前（引用符等を含む）は出さない
                .filter(|f| tv_core::record::is_valid_font(&format!("f:{}", f.name)))
                .map(|f| FontDto {
                    name: f.name,
                    ja: f.japanese,
                })
                .collect()
        });
        if first {
            st2.measure(&format!(
                "system_fonts families={} ms={:.1}",
                v.len(),
                t.elapsed().as_secs_f64() * 1000.0
            ));
        }
        Ok(v.clone())
    })
    .await
}

/// 外部のリンクを既定のブラウザー等で開く（S7。R-021。`http:`・`https:`・`mailto:` だけ）。
#[tauri::command]
async fn open_external(url: String) -> Result<(), String> {
    if !epub::is_safe_external(&url) {
        return Err(Strings::english().t("error.link"));
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("/usr/bin/open")
            .arg(url.trim())
            .spawn()
            .map(|_| ())
            .map_err(unexpected)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err(Strings::english().t("error.external"))
    }
}

/// 確認用: この窓の WebView を撮る（`TERAVIEWER_SNAPSHOT` のときだけ）。
#[tauri::command]
async fn debug_snapshot(window: WebviewWindow, st: St<'_>) -> Result<String, String> {
    let out = st
        .core
        .env
        .snapshot
        .clone()
        .ok_or("TERAVIEWER_SNAPSHOT is unset")?;
    let (tx, rx) = std::sync::mpsc::channel();
    snapshot::take(&window, out.clone(), move |r| {
        let _ = tx.send(r);
    })?;
    blocking(move || {
        rx.recv_timeout(std::time::Duration::from_secs(20))
            .map_err(unexpected)?
            .map(|()| out.display().to_string())
    })
    .await
}

/// 画面からの計測の行（`TERAVIEWER_MEASURE` のときだけ出す）。`{malloc}` は malloc の統計（MB）に置き換える。
#[tauri::command]
async fn report(st: St<'_>, line: String) -> Result<(), String> {
    if line.contains("{malloc}") {
        let (used, alloc) = tv_mac::malloc_stats();
        let m = format!(
            "malloc_used_mb={:.1} malloc_alloc_mb={:.1}",
            used as f64 / 1048576.0,
            alloc as f64 / 1048576.0
        );
        st.measure(&line.replace("{malloc}", &m));
    } else {
        st.measure(&line);
    }
    Ok(())
}

// ---------------------------------------------------------------- 処理

fn sync_menu(st: &Shared) {
    let s = st.core.state.get();
    // ロックを持ったままメニューを触らない（メニューの更新は主スレッドの完了を待つので、
    // 主スレッドが同じロックを待つとデッドロックする。v0.10.2）。
    let checks = st.menu.lock().ok().and_then(|g| g.as_ref().cloned());
    if let Some(m) = checks {
        m.sync(&s);
    }
    let focused = st.focused.lock().ok().and_then(|g| g.clone());
    if let Some(label) = focused {
        sync_reader_menu(st, &label);
    }
}

/// 読書の窓のメニューのチェックを、窓 `label` の状態に合わせる。
fn sync_reader_menu(st: &Shared, label: &str) {
    let Some(row) = label
        .strip_prefix("reader-")
        .and_then(|r| r.parse::<i64>().ok())
    else {
        return;
    };
    let thumbs = st
        .thumbs
        .lock()
        .ok()
        .and_then(|m| m.get(label).copied())
        .unwrap_or(false);
    let side = st
        .sides
        .lock()
        .ok()
        .and_then(|m| m.get(label).cloned())
        .unwrap_or_default();
    if let Some(es) = st.core.epub.session_by_row(row) {
        let e = es.effective();
        let ms = EpubMenuState {
            layout: e.layout,
            rtl: e.direction == tv_core::record::ReadingDirection::Rtl,
            writing: e.writing_override,
            prefs: st.core.state.get().reader,
            toc: thumbs,
        };
        let theme = st.core.state.get().theme;
        // ロックを外してからメニューを触る（sync_menu の注を参照）。
        let checks = st
            .menus
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|m| m.epub_checks.clone()));
        if let Some(c) = checks {
            c.sync(&ms, theme);
        }
        return;
    }
    let sess = st.core.reader.session_by_row(row);
    let ms = match &sess {
        Some(s) => {
            let e = s.effective();
            let pdf = st.core.pdf.get(s.id);
            ReaderMenuState {
                layout: e.layout,
                rtl: e.direction == tv_core::record::ReadingDirection::Rtl,
                cover_single: e.cover_single,
                crop: e.crop,
                thumbs: thumbs && (pdf.is_none() || side == "thumbs"),
                enabled: true,
                pdf: pdf.is_some(),
                toc: side == "toc",
                annots: pdf.as_ref().is_none_or(|b| b.source.annotations()),
            }
        }
        None => ReaderMenuState {
            layout: None,
            rtl: true,
            cover_single: true,
            crop: false,
            thumbs: false,
            enabled: false,
            pdf: false,
            toc: false,
            annots: true,
        },
    };
    let theme = st.core.state.get().theme;
    let checks = st
        .menus
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|m| m.reader_checks.clone()));
    if let Some(c) = checks {
        c.sync(&ms, theme);
    }
}

/// 前面の窓に合わせてメニューを切り替える（読書の窓は「表示」「移動」が違う）。
fn on_focus(app: &AppHandle, st: &Shared, label: &str) {
    if let Ok(mut f) = st.focused.lock() {
        *f = Some(label.to_string());
    }
    let reader = label.starts_with("reader-");
    let is_epub = label
        .strip_prefix("reader-")
        .and_then(|r| r.parse::<i64>().ok())
        .is_some_and(|row| st.core.epub.session_by_row(row).is_some());
    let kind = match (reader, is_epub) {
        (true, true) => MenuKind::Epub,
        (true, false) => MenuKind::Reader,
        _ => MenuKind::Library,
    };
    if let Ok(mut g) = st.menus.lock()
        && let Some(m) = g.as_mut()
        && m.active != kind
    {
        let set = match kind {
            MenuKind::Library => &m.library,
            MenuKind::Reader => &m.reader,
            MenuKind::Epub => &m.epub,
        };
        if set.activate(app).is_ok() {
            m.active = kind;
        }
    }
    if reader {
        sync_reader_menu(st, label);
    }
}

fn tauri_theme(mode: ThemeMode) -> Option<Theme> {
    match mode {
        ThemeMode::System => None,
        ThemeMode::Light => Some(Theme::Light),
        ThemeMode::Dark => Some(Theme::Dark),
    }
}

fn apply_theme_change(app: &AppHandle, st: &Shared, mode: ThemeMode) {
    st.core.state.update(|s| s.theme = mode);
    app.set_theme(tauri_theme(mode));
    sync_menu(st);
    let _ = app.emit("theme", mode.as_str());
}

fn emit_scan(app: &AppHandle, st: &Arc<Shared>) -> scan::Emit {
    let app = app.clone();
    let st = Arc::clone(st);
    // 走査の途中も 1 秒に 1 回まで一覧を読み直させる（走査は 200 冊ごとに確定する。大きなフォルダの初回の
    // 走査で、終わるまで「ライブラリは空です」のままにしない）
    let last_refresh = Mutex::new(Instant::now());
    Arc::new(move |ev: ScanEvent| {
        if matches!(ev, ScanEvent::Progress { .. })
            && let Ok(mut t) = last_refresh.lock()
            && t.elapsed() >= std::time::Duration::from_secs(1)
        {
            *t = Instant::now();
            let _ = app.emit("library-changed", ());
        }
        if let ScanEvent::Started {
            folders, folder_id, ..
        } = &ev
        {
            st.measure(&format!("scan_started folders={folders} folder={folder_id:?}"));
        }
        if let ScanEvent::Done {
            found,
            ms,
            cancelled,
            removed,
            unavailable,
            unreachable,
            folder_id,
            ..
        } = &ev
        {
            st.measure(&format!(
                "scan_done found={found} scan_ms={ms} cancelled={cancelled} removed={removed} unavailable={unavailable} unreachable={unreachable} folder={folder_id:?}"
            ));
        }
        // 走査が済んだら、そのフォルダ（全部の走査なら全部）を同期する（S11）
        if let ScanEvent::Done {
            cancelled: false,
            folder_id,
            ..
        } = &ev
        {
            st.core.sync.after_scan(*folder_id);
        }
        let done = matches!(ev, ScanEvent::Done { .. } | ScanEvent::Failed { .. });
        let _ = app.emit("scan", &ev);
        if done {
            let _ = app.emit("library-changed", ());
        }
    })
}

fn start_scan(app: &AppHandle, st: &Arc<Shared>) -> bool {
    st.core.scan.start(emit_scan(app, st))
}

/// 範囲を決めて走査を始める（S10a）。
fn start_scan_target(app: &AppHandle, st: &Arc<Shared>, target: ScanTarget) -> bool {
    st.measure(&format!("scan_request target={target:?}"));
    st.core.scan.start_target(target, emit_scan(app, st))
}

/// 選んでいるサイドバーの項目に合う走査の範囲（S10a。R-064: ⌘R はフォルダを選んでいればそれだけ、ほかは全部）。
fn selected_target(st: &Shared) -> ScanTarget {
    selected_folder(st).map_or(ScanTarget::All, ScanTarget::folder)
}

/// 選んでいるフォルダの番号（「All」「Recently Opened」なら無し）。
fn selected_folder(st: &Shared) -> Option<i64> {
    state::section_folder(&st.core.state.get().section)
}

/// フォルダを外す前の確認の窓（S10a。R-061）。OS の警告の窓（NSAlert）をライブラリの窓のシートとして出し、
/// 押されたボタンで外す。SMB の名前つきのフォルダには「Remove and Delete Password」も出す。主スレッドで待たない。
fn confirm_remove(app: &AppHandle, st: &Arc<Shared>, id: i64) {
    let info = match st.core.removal_info(id) {
        Ok(Some(i)) => i,
        Ok(None) => return,
        Err(e) => {
            let _ = app.emit("error", core_error(e));
            return;
        }
    };
    let s = st.strings;
    let mut msg = s.t(if info.remote {
        "remove.messageServer"
    } else {
        "remove.message"
    });
    if let Some(a) = &info.account {
        msg.push_str("\n\n");
        msg.push_str(&s.t("remove.messagePassword").replace("{account}", a));
    }
    let remove = s.t("remove.remove");
    let forget = s.t("remove.removeAndForget");
    let cancel = s.t("remove.cancel");
    let buttons = if info.account.is_some() {
        MessageDialogButtons::YesNoCancelCustom(remove.clone(), forget.clone(), cancel)
    } else {
        MessageDialogButtons::OkCancelCustom(remove.clone(), cancel)
    };
    let mut d = app
        .dialog()
        .message(msg)
        .title(s.t("remove.title").replace("{name}", &info.name))
        .buttons(buttons);
    if let Some(w) = app.get_webview_window(LIBRARY) {
        d = d.parent(&w);
    }
    st.measure(&format!(
        "remove_confirm_shown id={id} remote={} password_choice={}",
        info.remote,
        info.account.is_some()
    ));
    let app2 = app.clone();
    let st2 = Arc::clone(st);
    d.show_with_result(move |r| {
        let forget_pw = match r {
            MessageDialogResult::Custom(ref b) if *b == remove => false,
            MessageDialogResult::Custom(ref b) if *b == forget => true,
            MessageDialogResult::Ok | MessageDialogResult::Yes => false,
            _ => {
                st2.measure(&format!("remove_confirm id={id} answer=cancel"));
                return;
            }
        };
        match st2.core.remove_folder(id, forget_pw) {
            Ok(out) => {
                st2.measure(&format!(
                    "remove_confirm id={id} answer=remove forget={forget_pw} removed={} password_deleted={}",
                    out.removed, out.password_deleted
                ));
                if out.password_failed {
                    let _ = app2.emit("error", st2.strings.t("remove.error.keychain"));
                }
            }
            Err(e) => {
                let _ = app2.emit("error", core_error(e));
            }
        }
        let _ = app2.emit("library-changed", ());
    });
}

async fn add_paths(
    app: &AppHandle,
    st: Arc<Shared>,
    paths: Vec<PathBuf>,
) -> Result<Vec<FolderDto>, String> {
    let core = Arc::clone(&st.core);
    let added = blocking(move || {
        let mut out = Vec::new();
        let mut errs = Vec::new();
        for p in paths {
            if !p.is_dir() {
                continue; // フォルダだけを加える（本のファイル単体は、そのフォルダを加えてもらう）
            }
            match core.add_folder(&p) {
                Ok(f) => out.push(f),
                Err(e) => errs.push(core_error(e)),
            }
        }
        if out.is_empty() && !errs.is_empty() {
            return Err(errs.join("\n"));
        }
        Ok(out)
    })
    .await?;
    if !added.is_empty() {
        let _ = app.emit("folders-added", &added);
        let _ = app.emit("library-changed", ());
        start_scan(app, &st);
    }
    Ok(added)
}

fn pick_folders(app: &AppHandle, st: &Arc<Shared>) {
    let app2 = app.clone();
    let st2 = Arc::clone(st);
    let mut d = app
        .dialog()
        .file()
        .set_title(st.strings.t("dialog.addFolder"));
    if let Some(w) = app.get_webview_window(LIBRARY) {
        d = d.set_parent(&w);
    }
    d.pick_folders(move |picked| {
        let Some(picked) = picked else { return };
        let paths: Vec<PathBuf> = picked
            .into_iter()
            .filter_map(|p| p.into_path().ok())
            .collect();
        tauri::async_runtime::spawn(async move {
            if let Err(e) = add_paths(&app2, st2, paths).await {
                let _ = app2.emit("error", e);
            }
        });
    });
}

/// 初期化スクリプト（`window.__TV__ = {...}`）。
fn boot_script(st: &Shared, kind: &str, extra: serde_json::Value) -> String {
    #[derive(Serialize)]
    struct Boot<'a> {
        kind: &'a str,
        version: &'a str,
        strings: serde_json::Value,
        state: UiState,
        env: &'a EnvOverrides,
        data_dir: String,
        snapshot_enabled: bool,
        extra: serde_json::Value,
    }
    let b = Boot {
        kind,
        version: VERSION,
        strings: serde_json::from_str(&st.strings.to_json()).unwrap_or_default(),
        state: st.core.env.apply(&st.core.state.get()),
        env: &st.core.env,
        data_dir: st.core.data_dir.display().to_string(),
        snapshot_enabled: st.core.env.snapshot.is_some(),
        extra,
    };
    let json = serde_json::to_string(&b).unwrap_or_else(|_| "{}".into());
    format!("window.__TV__ = {json};")
}

fn screens(app: &AppHandle) -> Vec<Screen> {
    app.available_monitors()
        .unwrap_or_default()
        .iter()
        .map(|m| {
            let f = m.scale_factor();
            let p = m.position().to_logical::<f64>(f);
            let s = m.size().to_logical::<f64>(f);
            Screen {
                x: p.x,
                y: p.y,
                w: s.width,
                h: s.height,
            }
        })
        .collect()
}

fn open_library_window(app: &AppHandle, st: &Arc<Shared>) -> tauri::Result<WebviewWindow> {
    if let Some(w) = app.get_webview_window(LIBRARY) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return Ok(w);
    }
    let env = &st.core.env;
    let saved = st.core.state.get();
    let (mut pos, (mut w, mut h)) = match saved.window {
        Some(g) => state::fit_geometry(g, &screens(app)),
        None => (None, (state::DEFAULT_W, state::DEFAULT_H)),
    };
    if let (Some(ew), Some(eh)) = (env.win_w, env.win_h) {
        (w, h) = (ew.max(state::MIN_W), eh.max(state::MIN_H));
    }
    if let (Some(x), Some(y)) = (env.win_x, env.win_y) {
        pos = Some((x, y));
    }
    let theme = env.theme.unwrap_or(saved.theme);
    let mut b = WebviewWindowBuilder::new(app, LIBRARY, WebviewUrl::App("index.html".into()))
        .title(st.strings.t("app.name"))
        .inner_size(w, h)
        .min_inner_size(state::MIN_W, state::MIN_H)
        .theme(tauri_theme(theme))
        .focused(!env.background)
        .initialization_script(boot_script(st, "library", serde_json::Value::Null));
    #[cfg(target_os = "macos")]
    {
        // ブックと同じく、サイドバーとツールバーが窓の上端まで届き、信号機のボタンがその上に乗る
        b = b
            .title_bar_style(tauri::TitleBarStyle::Overlay)
            .hidden_title(true)
            .traffic_light_position(LogicalPosition::new(18.0, 24.0));
    }
    b = match pos {
        Some((x, y)) => b.position(x, y),
        None => b.center(),
    };
    let win = b.build()?;
    st.measure("window_built");
    let st2 = Arc::clone(st);
    let w2 = win.clone();
    win.on_window_event(move |ev| match ev {
        tauri::WindowEvent::Moved(_) | tauri::WindowEvent::Resized(_) => {
            remember_geometry(&w2, &st2);
        }
        tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) => {
            let app = w2.app_handle().clone();
            let st3 = Arc::clone(&st2);
            let paths = paths.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(e) = add_paths(&app, st3, paths).await {
                    let _ = app.emit("error", e);
                }
            });
        }
        tauri::WindowEvent::CloseRequested { .. } => {
            let _ = st2.core.state.flush();
        }
        tauri::WindowEvent::Focused(true) => {
            on_focus(w2.app_handle(), &st2, w2.label());
        }
        _ => {}
    });
    Ok(win)
}

fn remember_geometry(w: &WebviewWindow, st: &Shared) {
    // 最小化・全画面のときの大きさは覚えない
    if w.is_minimized().unwrap_or(false) || w.is_fullscreen().unwrap_or(false) {
        return;
    }
    let (Ok(f), Ok(p), Ok(s)) = (w.scale_factor(), w.outer_position(), w.inner_size()) else {
        return;
    };
    let p = p.to_logical::<f64>(f);
    let s = s.to_logical::<f64>(f);
    let g = WindowGeom {
        x: p.x,
        y: p.y,
        w: s.width,
        h: s.height,
    };
    st.core.state.update(|st| st.window = Some(g));
}

async fn open_reader(app: &AppHandle, st: Arc<Shared>, row: i64) -> Result<(), String> {
    let label = format!("reader-{row}");
    if let Some(w) = app.get_webview_window(&label) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return Ok(());
    }
    st.measure(&format!("reader_open_start row={row}"));
    // iCloud Drive の手元に無い本（S10）: 先にダウンロードし、済んだら開く（中身を読むと OS が黙って待たせるため）
    let core = Arc::clone(&st.core);
    if let Some((path, title, folder)) =
        blocking(move || core.offline_book(row).map_err(core_error)).await?
    {
        start_download(app, &st, row, path, title, folder);
        return Ok(());
    }
    let core = Arc::clone(&st.core);
    let boot: ReaderBoot = blocking(move || core.open_reader(row).map_err(core_error)).await?;
    st.measure(&format!(
        "reader_session row={row} pages={} sid={:?} epub={:?} pdf={}",
        boot.page_count,
        boot.sid,
        boot.epub.as_ref().map(|e| e.sid),
        boot.pdf
            .as_ref()
            .map_or("-", |p| if p.locked { "locked" } else { "1" })
    ));
    let _ = app.emit("library-changed", ());
    let extra = serde_json::to_value(&boot).map_err(unexpected)?;
    let env = &st.core.env;
    let (w, h) = match (env.win_w, env.win_h) {
        (Some(w), Some(h)) => (w.max(400.0), h.max(300.0)),
        _ => (900.0, 1000.0),
    };
    let mut b = WebviewWindowBuilder::new(app, &label, WebviewUrl::App("reader.html".into()))
        .title(&boot.info.title)
        .inner_size(w, h)
        .min_inner_size(400.0, 300.0)
        .focused(!env.background)
        .initialization_script(boot_script(&st, "reader", extra));
    if let (Some(x), Some(y)) = (env.win_x, env.win_y) {
        b = b.position(x + 40.0, y + 40.0);
    }
    #[cfg(target_os = "macos")]
    {
        b = b
            .title_bar_style(tauri::TitleBarStyle::Overlay)
            .hidden_title(true)
            .traffic_light_position(LogicalPosition::new(14.0, 20.0));
    }
    let win = b.build().map_err(unexpected)?;
    st.measure(&format!("reader_opened row={row}"));
    let sid = boot.sid;
    let epub_sid = boot.epub.as_ref().map(|e| e.sid);
    let st2 = Arc::clone(&st);
    let w2 = win.clone();
    win.on_window_event(move |ev| match ev {
        tauri::WindowEvent::Destroyed => {
            // 画像・PDF の窓の本は行で閉じる（PDF はパスワードを入れた後に作り直すことがある）
            st2.core.close_reader_row(row);
            if let Some(sid) = epub_sid {
                st2.core.epub.close_session(sid);
            }
            if let Ok(mut m) = st2.thumbs.lock() {
                m.remove(w2.label());
            }
            if let Ok(mut m) = st2.sides.lock() {
                m.remove(w2.label());
            }
        }
        tauri::WindowEvent::Focused(true) => {
            on_focus(w2.app_handle(), &st2, w2.label());
        }
        tauri::WindowEvent::Resized(_) => {
            let fs = w2.is_fullscreen().unwrap_or(false);
            let _ = w2.emit_to(w2.label(), "fullscreen", fs);
        }
        _ => {}
    });
    if let Some(sid) = sid {
        start_reader_background(&st, &win, sid);
        start_autoflip(&st, &win);
    }
    if epub_sid.is_some() {
        start_autoflip(&st, &win);
    }
    if !env.background {
        on_focus(app, &st, &label);
    }
    Ok(())
}

/// 読書の窓の本（画像・PDF）の裏の処理: 全ページの寸法を読み、終わったら画面に知らせる（見開きの組み合わせを
/// 決め直す）。PDF はページラベルも少しずつ読み、終わったら `pdf-labels` で知らせる（S8）。
fn start_reader_background(st: &Arc<Shared>, win: &WebviewWindow, sid: u64) {
    let st3 = Arc::clone(st);
    let w3 = win.clone();
    let _ = std::thread::Builder::new()
        .name("tv-probe".into())
        .spawn(move || {
            let t = Instant::now();
            if let Some(s) = st3.core.reader.session(sid) {
                s.probe_all();
                if s.probed() {
                    st3.measure(&format!(
                        "reader_probed sid={sid} pages={} probe_ms={:.1}",
                        s.page_count(),
                        t.elapsed().as_secs_f64() * 1000.0
                    ));
                    let _ = w3.emit_to(w3.label(), "reader-dims", sid);
                }
            }
            // ページラベル: 最初のページを出す邪魔をしないよう、少し待ってから
            if let Some(b) = st3.core.pdf.get(sid) {
                std::thread::sleep(std::time::Duration::from_millis(400));
                let t = Instant::now();
                let r = b.load_labels();
                st3.measure(&format!(
                    "pdf_labels sid={sid} ok={} labels_ms={:.1}",
                    r.is_ok(),
                    t.elapsed().as_secs_f64() * 1000.0
                ));
                if r.is_ok() {
                    let _ = w3.emit_to(w3.label(), "pdf-labels", sid);
                }
            }
        });
}

/// 確認・計測用: アプリ内のタイマーで読書の窓に「次のページ」を送る（`TERAVIEWER_AUTOFLIP=<回数>`。
/// 合成のキー・マウスの操作は送らない）。
fn start_autoflip(st: &Arc<Shared>, win: &WebviewWindow) {
    let env = &st.core.env;
    if env.autoflip == 0 {
        return;
    }
    let (n, delay, interval) = (
        env.autoflip,
        env.autoflip_delay_ms,
        env.autoflip_interval_ms,
    );
    let w = win.clone();
    let st2 = Arc::clone(st);
    let _ = std::thread::Builder::new()
        .name("tv-autoflip".into())
        .spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(u64::from(delay)));
            st2.measure(&format!("autoflip_start n={n} interval_ms={interval}"));
            for i in 0..n {
                let _ = w.emit_to(w.label(), "autoflip", i);
                if interval > 0 {
                    std::thread::sleep(std::time::Duration::from_millis(u64::from(interval)));
                }
            }
            let _ = w.emit_to(w.label(), "autoflip-end", n);
        });
}

/// iCloud Drive の本のダウンロードを裏のスレッドで始め、進み具合をライブラリの窓へ `cloud-download` で送る（S10）。
/// 済んだらそのフォルダを走査し直して（書籍 ID・表紙）本を開く。
fn start_download(
    app: &AppHandle,
    st: &Arc<Shared>,
    row: i64,
    path: PathBuf,
    title: String,
    folder: i64,
) {
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    if let Ok(mut m) = st.downloads.lock() {
        if m.contains_key(&row) {
            return; // 既に待っている
        }
        m.insert(row, Arc::clone(&cancel));
    }
    let app2 = app.clone();
    let st2 = Arc::clone(st);
    st.measure(&format!("cloud_download_start row={row}"));
    let _ = std::thread::Builder::new()
        .name("icloud-download".into())
        .spawn(move || {
            let t0 = Instant::now();
            let emit = |e: &remote::DownloadEvent| {
                let _ = app2.emit_to(LIBRARY, "cloud-download", e);
            };
            emit(&remote::DownloadEvent::Progress {
                row,
                title: title.clone(),
                fraction: None,
            });
            let end = remote::download(&path, row, &title, &cancel, &mut |e| emit(&e));
            if let Ok(mut m) = st2.downloads.lock() {
                m.remove(&row);
            }
            st2.measure(&format!(
                "cloud_download_end row={row} ms={} ok={}",
                t0.elapsed().as_millis(),
                matches!(end, remote::DownloadEvent::Done { .. })
            ));
            if matches!(end, remote::DownloadEvent::Done { .. }) {
                if let Err(e) = st2.core.rescan_folder(folder) {
                    emit(&remote::DownloadEvent::Failed {
                        row,
                        message: core_error(e),
                    });
                    return;
                }
                let _ = app2.emit("library-changed", ());
                emit(&end);
                let app3 = app2.clone();
                let st3 = Arc::clone(&st2);
                tauri::async_runtime::spawn(async move {
                    if let Err(e) = open_reader(&app3, st3, row).await {
                        let _ = app3.emit("error", e);
                    }
                });
            } else {
                emit(&end);
            }
        });
}

/// 「Connect to Server」の窓（S10。Finder の「サーバへ接続」に倣う小さな窓）。
fn show_connect(app: &AppHandle, st: &Arc<Shared>) -> tauri::Result<()> {
    if let Some(w) = app.get_webview_window(CONNECT) {
        let _ = w.show();
        let _ = w.set_focus();
        return Ok(());
    }
    let win = WebviewWindowBuilder::new(app, CONNECT, WebviewUrl::App("connect.html".into()))
        .title(st.strings.t("connect.title"))
        .inner_size(480.0, 330.0)
        .resizable(false)
        .minimizable(false)
        .maximizable(false)
        .focused(!st.core.env.background)
        .center()
        .initialization_script(boot_script(st, "connect", serde_json::Value::Null))
        .build()?;
    let st2 = Arc::clone(st);
    let w2 = win.clone();
    win.on_window_event(move |ev| {
        if let tauri::WindowEvent::Focused(true) = ev {
            on_focus(w2.app_handle(), &st2, w2.label());
        }
    });
    Ok(())
}

fn show_settings(app: &AppHandle, st: &Arc<Shared>) -> tauri::Result<()> {
    if let Some(w) = app.get_webview_window(SETTINGS) {
        let _ = w.show();
        let _ = w.set_focus();
        return Ok(());
    }
    let win = WebviewWindowBuilder::new(app, SETTINGS, WebviewUrl::App("settings.html".into()))
        .title(st.strings.t("settings.title"))
        .inner_size(560.0, 520.0)
        .resizable(false)
        .minimizable(false)
        .maximizable(false)
        .focused(!st.core.env.background)
        .center()
        .initialization_script(boot_script(st, "settings", serde_json::Value::Null))
        .build()?;
    let st2 = Arc::clone(st);
    let w2 = win.clone();
    win.on_window_event(move |ev| {
        if let tauri::WindowEvent::Focused(true) = ev {
            on_focus(w2.app_handle(), &st2, w2.label());
        }
    });
    Ok(())
}

fn on_menu(app: &AppHandle, id: &str) {
    let Some(st) = app.try_state::<Arc<Shared>>() else {
        return;
    };
    let st: Arc<Shared> = Arc::clone(&st);
    match id {
        ids::SETTINGS => {
            let _ = show_settings(app, &st);
        }
        ids::QUIT => {
            st.core.scan.cancel();
            let _ = st.core.state.flush();
            app.exit(0);
        }
        ids::ADD_FOLDER => {
            let _ = open_library_window(app, &st);
            pick_folders(app, &st);
        }
        ids::CONNECT_SERVER => {
            let _ = show_connect(app, &st);
        }
        ids::RESCAN => {
            // 選んでいるフォルダだけ（S10a。R-064）
            start_scan_target(app, &st, selected_target(&st));
        }
        ids::REMOVE_FOLDER => {
            if let Some(fid) = selected_folder(&st) {
                let app2 = app.clone();
                let st2 = Arc::clone(&st);
                // ライブラリの問い合わせは主スレッドの外で
                std::thread::spawn(move || confirm_remove(&app2, &st2, fid));
            }
        }
        ids::CANCEL_SCAN => st.core.scan.cancel(),
        ids::LIBRARY => {
            let _ = open_library_window(app, &st);
        }
        _ => {
            // 右クリックのメニュー（S10a）
            if let Some(rest) = id.strip_prefix(ids::CTX_REFRESH_PREFIX) {
                let target = rest
                    .parse::<i64>()
                    .map_or(ScanTarget::All, ScanTarget::folder);
                start_scan_target(app, &st, target);
                return;
            }
            if let Some(fid) = id
                .strip_prefix(ids::CTX_REMOVE_PREFIX)
                .and_then(|r| r.parse::<i64>().ok())
            {
                let app2 = app.clone();
                let st2 = Arc::clone(&st);
                std::thread::spawn(move || confirm_remove(&app2, &st2, fid));
                return;
            }
            if let Some(t) = id
                .strip_prefix(ids::THEME_PREFIX)
                .and_then(ThemeMode::parse)
            {
                apply_theme_change(app, &st, t);
                return;
            }
            if id.starts_with(ids::READER_PREFIX) {
                // 読書の窓の項目は前面の読書の窓の画面が処理する
                let focused = st.focused.lock().ok().and_then(|g| g.clone());
                if let Some(label) = focused.filter(|l| l.starts_with("reader-")) {
                    let _ = app.emit_to(label.as_str(), "menu", id);
                    sync_reader_menu(&st, &label);
                }
                return;
            }
            // 残り（開く・外す・検索・表示モード・並べ方・サイドバー）はライブラリの窓の画面が処理する
            if let Ok(w) = open_library_window(app, &st) {
                let _ = w.emit_to(LIBRARY, "menu", id);
            }
            // 押した項目のチェックの自動の切り替えを、いったん状態に戻す（画面が save_ui で変えた後に付け直る）
            sync_menu(&st);
        }
    }
}

/// アプリを動かす。
pub fn run() {
    let t0 = Instant::now();
    let _ = PROCESS_START.set(t0);
    let env = EnvOverrides::from_env();
    let data_dir = env
        .data_dir
        .clone()
        .or_else(tv_core::library::default_data_dir)
        .unwrap_or_else(|| PathBuf::from("teraviewer-data"));
    let core = match AppCore::open(&data_dir, env.clone(), core::pdf_handler()) {
        Ok(c) => Arc::new(c),
        Err(e) => {
            eprintln!("Cannot open the library ({}): {e}", data_dir.display());
            std::process::exit(1);
        }
    };
    let strings = Strings::english();
    let shared = Arc::new(Shared {
        core: Arc::clone(&core),
        strings,
        menu: Mutex::new(None),
        menus: Mutex::new(None),
        focused: Mutex::new(None),
        thumbs: Mutex::new(std::collections::HashMap::new()),
        sides: Mutex::new(std::collections::HashMap::new()),
        downloads: Mutex::new(std::collections::HashMap::new()),
        #[cfg(unix)]
        dict: std::sync::OnceLock::new(),
    });
    shared.measure("rust_main");

    let covers = core.covers.clone();
    let reader = core.reader.clone();
    let epubs = core.epub.clone();
    let st_setup = Arc::clone(&shared);
    #[allow(unused_mut)]
    let mut builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Arc::clone(&shared))
        // 表紙: UI のスレッドでは列に積むだけ（covers.rs）
        .register_asynchronous_uri_scheme_protocol("tvcover", move |_ctx, req, responder| {
            covers.request(
                req.uri().path(),
                Box::new(move |r: CoverResponse| {
                    let status = StatusCode::from_u16(r.status())
                        .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
                    let (mime, body) = match r {
                        CoverResponse::Jpeg(b) => ("image/jpeg", b),
                        CoverResponse::Failed(m) => ("text/plain", m.into_bytes()),
                        _ => ("text/plain", Vec::new()),
                    };
                    let resp = Response::builder()
                        .status(status)
                        .header("Content-Type", mime)
                        .header("Cache-Control", "no-cache")
                        .body(body);
                    if let Ok(resp) = resp {
                        responder.respond(resp);
                    }
                }),
            );
        })
        // 読書の窓のページの画像: UI のスレッドでは列に積むだけ（reader.rs）
        .register_asynchronous_uri_scheme_protocol("tvpage", move |_ctx, req, responder| {
            let uri = req.uri();
            reader.request(
                uri.path(),
                uri.query(),
                Box::new(move |r: PageResponse| {
                    let status = StatusCode::from_u16(r.status())
                        .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
                    let mut b = Response::builder()
                        .status(status)
                        .header("Access-Control-Allow-Origin", "*")
                        .header(
                            "Access-Control-Expose-Headers",
                            "X-Render-Ms, X-Adjust-Ms, X-Encode-Ms, X-Wait-Ms, X-Content-W, X-Content-H, X-Full, X-Crop",
                        )
                        .header("Cache-Control", "no-store");
                    let body = match r {
                        PageResponse::Image {
                            mime,
                            body,
                            render_ms,
                            adjust_ms,
                            encode_ms,
                            wait_ms,
                            content,
                            full,
                            crop,
                        } => {
                            if let Some(c) = crop {
                                b = b.header(
                                    "X-Crop",
                                    format!("{:.6},{:.6},{:.6},{:.6}", c.x, c.y, c.w, c.h),
                                );
                            }
                            b = b
                                .header("Content-Type", mime)
                                .header("X-Content-W", content.0.to_string())
                                .header("X-Content-H", content.1.to_string())
                                .header("X-Full", if full { "1" } else { "0" })
                                .header("X-Render-Ms", format!("{render_ms:.1}"))
                                .header("X-Adjust-Ms", format!("{adjust_ms:.2}"))
                                .header("X-Encode-Ms", format!("{encode_ms:.1}"))
                                .header("X-Wait-Ms", format!("{wait_ms:.1}"));
                            body
                        }
                        PageResponse::Failed(m) => m.into_bytes(),
                        _ => Vec::new(),
                    };
                    if let Ok(resp) = b.body(body) {
                        responder.respond(resp);
                    }
                }),
            );
        })
        // EPUB の資源（S7）: UI のスレッドでは列に積むだけ（epub.rs）
        .register_asynchronous_uri_scheme_protocol("tvbook", move |_ctx, req, responder| {
            epubs.request(
                req.uri().path(),
                Box::new(move |r: epub::BookResponse| {
                    let status = StatusCode::from_u16(r.status())
                        .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
                    let (mime, body) = match r {
                        epub::BookResponse::Ok { mime, body } => (mime, body),
                        epub::BookResponse::Failed(m) => ("text/plain".to_string(), m.into_bytes()),
                        _ => ("text/plain".to_string(), Vec::new()),
                    };
                    let resp = Response::builder()
                        .status(status)
                        .header("Content-Type", mime)
                        // 本の文書を直に開かれても、本のスクリプトは動かさず外部の資源を読まない（PLAN §5）
                        .header(
                            "Content-Security-Policy",
                            tv_core::epub::CONTENT_SECURITY_POLICY,
                        )
                        .header("X-Content-Type-Options", "nosniff")
                        // 読書の窓（tauri://localhost）からの fetch と、本のフォント（CORS の要る読み込み）のため
                        .header("Access-Control-Allow-Origin", "*")
                        .header("Cache-Control", "private, max-age=600")
                        .body(body);
                    if let Ok(resp) = resp {
                        responder.respond(resp);
                    }
                }),
            );
        })
        .invoke_handler(tauri::generate_handler![
            list_books,
            folders,
            add_folder_dialog,
            add_folders,
            remove_folder,
            confirm_remove_folder,
            refresh_folder,
            folder_menu,
            debug_menu,
            rescan,
            cancel_scan,
            scan_running,
            open_book,
            save_ui,
            set_theme,
            open_settings,
            reader_layout,
            reader_dims,
            reader_save_position,
            reader_save_settings,
            reader_thumbs,
            pdf_outline,
            pdf_page_info,
            pdf_page_text,
            pdf_labels,
            pdf_search,
            pdf_anchor,
            pdf_annotations,
            pdf_unlock,
            hl_list,
            hl_add,
            hl_update,
            hl_delete,
            epub_save_position,
            epub_save_settings,
            epub_search,
            reader_prefs,
            reader_lang_default,
            system_fonts,
            open_external,
            debug_snapshot,
            report,
            smb_connect,
            open_connect,
            close_connect,
            cancel_download,
            sync_status,
            sync_set_enabled,
            sync_now,
            sync_take_notice,
            dict_link_set_enabled
        ])
        .on_menu_event(|app, ev| on_menu(app, ev.id().as_ref()))
        .on_page_load(|w, p| {
            if let (tauri::webview::PageLoadEvent::Finished, Some(st)) =
                (p.event(), w.try_state::<Arc<Shared>>())
            {
                st.measure(&format!("page_load_finished window={}", w.label()));
            }
        })
        .setup(move |app| {
            let st = st_setup;
            st.measure("setup");
            let handle = app.handle().clone();
            let ui = st.core.env.apply(&st.core.state.get());
            let (library_menu, checks) = menu::build(&handle, st.strings, &ui)?;
            library_menu.activate(&handle)?;
            let (reader_menu, reader_checks) = menu::build_reader(&handle, st.strings, ui.theme)?;
            let (epub_menu, epub_checks) = menu::build_epub(&handle, st.strings, ui.theme)?;
            if let Ok(mut g) = st.menu.lock() {
                *g = Some(checks);
            }
            if let Ok(mut g) = st.menus.lock() {
                *g = Some(Menus {
                    library: library_menu,
                    reader: reader_menu,
                    reader_checks,
                    epub: epub_menu,
                    epub_checks,
                    active: MenuKind::Library,
                });
            }
            handle.set_theme(tauri_theme(ui.theme));
            st.core
                .sync
                .set_emit(Some(sync_emitter(&handle, st.core.state.clone())));
            open_library_window(&handle, &st)?;
            #[cfg(target_os = "macos")]
            start_dict_link(&handle, &st);
            if !st.core.env.no_scan {
                // 起動の走査（差分。変わっていない 1,000 冊で約 17 ms。PLAN §11.2）。最初の描画を待たずに裏で
                start_scan(&handle, &st);
            }
            // 表紙のキャッシュの整理（上限を超えていれば古いものから）も裏で
            let covers = st.core.covers.clone();
            let _ = std::thread::Builder::new()
                .name("cover-prune".into())
                .spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(5));
                    let _ = covers.prune();
                });
            if st.core.env.settings {
                let _ = show_settings(&handle, &st);
            }
            if st.core.env.connect.is_some() {
                let _ = show_connect(&handle, &st);
            }
            Ok(())
        });
    #[cfg(target_os = "macos")]
    {
        if env.background {
            // 確認・計測の起動は利用者の操作を奪わない（前面に割り込まない）
            builder = builder.activate_ignoring_other_apps(false);
        }
    }
    let app = match builder.build(tauri::generate_context!()) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("Cannot start teraviewer: {e}");
            std::process::exit(1);
        }
    };
    app.run(move |app, ev| match ev {
        // ブックと同じく、窓を全部閉じてもアプリは終わらない（⌘Q で終わる。Dock のアイコンで窓を戻す）
        RunEvent::ExitRequested {
            code: None, api, ..
        } => api.prevent_exit(),
        #[cfg(target_os = "macos")]
        RunEvent::Reopen {
            has_visible_windows: false,
            ..
        } => {
            if let Some(st) = app.try_state::<Arc<Shared>>() {
                let st: Arc<Shared> = Arc::clone(&st);
                let _ = open_library_window(app, &st);
            }
        }
        RunEvent::Exit => {
            if let Some(st) = app.try_state::<Arc<Shared>>() {
                st.core.scan.cancel();
                // 閉じた本・間引いて待っている変化の同期を済ませる（画面へは知らせない。3 秒まで。S11）
                st.core.sync.set_emit(None);
                let flushed = st.core.sync.flush(std::time::Duration::from_secs(3));
                st.measure(&format!("sync_flush_on_exit done={flushed}"));
                let _ = st.core.state.flush();
                #[cfg(unix)]
                if let Some(l) = st.dict.get() {
                    l.stop();
                }
            }
        }
        _ => {}
    });
}