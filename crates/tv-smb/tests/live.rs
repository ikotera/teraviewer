//! 本物の SMB サーバーを使う結合試験（S10）。既定では動かさない（`#[ignore]`）。
//!
//! 手順（ローカルの試験用サーバー。macOS のファイル共有の設定には触れない）:
//!
//! ```sh
//! D=~/.hermes/cache/scratch/s10/smbtest            # 置き場所は任意（スクラッチ）
//! scripts/smb_test_server.sh start $D               # 127.0.0.1:4455 に Samba を立てる
//! TV_SMB_TEST_URL="smb://$(whoami)@127.0.0.1:4455/authshare/s10" \
//! TV_SMB_TEST_PASSWORD_FILE=$D/testpass.txt \
//! TV_SMB_TEST_LOCAL_DIR=$D/share/s10 \
//! TV_SMB_TEST_SERVER_DIR=$D \
//! TV_SMB_TEST_DATA=$D/data TV_SMB_TEST_WRITE=1 \
//!   cargo test -j 4 -p tv-smb --test live -- --ignored --nocapture --test-threads 1
//! scripts/smb_test_server.sh stop $D
//! ```
//!
//! - `TV_SMB_TEST_URL`: 試すフォルダの URL（ユーザーが無ければゲスト）。
//! - `TV_SMB_TEST_PASSWORD_FILE`: パスワードを書いたファイル（環境変数・コマンドラインに直に書かない）。
//! - `TV_SMB_TEST_LOCAL_DIR`: 共有のそのフォルダのローカルの実体（ローカルの試験用サーバーのときだけ）。あれば
//!   見本の本（cbz・EPUB・rar・NFD の名前のフォルダ）をそこに作ってから SMB で読む。無ければ既にある本を読むだけ。
//! - `TV_SMB_TEST_SERVER_DIR`: あれば試験の途中でサーバーを止めて立て直し、再接続を確かめる。
//! - `TV_SMB_TEST_WRITE=1`: 同期ファイル（`.teraviewer/sync/<端末 ID>.json`）を書く試験もする。
//! - `TV_SMB_TEST_DATA`: ライブラリのデータの場所（スクラッチ。本物の Application Support には書かない）。
//!
//! 本物の NAS（利用者の手順。docs/steps/S10.md）: `TV_SMB_TEST_URL` にユーザー名付きの実際の検証用 URL を設定し、
//! `TV_SMB_TEST_PASSWORD_FILE` にパスワードのファイルを渡す。`smb://nas.example/share/test` は架空例。
//! `TV_SMB_TEST_LOCAL_DIR`・`TV_SMB_TEST_SERVER_DIR` は付けない。
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use tv_core::Result;
use tv_core::library::{BookQuery, Library, ScanOptions};
use tv_core::storage::{EntryKind, Storage};
use tv_smb::{Credentials, SmbConnector, SmbStorage, SmbUrl};

fn env(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.is_empty())
}

fn creds(url: &SmbUrl) -> Credentials {
    match env("TV_SMB_TEST_PASSWORD_FILE") {
        Some(f) => Credentials::for_url(url, std::fs::read_to_string(f).unwrap().trim()),
        None => Credentials::guest(),
    }
}

fn jpeg(w: u16, h: u16, seed: u8) -> Vec<u8> {
    let mut px = Vec::with_capacity(usize::from(w) * usize::from(h) * 3);
    for y in 0..h {
        for x in 0..w {
            let v = (x / 7 + y / 5) as u8 ^ seed;
            px.extend_from_slice(&[v, v.wrapping_mul(3), 255 - v]);
        }
    }
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, 85)
        .encode(&px, w, h, jpeg_encoder::ColorType::Rgb)
        .unwrap();
    out
}

fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (n, d) in entries {
        w.start_file(*n, o).unwrap();
        w.write_all(d).unwrap();
    }
    w.finish().unwrap().into_inner()
}

fn epub(title: &str) -> Vec<u8> {
    let opf = format!(
        r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="u"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="u">x</dc:identifier><dc:title>{title}</dc:title><dc:language>ja</dc:language></metadata><manifest><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c"/></spine></package>"#
    );
    zip(&[
        ("mimetype", b"application/epub+zip"),
        (
            "META-INF/container.xml",
            br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
        ),
        ("content.opf", opf.as_bytes()),
        (
            "c.xhtml",
            "<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>本文</p></body></html>".as_bytes(),
        ),
    ])
}

