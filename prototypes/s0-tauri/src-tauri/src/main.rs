//! teraviewer S0: Tauri 2 の最小試作（計測用）。
//!
//! 画面は環境変数 `TERAVIEWER_SCREEN` で選ぶ: `empty`（空の窓）／`epub`（縦書き・ルビの1章）／
//! `jpeg`・`heic`（4K の画像と先読み）／`pdf`（PDFium で Rust 側で描画）。
//! 計測: `TERAVIEWER_MEASURE=<起動直前の UNIX 時刻（ミリ秒）>` を渡すと、最初の描画までの時間などを
//! 標準エラーに `TV_MEASURE ...` の行で出す。`TERAVIEWER_AUTOFLIP=<回数>` でアプリ内のタイマーが
//! 自動でページをめくる（合成のキー・マウスイベントは使わない）。
//!
//! 本のファイルは読み取り専用で開く（PLAN §4.1）。資源はアプリ独自の URL スキームで、
//! 決めたファイル・決めた zip の中だけを返す（PLAN §5）。

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::http::{Request, Response, StatusCode};
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

fn env_f64(name: &str) -> Option<f64> {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok())
}

#[derive(Serialize, Clone)]
struct Config {
    screen: String,
    measure_start_ms: Option<f64>,
    autoflip: u32,
    autoflip_delay_ms: u32,
    flip_interval_ms: u32,
    prefetch_ahead: u32,
    prefetch_behind: u32,
    start_page: u32,
    version: String,
}

static CONFIG: OnceLock<Config> = OnceLock::new();
static SAMPLES: OnceLock<PathBuf> = OnceLock::new();

fn samples_dir() -> &'static Path {
    SAMPLES.get_or_init(|| {
        std::env::var_os("TERAVIEWER_SAMPLES")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../samples")))
    })
}

#[tauri::command]
fn config() -> Config {
    CONFIG.get().cloned().expect("config")
}

/// 計測の行を標準エラーに出す（Rust 側で受け取った時刻も付ける）
#[tauri::command]
fn report(line: String) {
    let start = CONFIG.get().and_then(|c| c.measure_start_ms);
    match start {
        Some(s) => eprintln!("TV_MEASURE {line} rust_recv_ms={:.1}", now_ms() - s),
        None => eprintln!("TV_MEASURE {line}"),
    }
}

#[tauri::command]
fn quit(app: tauri::AppHandle) {
    app.exit(0);
}

#[derive(Serialize)]
struct PdfInfo {
    pages: u32,
    /// ページの幅と高さ（PDF の点）
    sizes: Vec<(f32, f32)>,
    load_ms: f64,
}

#[tauri::command]
fn pdf_info() -> Result<PdfInfo, String> {
    let (tx, rx) = mpsc::channel();
    pdf_worker().send(PdfJob::Info(tx)).map_err(|e| e.to_string())?;
    rx.recv().map_err(|e| e.to_string())?
}

// ---------------------------------------------------------------- PDF（PDFium）

enum PdfJob {
    Info(mpsc::Sender<Result<PdfInfo, String>>),
    Render {
        page: i32,
        max_w: i32,
        max_h: i32,
        reply: mpsc::Sender<Result<Vec<u8>, String>>,
    },
}

static PDF_TX: OnceLock<Mutex<mpsc::Sender<PdfJob>>> = OnceLock::new();

fn pdfium_path() -> PathBuf {
    if let Some(p) = std::env::var_os("TERAVIEWER_PDFIUM") {
        return PathBuf::from(p);
    }
    // .app の中（Contents/Frameworks）にあればそれを使う
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let p = dir.join("../Frameworks/libpdfium.dylib");
        if p.exists() {
            return p;
        }
    }
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../vendor/pdfium/lib/libpdfium.dylib"))
}

