//! tv-app の Rust 側（画面のコマンドが呼ぶ中身）の単体テスト。素材（画像のフォルダの本）はテストの中で作り、
//! データの場所は一時フォルダにする（利用者のライブラリには触れない）。
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::books::{ListQuery, is_sorted_by};
use crate::core::AppCore;
use crate::covers::{CoverResponse, parse_cover_path};
use crate::scan::{ScanEvent, ScanService, ScanTarget};
use crate::state::{EnvOverrides, SortKey};

struct Tmp(PathBuf);
impl Tmp {
    fn new(name: &str) -> Self {
        let d = std::env::temp_dir().join(format!(
            "tv-app-test-{name}-{}-{}",
            std::process::id(),
            tv_core::fsutil::random_hex(4)
        ));
        std::fs::create_dir_all(&d).unwrap();
        Self(d)
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn jpeg(w: u16, h: u16, seed: u8) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(usize::from(w) * usize::from(h) * 3);
    for y in 0..h {
        for x in 0..w {
            rgb.extend_from_slice(&[(x as u8).wrapping_add(seed), (y as u8) ^ seed, seed]);
        }
    }
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, 80)
        .encode(&rgb, w, h, jpeg_encoder::ColorType::Rgb)
        .unwrap();
    out
}

/// 画像のフォルダの本 3 冊（ページ数＝大きさが違う）、表紙の作れない本、PDF もどき。
fn make_books(root: &Path) {
    for (name, pages, seed) in [
        ("漫画 第10巻", 3u8, 1u8),
        ("漫画 第2巻", 1, 2),
        ("Alpha", 2, 3),
    ] {
        let d = root.join(name);
        std::fs::create_dir_all(&d).unwrap();
        for i in 0..pages {
            std::fs::write(d.join(format!("{:03}.jpg", i + 1)), jpeg(60, 90, seed + i)).unwrap();
        }
    }
    let bad = root.join("壊れた本");
    std::fs::create_dir_all(&bad).unwrap();
    std::fs::write(bad.join("001.jpg"), b"not a jpeg at all").unwrap();
    std::fs::write(root.join("資料.pdf"), b"%PDF-1.7\n% not really\n").unwrap();
}

fn core_with_books(t: &Tmp) -> AppCore {
    let books = t.0.join("books");
    make_books(&books);
    let core = AppCore::open(&t.0.join("data"), EnvOverrides::default(), None).unwrap();
    core.add_folder(&books).unwrap();
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    assert!(core.scan.start(Arc::new(move |e| {
        let _ = tx.lock().unwrap().send(e);
    })));
    core.scan.wait();
    let evs: Vec<ScanEvent> = rx.try_iter().collect();
    assert!(
        matches!(evs.last(), Some(ScanEvent::Done { found: 5, .. })),
        "{evs:?}"
    );
    core
}

fn q(section: &str, sort: SortKey, reverse: bool, text: Option<&str>) -> ListQuery {
    ListQuery {
        section: section.into(),
        text: text.map(str::to_string),
        sort,
        reverse,
    }
}

fn titles(core: &AppCore, query: &ListQuery) -> Vec<String> {
    core.list_books(query)
        .unwrap()
        .books
        .into_iter()
        .map(|b| b.title)
        .collect()
}

#[test]
fn list_sorts_filters_and_sections() {
    let t = Tmp::new("list");
    let core = core_with_books(&t);
    // 題名は自然順（第2巻 < 第10巻）
    assert_eq!(
        titles(&core, &q("all", SortKey::Title, false, None)),
        ["Alpha", "壊れた本", "漫画 第2巻", "漫画 第10巻", "資料"]
    );
    let rev = titles(&core, &q("all", SortKey::Title, true, None));
    assert_eq!(rev.first().map(String::as_str), Some("資料"));
    // 大きさ・種類は安定な並べ替え（同じ値は題名の順）
    for key in [SortKey::Size, SortKey::Kind, SortKey::Added] {
        let r = core.list_books(&q("all", key, false, None)).unwrap();
        assert!(is_sorted_by(&r.books, key), "{key:?}");
        assert_eq!((r.total, r.books.len()), (5, 5));
    }
    let kinds: Vec<&str> = core
        .list_books(&q("all", SortKey::Kind, false, None))
        .unwrap()
        .books
        .iter()
        .map(|b| b.kind)
        .collect();
    assert_eq!(kinds, ["folder", "folder", "folder", "folder", "pdf"]);
    // 検索（NFKC・大文字小文字を同一視）。total は絞り込みの前
    let r = core
        .list_books(&q("all", SortKey::Title, false, Some("ＡＬＰＨＡ")))
        .unwrap();
    assert_eq!((r.books.len(), r.total), (1, 5));
    assert_eq!(r.books[0].title, "Alpha");
    // フォルダの項目
    let fid = core.folders().unwrap()[0].id;
    assert_eq!(
        core.list_books(&q(&format!("folder:{fid}"), SortKey::Title, false, None))
            .unwrap()
            .books
            .len(),
        5
    );
    assert!(
        core.list_books(&q("folder:999", SortKey::Title, false, None))
            .unwrap()
            .books
            .is_empty()
    );
    // 最近読んだ本: まだ無い
    assert!(
        core.list_books(&q("recent", SortKey::Title, false, None))
            .unwrap()
            .books
            .is_empty()
    );
}

#[test]
fn open_book_records_opened_and_recent_is_newest_first() {
    let t = Tmp::new("open");
    let core = core_with_books(&t);
    let all = core
        .list_books(&q("all", SortKey::Title, false, None))
        .unwrap()
        .books;
    let a = all.iter().find(|b| b.title == "Alpha").unwrap();
    let b = all.iter().find(|b| b.title == "漫画 第2巻").unwrap();
    let info = core.open_book(a.row).unwrap();
    assert_eq!((info.title.as_str(), info.kind), ("Alpha", "folder"));
    assert!(info.path.ends_with("Alpha"));
    std::thread::sleep(Duration::from_millis(5));
    core.open_book(b.row).unwrap();
    // 「最近読んだ本」は開いた本だけ、最近読んだ順（並べ方の指定に依らない）
    let r = core
        .list_books(&q("recent", SortKey::Size, true, None))
        .unwrap();
    let names: Vec<&str> = r.books.iter().map(|b| b.title.as_str()).collect();
    assert_eq!(names, ["漫画 第2巻", "Alpha"]);
    assert_eq!((r.sort, r.reverse), (SortKey::Opened, false));
    assert!(r.books[0].opened >= r.books[1].opened);
    // 無い行は失敗
    assert!(core.open_book(999_999).is_err());
}

