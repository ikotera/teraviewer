//! 同期 1 回の時間を測る（S11。PLAN §11.2、docs/measurements.md）。端末 3 台を別々のデータの場所で模し、
//! 1 冊にハイライト 1,000 個（3 台で分けて付け、併合後はどのファイルにも 1,000 個）を付けて同期する。
//!
//! ```text
//! cargo run --release -p tv-smb --example bench_sync -- <データの根（スクラッチ）> <本のフォルダか smb:// の URL>
//!     [--make-book <本のフォルダのローカルの実体>] [--password-file <ファイル>] [--runs 5] [--highlights 1000] [--devices 3]
//! ```
//!
//! - `--make-book`: 小さな cbz（`bench-s11.cbz`）をそのフォルダに作る（試験用の新しいフォルダでだけ使う）。
//! - 本のフォルダに書くのは `.teraviewer/sync/<端末 ID>.json`（3 つ）と `--make-book` の cbz だけ。後片付けは呼ぶ側
//!   （作ったファイルを名前で消す）。データの根はスクラッチに置き、終わったら消す。
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use tv_core::device::DeviceInfo;
use tv_core::library::{BookQuery, Folder, Library, ScanOptions};
use tv_core::record::{HighlightAnchor, Locator};
use tv_smb::{Credentials, SmbConnector, SmbUrl};

fn arg(args: &[String], k: &str) -> Option<String> {
    args.iter()
        .position(|a| a == k)
        .and_then(|i| args.get(i + 1).cloned())
}

fn cbz() -> Vec<u8> {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored);
    for i in 0..3u8 {
        let (wd, ht) = (64u16, 96u16);
        let mut px = Vec::new();
        for y in 0..ht {
            for x in 0..wd {
                px.extend_from_slice(&[(x as u8) ^ i, y as u8, 200]);
            }
        }
        let mut j = Vec::new();
        jpeg_encoder::Encoder::new(&mut j, 80)
            .encode(&px, wd, ht, jpeg_encoder::ColorType::Rgb)
            .unwrap();
        w.start_file(format!("{:03}.jpg", i + 1), o).unwrap();
        w.write_all(&j).unwrap();
    }
    w.finish().unwrap().into_inner()
}

fn stats(v: &mut [f64]) -> String {
    v.sort_by(f64::total_cmp);
    let med = v[v.len() / 2];
    format!(
        "中央値 {med:.1} ms（{:.1}〜{:.1}、{} 回）",
        v[0],
        v[v.len() - 1],
        v.len()
    )
}

