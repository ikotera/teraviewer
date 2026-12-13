//! dict_link（S12）の試験: 問い合わせ・答えの確かめ、本物の Unix ソケットでの往復、壊れた入力、時間切れ、入切、
//! フォルダの権限と残ったソケットの掃除。
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

/// 試験ごとの一時フォルダ（ソケットのパスは 104 バイトまでなので短く）。
fn tmp(name: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let base = std::env::temp_dir().join(format!(
        "tvdl-{}-{}-{}",
        std::process::id(),
        name,
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    base
}

/// 決まった答えを返す偽物（待ち時間を指定できる）。
struct Fake {
    delay: Duration,
    calls: AtomicUsize,
}
impl Resolver for Fake {
    fn word_at(&self, req: Request, deadline: Instant) -> Value {
        self.calls.fetch_add(1, Ordering::Relaxed);
        // 本物と同じく、締め切りまでに答えが来なければ時間切れ
        let (tx, rx) = std::sync::mpsc::channel();
        let d = self.delay;
        std::thread::spawn(move || {
            std::thread::sleep(d);
            let _ = tx.send(());
        });
        if rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .is_err()
        {
            return error("timeout");
        }
        json!({"v": VERSION, "status": "word", "text": "hello world", "start": 0, "end": 5, "word": "hello",
               "rect": [req.x, req.y, 1.0, 1.0]})
    }
}

fn link(dir: &Path, delay_ms: u64, on: bool) -> (DictLink, Arc<Fake>) {
    let fake = Arc::new(Fake {
        delay: Duration::from_millis(delay_ms),
        calls: AtomicUsize::new(0),
    });
    let l = DictLink::new(dir.join(DIR_NAME), fake.clone(), on, None);
    (l, fake)
}

fn ask(path: &Path, line: &[u8]) -> String {
    let mut s = UnixStream::connect(path).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    s.write_all(line).unwrap();
    // 送り終わりを知らせる（改行の無い行も「届いた」とわかる）
    let _ = s.shutdown(std::net::Shutdown::Write);
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    out
}

#[test]
fn parse_request_accepts_only_word_at_v1() {
    assert_eq!(
        parse_request(br#"{"v":1,"op":"word_at","x":10.5,"y":-3}"#),
        Ok(Request { x: 10.5, y: -3.0 })
    );
    for bad in [
        &br#"{"v":2,"op":"word_at","x":1,"y":1}"#[..],
        br#"{"v":1,"op":"read_book","x":1,"y":1}"#,
        br#"{"v":1,"op":"word_at","x":1}"#,
        br#"{"v":1,"op":"word_at","x":"1","y":1}"#,
        br#"{"v":1,"op":"word_at","x":1e9,"y":1}"#,
        br#"[1,2]"#,
        b"not json",
        b"",
    ] {
        assert!(parse_request(bad).is_err(), "{}", String::from_utf8_lossy(bad));
    }
    let long = format!(
        r#"{{"v":1,"op":"word_at","x":1,"y":1,"pad":"{}"}}"#,
        "a".repeat(MAX_REQUEST)
    );
    assert!(parse_request(long.as_bytes()).is_err());
}

#[test]
fn sanitize_js_checks_shape_and_maps_rect() {
    let ok = r#"{"status":"word","text":"吾輩は猫である","start":3,"end":4,"word":"猫","lang":"ja","vertical":true,
                 "ruby":"ねこ","source":"epub","rect":[10,20,5,6]}"#;
    let v = sanitize_js(ok, |r| [r[0] + 100.0, r[1] + 200.0, r[2] * 2.0, r[3] * 2.0]);
    assert_eq!(v["status"], "word");
    assert_eq!(v["word"], "猫");
    assert_eq!((v["start"].as_u64(), v["end"].as_u64()), (Some(3), Some(4)));
    assert_eq!(v["lang"], "ja");
    assert_eq!(v["vertical"], true);
    assert_eq!(v["ruby"], "ねこ");
    assert_eq!(v["source"], "epub");
    assert_eq!(v["rect"], json!([110.0, 220.0, 10.0, 12.0]));
    assert_eq!(v["v"], VERSION);

    let id = |r: [f64; 4]| r;
    for (bad, why) in [
        (r#"{"status":"word","text":"abc","start":0,"end":1,"word":"b"}"#, "単語が文脈と合わない"),
        (r#"{"status":"word","text":"abc","start":2,"end":1,"word":""}"#, "範囲が逆"),
        (r#"{"status":"word","text":"abc","start":0,"end":9,"word":"abc"}"#, "範囲の外"),
        (r#"{"status":"word","text":"","start":0,"end":0,"word":""}"#, "空の文脈"),
        (r#"{"status":"word","start":0,"end":1,"word":"a"}"#, "文脈なし"),
        (r#"{"status":"steal"}"#, "知らない状態"),
        ("<html>", "JSON でない"),
        ("null", "null"),
    ] {
        assert_eq!(sanitize_js(bad, id)["status"], "error", "{why}");
    }
    let huge = format!(
        r#"{{"status":"word","text":"{}","start":0,"end":1,"word":"a"}}"#,
        "a".repeat(MAX_TEXT_CHARS + 1)
    );
    assert_eq!(sanitize_js(&huge, id)["status"], "error", "長すぎる文脈");
    assert_eq!(sanitize_js(r#"{"status":"none"}"#, id), status("none"));
    assert_eq!(sanitize_js(r#"{"status":"no_text"}"#, id), status("no_text"));
    // 余計な・おかしな項目は落とす（外へ渡さない）
    let v = sanitize_js(
        r#"{"status":"word","text":"ab","start":0,"end":2,"word":"ab","lang":"<script>","source":"x",
             "rect":[1,2,3],"secret":"page text"}"#,
        id,
    );
    assert_eq!(v["status"], "word");
    for k in ["lang", "source", "rect", "secret"] {
        assert!(v.get(k).is_none(), "{k}");
    }
}

#[test]
fn server_round_trip_and_bad_input() {
    let dir = tmp("rt");
    let (l, fake) = link(&dir, 0, true);
    let path = l.socket_path().expect("listening");
    // 権限: フォルダ 0700・ソケット 0600
    let dm = std::fs::metadata(dir.join(DIR_NAME)).unwrap().permissions().mode() & 0o777;
    let sm = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!((dm, sm), (0o700, 0o600));

    let out = ask(&path, b"{\"v\":1,\"op\":\"word_at\",\"x\":3,\"y\":4}\n");
    let v: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(v["word"], "hello");
    assert_eq!(v["rect"], json!([3.0, 4.0, 1.0, 1.0]));
    assert!(out.ends_with('\n'));

    // 壊れた入力には error を返し、resolver は呼ばない
    let before = fake.calls.load(Ordering::Relaxed);
    for bad in [&b"garbage\n"[..], b"{\"v\":9}\n", b"{\"v\":1,\"op\":\"word_at\",\"x\":1,\"y\":1}"] {
        let v: Value = serde_json::from_str(ask(&path, bad).trim()).unwrap();
        assert_eq!(v["status"], "error");
    }
    // 上限を超える行
    let mut long = vec![b'a'; MAX_REQUEST + 50];
    long.push(b'\n');
    let v: Value = serde_json::from_str(ask(&path, &long).trim()).unwrap();
    assert_eq!(v["status"], "error");
    assert_eq!(fake.calls.load(Ordering::Relaxed), before);

    // 何も送らない接続は時間切れで閉じ、後の問い合わせを止めない
    let idle = UnixStream::connect(&path).unwrap();
    let t = Instant::now();
    let out = ask(&path, b"{\"v\":1,\"op\":\"word_at\",\"x\":1,\"y\":1}\n");
    assert!(out.contains("hello"));
    assert!(t.elapsed() < Duration::from_millis(1000), "{:?}", t.elapsed());
    drop(idle);
    drop(l);
    assert!(!path.exists(), "閉じたらソケットを消す");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn server_times_out_slow_page() {
    let dir = tmp("slow");
    let (l, _) = link(&dir, 400, true);
    let path = l.socket_path().unwrap();
    let t = Instant::now();
    let v: Value = serde_json::from_str(
        ask(&path, b"{\"v\":1,\"op\":\"word_at\",\"x\":1,\"y\":1}\n").trim(),
    )
    .unwrap();
    assert_eq!(v["status"], "error");
    assert_eq!(v["error"], "timeout");
    assert!(t.elapsed() < Duration::from_millis(300), "{:?}", t.elapsed());
    drop(l);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn disable_removes_socket_and_enable_restores() {
    let dir = tmp("onoff");
    let (l, _) = link(&dir, 0, false);
    assert!(l.socket_path().is_none(), "切ってあれば口を作らない");
    l.set_enabled(true);
    let path = l.socket_path().unwrap();
    assert!(path.exists());
    l.set_enabled(false);
    assert!(!path.exists());
    assert!(UnixStream::connect(&path).is_err());
    l.set_enabled(true);
    let out = ask(&l.socket_path().unwrap(), b"{\"v\":1,\"op\":\"word_at\",\"x\":1,\"y\":1}\n");
    assert!(out.contains("hello"));
    drop(l);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prepare_dir_refuses_symlink_and_fixes_mode() {
    let dir = tmp("dir");
    let d = dir.join("d");
    prepare_dir(&d).unwrap();
    assert_eq!(std::fs::metadata(&d).unwrap().permissions().mode() & 0o777, 0o700);
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
    prepare_dir(&d).unwrap();
    assert_eq!(std::fs::metadata(&d).unwrap().permissions().mode() & 0o777, 0o700);
    let link = dir.join("ln");
    std::os::unix::fs::symlink(&d, &link).unwrap();
    assert!(prepare_dir(&link).is_err(), "シンボリックリンクは使わない");
    let file = dir.join("f");
    std::fs::write(&file, b"x").unwrap();
    assert!(prepare_dir(&file).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn clean_stale_removes_only_dead_pid_sockets() {
    let dir = tmp("stale");
    let me = dir.join(format!("{}.sock", std::process::id()));
    let dead = dir.join("999999.sock"); // 存在しないはずの pid
    let other = dir.join("notes.txt");
    for p in [&me, &dead, &other] {
        std::fs::write(p, b"").unwrap();
    }
    clean_stale(&dir);
    assert!(me.exists() && other.exists());
    assert!(!dead.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(target_os = "macos")]
#[test]
fn base_dir_is_private_user_temp() {
    use std::os::unix::fs::MetadataExt;
    let d = base_dir().expect("user temp dir");
    let m = std::fs::metadata(&d).unwrap();
    assert!(m.is_dir());
    assert_eq!(m.uid(), my_uid());
    assert_eq!(m.mode() & 0o077, 0, "ほかの人が入れない");
    // ソケットのパスが 104 バイトに収まる
    assert!(d.join(DIR_NAME).join("4194304.sock").as_os_str().len() < 104);
}