#[test]
fn covers_are_made_on_request_and_validated() {
    let t = Tmp::new("cover");
    let core = core_with_books(&t);
    let all = core
        .list_books(&q("all", SortKey::Title, false, None))
        .unwrap()
        .books;
    assert!(all.iter().all(|b| b.cover == 0), "まだ作っていない");
    let alpha = all.iter().find(|b| b.title == "Alpha").unwrap();
    let bad = all.iter().find(|b| b.title == "壊れた本").unwrap();
    // その場で作って返す（JPEG）
    let CoverResponse::Jpeg(bytes) = core.covers.answer_now(&format!("/{}", alpha.id)) else {
        panic!("表紙が返らない")
    };
    assert_eq!(&bytes[..2], &[0xFF, 0xD8]);
    // 2 回目はキャッシュから同じもの（拡張子つきの形も受ける）
    assert_eq!(
        core.covers.answer_now(&format!("/{}.jpg", alpha.id)),
        CoverResponse::Jpeg(bytes)
    );
    // 表紙なし → 404 で、一覧には「表紙なし」と出る
    assert_eq!(
        core.covers.answer_now(&format!("/{}", bad.id)),
        CoverResponse::NoCover
    );
    let after = core
        .list_books(&q("all", SortKey::Title, false, None))
        .unwrap()
        .books;
    let cov = |t: &str| after.iter().find(|b| b.title == t).unwrap().cover;
    assert_eq!(
        (cov("Alpha"), cov("壊れた本"), cov("漫画 第2巻")),
        (1, 2, 0)
    );
    // ライブラリに無い ID・ID でないパス
    assert_eq!(
        core.covers
            .answer_now("/q1-0123456789abcdef0123456789abcdef"),
        CoverResponse::NotFound
    );
    for bad_path in [
        "/",
        "/../library.sqlite3",
        "/q1-0123456789ABCDEF0123456789ABCDEF",
        "/covers/q1-0123456789abcdef0123456789abcdef",
        "/q1-0123456789abcdef0123456789abcde%66",
    ] {
        assert_eq!(parse_cover_path(bad_path), None, "{bad_path}");
        assert_eq!(core.covers.answer_now(bad_path), CoverResponse::BadRequest);
        assert_eq!(CoverResponse::BadRequest.status(), 400);
    }
}

#[test]
fn cover_requests_are_answered_on_worker_threads() {
    let t = Tmp::new("cover-async");
    let core = core_with_books(&t);
    let all = core
        .list_books(&q("all", SortKey::Title, false, None))
        .unwrap()
        .books;
    let (tx, rx) = mpsc::channel();
    for b in &all {
        let tx = tx.clone();
        let title = b.title.clone();
        core.covers.request(
            &format!("/{}", b.id),
            Box::new(move |r| tx.send((title, r)).unwrap()),
        );
    }
    let mut got = std::collections::HashMap::new();
    for _ in 0..all.len() {
        let (title, r) = rx.recv_timeout(Duration::from_secs(20)).unwrap();
        got.insert(title, r.status());
    }
    assert_eq!(got["Alpha"], 200);
    assert_eq!(got["漫画 第10巻"], 200);
    assert_eq!(got["壊れた本"], 404);
    assert_eq!(got["資料"], 404, "PDF を読む仕組みが無いので表紙なし");
    assert_eq!(core.covers.pending(), 0);
}

#[test]
fn folders_add_remove_and_reject_files() {
    let t = Tmp::new("folders");
    let core = core_with_books(&t);
    let f = core.folders().unwrap();
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].name, "books");
    assert!(!f[0].missing);
    // 同じフォルダは 1 つ
    assert_eq!(core.add_folder(&t.0.join("books")).unwrap().id, f[0].id);
    // ファイルはフォルダとして加えない
    assert!(core.add_folder(&t.0.join("books/資料.pdf")).is_err());
    // 外すと本の行が消える（本のファイルは残る）
    assert!(core.remove_folder(f[0].id, false).unwrap().removed);
    assert!(core.folders().unwrap().is_empty());
    let r = core
        .list_books(&q("all", SortKey::Title, false, None))
        .unwrap();
    assert_eq!((r.books.len(), r.total), (0, 0));
    assert!(t.0.join("books/資料.pdf").is_file());
}

#[test]
fn scan_service_reports_progress_runs_again_and_cancels() {
    let t = Tmp::new("scan");
    let books = t.0.join("books");
    make_books(&books);
    // 本を増やす（進み具合が出るように）
    for i in 0..40 {
        let d = books.join(format!("追加 {i:02}"));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("001.jpg"), jpeg(40, 60, i)).unwrap();
    }
    let data = t.0.join("data");
    let core = AppCore::open(&data, EnvOverrides::default(), None).unwrap();
    core.add_folder(&books).unwrap();
    let svc = ScanService::new(&data, None);
    let (tx, rx) = mpsc::channel();
    let tx = Arc::new(Mutex::new(tx));
    let emit = {
        let tx = Arc::clone(&tx);
        Arc::new(move |e: ScanEvent| {
            let _ = tx.lock().unwrap().send(e);
        })
    };
    assert!(svc.start(emit.clone()));
    // 走っている間に頼むと、終わった後にもう 1 回走る
    let second = svc.start(emit.clone());
    svc.wait();
    let evs: Vec<ScanEvent> = rx.try_iter().collect();
    let dones: Vec<&ScanEvent> = evs
        .iter()
        .filter(|e| matches!(e, ScanEvent::Done { .. }))
        .collect();
    assert!(matches!(evs.first(), Some(ScanEvent::Started { folder_id: None, .. })));
    assert!(evs.iter().any(|e| matches!(e, ScanEvent::Progress { .. })));
    if second {
        // 1 回目が start の前に終わっていた（速い Mac）。2 回目は差分で全部「変わらず」
        assert_eq!(dones.len(), 1);
    } else {
        assert_eq!(dones.len(), 2, "{evs:?}");
    }
    assert!(matches!(
        dones[0],
        ScanEvent::Done {
            found: 45,
            added: 45,
            cancelled: false,
            ..
        }
    ));
    assert!(!svc.is_running());

    // 中止: 始めてすぐ止める（途中まで保存。走り直しもしない）
    std::fs::remove_file(data.join(tv_core::library::DB_FILE)).ok();
    let core2 = AppCore::open(&t.0.join("data2"), EnvOverrides::default(), None).unwrap();
    core2.add_folder(&books).unwrap();
    let svc2 = ScanService::new(&t.0.join("data2"), None);
    assert!(svc2.start(emit.clone()));
    let restarted = svc2.start(emit);
    svc2.cancel();
    svc2.wait();
    let evs: Vec<ScanEvent> = rx.try_iter().collect();
    let dones: Vec<&ScanEvent> = evs
        .iter()
        .filter(|e| matches!(e, ScanEvent::Done { .. }))
        .collect();
    // 2 回目の start が 1 回目の終わった後だった（速い Mac）ときだけ 2 回
    assert_eq!(
        dones.len(),
        if restarted { 2 } else { 1 },
        "中止したら走り直さない: {evs:?}"
    );
    assert!(!svc2.is_running());
}