/// PDFium は1つのスレッドに閉じ込めて使う（UI のスレッドで描画しない）
fn pdf_worker() -> mpsc::Sender<PdfJob> {
    PDF_TX
        .get_or_init(|| {
            let (tx, rx) = mpsc::channel::<PdfJob>();
            std::thread::Builder::new()
                .name("pdfium".into())
                .spawn(move || pdf_thread(rx))
                .expect("spawn pdfium");
            Mutex::new(tx)
        })
        .lock()
        .expect("pdf tx")
        .clone()
}

fn pdf_thread(rx: mpsc::Receiver<PdfJob>) {
    use pdfium_render::prelude::*;
    let t0 = Instant::now();
    let pdfium = match Pdfium::bind_to_library(pdfium_path()) {
        Ok(b) => Pdfium::new(b),
        Err(e) => {
            let msg = format!("PDFium を読み込めない: {e:?}");
            for job in rx {
                match job {
                    PdfJob::Info(r) => drop(r.send(Err(msg.clone()))),
                    PdfJob::Render { reply, .. } => drop(reply.send(Err(msg.clone()))),
                }
            }
            return;
        }
    };
    let path = samples_dir().join("sample.pdf");
    // 読み取り専用で開く（load_pdf_from_file はファイルを読むだけ）
    let doc = pdfium.load_pdf_from_file(&path, None);
    let load_ms = t0.elapsed().as_secs_f64() * 1000.0;
    for job in rx {
        match job {
            PdfJob::Info(reply) => {
                let r = match &doc {
                    Ok(d) => {
                        let pages = d.pages();
                        let sizes = pages
                            .iter()
                            .map(|p| (p.width().value, p.height().value))
                            .collect::<Vec<_>>();
                        Ok(PdfInfo { pages: pages.len() as u32, sizes, load_ms })
                    }
                    Err(e) => Err(format!("{e:?}")),
                };
                let _ = reply.send(r);
            }
            PdfJob::Render { page, max_w, max_h, reply } => {
                let t = Instant::now();
                let r = (|| {
                    let d = doc.as_ref().map_err(|e| format!("{e:?}"))?;
                    let p = d.pages().get(page).map_err(|e| format!("{e:?}"))?;
                    // 枠に収まる倍率を自分で決める（set_maximum_* は縮小しかせず、既定は 72 dpi の大きさ）
                    let (pw, ph) = (p.width().value, p.height().value);
                    let scale = (max_w as f32 / pw).min(max_h as f32 / ph);
                    let cfg = PdfRenderConfig::new()
                        .set_target_width((pw * scale).floor() as i32)
                        .set_maximum_width(max_w)
                        .set_maximum_height(max_h)
                        .set_reverse_byte_order(true) // BGRA → RGBA（Canvas の ImageData の並び）
                        .render_form_data(true)
                        .render_annotations(true);
                    let bmp = p.render_with_config(&cfg).map_err(|e| format!("{e:?}"))?;
                    let (w, h) = (bmp.width() as u32, bmp.height() as u32);
                    let raw = bmp.as_raw_bytes();
                    // 先頭 8 バイトに幅と高さ（u32 LE）、続けて RGBA
                    let mut out = Vec::with_capacity(8 + raw.len());
                    out.extend_from_slice(&w.to_le_bytes());
                    out.extend_from_slice(&h.to_le_bytes());
                    out.extend_from_slice(&raw);
                    Ok(out)
                })();
                if CONFIG.get().and_then(|c| c.measure_start_ms).is_some() {
                    eprintln!(
                        "TV_MEASURE pdf_render page={page} rust_ms={:.1} max={max_w}x{max_h}",
                        t.elapsed().as_secs_f64() * 1000.0
                    );
                }
                let _ = reply.send(r);
            }
        }
    }
}

// ---------------------------------------------------------------- URL スキーム

fn mime_of(path: &str) -> &'static str {
    let lower = path.to_ascii_lowercase();
    match lower.rsplit('.').next().unwrap_or("") {
        "xhtml" | "xht" => "application/xhtml+xml",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "heic" => "image/heic",
        "pdf" => "application/pdf",
        "otf" => "font/otf",
        "ttf" => "font/ttf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    }
}