/// 見本の本をローカルの実体に作る（ローカルの試験用サーバーのときだけ）。
fn make_samples(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    // NFD の名前のフォルダ（「ガイド」の濁点を分けた形）
    let nfd = "カ\u{3099}イト\u{3099}";
    std::fs::create_dir_all(dir.join(nfd)).unwrap();
    std::fs::write(dir.join(nfd).join("小説.epub"), epub("SMB の小説")).unwrap();
    let pages: Vec<(String, Vec<u8>)> = (0..30)
        .map(|i| (format!("{:03}.jpg", i + 1), jpeg(800, 1200, i as u8)))
        .collect();
    let refs: Vec<(&str, &[u8])> = pages.iter().map(|(n, d)| (n.as_str(), d.as_slice())).collect();
    std::fs::write(dir.join("comic.cbz"), zip(&refs)).unwrap();
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../tv-core/tests/fixtures/sample.rar"),
        dir.join("sample.cbr"),
    )
    .unwrap();
    // 利用者の権限で動かす macOS の Samba（scripts/smb_test_server.sh）は、SMB で作ったフォルダの権限を 000 に
    // してしまう（smbclient の mkdir でも同じ。サーバーの環境の癖）。同期のフォルダは先に作っておき、
    // 一時ファイル→rename の書き込みを確かめる（フォルダを作る所は本物の NAS で確かめる）
    std::fs::create_dir_all(dir.join(".teraviewer/sync")).unwrap();
}