#[test]
fn ui_state_is_kept_in_data_dir() {
    let t = Tmp::new("state");
    let data = t.0.join("data");
    let core = AppCore::open(&data, EnvOverrides::default(), None).unwrap();
    core.state.update(|s| s.view = crate::state::ViewMode::List);
    core.state.flush().unwrap();
    drop(core);
    let core = AppCore::open(&data, EnvOverrides::default(), None).unwrap();
    assert_eq!(core.state.get().view, crate::state::ViewMode::List);
    assert!(data.join(crate::state::STATE_FILE).is_file());
}

/// S10: 本物の SMB サーバー（ローカルの試験用 Samba。crates/tv-smb/tests/live.rs の冒頭の手順で立て、見本の本を
/// 置いておく）で「Connect to Server」→ 走査 → 本を開く、を AppCore で通す。既定では動かさない:
///
/// ```sh
/// TV_SMB_TEST_URL="smb://$(whoami)@127.0.0.1:4455/authshare/s10" TV_SMB_TEST_PASSWORD_FILE=$D/testpass.txt \
///   cargo test -j 4 -p tv-app smb_connect_scan_open -- --ignored --nocapture
/// ```
///
/// パスワードは覚えない（キーチェーンに書かない）で試す。
#[test]
#[ignore = "本物の SMB サーバーが要る"]
fn smb_connect_scan_open() {
    use crate::remote::{ConnectFailure, ConnectRequest};
    let Ok(url) = std::env::var("TV_SMB_TEST_URL") else {
        eprintln!("TV_SMB_TEST_URL が無いので飛ばす");
        return;
    };
    let pw = std::env::var("TV_SMB_TEST_PASSWORD_FILE")
        .map(|f| std::fs::read_to_string(f).unwrap().trim().to_string())
        .unwrap_or_default();
    let named = tv_smb::SmbUrl::parse(&url).unwrap().user.is_some();
    let t = Tmp::new("smb-app");
    let core = AppCore::open(&t.0.join("data"), EnvOverrides::default(), None).unwrap();
    if named {
        let bad = core.connect_server(&ConnectRequest {
            url: url.clone(),
            password: "wrong-password".into(),
            ..ConnectRequest::default()
        });
        assert_eq!(bad.err(), Some(ConnectFailure::Auth));
    }
    let t0 = std::time::Instant::now();
    let f = core
        .connect_server(&ConnectRequest {
            url: url.clone(),
            guest: !named,
            password: pw,
            remember: false,
            ..ConnectRequest::default()
        })
        .unwrap();
    eprintln!("connect_server {:?} {:?}", f.remote, t0.elapsed());
    assert!(f.remote && !f.missing);
    let t0 = std::time::Instant::now();
    core.rescan_folder(f.id).unwrap();
    eprintln!("rescan {:?}", t0.elapsed());
    let list = core.list_books(&q("all", SortKey::Title, false, None)).unwrap();
    assert!(!list.books.is_empty());
    for b in &list.books {
        let t0 = std::time::Instant::now();
        let boot = core.open_reader(b.row).unwrap();
        assert!(boot.error.is_none(), "{}: {:?}", b.kind, boot.error);
        assert!(boot.sid.is_some() || boot.epub.is_some() || boot.pdf.is_some());
        eprintln!("open {} pages={} {:?}", b.kind, boot.page_count, t0.elapsed());
    }
    // フォルダを外すと接続も捨てる（本の行が消える）
    assert!(core.remove_folder(f.id, false).unwrap().removed);
}

// ---------------------------------------------------------------- S10a: ライブラリの管理（R-061〜R-064）

/// キーチェーンの代わり（試験で本物のキーチェーンに触れない）。
#[derive(Default)]
struct MemPasswords(Mutex<std::collections::HashMap<String, String>>);

impl crate::remote::PasswordStore for MemPasswords {
    fn get(&self, account: &str) -> Option<String> {
        self.0.lock().unwrap().get(account).cloned()
    }
    fn set(&self, account: &str, password: &str) -> tv_core::Result<()> {
        self.0
            .lock()
            .unwrap()
            .insert(account.into(), password.into());
        Ok(())
    }
    fn delete(&self, account: &str) -> tv_core::Result<()> {
        self.0.lock().unwrap().remove(account);
        Ok(())
    }
}

/// R-061: 外す確認の窓に出すこと（パスワードの選択肢は SMB の名前つきで、同じアカウントのほかのフォルダが無いとき
/// だけ）と、選んだときだけパスワードを消すこと。本のファイルには触れない。
#[test]
fn removing_folders_forgets_passwords_only_when_asked() {
    let t = Tmp::new("remove-pw");
    let books = t.0.join("books");
    make_books(&books);
    let data = t.0.join("data");
    let pw = Arc::new(MemPasswords::default());
    pw.set_for_test("alice@nas", "secret");
    pw.set_for_test("bob@nas", "other");
    let core = AppCore::open_with_passwords(
        &data,
        EnvOverrides::default(),
        None,
        Arc::clone(&pw) as Arc<dyn crate::remote::PasswordStore>,
    )
    .unwrap();
    let local = core.add_folder(&books).unwrap();
    let lib = tv_core::library::Library::open(&data).unwrap();
    let a1 = lib.add_remote_folder("smb://alice@nas/share/books").unwrap();
    let a2 = lib.add_remote_folder("smb://alice@nas/share/comics").unwrap();
    let guest = lib.add_remote_folder("smb://nas/public").unwrap();
    drop(lib);

    let info = core.removal_info(local.id).unwrap().unwrap();
    assert_eq!((info.name.as_str(), info.remote, info.account.as_deref()), ("books", false, None));
    let info = core.removal_info(guest.id).unwrap().unwrap();
    assert!(info.remote && info.account.is_none(), "{info:?}");
    // 同じアカウントのフォルダがほかにあると、パスワードを消す選択肢を出さない
    assert_eq!(core.removal_info(a1.id).unwrap().unwrap().account, None);
    assert!(core.removal_info(9999).unwrap().is_none());

    // 既定（Remove）: パスワードは残す
    let r = core.remove_folder(a2.id, false).unwrap();
    assert_eq!((r.removed, r.password_deleted), (true, false));
    assert!(pw.has("alice@nas"));
    // 残った 1 つには選択肢が出る。「Remove and Delete Password」で消す（ほかのアカウントには触れない）
    assert_eq!(
        core.removal_info(a1.id).unwrap().unwrap().account.as_deref(),
        Some("alice@nas")
    );
    let r = core.remove_folder(a1.id, true).unwrap();
    assert_eq!((r.removed, r.password_deleted, r.password_failed), (true, true, false));
    assert!(!pw.has("alice@nas"));
    assert!(pw.has("bob@nas"));
    // ゲストのフォルダ・ローカルのフォルダは、消す指定でも何も消さない
    assert!(core.remove_folder(guest.id, true).unwrap().removed);
    assert!(core.remove_folder(local.id, true).unwrap().removed);
    assert!(pw.has("bob@nas"));
    assert!(core.folders().unwrap().is_empty());
    // 本のファイルは残る（PLAN §4.1）
    assert!(books.join("資料.pdf").is_file() && books.join("Alpha/001.jpg").is_file());
    // 無い番号
    assert!(!core.remove_folder(9999, false).unwrap().removed);
}

