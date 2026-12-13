//! S12: どこでもポップアップ辞書（利用者自作の mouse-dict-ocr）への受け渡し（R-007。docs/steps/S12.md、
//! 取り決めは docs/dict-link.md）。
//!
//! 辞書のアプリがカーソルの下の窓を OCR する代わりに、teraviewer に「画面のこの点の単語」を尋ねる。
//! teraviewer は利用者だけが入れるフォルダ（macOS は `confstr(_CS_DARWIN_USER_TEMP_DIR)` の下の
//! `teraviewer-dict/`、権限 0700）に `<pid>.sock`（Unix ドメインソケット、権限 0600）を置き、1 行の JSON の
//! 問い合わせ（`{"v":1,"op":"word_at","x":…,"y":…}`）にだけ 1 行の JSON で答える。ほかの操作は受け付けない。
//! 相手のユーザー ID が自分と違えば答えずに切る。
//!
//! - 重さ: 待つのは `accept` の中だけ（無操作時の CPU は 0）。問い合わせが来たときだけ、主スレッドで点の窓を確かめ
//!   （`NSWindow windowNumberAtPoint`）、本文の WebView で `window.__tvDictAt(x, y)`（ui/dict-core.js）を
//!   `evaluateJavaScript` する。主スレッドでは待たない（v0.10.2 の教訓: ロックを持ったまま主スレッドの完了を待たない）。
//! - 辞書のアプリが動いていなければ誰も接続しないので、teraviewer は何もしない。設定で切るとソケットを消す。
//! - 外から来た値（問い合わせ・JS の答え）は形・長さ・範囲を確かめてから使う。

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// 取り決めの版。意味を変えるときだけ上げる（項目を足すだけなら上げない。読み手は知らない項目を読み飛ばす）。
pub const VERSION: u64 = 1;
/// 問い合わせの 1 行の上限（バイト）。
pub const MAX_REQUEST: usize = 1024;
/// 答えの文脈の上限（Unicode のスカラー値）。JS は前後 60 字（ui/dict-core.js の RADIUS）。
pub const MAX_TEXT_CHARS: usize = 512;
/// 本文の WebView の答えを待つ上限。辞書のアプリは、しばらく尋ねていなかった最初の問い合わせだけ 150 ms、
/// 続けて尋ねている間は 50 ms で諦めて OCR に戻る（暫く使わなかった WebView は最初の答えに 100 ms ほどかかる。
/// docs/steps/S12.md の計測）。
pub const JS_BUDGET: Duration = Duration::from_millis(140);
/// 接続してから問い合わせの行が届くまでの上限。
const READ_TIMEOUT: Duration = Duration::from_millis(100);
/// ソケットを置くフォルダの名前（利用者の一時フォルダの下）。
pub const DIR_NAME: &str = "teraviewer-dict";

/// 問い合わせ: 画面の点（Quartz の大域の座標。主画面の左上が原点、y は下向き、単位は点）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Request {
    pub x: f64,
    pub y: f64,
}

/// 状態だけの答え（`not_mine`・`no_text`・`disabled` 等）。
pub fn status(s: &str) -> Value {
    json!({"v": VERSION, "status": s})
}

/// 失敗の答え。
pub fn error(msg: &str) -> Value {
    json!({"v": VERSION, "status": "error", "error": msg})
}

/// 問い合わせの 1 行を読む。形の違うもの・版の違うもの・範囲の外の座標は断る。
pub fn parse_request(line: &[u8]) -> Result<Request, String> {
    if line.len() > MAX_REQUEST {
        return Err("request too long".into());
    }
    let v: Value = serde_json::from_slice(line).map_err(|_| "bad json".to_string())?;
    let o = v.as_object().ok_or("not an object")?;
    if o.get("v").and_then(Value::as_u64) != Some(VERSION) {
        return Err("unsupported version".into());
    }
    if o.get("op").and_then(Value::as_str) != Some("word_at") {
        return Err("unsupported op".into());
    }
    let num = |k: &str| {
        o.get(k)
            .and_then(Value::as_f64)
            .filter(|f| f.is_finite() && f.abs() <= 1.0e6)
            .ok_or_else(|| format!("bad {k}"))
    };
    Ok(Request {
        x: num("x")?,
        y: num("y")?,
    })
}

