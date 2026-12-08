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
use crate::scan::{ScanEvent, ScanService};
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
    assert!(core.remove_folder(f[0].id).unwrap());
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
    assert!(matches!(evs.first(), Some(ScanEvent::Started)));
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

#[test]
fn version_comes_from_workspace() {
    assert_eq!(crate::VERSION, tv_core::VERSION);
}