impl MemPasswords {
    fn set_for_test(&self, a: &str, p: &str) {
        self.0.lock().unwrap().insert(a.into(), p.into());
    }
    fn has(&self, a: &str) -> bool {
        self.0.lock().unwrap().contains_key(a)
    }
}

/// R-063・R-064: 1 つのフォルダだけを走査し、進み具合にそのフォルダの番号と名前が付く。走っている間の頼みは
/// 合わせて後で 1 回走らせる。
#[test]
fn scan_service_scans_only_the_requested_folder() {
    let t = Tmp::new("scan-target");
    let a = t.0.join("Comics");
    let b = t.0.join("Novels");
    make_books(&a);
    make_books(&b);
    let data = t.0.join("data");
    let core = AppCore::open(&data, EnvOverrides::default(), None).unwrap();
    let fa = core.add_folder(&a).unwrap();
    let fb = core.add_folder(&b).unwrap();
    let svc = ScanService::new(&data, None);
    let (tx, rx) = mpsc::channel();
    let tx = Arc::new(Mutex::new(tx));
    let emit = {
        let tx = Arc::clone(&tx);
        Arc::new(move |e: ScanEvent| {
            let _ = tx.lock().unwrap().send(e);
        })
    };
    assert!(svc.start_target(ScanTarget::folder(fa.id), emit.clone()));
    svc.wait();
    let evs: Vec<ScanEvent> = rx.try_iter().collect();
    assert!(
        matches!(&evs[0], ScanEvent::Started { folders: 1, folder_id: Some(id), folder_name: Some(n) } if *id == fa.id && n == "Comics"),
        "{evs:?}"
    );
    assert!(evs.iter().all(|e| match e {
        ScanEvent::Progress { folder_id, folder_name, .. } => *folder_id == fa.id && folder_name == "Comics",
        _ => true,
    }));
    assert!(
        matches!(evs.last(), Some(ScanEvent::Done { found: 5, added: 5, folder_id: Some(id), .. }) if *id == fa.id),
        "{evs:?}"
    );
    // Novels はまだ走査していない
    let novels = core
        .list_books(&q(&format!("folder:{}", fb.id), SortKey::Title, false, None))
        .unwrap();
    assert_eq!(novels.total, 5, "total は全部の数");
    assert!(novels.books.is_empty(), "Novels の本はまだ無い");

    // Finder で消した本は次の走査で一覧から消える（R-062）。「All」の走査は全部
    std::fs::remove_dir_all(a.join("Alpha")).unwrap();
    assert!(svc.start(emit.clone()));
    svc.wait();
    let evs: Vec<ScanEvent> = rx.try_iter().collect();
    assert!(matches!(&evs[0], ScanEvent::Started { folders: 2, folder_id: None, .. }), "{evs:?}");
    assert!(
        matches!(evs.last(), Some(ScanEvent::Done { removed: 1, added: 5, unreachable: 0, folder_id: None, .. })),
        "{evs:?}"
    );
    let titles_a = titles(&core, &q(&format!("folder:{}", fa.id), SortKey::Title, false, None));
    assert!(!titles_a.iter().any(|t| t == "Alpha"), "{titles_a:?}");

    // フォルダごと無い（外付けのディスクを外した）: 消さず Unavailable
    std::fs::rename(&b, t.0.join("away")).unwrap();
    assert!(svc.start_target(ScanTarget::folder(fb.id), emit.clone()));
    svc.wait();
    let evs: Vec<ScanEvent> = rx.try_iter().collect();
    assert!(
        matches!(evs.last(), Some(ScanEvent::Done { removed: 0, unavailable: 5, unreachable: 1, errors: 0, .. })),
        "{evs:?}"
    );
    let f = core.folders().unwrap();
    assert!(f.iter().any(|x| x.id == fb.id && x.missing));
    let nov = core
        .list_books(&q(&format!("folder:{}", fb.id), SortKey::Title, false, None))
        .unwrap();
    assert_eq!(nov.books.len(), 5);
    assert!(nov.books.iter().all(|b| b.missing));
}

#[test]
fn scan_targets_merge_and_sections_map_to_folders() {
    assert_eq!(
        ScanTarget::folder(1).merge(ScanTarget::folder(2)),
        ScanTarget::Folders(vec![1, 2])
    );
    assert_eq!(
        ScanTarget::folder(1).merge(ScanTarget::folder(1)),
        ScanTarget::Folders(vec![1])
    );
    assert_eq!(ScanTarget::folder(1).merge(ScanTarget::All), ScanTarget::All);
    assert_eq!(ScanTarget::All.merge(ScanTarget::folder(3)), ScanTarget::All);
    assert_eq!(crate::state::section_folder("folder:7"), Some(7));
    assert_eq!(crate::state::section_folder("all"), None);
    assert_eq!(crate::state::section_folder("recent"), None);
    assert_eq!(crate::state::section_folder("folder:0"), None);
    assert_eq!(crate::state::section_folder("folder:x"), None);
}

#[test]
fn version_comes_from_workspace() {
    assert_eq!(crate::VERSION, tv_core::VERSION);
}

// ---------------------------------------------------------------- S6: 読書の窓（画像の本）

use crate::core::SettingsPatch;
use crate::reader::{self, PageResponse, ReaderService, compute_layout, parse_request};
use tv_core::pages::{PageSource, WireFormat};
use tv_core::record::{Locator, PageLayout, ReadingDirection};

fn row_of(core: &AppCore, title: &str) -> i64 {
    core.list_books(&q("all", SortKey::Title, false, None))
        .unwrap()
        .books
        .into_iter()
        .find(|b| b.title == title)
        .unwrap()
        .row
}