/// 本文の WebView の答え（ui/dict-core.js の JSON の文字列）を確かめ、取り決めの答えにする。
/// `map_rect` は CSS 画素の矩形を画面の点の矩形に直す。おかしな答えは `error` にする（辞書のアプリは OCR に戻る）。
pub fn sanitize_js(answer: &str, map_rect: impl Fn([f64; 4]) -> [f64; 4]) -> Value {
    let Ok(v) = serde_json::from_str::<Value>(answer) else {
        return error("bad answer");
    };
    let Some(o) = v.as_object() else {
        return error("bad answer");
    };
    match o.get("status").and_then(Value::as_str) {
        Some(s @ ("none" | "no_text")) => return status(s),
        Some("error") => return error("page error"),
        Some("word") => {}
        _ => return error("bad answer"),
    }
    let Some(text) = o.get("text").and_then(Value::as_str) else {
        return error("bad answer");
    };
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() || chars.len() > MAX_TEXT_CHARS {
        return error("bad text");
    }
    let idx = |k: &str| o.get(k).and_then(Value::as_u64).map(|n| n as usize);
    let (Some(start), Some(end)) = (idx("start"), idx("end")) else {
        return error("bad range");
    };
    if start >= end || end > chars.len() {
        return error("bad range");
    }
    let word: String = chars[start..end].iter().collect();
    if o.get("word").and_then(Value::as_str) != Some(word.as_str()) {
        return error("word mismatch");
    }
    let mut out = json!({
        "v": VERSION, "status": "word", "text": text, "start": start, "end": end, "word": word,
    });
    let lang = o
        .get("lang")
        .and_then(Value::as_str)
        .filter(|l| !l.is_empty() && l.len() <= 35 && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
    if let Some(l) = lang {
        out["lang"] = json!(l);
    }
    if let Some(b) = o.get("vertical").and_then(Value::as_bool) {
        out["vertical"] = json!(b);
    }
    if let Some(r) = o
        .get("ruby")
        .and_then(Value::as_str)
        .filter(|r| !r.is_empty() && r.chars().count() <= 64)
    {
        out["ruby"] = json!(r);
    }
    if let Some(s) = o
        .get("source")
        .and_then(Value::as_str)
        .filter(|s| matches!(*s, "epub" | "pdf"))
    {
        out["source"] = json!(s);
    }
    let rect = o.get("rect").and_then(Value::as_array).and_then(|a| {
        let v: Vec<f64> = a.iter().filter_map(Value::as_f64).collect();
        (v.len() == 4 && a.len() == 4 && v.iter().all(|f| f.is_finite() && f.abs() <= 1.0e6))
            .then(|| [v[0], v[1], v[2], v[3]])
    });
    if let Some(r) = rect {
        let m = map_rect(r);
        if m.iter().all(|f| f.is_finite()) {
            out["rect"] = json!(m.iter().map(|f| (f * 100.0).round() / 100.0).collect::<Vec<_>>());
        }
    }
    out
}

/// 点の単語を求めるもの（macOS は主スレッドと WebView、試験は偽物）。`deadline` までに答える。
pub trait Resolver: Send + Sync + 'static {
    fn word_at(&self, req: Request, deadline: Instant) -> Value;
}

/// 計測の記録（`TERAVIEWER_MEASURE=1` のとき標準エラーへ）。
pub type Log = Arc<dyn Fn(&str) + Send + Sync>;

/// 相手のプロセスのユーザー ID。
fn peer_uid(s: &UnixStream) -> Option<u32> {
    use std::os::fd::AsRawFd;
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
    {
        let (mut uid, mut gid) = (0, 0);
        // SAFETY: 開いているソケットの記述子と、書き込み先の 2 つの変数を渡すだけ
        #[allow(unsafe_code)]
        let r = unsafe { libc::getpeereid(s.as_raw_fd(), &mut uid, &mut gid) };
        (r == 0).then_some(uid)
    }
    #[cfg(target_os = "linux")]
    {
        let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: 開いているソケットの記述子と、大きさを合わせた書き込み先を渡すだけ
        #[allow(unsafe_code)]
        let r = unsafe {
            libc::getsockopt(
                s.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut cred as *mut libc::ucred).cast(),
                &mut len,
            )
        };
        (r == 0).then_some(cred.uid)
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "freebsd", target_os = "linux")))]
    {
        let _ = s;
        None
    }
}

/// 自分のユーザー ID。
fn my_uid() -> u32 {
    // SAFETY: 引数の無い問い合わせ
    #[allow(unsafe_code)]
    unsafe {
        libc::getuid()
    }
}

