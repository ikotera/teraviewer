//! 確認用: 窓の WebView の中身を画像に撮る（`TERAVIEWER_SNAPSHOT=<出力.png>`。docs/steps/S6.md）。
//!
//! 画面がロックされ・ディスプレイが眠っている間は `screencapture -l` で窓を撮れない（PLAN §12）。WKWebView の
//! `takeSnapshotWithConfiguration:completionHandler:` は描画を止めた WebView でも描かせて撮れるので、本物のアプリの
//! 本物のデータ（スクラッチ）の画面を確かめられる。窓の枠・信号機・メニューバーは写らない。
//! TIFF で受けて `sips` で PNG にする（PNG の書き出しのための依存を増やさない）。

use std::path::PathBuf;

use tauri::WebviewWindow;

/// 窓 `win` の WebView を撮って `out`（PNG）に書く。終わったら `done` を呼ぶ（別のスレッドから）。
pub fn take(
    win: &WebviewWindow,
    out: PathBuf,
    done: impl FnOnce(Result<(), String>) + Send + 'static,
) -> Result<(), String> {
    imp::take(win, out, Box::new(done))
}

#[cfg(target_os = "macos")]
mod imp {
    // WKWebView の Objective-C のメソッドを呼ぶため、このモジュールだけ unsafe を許す。
    // 理由: Tauri（wry）が渡す WebView のポインタを WKWebView として借り、objc2 の束ねの unsafe なメソッド
    // （takeSnapshot）を呼ぶ。ポインタは with_webview の中（UI のスレッド、WebView が生きている間）でだけ使う。
    #![allow(unsafe_code)]

    use std::path::PathBuf;
    use std::sync::Mutex;

    use block2::RcBlock;
    use objc2_app_kit::NSImage;
    use objc2_foundation::NSError;
    use objc2_web_kit::WKWebView;
    use tauri::WebviewWindow;

    type Done = Box<dyn FnOnce(Result<(), String>) + Send + 'static>;

    pub fn take(win: &WebviewWindow, out: PathBuf, done: Done) -> Result<(), String> {
        let done = Mutex::new(Some(done));
        win.with_webview(move |pw| {
            let ptr = pw.inner().cast::<WKWebView>();
            if ptr.is_null() {
                if let Some(d) = done.lock().ok().and_then(|mut g| g.take()) {
                    d(Err("WebView unavailable".into()));
                }
                return;
            }
            // SAFETY: wry が渡す macOS の WebView は WKWebView。この閉包は UI のスレッドで、WebView が生きている間に呼ばれる
            let wv: &WKWebView = unsafe { &*ptr };
            let out2 = out.clone();
            let block = RcBlock::new(move |img: *mut NSImage, _err: *mut NSError| {
                let Some(d) = done.lock().ok().and_then(|mut g| g.take()) else {
                    return;
                };
                // SAFETY: WebKit が渡す NSImage（失敗のときは null）。この呼び出しの間だけ借りる
                let tiff = unsafe { img.as_ref() }
                    .and_then(|i| i.TIFFRepresentation())
                    .map(|d| d.to_vec());
                let out3 = out2.clone();
                std::thread::spawn(move || d(write_png(tiff, &out3)));
            });
            // SAFETY: 設定は無し（窓の全体）。block は WebKit が保持する
            unsafe { wv.takeSnapshotWithConfiguration_completionHandler(None, &block) };
        })
        .map_err(|e| e.to_string())
    }

    fn write_png(tiff: Option<Vec<u8>>, out: &std::path::Path) -> Result<(), String> {
        let tiff = tiff.ok_or("Snapshot failed: no NSImage")?;
        let tmp = out.with_extension("tiff");
        std::fs::write(&tmp, tiff).map_err(|e| e.to_string())?;
        let st = std::process::Command::new("sips")
            .args(["-s", "format", "png"])
            .arg(&tmp)
            .arg("--out")
            .arg(out)
            .output()
            .map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(&tmp);
        if st.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&st.stderr).into_owned())
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use std::path::PathBuf;
    use tauri::WebviewWindow;

    pub fn take(
        _win: &WebviewWindow,
        _out: PathBuf,
        _done: Box<dyn FnOnce(Result<(), String>) + Send + 'static>,
    ) -> Result<(), String> {
        Err("Snapshots are unavailable on this operating system".into())
    }
}