#[test]
fn open_reader_makes_session_for_image_books_only() {
    let t = Tmp::new("reader-open");
    let core = core_with_books(&t);
    let row = row_of(&core, "漫画 第10巻");
    let boot = core.open_reader(row).unwrap();
    let sid = boot.sid.expect("画像の本は窓の本を作る");
    assert_eq!((boot.page_count, boot.start_page), (3, 0));
    // 最初のページの近くの寸法は先に読んである
    assert_eq!(boot.dims, vec![Some((60, 90)); 3]);
    let s = boot.settings.unwrap();
    assert_eq!(s.layout, None, "既定は自動");
    assert_eq!(s.direction, ReadingDirection::Rtl);
    assert!(s.cover_single && !s.crop);
    assert!(core.reader.session(sid).is_some());
    // PDF の形をしていない PDF は窓の本を作らず、理由を返す（本物の PDF は pdf_tests.rs）
    let pdf = row_of(&core, "資料");
    let b = core.open_reader(pdf).unwrap();
    assert!(b.sid.is_none() && b.error.is_some(), "{:?}", b.error);
    // 壊れた本は理由を返す（窓は開ける）
    let bad = row_of(&core, "壊れた本");
    let b = core.open_reader(bad).unwrap();
    assert!(b.sid.is_some() || b.error.is_some());
    core.reader.close_session(sid);
    assert!(core.reader.session(sid).is_none());
}

#[test]
fn layout_follows_settings_and_window_shape() {
    let t = Tmp::new("reader-layout");
    let core = core_with_books(&t);
    let row = row_of(&core, "漫画 第10巻");
    let sid = core.open_reader(row).unwrap().sid.unwrap();
    // 自動・横長の窓 → 見開き。表紙は単独、右開きなら画面の左に次のページ
    let l = core
        .reader_layout(sid, 1400.0, 900.0, 9 << 20, None)
        .unwrap();
    assert_eq!(l.layout, "spread");
    assert_eq!(l.spreads, vec![vec![0], vec![1, 2]]);
    assert_eq!(l.visual, vec![vec![0], vec![2, 1]]);
    assert_eq!((l.arrow_left, l.arrow_right), (1, -1));
    // 自動・縦長の窓 → 単ページ
    let l = core
        .reader_layout(sid, 700.0, 900.0, 9 << 20, None)
        .unwrap();
    assert_eq!((l.layout, l.spreads.len()), ("single", 3));
    // 左開き・表紙を単独にしない・見開きに固定
    let eff = core
        .save_settings(
            sid,
            &SettingsPatch {
                layout: Some("spread".into()),
                direction: Some("ltr".into()),
                cover_single: Some(false),
                crop: Some(true),
                ..SettingsPatch::default()
            },
        )
        .unwrap();
    assert_eq!(eff.layout, Some(PageLayout::Spread));
    assert!(eff.crop);
    let l = core
        .reader_layout(sid, 700.0, 900.0, 9 << 20, None)
        .unwrap();
    assert_eq!(l.spreads, vec![vec![0, 1], vec![2]]);
    assert_eq!(l.visual, vec![vec![0, 1], vec![2]]);
    assert_eq!((l.arrow_left, l.arrow_right), (-1, 1));
    // 本ごとに保存され、開き直すと戻る
    core.reader.close_session(sid);
    let b = core.open_reader(row).unwrap();
    let s = b.settings.unwrap();
    assert_eq!(
        (s.layout, s.direction, s.cover_single, s.crop),
        (Some(PageLayout::Spread), ReadingDirection::Ltr, false, true)
    );
    // 自動に戻せる・知らない値は断る
    let sid = b.sid.unwrap();
    let eff = core
        .save_settings(
            sid,
            &SettingsPatch {
                layout: Some("auto".into()),
                ..SettingsPatch::default()
            },
        )
        .unwrap();
    assert_eq!(eff.layout, None);
    assert!(
        core.save_settings(
            sid,
            &SettingsPatch {
                direction: Some("up".into()),
                ..SettingsPatch::default()
            }
        )
        .is_err()
    );
    // 連続スクロールは 1 ページずつ
    let l = compute_layout(
        &[Some((60, 90)); 5],
        reader::EffectiveSettings {
            layout: Some(PageLayout::Continuous),
            direction: ReadingDirection::Rtl,
            cover_single: true,
            crop: false,
            crop_pad: tv_core::record::CropPad::default(),
            fill: false,
            adjust: None,
        },
        1400.0,
        900.0,
        1 << 20,
        true,
        None,
    );
    assert_eq!((l.layout, l.spreads.len()), ("continuous", 5));
}

#[test]
fn reading_position_is_saved_and_restored() {
    let t = Tmp::new("reader-pos");
    let core = core_with_books(&t);
    let row = row_of(&core, "漫画 第10巻");
    let b = core.open_reader(row).unwrap();
    let sid = b.sid.unwrap();
    core.save_position(sid, 2, 0.25).unwrap();
    // 範囲の外は最後のページに丸める
    core.save_position(sid, 99, 0.0).unwrap();
    core.save_position(sid, 2, 0.25).unwrap();
    core.reader.close_session(sid);
    let b2 = core.open_reader(row).unwrap();
    assert_eq!((b2.start_page, b2.start_y), (2, 0.25));
    // ライブラリの一覧の進み具合（最後のページで 100%）
    let p = core
        .list_books(&q("all", SortKey::Title, false, None))
        .unwrap()
        .books
        .into_iter()
        .find(|x| x.row == row)
        .unwrap()
        .progress;
    assert_eq!(p, Some(1.0));
    let id = tv_core::bookid::BookId::parse(&b2.info.id).unwrap();
    let lib = tv_core::library::Library::open(&t.0.join("data")).unwrap();
    assert!(matches!(
        lib.position(&id).unwrap().unwrap().locator,
        Locator::Page { page: 2, .. }
    ));
}

#[test]
fn page_requests_are_parsed_strictly() {
    let r = parse_request(
        "/3/7",
        Some("w=800&h=1200&crop=1&fmt=bmp&pri=thumb&cur=5&lo=4&hi=9&seq=12"),
    )
    .unwrap();
    assert_eq!((r.sid, r.page, r.w, r.h), (3, 7, 800, 1200));
    assert!(r.crop && r.thumb);
    assert_eq!(r.fmt, WireFormat::Bmp);
    assert_eq!((r.cur, r.lo, r.hi, r.seq), (5, 4, 9, 12));
    // 既定: RGBA・今＝そのページ
    let r = parse_request("/3/7", Some("w=10&h=10")).unwrap();
    assert_eq!(
        (r.fmt, r.cur, r.lo, r.hi, r.crop),
        (WireFormat::Rgba, 7, 7, 7, false)
    );
    // 枠は 1〜16384 に丸める
    let r = parse_request("/1/0", Some("w=0&h=999999")).unwrap();
    assert_eq!((r.w, r.h), (1, reader::MAX_BOX));
    for (p, q) in [
        ("/1", Some("w=1&h=1")),
        ("/1/2/3", Some("w=1&h=1")),
        ("/x/2", Some("w=1&h=1")),
        ("/1/-2", Some("w=1&h=1")),
        ("/1/2", Some("h=1")),
        ("/1/2", Some("w=1&h=1&fmt=gif")),
        ("/../2", Some("w=1&h=1")),
        ("/1/2", None),
    ] {
        assert!(parse_request(p, q).is_none(), "{p} {q:?}");
    }
}

