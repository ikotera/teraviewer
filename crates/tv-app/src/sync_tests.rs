//! 端末間の同期の試験（S11。2 台の端末を、別々のデータの場所の AppCore で模す）。
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::books::ListQuery;
use crate::core::{AppCore, reader_label};
use crate::scan::ScanEvent;
use crate::state::{EnvOverrides, SortKey};
use crate::sync_svc::{Reason, SyncEvent};
use tv_core::record::{HighlightAnchor, Locator};

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tmp(name: &str) -> Tmp {
    let d = std::env::temp_dir().join(format!(
        "tv-app-sync-{name}-{}-{}",
        std::process::id(),
        tv_core::fsutil::random_hex(4)
    ));
    std::fs::create_dir_all(&d).unwrap();
    Tmp(d)
}

fn jpeg(seed: u8) -> Vec<u8> {
    let (w, h) = (40u16, 60u16);
    let mut rgb = Vec::new();
    for y in 0..h {
        for x in 0..w {
            rgb.extend_from_slice(&[(x as u8) ^ seed, y as u8, seed]);
        }
    }
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, 80)
        .encode(&rgb, w, h, jpeg_encoder::ColorType::Rgb)
        .unwrap();
    out
}

fn device(data: &Path, books: &Path) -> AppCore {
    let core = AppCore::open(data, EnvOverrides::default(), None).unwrap();
    core.add_folder(books).unwrap();
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    assert!(core.scan.start(Arc::new(move |e| {
        let _ = tx.lock().unwrap().send(e);
    })));
    core.scan.wait();
    let evs: Vec<ScanEvent> = rx.try_iter().collect();
    assert!(
        matches!(evs.last(), Some(ScanEvent::Done { found: 1, .. })),
        "{evs:?}"
    );
    core
}

fn row(core: &AppCore) -> i64 {
    core.list_books(&ListQuery {
        section: "all".into(),
        text: None,
        sort: SortKey::Title,
        reverse: false,
    })
    .unwrap()
    .books[0]
        .row
}

fn events(core: &AppCore) -> Arc<Mutex<Vec<SyncEvent>>> {
    let got = Arc::new(Mutex::new(Vec::new()));
    let g = Arc::clone(&got);
    core.sync.set_emit(Some(Arc::new(move |e| g.lock().unwrap().push(e))));
    got
}

fn flush(core: &AppCore) {
    assert!(core.sync.flush(Duration::from_secs(20)), "同期が終わらない");
}