fn respond(status: StatusCode, mime: &str, body: Vec<u8>) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header("Content-Type", mime)
        // ページ（tauri://localhost）から fetch で読めるようにする
        .header("Access-Control-Allow-Origin", "*")
        .body(body)
        .expect("response")
}

/// URL のパスを、`..` や絶対パスを含まない相対パスにする（含めば None）
fn safe_rel_path(uri_path: &str) -> Option<String> {
    let p = uri_path.trim_start_matches('/');
    let decoded = percent_decode(p)?;
    if decoded.is_empty()
        || decoded.split('/').any(|s| s == ".." || s == "." || s.is_empty())
        || decoded.contains('\\')
    {
        return None;
    }
    Some(decoded)
}

fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// tvbook://localhost/<EPUB の中のパス>: EPUB（zip）の中の項目だけを返す。展開してディスクに書かない
fn handle_book(req: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    let Some(rel) = safe_rel_path(req.uri().path()) else {
        return respond(StatusCode::BAD_REQUEST, "text/plain", b"bad path".to_vec());
    };
    let r = (|| -> Result<Vec<u8>, String> {
        let f = std::fs::File::open(samples_dir().join("rashomon.epub")).map_err(|e| e.to_string())?;
        let mut z = zip::ZipArchive::new(f).map_err(|e| e.to_string())?;
        let mut e = z.by_name(&rel).map_err(|e| e.to_string())?;
        // 展開後の大きさの上限（zip 爆弾対策の雛形）
        const MAX: u64 = 64 * 1024 * 1024;
        if e.size() > MAX {
            return Err("too large".into());
        }
        let mut buf = Vec::with_capacity(e.size() as usize);
        e.by_ref().take(MAX).read_to_end(&mut buf).map_err(|e| e.to_string())?;
        Ok(buf)
    })();
    match r {
        Ok(b) => respond(StatusCode::OK, mime_of(&rel), b),
        Err(e) => respond(StatusCode::NOT_FOUND, "text/plain", e.into_bytes()),
    }
}

/// tvfile://localhost/images/<名前>・sample.pdf: 見本の画像のフォルダと見本の PDF だけを返す
fn handle_file(req: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    let Some(rel) = safe_rel_path(req.uri().path()) else {
        return respond(StatusCode::BAD_REQUEST, "text/plain", b"bad path".to_vec());
    };
    if !rel.starts_with("images/") && rel != "sample.pdf" {
        return respond(StatusCode::FORBIDDEN, "text/plain", b"forbidden".to_vec());
    }
    match std::fs::read(samples_dir().join(&rel)) {
        Ok(b) => respond(StatusCode::OK, mime_of(&rel), b),
        Err(e) => respond(StatusCode::NOT_FOUND, "text/plain", e.to_string().into_bytes()),
    }
}

/// tvpdf://localhost/render?page=N&w=W&h=H: PDF のページを RGBA にして返す
fn handle_pdf(req: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    let q = req.uri().query().unwrap_or("");
    let get = |k: &str| -> Option<i64> {
        q.split('&')
            .filter_map(|kv| kv.split_once('='))
            .find(|(a, _)| *a == k)
            .and_then(|(_, v)| v.parse().ok())
    };
    let (Some(page), Some(w), Some(h)) = (get("page"), get("w"), get("h")) else {
        return respond(StatusCode::BAD_REQUEST, "text/plain", b"bad query".to_vec());
    };
    // 画素数の上限（PLAN §5）
    let (w, h) = (w.clamp(16, 8192) as i32, h.clamp(16, 8192) as i32);
    let (tx, rx) = mpsc::channel();
    let job = PdfJob::Render { page: page.clamp(0, i32::MAX as i64) as i32, max_w: w, max_h: h, reply: tx };
    if pdf_worker().send(job).is_err() {
        return respond(StatusCode::INTERNAL_SERVER_ERROR, "text/plain", b"pdf worker".to_vec());
    }
    match rx.recv() {
        Ok(Ok(b)) => respond(StatusCode::OK, "application/octet-stream", b),
        Ok(Err(e)) => respond(StatusCode::INTERNAL_SERVER_ERROR, "text/plain", e.into_bytes()),
        Err(e) => respond(StatusCode::INTERNAL_SERVER_ERROR, "text/plain", e.to_string().into_bytes()),
    }
}