#[test]
fn page_requests_return_scaled_images() {
    let t = Tmp::new("reader-req");
    let core = core_with_books(&t);
    let row = row_of(&core, "漫画 第10巻");
    let sid = core.open_reader(row).unwrap().sid.unwrap();
    let r = core
        .reader
        .answer_now(&format!("/{sid}/1"), Some("w=30&h=40&fmt=rgba"));
    let PageResponse::Image {
        body,
        mime,
        content,
        full,
        ..
    } = r
    else {
        panic!("{r:?}");
    };
    assert_eq!(mime, "application/octet-stream");
    assert_eq!(&body[..4], b"TVPG");
    let w = u32::from_le_bytes(body[4..8].try_into().unwrap());
    let h = u32::from_le_bytes(body[8..12].try_into().unwrap());
    // 60×90 の元を、枠（30×40 を刻み 64 に切り上げた 64×64）に収める
    assert!(h == 64 && (42..=43).contains(&w), "{w}×{h}");
    assert_eq!(body.len(), 16 + (w * h * 4) as usize);
    assert_eq!(content, (60, 90));
    assert!(!full, "もっと大きく描ける");
    // 大きな枠でも元より大きくしない
    let r = core
        .reader
        .answer_now(&format!("/{sid}/1"), Some("w=3000&h=3000&fmt=jpeg"));
    let PageResponse::Image { mime, full, .. } = r else {
        panic!("{r:?}");
    };
    assert_eq!(mime, "image/jpeg");
    assert!(full);
    assert_eq!(
        core.reader
            .answer_now(&format!("/{sid}/9"), Some("w=30&h=40"))
            .status(),
        404
    );
    assert_eq!(
        core.reader.answer_now("/999/0", Some("w=30&h=40")).status(),
        404
    );
    assert_eq!(core.reader.answer_now("/x", None).status(), 400);
}

/// テスト用: 描くのに時間がかかり、描いた順を覚える本。
struct SlowSource {
    n: usize,
    order: Arc<Mutex<Vec<usize>>>,
}

impl PageSource for SlowSource {
    fn page_count(&self) -> usize {
        self.n
    }
    fn page_size(&self, _i: usize) -> tv_core::Result<(u32, u32)> {
        Ok((10, 10))
    }
    fn render(&self, i: usize, _w: u32, _h: u32) -> tv_core::Result<tv_core::img::DecodedImage> {
        self.order.lock().unwrap().push(i);
        // 最初に描くページ（0・10）は長くかかるようにし、その間に後の要求を積み終える（積むのが遅れると
        // 先に積んだ要求から描いてしまい、順番の試験が時々外れた）
        let ms = if i == 0 || i == 10 { 250 } else { 40 };
        std::thread::sleep(Duration::from_millis(ms));
        Ok(tv_core::img::DecodedImage {
            width: 10,
            height: 10,
            rgba: vec![9; 400],
            source_width: 10,
            source_height: 10,
        })
    }
}

#[test]
fn queue_serves_nearest_first_and_drops_stale_requests() {
    let order = Arc::new(Mutex::new(Vec::new()));
    let svc = ReaderService::with_workers(1);
    let src = Arc::new(SlowSource {
        n: 100,
        order: Arc::clone(&order),
    });
    let id = tv_core::bookid::BookId::parse("q1-00000000000000000000000000000001").unwrap();
    let sess = svc.open_session(1, id, src, Default::default(), 0);
    let (tx, rx) = mpsc::channel::<(usize, u16)>();
    let ask = |page: usize, cur: usize, lo: usize, hi: usize, seq: u64, thumb: bool| {
        let tx = tx.clone();
        svc.request(
            &format!("/{}/{page}", sess.id),
            Some(&format!(
                "w=10&h=10&cur={cur}&lo={lo}&hi={hi}&seq={seq}{}",
                if thumb { "&pri=thumb" } else { "" }
            )),
            Box::new(move |r: PageResponse| {
                let _ = tx.send((page, r.status()));
            }),
        );
    };
    // 0 を描いている間に、サムネイル・先（9・1・5）・前を積む
    ask(0, 0, 0, 10, 1, false);
    std::thread::sleep(Duration::from_millis(10));
    ask(30, 30, 25, 35, 2, true);
    ask(9, 4, 0, 10, 3, false);
    ask(1, 4, 0, 10, 4, false);
    ask(5, 4, 0, 10, 5, false);
    ask(3, 4, 0, 10, 6, false);
    let got: Vec<(usize, u16)> = (0..6)
        .map(|_| rx.recv_timeout(Duration::from_secs(10)).unwrap())
        .collect();
    // 今（4）に近い順で先を優先（5 → 3 → 1 → 9）、本のページの後にサムネイル
    assert_eq!(*order.lock().unwrap(), vec![0, 5, 3, 1, 9, 30]);
    assert!(got.iter().all(|(_, s)| *s == 200), "{got:?}");

    // キーの連打: 先へ飛んだら、範囲の外の古い要求は描かずに 409
    order.lock().unwrap().clear();
    ask(10, 10, 10, 14, 10, false);
    std::thread::sleep(Duration::from_millis(10));
    for (k, p) in [11usize, 12, 13, 14].into_iter().enumerate() {
        ask(p, 10, 10, 14, 11 + k as u64, false);
    }
    ask(60, 60, 60, 62, 20, false);
    ask(61, 60, 60, 62, 21, false);
    let got: Vec<(usize, u16)> = (0..7)
        .map(|_| rx.recv_timeout(Duration::from_secs(10)).unwrap())
        .collect();
    let stale: Vec<usize> = got
        .iter()
        .filter(|(_, s)| *s == 409)
        .map(|(p, _)| *p)
        .collect();
    assert_eq!(stale.len(), 4, "{got:?}");
    assert_eq!(
        *order.lock().unwrap(),
        vec![10, 60, 61],
        "最後の要求を先に描く"
    );
    // 窓を閉じたら残りは 404
    svc.close_session(sess.id);
    ask(62, 60, 60, 62, 30, false);
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), (62, 404));
}