struct Dev {
    lib: Library,
    info: DeviceInfo,
    folder: Folder,
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let root = PathBuf::from(args.first().expect("データの根"));
    let location = args.get(1).expect("本のフォルダか URL").clone();
    let runs: usize = arg(&args, "--runs").map_or(5, |v| v.parse().unwrap());
    let n_hl: u32 = arg(&args, "--highlights").map_or(1000, |v| v.parse().unwrap());
    let n_dev: usize = arg(&args, "--devices").map_or(3, |v| v.parse().unwrap());
    if let Some(d) = arg(&args, "--make-book") {
        std::fs::write(Path::new(&d).join("bench-s11.cbz"), cbz()).unwrap();
    }
    let remote = location.starts_with("smb://");
    let conn = remote.then(|| {
        let url = SmbUrl::parse(&location).unwrap();
        let pw = arg(&args, "--password-file")
            .map(|f| std::fs::read_to_string(f).unwrap().trim().to_string());
        SmbConnector::new(Box::new(move |_| {
            Some(match &pw {
                Some(p) => Credentials::for_url(&url, p),
                None => Credentials::guest(),
            })
        }))
    });
    let remotes = conn
        .as_ref()
        .map(|c| c as &dyn tv_core::remote::RemoteStorages);
    let mut devs = Vec::new();
    for k in 0..n_dev {
        let data = root.join(format!("dev{k}"));
        let _ = std::fs::remove_dir_all(&data);
        let lib = Library::open(&data).unwrap();
        let folder = if remote {
            lib.add_remote_folder(&location).unwrap()
        } else {
            lib.add_folder(Path::new(&location)).unwrap()
        };
        let opts = ScanOptions {
            remote: remotes,
            ..ScanOptions::default()
        };
        let r = lib.scan(&opts, &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert!(r.found >= 1, "本が無い: {r:?}");
        let info = tv_core::device::load_or_create(&data, Some(&format!("bench{k}"))).unwrap();
        devs.push(Dev { lib, info, folder });
    }
    let book = devs[0]
        .lib
        .books(&BookQuery::default())
        .unwrap()
        .into_iter()
        .find(|b| b.title.contains("bench-s11") || !b.cloud)
        .expect("本")
        .book_id;
    // 3 台で 1,000 個を分けて付ける（PDF の形の範囲。抜き書きつき）
    for (k, d) in devs.iter().enumerate() {
        let start = (n_hl as usize * k / n_dev) as u32;
        let end = (n_hl as usize * (k + 1) / n_dev) as u32;
        for i in start..end {
            d.lib
                .add_highlight(
                    &book,
                    HighlightAnchor::Pdf {
                        page: i % 3,
                        start: i * 10,
                        end: i * 10 + 8,
                        rects: vec![[72.0, 100.0 + (i % 40) as f32 * 14.0, 200.0, 12.0]],
                    },
                    ["yellow", "green", "blue", "pink", "purple"][i as usize % 5],
                    (i % 5 == 0).then_some("メモ"),
                    Some("ハイライトの抜き書きの見本の文"),
                    &d.info.id,
                )
                .unwrap();
        }
        d.lib
            .set_position(
                &book,
                Locator::Page {
                    page: k as u32,
                    x: None,
                    y: 0.0,
                },
                0.3,
                &d.info.id,
            )
            .unwrap();
    }
    let sync = |d: &Dev| -> (f64, tv_core::library::SyncReport) {
        let t = Instant::now();
        let r = d
            .lib
            .sync_library_folder(&d.folder, &d.info, remotes, false)
            .unwrap();
        (t.elapsed().as_secs_f64() * 1e3, r)
    };
    // 1 巡目: 順に書く（最後の端末は 2 台分を取り込む）
    for (k, d) in devs.iter().enumerate() {
        let (ms, r) = sync(d);
        println!(
            "初回 dev{k}: {ms:.1} ms（読んだ {} ファイル、取り込んだ変化 {}、書いた {}）",
            r.files.len(),
            r.changes.len(),
            r.own_file_written
        );
    }
    // 2 巡目で全部の端末が揃う
    for d in &devs {
        sync(d);
    }
    let n = devs[0].lib.highlights(&book, true).unwrap().len();
    println!("揃った後のハイライト: {n}");
    // 変化なし（読むだけ。書かない）
    let mut idle = Vec::new();
    for _ in 0..runs {
        let (ms, r) = sync(&devs[0]);
        assert!(!r.own_file_written && r.changes.is_empty());
        idle.push(ms);
    }
    println!("変化なし（{} ファイル）: {}", n_dev, stats(&mut idle));
    // ほかの端末が位置とハイライト 20 個を変えた後の同期（取り込んで自分のファイルを書き直す）
    let mut changed = Vec::new();
    for run in 0..runs {
        let other = &devs[1 + run % (n_dev - 1).max(1)];
        let hs = other.lib.highlights(&book, false).unwrap();
        for h in hs.iter().skip(run * 20).take(20) {
            other
                .lib
                .update_highlight(&book, &h.id, Some("blue"), Some(&format!("run {run}")), &other.info.id)
                .unwrap();
        }
        other
            .lib
            .set_position(
                &book,
                Locator::Page {
                    page: 2,
                    x: None,
                    y: run as f64 / 10.0,
                },
                0.9,
                &other.info.id,
            )
            .unwrap();
        sync(other);
        let (ms, r) = sync(&devs[0]);
        assert!(r.own_file_written && !r.changes.is_empty());
        changed.push(ms);
    }
    println!("ほかの端末の変化を取り込む: {}", stats(&mut changed));
    let own = devs[0]
        .lib
        .sync_library_folder(&devs[0].folder, &devs[0].info, remotes, true)
        .unwrap()
        .own_file;
    if !remote {
        let size = std::fs::metadata(Path::new(&location).join(&own))
            .or_else(|_| std::fs::metadata(&own))
            .map(|m| m.len())
            .unwrap_or(0);
        println!("自分の同期ファイル: {size} バイト");
    }
    for d in &devs {
        println!("端末 {}", d.info.id);
    }
}