fn main() {
    let main_ms = now_ms();
    let measure_start_ms = env_f64("TERAVIEWER_MEASURE");
    let env_u32 = |n: &str, d: u32| env_f64(n).map(|v| v as u32).unwrap_or(d);
    let screen = std::env::var("TERAVIEWER_SCREEN").unwrap_or_else(|_| "epub".into());
    let cfg = Config {
        screen: screen.clone(),
        measure_start_ms,
        autoflip: env_u32("TERAVIEWER_AUTOFLIP", 0),
        autoflip_delay_ms: env_u32("TERAVIEWER_AUTOFLIP_DELAY_MS", 1000),
        flip_interval_ms: env_u32("TERAVIEWER_FLIP_INTERVAL_MS", 300),
        prefetch_ahead: env_u32("TERAVIEWER_PREFETCH_AHEAD", 2),
        prefetch_behind: env_u32("TERAVIEWER_PREFETCH_BEHIND", 1),
        start_page: env_u32("TERAVIEWER_START_PAGE", 0),
        version: env!("CARGO_PKG_VERSION").into(),
    };
    let _ = CONFIG.set(cfg);
    if let Some(s) = measure_start_ms {
        eprintln!("TV_MEASURE rust_main_ms={:.1} screen={screen}", main_ms - s);
    }

    // 3 つの URL スキームは、それぞれ別スレッドで応答する（UI のスレッドでファイルを読まない）
    let builder = tauri::Builder::default()
        .register_asynchronous_uri_scheme_protocol("tvbook", |_ctx, req, responder| {
            std::thread::spawn(move || responder.respond(handle_book(&req)));
        })
        .register_asynchronous_uri_scheme_protocol("tvfile", |_ctx, req, responder| {
            std::thread::spawn(move || responder.respond(handle_file(&req)));
        })
        .register_asynchronous_uri_scheme_protocol("tvpdf", |_ctx, req, responder| {
            std::thread::spawn(move || responder.respond(handle_pdf(&req)));
        })
        .invoke_handler(tauri::generate_handler![config, report, quit, pdf_info])
        // 計測: ページの読み込みの開始と終了の時刻（WebView の起動の内訳を見るため）
        .on_page_load(|_webview, payload| {
            if let Some(s) = CONFIG.get().and_then(|c| c.measure_start_ms) {
                let ev = match payload.event() {
                    tauri::webview::PageLoadEvent::Started => "page_load_started_ms",
                    tauri::webview::PageLoadEvent::Finished => "page_load_finished_ms",
                };
                eprintln!("TV_MEASURE {ev}={:.1}", now_ms() - s);
            }
        });

    // 試作は利用者の操作を奪わないよう、起動時に前面へ割り込まない
    #[cfg(target_os = "macos")]
    let builder = builder.activate_ignoring_other_apps(false);

    builder
        .setup(move |app| {
            if let Some(s) = CONFIG.get().and_then(|c| c.measure_start_ms) {
                eprintln!("TV_MEASURE setup_ms={:.1}", now_ms() - s);
            }
            let title = format!(
                "teraviewer S0 (Tauri) v{} — {}",
                env!("CARGO_PKG_VERSION"),
                CONFIG.get().map(|c| c.screen.as_str()).unwrap_or("")
            );
            let w = env_f64("TERAVIEWER_WIN_W").unwrap_or(1200.0);
            let h = env_f64("TERAVIEWER_WIN_H").unwrap_or(800.0);
            WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title(title)
                .inner_size(w, h)
                .focused(false)
                .build()?;
            if let Some(s) = CONFIG.get().and_then(|c| c.measure_start_ms) {
                eprintln!("TV_MEASURE window_built_ms={:.1}", now_ms() - s);
            }
            let _ = app.get_webview_window("main");
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("tauri の起動に失敗");
}