#[test]
fn probing_all_pages_fills_dims() {
    let t = Tmp::new("reader-probe");
    let core = core_with_books(&t);
    let row = row_of(&core, "漫画 第10巻");
    let sid = core.open_reader(row).unwrap().sid.unwrap();
    let s = core.reader.session(sid).unwrap();
    s.probe_all();
    assert!(s.probed());
    assert!(s.dims().iter().all(Option::is_some));
    assert_eq!(core.reader.session_by_row(row).unwrap().id, sid);
}

/// S8b: 窓いっぱい（R-056）とクロップのパッド（R-058）は本ごとに保存し、見開きの 1 ページ送り（R-059）は
/// 組み合わせの始めを指定して並べ直す。
#[test]
fn fill_crop_pad_and_aligned_spreads() {
    use tv_core::record::CropPad;
    let t = Tmp::new("reader-s8b");
    let core = core_with_books(&t);
    let row = row_of(&core, "漫画 第10巻");
    let sid = core.open_reader(row).unwrap().sid.unwrap();
    let eff = core.open_reader(row).unwrap().settings.unwrap();
    assert!(
        !eff.fill && eff.crop_pad.is_zero(),
        "既定は窓いっぱいでなく、パッドなし"
    );
    let sid2 = core.reader.session_by_row(row).unwrap().id;
    let _ = sid;
    let eff = core
        .save_settings(
            sid2,
            &SettingsPatch {
                layout: Some("spread".into()),
                crop: Some(true),
                crop_pad: Some(CropPad { x: 0.05, y: 0.1 }),
                fill: Some(true),
                ..SettingsPatch::default()
            },
        )
        .unwrap();
    assert!(eff.fill && eff.crop);
    assert_eq!(eff.crop_pad, CropPad { x: 0.05, y: 0.1 });
    // 範囲の外は断り、前の値のまま
    for bad in [
        CropPad { x: 0.3, y: 0.0 },
        CropPad { x: 0.0, y: -0.1 },
        CropPad {
            x: f64::NAN,
            y: 0.0,
        },
    ] {
        assert!(
            core.save_settings(
                sid2,
                &SettingsPatch {
                    crop_pad: Some(bad),
                    ..SettingsPatch::default()
                }
            )
            .is_err()
        );
    }
    assert_eq!(
        core.reader.session(sid2).unwrap().effective().crop_pad,
        CropPad { x: 0.05, y: 0.1 }
    );
    // 開き直しても残る
    core.close_reader_row(row);
    let b = core.open_reader(row).unwrap();
    let s = b.settings.unwrap();
    assert!(s.fill);
    assert_eq!(s.crop_pad, CropPad { x: 0.05, y: 0.1 });
    let sid = b.sid.unwrap();
    // 0 にするとパッドを消す
    let eff = core
        .save_settings(
            sid,
            &SettingsPatch {
                crop_pad: Some(CropPad::default()),
                fill: Some(false),
                ..SettingsPatch::default()
            },
        )
        .unwrap();
    assert!(eff.crop_pad.is_zero() && !eff.fill);
    // 1 ページ送り: 3 ページの本の見開きは [0] [1,2]。0 を始めにすると [0,1] [2]、2 を始めにすると [0] [1] [2]
    let l = core
        .reader_layout(sid, 1400.0, 900.0, 9 << 20, None)
        .unwrap();
    assert_eq!(l.spreads, vec![vec![0], vec![1, 2]]);
    let l = core
        .reader_layout(sid, 1400.0, 900.0, 9 << 20, Some(0))
        .unwrap();
    assert_eq!(l.spreads, vec![vec![0, 1], vec![2]]);
    assert_eq!(l.visual, vec![vec![1, 0], vec![2]], "右開き");
    let l = core
        .reader_layout(sid, 1400.0, 900.0, 9 << 20, Some(2))
        .unwrap();
    assert_eq!(l.spreads, vec![vec![0], vec![1], vec![2]]);
    // 範囲の外は無視
    let l = core
        .reader_layout(sid, 1400.0, 900.0, 9 << 20, Some(99))
        .unwrap();
    assert_eq!(l.spreads, vec![vec![0], vec![1, 2]]);
}

/// 小さな EPUB 3（題名つき）を作る。
fn tiny_epub(title: &str) -> Vec<u8> {
    use std::io::Write;
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let opf = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="u"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="u">urn:x:{title}</dc:identifier><dc:title>{title}</dc:title><dc:language>en</dc:language></metadata><manifest><item id="c1" href="c1.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c1"/></spine></package>"#
    );
    for (name, data) in [
        ("mimetype", b"application/epub+zip".to_vec()),
        ("META-INF/container.xml", br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="c.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#.to_vec()),
        ("c.opf", opf.into_bytes()),
        ("c1.xhtml", br#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><body><p>Inside an archive.</p></body></html>"#.to_vec()),
    ] {
        w.start_file(name, stored).unwrap();
        w.write_all(&data).unwrap();
    }
    w.finish().unwrap().into_inner()
}

fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::Write;
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let o =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (n, d) in entries {
        w.start_file(*n, o).unwrap();
        w.write_all(d).unwrap();
    }
    w.finish().unwrap().into_inner()
}

/// S8b（R-060）: zip の中の EPUB をライブラリに出し、読書の窓で開ける（小さい本はメモリ、大きい本は一時領域）。
/// 書籍 ID・読書位置は外の同じ本と同じ。本のフォルダには何も書かない。
#[test]
fn epub_inside_a_zip_opens_in_the_reader() {
    let t = Tmp::new("member-epub");
    let books = t.0.join("books");
    std::fs::create_dir_all(&books).unwrap();
    let e = tiny_epub("Packed Novel");
    std::fs::write(
        books.join("pack.zip"),
        zip_of(&[("novels/packed.epub", &e), ("cover.jpg", &jpeg(60, 90, 9))]),
    )
    .unwrap();
    let data = t.0.join("data");
    let core = AppCore::open(&data, EnvOverrides::default(), None).unwrap();
    core.add_folder(&books).unwrap();
    assert!(core.scan.start(Arc::new(|_| {})));
    core.scan.wait();
    let list = core
        .list_books(&q("all", SortKey::Title, false, None))
        .unwrap()
        .books;
    let titles: Vec<&str> = list.iter().map(|b| b.title.as_str()).collect();
    assert!(
        titles.contains(&"Packed Novel") && titles.contains(&"pack"),
        "{titles:?}"
    );
    let row = row_of(&core, "Packed Novel");
    let boot = core.open_reader(row).unwrap();
    assert!(boot.error.is_none(), "{:?}", boot.error);
    assert_eq!(boot.info.member.as_deref(), Some("novels/packed.epub"));
    assert!(boot.epub.is_some());
    assert_eq!(boot.page_count, 1);
    // 本の資源（章の XHTML）を返せる
    let sess = core.epub.session_by_row(row).unwrap();
    let ch = sess.epub.spine()[0].path.clone().unwrap();
    let r = core.epub.answer_now(&format!("/{}/{}", sess.id, ch));
    assert!(matches!(r, crate::epub::BookResponse::Ok { .. }), "{r:?}");
    // 表紙: 表紙の無い EPUB なので「表紙なし」（作れないことを覚える）
    let id = list
        .iter()
        .find(|b| b.title == "Packed Novel")
        .unwrap()
        .id
        .clone();
    assert_eq!(
        core.covers.answer_now(&format!("/{id}")),
        CoverResponse::NoCover
    );
    // 本のフォルダには何も増えない・小さい本なので一時領域にも書かない
    assert_eq!(std::fs::read_dir(&books).unwrap().count(), 1);
    assert_eq!(core.extract.total_bytes(), 0);
    assert!(
        core.extract.dir().starts_with(&data),
        "スクラッチのデータの場所の下"
    );
}