/// 1 つの接続に答える（1 行読んで 1 行返して閉じる）。
fn handle(mut s: UnixStream, resolver: &dyn Resolver, enabled: &AtomicBool, log: Option<&Log>) {
    let t0 = Instant::now();
    if peer_uid(&s) != Some(my_uid()) {
        return; // ほかのユーザーには答えない
    }
    let _ = s.set_read_timeout(Some(READ_TIMEOUT));
    let _ = s.set_write_timeout(Some(READ_TIMEOUT));
    let mut line = Vec::with_capacity(128);
    let read = {
        let Ok(r) = s.try_clone() else { return };
        BufReader::new(r.take(MAX_REQUEST as u64 + 1)).read_until(b'\n', &mut line)
    };
    let reply = match read {
        Err(_) | Ok(0) => return, // 時間切れ・何も来ない: 答えずに閉じる
        Ok(_) if !line.ends_with(b"\n") => error("bad request"),
        Ok(_) => match parse_request(line.trim_ascii()) {
            Err(e) => error(&e),
            Ok(_) if !enabled.load(Ordering::Relaxed) => status("disabled"),
            Ok(req) => resolver.word_at(req, t0 + JS_BUDGET),
        },
    };
    let mut out = reply.to_string();
    out.push('\n');
    let _ = s.write_all(out.as_bytes());
    if let Some(l) = log {
        l(&format!(
            "dict_query ms={:.2} status={}",
            t0.elapsed().as_secs_f64() * 1000.0,
            reply.get("status").and_then(Value::as_str).unwrap_or("?")
        ));
    }
}

/// 受け付けの輪（専用のスレッドで回す）。`stop` が立ったらソケットを消して終わる。
fn serve(
    listener: UnixListener,
    path: PathBuf,
    resolver: Arc<dyn Resolver>,
    enabled: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    log: Option<Log>,
) {
    for conn in listener.incoming() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if let Ok(s) = conn {
            handle(s, resolver.as_ref(), &enabled, log.as_ref());
        }
    }
    let _ = std::fs::remove_file(&path);
}

/// ソケットを置く利用者の一時フォルダ（macOS は `confstr(_CS_DARWIN_USER_TEMP_DIR)`。環境変数 TMPDIR に左右されない）。
pub fn base_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let mut buf = vec![0u8; 1024];
        // SAFETY: 大きさを渡した書き込み先。戻り値は必要な大きさ（0 は失敗）
        #[allow(unsafe_code)]
        let n = unsafe { libc::confstr(libc::_CS_DARWIN_USER_TEMP_DIR, buf.as_mut_ptr().cast(), buf.len()) };
        if n == 0 || n > buf.len() {
            return None;
        }
        buf.truncate(n - 1);
        let p = PathBuf::from(String::from_utf8(buf).ok()?);
        p.is_absolute().then_some(p)
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    }
}

/// ソケットのフォルダを用意する（無ければ 0700 で作る）。シンボリックリンク・ほかのユーザーのもの・ほかの人が
/// 入れる権限のものは使わない。
pub fn prepare_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    match std::fs::symlink_metadata(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir(dir)?;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
        Err(e) => return Err(e),
        Ok(m) => {
            if !m.is_dir() || m.file_type().is_symlink() {
                return Err(std::io::Error::other("not a directory"));
            }
            if m.uid() != my_uid() {
                return Err(std::io::Error::other("owned by another user"));
            }
            if m.mode() & 0o077 != 0 {
                std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
            }
        }
    }
    Ok(())
}