#[test]
#[ignore = "本物の SMB サーバーが要る（冒頭の手順）"]
fn live_smb_storage_library_and_sync() -> Result<()> {
    let Some(url_s) = env("TV_SMB_TEST_URL") else {
        eprintln!("TV_SMB_TEST_URL が無いので飛ばす");
        return Ok(());
    };
    let url = SmbUrl::parse(&url_s)?;
    if let Some(d) = env("TV_SMB_TEST_LOCAL_DIR") {
        make_samples(Path::new(&d));
    }
    let t = Instant::now();
    let st = match SmbStorage::connect(&url, creds(&url)) {
        Ok(s) => s,
        Err(e) => {
            // 認証が要るのに渡していない等。結果をそのまま見せて失敗にする
            panic!("接続できない（{}）: {e}", url);
        }
    };
    eprintln!("connect {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
    let t = Instant::now();
    let list = st.list("")?;
    eprintln!(
        "list: {} 項目（フォルダ {}・ファイル {}）{:.1} ms",
        list.len(),
        list.iter().filter(|e| e.kind == EntryKind::Dir).count(),
        list.iter().filter(|e| e.kind == EntryKind::File).count(),
        t.elapsed().as_secs_f64() * 1e3
    );
    assert!(list.iter().all(|e| e.name != "." && e.name != ".."));
    for e in list.iter().filter(|e| e.kind == EntryKind::File && e.size > 32).take(3) {
        let m = st.metadata(&e.name)?;
        assert_eq!(m.size, e.size);
        let head = st.read_range(&e.name, 0, 16)?;
        let tail = st.read_range(&e.name, e.size - 8, 100)?;
        assert_eq!((head.len(), tail.len()), (16, 8));
        // 範囲の読み出しと、開いて seek した読み出しが同じ
        let mut r = st.open(&e.name)?;
        std::io::Seek::seek(&mut r, std::io::SeekFrom::End(-8))?;
        let mut t2 = Vec::new();
        std::io::Read::read_to_end(&mut r, &mut t2)?;
        assert_eq!(t2, tail);
    }

    if env("TV_SMB_TEST_LOCAL_DIR").is_some() {
        // NFC で書いた URL でも NFD の名前のフォルダに入れる
        let nfc_url = SmbUrl::parse(&format!("{}/ガイド", url))?;
        let sub = st.open_at(&nfc_url)?;
        assert!(sub.list("")?.iter().any(|e| e.name == "小説.epub"));
        // .teraviewer の外には書けない
        assert!(st.write_app_file("comic.cbz", b"x").is_err());
        assert!(st.write_app_file("../x/.teraviewer/a", b"x").is_err());
    }

    // ライブラリ: 加える → 走査 → 開く → 最初のページ
    let data = PathBuf::from(env("TV_SMB_TEST_DATA").unwrap_or_else(|| {
        std::env::temp_dir()
            .join(format!("tv-smb-live-{}", std::process::id()))
            .display()
            .to_string()
    }));
    let _ = std::fs::remove_dir_all(&data);
    let lib = Library::open(&data)?;
    let folder = lib.add_remote_folder(&url.to_string())?;
    let u2 = url.clone();
    let conn = SmbConnector::new(Box::new(move |_| Some(creds(&u2))));
    let cache = tv_core::archive::ExtractCache::for_data_dir(&data);
    let opts = ScanOptions {
        remote: Some(&conn),
        extract: Some(&cache),
        ..ScanOptions::default()
    };
    let t = Instant::now();
    let r = lib.scan(&opts, &AtomicBool::new(false), &mut |_| {})?;
    let scan_ms = t.elapsed().as_secs_f64() * 1e3;
    eprintln!(
        "scan (初回): 本 {}（新しく {}）・エラー {}・{:.0} ms",
        r.found,
        r.added,
        r.errors.len(),
        scan_ms
    );
    for (p, e) in &r.errors {
        eprintln!("  error: {} — {e}", p.chars().count());
    }
    let t = Instant::now();
    let r2 = lib.scan(&opts, &AtomicBool::new(false), &mut |_| {})?;
    eprintln!(
        "scan (差分): 変わらず {}・{:.0} ms",
        r2.unchanged,
        t.elapsed().as_secs_f64() * 1e3
    );
    assert_eq!(r2.unchanged, r.found);
    let books = lib.books(&BookQuery::default())?;
    for b in &books {
        eprintln!(
            "  {} pages={:?} cloud={} error={}",
            b.format.as_str(),
            b.pages,
            b.cloud,
            b.error.is_some()
        );
    }
    let storage: Arc<dyn Storage> = Arc::new(conn.open_url(&url)?);
    for b in books.iter().filter(|b| b.error.is_none()) {
        let t = Instant::now();
        let (s, rel) = tv_core::archive::open_book_in(
            Arc::clone(&storage),
            &b.rel_path,
            tv_core::archive::MemberLimits::default(),
            Some(&cache),
        )?;
        match b.format {
            tv_core::inspect::BookFormat::Epub => {
                let e = tv_core::epub::Epub::open(s, &rel, tv_core::epub::EpubLimits::default())?;
                assert!(!e.spine().is_empty());
                eprintln!("open epub → spine {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
            }
            tv_core::inspect::BookFormat::Zip | tv_core::inspect::BookFormat::Rar => {
                let mut book = tv_core::book::open(s, &rel, tv_core::book::Limits::default())?;
                let p0 = book.read_page(0)?;
                let img = tv_core::img::decode(&p0, &tv_core::img::DecodeOptions::default())?;
                eprintln!(
                    "open {} → 最初のページ {}×{} {:.1} ms",
                    b.format.as_str(),
                    img.width,
                    img.height,
                    t.elapsed().as_secs_f64() * 1e3
                );
                let n = book.pages().len();
                if n > 2 {
                    let t = Instant::now();
                    let k = n.min(21);
                    for i in 1..k {
                        let _ = book.read_page(i)?;
                    }
                    eprintln!(
                        "めくり（読み出し）{} 枚 平均 {:.1} ms",
                        k - 1,
                        t.elapsed().as_secs_f64() * 1e3 / (k - 1) as f64
                    );
                }
            }
            _ => {}
        }
    }

    if let Some(dir) = env("TV_SMB_TEST_SERVER_DIR") {
        // サーバーを立て直す → 次の操作でつなぎ直す
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/smb_test_server.sh");
        for a in ["stop", "start"] {
            let ok = std::process::Command::new(&script).args([a, &dir]).status()?.success();
            assert!(ok, "{a}");
            if a == "stop" {
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        }
        let t = Instant::now();
        let again = storage.list("")?;
        eprintln!(
            "再起動の後の一覧 {} 項目 {:.0} ms（つなぎ直した）",
            again.len(),
            t.elapsed().as_secs_f64() * 1e3
        );
        assert_eq!(again.len(), list.len());
    }

    if env("TV_SMB_TEST_WRITE").as_deref() == Some("1") {
        let dev = tv_core::device::load_or_create(&data, Some("tv-smb-live"))?;
        let b = books.iter().find(|b| b.error.is_none()).expect("本");
        lib.set_position(
            &b.book_id,
            tv_core::record::Locator::Page { page: 1, x: None, y: 0.0 },
            0.1,
            &dev.id,
        )?;
        let rep = lib.sync_storage_folder(&folder, storage.as_ref(), &dev, false)?;
        assert!(rep.own_file_written);
        let back = storage.read_all(&tv_core::sync::own_file_rel(&dev.id), 1 << 20)?;
        assert!(back.starts_with(b"{"));
        assert!(!lib.sync_storage_folder(&folder, storage.as_ref(), &dev, false)?.own_file_written);
        eprintln!("同期ファイル {} バイト（.teraviewer/sync/）", back.len());
    }
    Ok(())
}

#[test]
#[ignore = "ネットワークに出る（応答の無いアドレスへの接続の時間切れ）"]
fn unreachable_host_times_out() {
    // TEST-NET-1（RFC 5737。どこにもつながらない）
    let url = SmbUrl::parse("smb://192.0.2.1/share").unwrap();
    let t = Instant::now();
    let r = SmbStorage::connect(&url, Credentials::guest());
    let s = t.elapsed().as_secs_f64();
    eprintln!("{r:?} {s:.1} s");
    assert!(matches!(
        r,
        Err(tv_core::Error::Network(_) | tv_core::Error::Timeout(_))
    ));
    assert!(s < 20.0);
}