#[test]
fn adjust_is_saved_per_book_and_applied_to_page_requests() {
    use tv_core::adjust::{ImageAdjust, Mono};
    let t = Tmp::new("adjust");
    let core = core_with_books(&t);
    let row = row_of(&core, "漫画 第10巻");
    let sid = core.open_reader(row).unwrap().sid.unwrap();
    // 保存: 本ごとの表示設定に入り、既定を当てた設定に出る
    let a = ImageAdjust {
        contrast: 30,
        white: 60,
        mono: Mono::Gray,
        ..Default::default()
    };
    let patch = SettingsPatch {
        adjust: Some(a),
        ..Default::default()
    };
    let eff = core.save_settings(sid, &patch).unwrap();
    assert_eq!(eff.adjust, Some(a));
    let id = tv_core::bookid::BookId::parse(&core.open_reader(row).unwrap().info.id).unwrap();
    // 開き直しても残る（別の窓の本でも同じ本の設定）
    let sid2 = core.open_reader(row).unwrap().sid.unwrap();
    assert_eq!(
        core.reader.session(sid2).unwrap().effective().adjust,
        Some(a)
    );
    let _ = id;
    // 範囲の外は断る。すべて 0 は補正を消す
    let bad = SettingsPatch {
        adjust: Some(ImageAdjust {
            brightness: 200,
            ..Default::default()
        }),
        ..Default::default()
    };
    assert!(core.save_settings(sid, &bad).is_err());
    let zero = SettingsPatch {
        adjust: Some(ImageAdjust::default()),
        ..Default::default()
    };
    assert_eq!(core.save_settings(sid, &zero).unwrap().adjust, None);
    // ページの要求の adj=: 白黒（2 値）にすると画素は 0 か 255 だけ
    let px = |q: &str| -> Vec<u8> {
        match core.reader.answer_now(&format!("/{sid}/1"), Some(q)) {
            PageResponse::Image { body, .. } => body[16..].to_vec(),
            other => panic!("{other:?}"),
        }
    };
    let plain = px("w=60&h=90");
    assert!(
        plain.chunks_exact(4).any(|p| p[0] != 0 && p[0] != 255),
        "元は中間の色がある"
    );
    let bw = px("w=60&h=90&adj=0,0,0,0,0,0,0,0,2");
    assert!(
        bw.chunks_exact(4)
            .all(|p| (p[0] == 0 || p[0] == 255) && p[0] == p[1] && p[1] == p[2])
    );
    let comma = px("w=60&h=90&adj=0%2C0%2C0%2C0%2C0%2C0%2C0%2C0%2C2");
    assert_eq!(bw, comma, "逃がした , も読む");
    // 形の違う adj は 400
    for q in ["w=60&h=90&adj=1,2", "w=60&h=90&adj=a,0,0,0,0,0,0,0,0"] {
        assert_eq!(
            core.reader
                .answer_now(&format!("/{sid}/1"), Some(q))
                .status(),
            400,
            "{q}"
        );
    }
    let r = parse_request("/3/7", Some("w=8&h=8&adj=-5,10,0,0,0,40,0,0,1")).unwrap();
    assert_eq!(
        (
            r.adjust.brightness,
            r.adjust.contrast,
            r.adjust.sharpen,
            r.adjust.mono
        ),
        (-5, 10, 40, Mono::Gray)
    );
    assert!(
        parse_request("/3/7", Some("w=8&h=8"))
            .unwrap()
            .adjust
            .is_identity()
    );
}

#[test]
fn queue_drops_requests_made_before_the_adjustment_changed() {
    let order = Arc::new(Mutex::new(Vec::new()));
    let svc = ReaderService::with_workers(1);
    let src = Arc::new(SlowSource {
        n: 100,
        order: Arc::clone(&order),
    });
    let id = tv_core::bookid::BookId::parse("q1-00000000000000000000000000000002").unwrap();
    let sess = svc.open_session(1, id, src, Default::default(), 0);
    let (tx, rx) = mpsc::channel::<(usize, String, u16)>();
    let ask = |page: usize, seq: u64, adj: &str| {
        let tx = tx.clone();
        let tag = adj.to_string();
        svc.request(
            &format!("/{}/{page}", sess.id),
            Some(&format!("w=10&h=10&cur=1&lo=0&hi=5&seq={seq}&adj={adj}")),
            Box::new(move |r: PageResponse| {
                let _ = tx.send((page, tag, r.status()));
            }),
        );
    };
    // 0 を描いている間に、スライダーを動かして 3 回同じページを求める: 最後の補正だけを描く
    ask(0, 1, "0,10,0,0,0,0,0,0,0");
    std::thread::sleep(Duration::from_millis(10));
    ask(1, 2, "0,20,0,0,0,0,0,0,0");
    ask(1, 3, "0,30,0,0,0,0,0,0,0");
    ask(1, 4, "0,40,0,0,0,0,0,0,0");
    let got: Vec<(usize, String, u16)> = (0..4)
        .map(|_| rx.recv_timeout(Duration::from_secs(10)).unwrap())
        .collect();
    let drawn: Vec<&str> = got
        .iter()
        .filter(|(p, _, s)| *p == 1 && *s == 200)
        .map(|(_, a, _)| a.as_str())
        .collect();
    assert_eq!(drawn, vec!["0,40,0,0,0,0,0,0,0"], "{got:?}");
    assert_eq!(
        got.iter().filter(|(_, _, s)| *s == 409).count(),
        2,
        "{got:?}"
    );
    assert_eq!(*order.lock().unwrap(), vec![0, 1]);
}