/// 落ちたプロセスが残した `<pid>.sock` を消す（そのプロセスが無いものだけ。名前の形が違うものには触れない）。
pub fn clean_stale(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name();
        let Some(pid) = name
            .to_str()
            .and_then(|n| n.strip_suffix(".sock"))
            .and_then(|p| p.parse::<i32>().ok())
            .filter(|p| *p > 0)
        else {
            continue;
        };
        // SAFETY: シグナル 0 は送らずに「そのプロセスがあるか」だけを確かめる
        #[allow(unsafe_code)]
        let gone = unsafe { libc::kill(pid, 0) } != 0
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        if gone {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// ソケットを作って受け付けを始める（0600）。
fn bind(path: &Path) -> std::io::Result<UnixListener> {
    let _ = std::fs::remove_file(path);
    let l = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(l)
}

struct Running {
    stop: Arc<AtomicBool>,
    path: PathBuf,
}

/// 受け渡しの口（アプリに 1 つ）。
pub struct DictLink {
    dir: PathBuf,
    resolver: Arc<dyn Resolver>,
    enabled: Arc<AtomicBool>,
    running: Mutex<Option<Running>>,
    log: Option<Log>,
}

impl DictLink {
    /// `dir`（`base_dir()/teraviewer-dict`）に口を作る。`on` なら受け付けを始める。
    pub fn new(dir: PathBuf, resolver: Arc<dyn Resolver>, on: bool, log: Option<Log>) -> Self {
        let link = DictLink {
            dir,
            resolver,
            enabled: Arc::new(AtomicBool::new(on)),
            running: Mutex::new(None),
            log,
        };
        if on {
            let _ = link.start();
        }
        link
    }

    /// 今のソケットのパス（受け付けていなければ None）。
    pub fn socket_path(&self) -> Option<PathBuf> {
        self.running
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|r| r.path.clone()))
    }

    fn start(&self) -> std::io::Result<()> {
        let mut g = self.running.lock().map_err(|_| std::io::Error::other("lock"))?;
        if g.is_some() {
            return Ok(());
        }
        prepare_dir(&self.dir)?;
        clean_stale(&self.dir);
        let path = self.dir.join(format!("{}.sock", std::process::id()));
        let listener = bind(&path)?;
        let stop = Arc::new(AtomicBool::new(false));
        let (r, e, s, p, l) = (
            Arc::clone(&self.resolver),
            Arc::clone(&self.enabled),
            Arc::clone(&stop),
            path.clone(),
            self.log.clone(),
        );
        std::thread::Builder::new()
            .name("dict-link".into())
            .spawn(move || serve(listener, p, r, e, s, l))?;
        *g = Some(Running { stop, path });
        Ok(())
    }

    /// 受け付けをやめてソケットを消す（受け付けのスレッドは起こして終わらせる）。
    pub fn stop(&self) {
        let taken = self.running.lock().ok().and_then(|mut g| g.take());
        if let Some(r) = taken {
            r.stop.store(true, Ordering::Relaxed);
            let _ = std::fs::remove_file(&r.path);
            // accept で眠っているスレッドを起こす（パスを消しても既に開いている口には届く。届かなくても害は無い）
            let _ = UnixStream::connect(&r.path);
        }
    }

    /// 設定の入切（切るとソケットを消し、誰からも尋ねられなくなる）。
    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::Relaxed);
        if on {
            let _ = self.start();
        } else {
            self.stop();
        }
    }
}

impl Drop for DictLink {
    fn drop(&mut self) {
        self.stop();
    }
}

// ------------------------------------------------------------ macOS: 主スレッドで窓を確かめ、WebView の JS に尋ねる

#[cfg(target_os = "macos")]
pub mod mac {
    // AppKit・WebKit の Objective-C のメソッドを呼ぶため、このモジュールだけ unsafe を許す。
    // 理由: Tauri（wry）が渡す NSWindow・WKWebView のポインタを借りて、窓の番号・座標の変換・evaluateJavaScript を呼ぶ。
    // どれも主スレッドで、窓・WebView が生きている間（run_on_main_thread・with_webview の閉包の中）だけ使う。
    #![allow(unsafe_code)]

    use std::sync::mpsc;
    use std::time::Instant;

    use block2::RcBlock;
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2_foundation::{NSError, NSPoint, NSRect, NSString};
    use objc2_web_kit::WKWebView;
    use serde_json::Value;
    use tauri::{AppHandle, Manager};


    use super::{Request, Resolver, error, sanitize_js, status};

    /// 読書の窓の WebView に尋ねるもの。`measure` なら段階ごとの時間を標準エラーに出す（`TERAVIEWER_MEASURE`）。
    pub struct MacResolver {
        pub app: AppHandle,
        pub measure: bool,
    }