/// 2 台の端末: 開く・閉じる・位置の変化で同期ファイルを書き、ほかの端末の新しい位置は開いている窓に知らせる
/// （取り込んでも勝手に移らない）。ハイライトの変化は窓に読み直させる。同期を切ると読み書きしない。
#[test]
fn two_devices_sync_positions_and_notify_open_books() {
    let t = tmp("two");
    let books = t.0.join("books");
    std::fs::create_dir_all(books.join("漫画")).unwrap();
    for i in 0..4u8 {
        std::fs::write(books.join(format!("漫画/{:03}.jpg", i + 1)), jpeg(i)).unwrap();
    }
    let a = device(&t.0.join("mac-a"), &books);
    let b = device(&t.0.join("mac-b"), &books);
    let ev_a = events(&a);
    let _ev_b = events(&b);

    // A で開く: すぐ同期し、A の同期ファイルができる
    let ra = row(&a);
    let boot_a = a.open_reader(ra).unwrap();
    assert!(boot_a.sid.is_some());
    flush(&a);
    let sync_dir = tv_core::sync::sync_dir(&books);
    let files = |d: &Path| -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(d)
            .map(|r| {
                r.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    };
    assert_eq!(a.sync.open_books().len(), 1);
    let st = a.sync.status();
    assert!(st.enabled && st.last.is_some(), "{st:?}");
    assert_eq!(st.folders.len(), 1);
    assert!(st.folders[0].ok, "{st:?}");

    // B で開いて 3 ページ目まで読み、閉じる
    let rb = row(&b);
    let boot_b = b.open_reader(rb).unwrap();
    b.save_position(boot_b.sid.unwrap(), 2, 0.0).unwrap();
    b.close_reader_row(rb);
    flush(&b);
    assert_eq!(files(&sync_dir).len(), 2, "{:?}", files(&sync_dir));
    assert!(b.sync.open_books().is_empty());

    // A の定期の同期: B の新しい位置を取り込み、開いている窓に知らせる（窓のページは変えない）
    a.sync
        .request(Some(vec![boot_a.info.folder_id]), Reason::Periodic, Duration::ZERO);
    flush(&a);
    let label = reader_label(ra);
    let got: Vec<SyncEvent> = ev_a.lock().unwrap().drain(..).collect();
    let notice = got
        .iter()
        .find_map(|e| match e {
            SyncEvent::Position { label: l, notice } if *l == label => Some(notice.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("知らせが無い: {got:?}"));
    assert!(matches!(notice.locator, Locator::Page { page: 2, .. }));
    assert!(got.iter().any(|e| matches!(e, SyncEvent::LibraryChanged)));
    // 窓ができる前に来た知らせは 1 回だけ取り出せる
    assert_eq!(a.sync.take_notice(&label).position, Some(notice.clone()));
    assert_eq!(a.sync.take_notice(&label).position, None);
    // A のライブラリは B の位置になった（次に開けばそこから）
    let id = tv_core::bookid::BookId::parse(&boot_a.info.id).unwrap();
    let lib_a = tv_core::library::Library::open(&a.data_dir).unwrap();
    assert!(matches!(
        lib_a.position(&id).unwrap().map(|p| p.locator),
        Some(Locator::Page { page: 2, .. })
    ));
    // もう一度同期しても同じ知らせは出さない
    a.sync
        .request(Some(vec![boot_a.info.folder_id]), Reason::Periodic, Duration::ZERO);
    flush(&a);
    assert!(
        !ev_a
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, SyncEvent::Position { .. })),
        "同じ知らせを繰り返した"
    );

    // B でハイライト（同じ書籍 ID の記録）を付けて同期すると、A の窓に読み直させる
    let dev_b = tv_core::device::load_or_create(&t.0.join("mac-b"), None).unwrap();
    tv_core::library::Library::open(&t.0.join("mac-b"))
        .unwrap()
        .add_highlight(
            &id,
            HighlightAnchor::Pdf {
                page: 0,
                start: 0,
                end: 3,
                rects: vec![],
            },
            "green",
            None,
            None,
            &dev_b.id,
        )
        .unwrap();
    b.sync.request_all(Reason::Manual, Duration::ZERO);
    flush(&b);
    a.sync
        .request(Some(vec![boot_a.info.folder_id]), Reason::Periodic, Duration::ZERO);
    flush(&a);
    assert!(
        ev_a.lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, SyncEvent::Highlights { label: l } if *l == label)),
        "ハイライトの読み直しの知らせが無い"
    );
    // 窓の読み込みの前に来たハイライトの知らせも残る（窓が取り出して読み直す）
    assert!(a.sync.take_notice(&label).highlights);
    assert!(!a.sync.take_notice(&label).highlights);

    // 同期を切ると、本のフォルダの同期ファイルを読み書きしない
    let own_a = sync_dir.join(format!(
        "{}.json",
        tv_core::device::load_or_create(&a.data_dir, None).unwrap().id
    ));
    let before = std::fs::read(&own_a).unwrap();
    a.sync.set_enabled(false);
    let boot_b = b.open_reader(rb).unwrap();
    b.save_position(boot_b.sid.unwrap(), 3, 0.0).unwrap();
    b.close_reader_row(rb);
    flush(&b);
    ev_a.lock().unwrap().clear();
    a.save_position(boot_a.sid.unwrap(), 1, 0.0).unwrap();
    a.sync
        .request(Some(vec![boot_a.info.folder_id]), Reason::Periodic, Duration::ZERO);
    flush(&a);
    assert_eq!(std::fs::read(&own_a).unwrap(), before, "切っているのに書いた");
    assert!(
        !ev_a
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, SyncEvent::Position { .. })),
    );
    assert!(!a.sync.status().enabled);
    a.close_reader_row(ra);

    // 本のフォルダに増えたのは .teraviewer だけ
    assert_eq!(files(&books), vec![".teraviewer", "漫画"]);
}

