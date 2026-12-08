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
pub mod menu;
pub mod scan;
pub mod state;
pub mod strings;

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
use tauri_plugin_dialog::DialogExt;

use crate::books::{FolderDto, ListQuery, ListResult};
use crate::core::{AppCore, ReaderInfo};
use crate::covers::CoverResponse;
use crate::menu::{MenuChecks, ids};
use crate::scan::ScanEvent;
use crate::state::{EnvOverrides, Screen, SortKey, ThemeMode, UiState, ViewMode, WindowGeom};
use crate::strings::Strings;

/// 版（ワークスペースの `Cargo.toml` が正本）。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// ライブラリの窓のラベル。
pub const LIBRARY: &str = "library";
/// 設定の窓のラベル。
pub const SETTINGS: &str = "settings";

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
    strings: Strings,
    menu: Mutex<Option<MenuChecks<Wry>>>,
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

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(err)?
}

// ---------------------------------------------------------------- コマンド

#[tauri::command]
async fn list_books(st: St<'_>, query: ListQuery) -> Result<ListResult, String> {
    let core = Arc::clone(&st.core);
    blocking(move || core.list_books(&query).map_err(err)).await
}

#[tauri::command]
async fn folders(st: St<'_>) -> Result<Vec<FolderDto>, String> {
    let core = Arc::clone(&st.core);
    blocking(move || core.folders().map_err(err)).await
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

#[tauri::command]
async fn remove_folder(app: AppHandle, st: St<'_>, id: i64) -> Result<bool, String> {
    let core = Arc::clone(&st.core);
    let r = blocking(move || core.remove_folder(id).map_err(err)).await?;
    let _ = app.emit("library-changed", ());
    Ok(r)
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
    let mode = ThemeMode::parse(&mode).ok_or_else(|| format!("知らない外観: {mode}"))?;
    apply_theme_change(&app, &st, mode);
    Ok(())
}

#[tauri::command]
async fn open_settings(app: AppHandle, st: St<'_>) -> Result<(), String> {
    show_settings(&app, &st).map_err(err)
}

/// 画面からの計測の行（`TERAVIEWER_MEASURE` のときだけ出す）。
#[tauri::command]
async fn report(st: St<'_>, line: String) -> Result<(), String> {
    st.measure(&line);
    Ok(())
}

// ---------------------------------------------------------------- 処理

fn sync_menu(st: &Shared) {
    let s = st.core.state.get();
    if let Ok(g) = st.menu.lock()
        && let Some(m) = g.as_ref()
    {
        m.sync(&s);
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
        if let ScanEvent::Done {
            found,
            ms,
            cancelled,
            ..
        } = &ev
        {
            st.measure(&format!(
                "scan_done found={found} scan_ms={ms} cancelled={cancelled}"
            ));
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
                Err(e) => errs.push(e.to_string()),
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
        lang: &'a str,
        strings: serde_json::Value,
        state: UiState,
        env: &'a EnvOverrides,
        data_dir: String,
        extra: serde_json::Value,
    }
    let b = Boot {
        kind,
        version: VERSION,
        lang: st.strings.lang(),
        strings: serde_json::from_str(&st.strings.to_json()).unwrap_or_default(),
        state: st.core.env.apply(&st.core.state.get()),
        env: &st.core.env,
        data_dir: st.core.data_dir.display().to_string(),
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
    let core = Arc::clone(&st.core);
    let info: ReaderInfo = blocking(move || core.open_book(row).map_err(err)).await?;
    let _ = app.emit("library-changed", ());
    if let Some(w) = app.get_webview_window(&label) {
        let _ = w.show();
        let _ = w.set_focus();
        return Ok(());
    }
    let extra = serde_json::to_value(&info).map_err(err)?;
    let mut b = WebviewWindowBuilder::new(app, &label, WebviewUrl::App("reader.html".into()))
        .title(&info.title)
        .inner_size(760.0, 900.0)
        .min_inner_size(400.0, 300.0)
        .focused(!st.core.env.background)
        .initialization_script(boot_script(&st, "reader", extra));
    #[cfg(target_os = "macos")]
    {
        b = b.title_bar_style(tauri::TitleBarStyle::Overlay);
    }
    b.build().map_err(err)?;
    st.measure(&format!("reader_opened row={row}"));
    Ok(())
}

fn show_settings(app: &AppHandle, st: &Arc<Shared>) -> tauri::Result<()> {
    if let Some(w) = app.get_webview_window(SETTINGS) {
        let _ = w.show();
        let _ = w.set_focus();
        return Ok(());
    }
    WebviewWindowBuilder::new(app, SETTINGS, WebviewUrl::App("settings.html".into()))
        .title(st.strings.t("settings.title"))
        .inner_size(520.0, 300.0)
        .resizable(false)
        .minimizable(false)
        .maximizable(false)
        .focused(!st.core.env.background)
        .center()
        .initialization_script(boot_script(st, "settings", serde_json::Value::Null))
        .build()?;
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
        ids::RESCAN => {
            start_scan(app, &st);
        }
        ids::CANCEL_SCAN => st.core.scan.cancel(),
        ids::LIBRARY => {
            let _ = open_library_window(app, &st);
        }
        _ => {
            if let Some(t) = id
                .strip_prefix(ids::THEME_PREFIX)
                .and_then(ThemeMode::parse)
            {
                apply_theme_change(app, &st, t);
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
            eprintln!("ライブラリを開けない（{}）: {e}", data_dir.display());
            std::process::exit(1);
        }
    };
    let ui = env.apply(&core.state.get());
    let strings = Strings::load(ui.lang.as_deref());
    let shared = Arc::new(Shared {
        core: Arc::clone(&core),
        strings,
        menu: Mutex::new(None),
    });
    shared.measure("rust_main");

    let covers = core.covers.clone();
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
        .invoke_handler(tauri::generate_handler![
            list_books,
            folders,
            add_folder_dialog,
            add_folders,
            remove_folder,
            rescan,
            cancel_scan,
            scan_running,
            open_book,
            save_ui,
            set_theme,
            open_settings,
            report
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
            let (menu, checks) = menu::build(&handle, &st.strings, &ui)?;
            app.set_menu(menu)?;
            if let Ok(mut g) = st.menu.lock() {
                *g = Some(checks);
            }
            handle.set_theme(tauri_theme(ui.theme));
            open_library_window(&handle, &st)?;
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
            eprintln!("アプリを起動できない: {e}");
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
                let _ = st.core.state.flush();
            }
        }
        _ => {}
    });
}