    impl Resolver for MacResolver {
        fn word_at(&self, req: Request, deadline: Instant) -> Value {
            // 読書の窓ごとに、主スレッドで「点の最前面の窓が自分か」を確かめ、自分なら本文の JS に尋ねる。
            // 主スレッドへは 1 回の往復だけ（with_webview）。ロックは持たずに答えを待つ（v0.10.2）
            let wins: Vec<_> = self
                .app
                .webview_windows()
                .into_iter()
                .filter(|(label, _)| label.starts_with("reader-"))
                .map(|(_, w)| w)
                .collect();
            if wins.is_empty() {
                return status("not_mine");
            }
            let (tx, rx) = mpsc::channel::<Value>();
            let t0 = self.measure.then(Instant::now);
            let n = wins.len();
            for w in wins {
                let tx2 = tx.clone();
                if w
                    .with_webview(move |pw| on_webview(pw.inner().cast::<WKWebView>(), req, tx2, t0))
                    .is_err()
                {
                    let _ = tx.send(status("not_mine"));
                }
            }
            drop(tx);
            let mut not_mine = 0;
            while not_mine < n {
                match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(v) if v.get("status").and_then(Value::as_str) == Some("not_mine") => not_mine += 1,
                    Ok(v) => return v,
                    Err(_) => return error("timeout"),
                }
            }
            status("not_mine")
        }
    }

    /// 主画面（原点の画面）の高さ（Quartz の y → Cocoa の y）。
    unsafe fn primary_height() -> Option<f64> {
        let cls = AnyClass::get(c"NSScreen")?;
        let screens: *mut AnyObject = unsafe { msg_send![cls, screens] };
        let first: *mut AnyObject = unsafe { msg_send![screens.as_ref()?, firstObject] };
        let frame: NSRect = unsafe { msg_send![first.as_ref()?, frame] };
        Some(frame.size.height)
    }

    /// 主スレッド（with_webview の閉包）: 点の最前面の窓がこの WebView の窓なら、本文の JS に点の単語を尋ねる。
    fn on_webview(ptr: *mut WKWebView, req: Request, tx: mpsc::Sender<Value>, t0: Option<Instant>) {
        let ms = move || t0.map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0);
        let t_main = ms();
        // SAFETY: wry が渡す macOS の WebView は WKWebView。この閉包は主スレッドで、WebView が生きている間に呼ばれる
        let Some(wv) = (unsafe { ptr.as_ref() }) else {
            let _ = tx.send(status("not_mine"));
            return;
        };
        // SAFETY: 主スレッド
        let (Some(ph), Some(win_cls)) = (unsafe { primary_height() }, AnyClass::get(c"NSWindow")) else {
            let _ = tx.send(error("no screen"));
            return;
        };
        let cocoa = NSPoint::new(req.x, ph - req.y);
        // 点で押したときに当たる最前面の窓（ほかのアプリの窓も含む）。覆われた teraviewer の窓には答えない
        // SAFETY: AppKit のクラスのメソッド（主スレッド）
        let top: isize = unsafe { msg_send![win_cls, windowNumberAtPoint: cocoa, belowWindowWithWindowNumber: 0isize] };
        // SAFETY: 生きている WKWebView の窓（主スレッド）
        let nsw: *mut AnyObject = unsafe { msg_send![wv, window] };
        let Some(nsw) = (unsafe { nsw.as_ref() }) else {
            let _ = tx.send(status("not_mine"));
            return;
        };
        let num: isize = unsafe { msg_send![nsw, windowNumber] };
        if num != top {
            let _ = tx.send(status("not_mine"));
            return;
        }
        // 画面の点 → 窓 → WebView（上が原点か確かめる）→ CSS 画素（ページの拡大を除く）
        let wp: NSPoint = unsafe { msg_send![nsw, convertPointFromScreen: cocoa] };
        let nil: *const AnyObject = std::ptr::null();
        let vp: NSPoint = unsafe { msg_send![wv, convertPoint: wp, fromView: nil] };
        let flipped: bool = unsafe { msg_send![wv, isFlipped] };
        let bounds: NSRect = unsafe { msg_send![wv, bounds] };
        let vy = if flipped { vp.y } else { bounds.size.height - vp.y };
        if vp.x < 0.0 || vy < 0.0 || vp.x > bounds.size.width || vy > bounds.size.height {
            let _ = tx.send(status("no_text"));
            return;
        }
        let zoom: f64 = unsafe { msg_send![wv, pageZoom] };
        let z = if zoom.is_finite() && zoom > 0.0 { zoom } else { 1.0 };
        let (cx, cy) = (vp.x / z, vy / z);
        let js = format!(
            "(window.__tvDictAt ? window.__tvDictAt({cx:.2}, {cy:.2}) : '{{\"status\":\"no_text\"}}')"
        );
        let (qx, qy) = (req.x, req.y);
        let block = RcBlock::new(move |res: *mut AnyObject, _err: *mut NSError| {
            // SAFETY: WebKit が渡す答え（文字列でなければ・失敗なら null）。この呼び出しの間だけ借りる
            let text = unsafe { res.as_ref() }
                .and_then(|o| o.downcast_ref::<NSString>())
                .map(|s| s.to_string());
            let v = match text {
                Some(t) => sanitize_js(&t, |r| [qx + (r[0] - cx) * z, qy + (r[1] - cy) * z, r[2] * z, r[3] * z]),
                None => error("no answer"),
            };
            if t0.is_some() {
                eprintln!("TV_MEASURE dict_stage main_ms={t_main:.2} js_done_ms={:.2}", ms());
            }
            let _ = tx.send(v);
        });
        // SAFETY: 文字列と完了の block を渡す（block は WebKit が保持する）
        unsafe { wv.evaluateJavaScript_completionHandler(&NSString::from_str(&js), Some(&block)) };
    }
}

#[cfg(test)]
#[path = "dict_link_tests.rs"]
mod tests;