/// 開いてすぐの保存（最初のページを出したとき）は、ほかの端末の新しい位置の知らせを隠さない。
/// 利用者がこの端末で動かした後の、それより古いほかの端末の位置は知らせない。
#[test]
fn opening_save_does_not_hide_a_newer_remote_position() {
    let t = tmp("grace");
    let books = t.0.join("books");
    std::fs::create_dir_all(books.join("本")).unwrap();
    for i in 0..5u8 {
        std::fs::write(books.join(format!("本/{:03}.jpg", i + 1)), jpeg(i)).unwrap();
    }
    let a = device(&t.0.join("a"), &books);
    let b = device(&t.0.join("b"), &books);
    let ev_a = events(&a);
    // B が読んで書いておく（A はまだ取り込んでいない）
    let rb = row(&b);
    let bb = b.open_reader(rb).unwrap();
    b.save_position(bb.sid.unwrap(), 4, 0.0).unwrap();
    b.close_reader_row(rb);
    flush(&b);
    // A が開き、最初のページを出したときの保存が先に走る（同期より新しい時刻になる）
    a.sync.set_enabled(false);
    let ra = row(&a);
    let ba = a.open_reader(ra).unwrap();
    a.save_position(ba.sid.unwrap(), 0, 0.0).unwrap();
    a.sync.set_enabled(true);
    flush(&a);
    let n = ev_a
        .lock()
        .unwrap()
        .iter()
        .filter(|e| matches!(e, SyncEvent::Position { .. }))
        .count();
    assert_eq!(n, 1, "開いてすぐの保存で知らせが隠れた");
    // A の手元の位置は、開いた後に書いた方（新しい）のまま
    let id = tv_core::bookid::BookId::parse(&ba.info.id).unwrap();
    let lib_a = tv_core::library::Library::open(&a.data_dir).unwrap();
    assert!(matches!(
        lib_a.position(&id).unwrap().map(|p| p.locator),
        Some(Locator::Page { page: 0, .. })
    ));
    a.close_reader_row(ra);
}

/// SMB の共有のフォルダで 2 台の同期（S11）。本物の SMB サーバーが要る（`scripts/smb_test_server.sh` のローカルの
/// Samba。手順は crates/tv-smb/tests/live.rs の冒頭と同じ環境変数）。共有のフォルダに画像の本が 1 冊以上あること。
/// パスワードは覚えない（キーチェーンに書かない）。書くのは `.teraviewer/sync/<端末 ID>.json` だけ。
#[test]
#[ignore = "本物の SMB サーバーが要る"]
fn smb_two_devices_sync_through_the_share() {
    use crate::remote::ConnectRequest;
    let Ok(url) = std::env::var("TV_SMB_TEST_URL") else {
        eprintln!("TV_SMB_TEST_URL が無いので飛ばす");
        return;
    };
    let pw = std::env::var("TV_SMB_TEST_PASSWORD_FILE")
        .map(|f| std::fs::read_to_string(f).unwrap().trim().to_string())
        .unwrap_or_default();
    let named = tv_smb::SmbUrl::parse(&url).unwrap().user.is_some();
    let t = tmp("smb");
    let connect = |name: &str| -> (AppCore, i64) {
        let core = AppCore::open(&t.0.join(name), EnvOverrides::default(), None).unwrap();
        let f = core
            .connect_server(&ConnectRequest {
                url: url.clone(),
                guest: !named,
                password: pw.clone(),
                remember: false,
                ..ConnectRequest::default()
            })
            .unwrap();
        core.rescan_folder(f.id).unwrap();
        (core, f.id)
    };
    let (a, fa) = connect("a");
    let (b, _) = connect("b");
    let ev_a = events(&a);
    let pick = |c: &AppCore| -> i64 {
        c.list_books(&ListQuery {
            section: "all".into(),
            text: None,
            sort: SortKey::Title,
            reverse: false,
        })
        .unwrap()
        .books
        .into_iter()
        .find(|x| matches!(x.kind, "zip" | "rar" | "folder"))
        .expect("画像の本が要る")
        .row
    };
    let ra = pick(&a);
    let t0 = std::time::Instant::now();
    let boot_a = a.open_reader(ra).unwrap();
    assert!(boot_a.sid.is_some(), "{:?}", boot_a.error);
    flush(&a);
    eprintln!("A: 開いて同期 {:?}", t0.elapsed());
    let st = a.sync.status();
    assert!(st.folders.iter().any(|f| f.id == fa && f.ok), "{st:?}");
    let rb = pick(&b);
    let boot_b = b.open_reader(rb).unwrap();
    let last = boot_b.page_count.saturating_sub(1);
    b.save_position(boot_b.sid.unwrap(), last, 0.0).unwrap();
    b.close_reader_row(rb);
    flush(&b);
    let t0 = std::time::Instant::now();
    a.sync.request(Some(vec![fa]), Reason::Periodic, Duration::ZERO);
    flush(&a);
    eprintln!("A: 定期の同期 {:?}", t0.elapsed());
    let got: Vec<SyncEvent> = ev_a.lock().unwrap().drain(..).collect();
    assert!(
        got.iter().any(|e| matches!(e, SyncEvent::Position { notice, .. }
            if matches!(notice.locator, Locator::Page { page, .. } if page as usize == last))),
        "{got:?}"
    );
    a.close_reader_row(ra);
    flush(&a);
    if let Ok(local) = std::env::var("TV_SMB_TEST_LOCAL_DIR") {
        let n = std::fs::read_dir(Path::new(&local).join(".teraviewer/sync"))
            .unwrap()
            .count();
        eprintln!("共有の .teraviewer/sync のファイル: {n}");
    }
}
