//! 同期の計測の素材を作る（PLAN §11.2）: ライブラリの全冊に読書位置とハイライト 2 つを付け、
//! 他の端末 2 台分の同期ファイルを本のフォルダに置く（半分の本は他の端末の方が新しい）。
//!
//! ```text
//! cargo run --release -p tv-core --example make_bench_sync -- <データの場所> <本のフォルダ>
//! ```
//!
//! 先に `tv lib add`・`tv lib scan` を済ませておく。リポジトリには置かない。計測の後に素材は消す。
//! 3 つ目の引数に `--measure` を付けると、素材を作らずに、置いてある同期ファイルの読み込み（解析）と
//! 併合の純粋な関数だけの時間を 5 回測って出す。
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;

use std::collections::BTreeSet;
use std::time::Instant;
use tv_core::library::{BookQuery, Library};
use tv_core::record::{Highlight, HighlightAnchor, Locator, ReadingPosition};

use tv_core::sync::{BookRecord, DeviceRef, Records, SyncFile, diff, merge, read_folder, sync_dir};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let data = Path::new(args.first().expect("データの場所"));
    let folder = Path::new(args.get(1).expect("本のフォルダ"));
    let lib = Library::open(data).unwrap();
    let me = tv_core::device::load_or_create(data, Some("bench")).unwrap();
    if args.get(2).is_some_and(|a| a == "--measure") {
        measure(&lib, folder, &me.id);
        return;
    }
    let books = lib.books(&BookQuery::default()).unwrap();
    let now = tv_core::fsutil::now_ms();
    for (i, b) in books.iter().enumerate() {
        let loc = if b.format.is_paged() {
            Locator::Page {
                page: (i % 3) as u32,
                x: None,
                y: 0.25,
            }
        } else {
            Locator::Epub {
                cfi: format!("epubcfi(/6/2[c1]!/4/2/1:{})", i % 500),
                chapter: 0,
                chapter_progress: Some(0.5),
            }
        };
        lib.set_position(&b.book_id, loc, 0.4, &me.id).unwrap();
        for k in 0..2u32 {
            let anchor = if b.format.is_paged() {
                HighlightAnchor::Pdf {
                    page: 0,
                    start: k * 10,
                    end: k * 10 + 8,
                    rects: vec![[72.0, 100.0 + k as f32 * 20.0, 200.0, 14.0]],
                }
            } else {
                HighlightAnchor::Epub {
                    cfi: format!("epubcfi(/6/2!/4/2,/1:{},/1:{})", k * 10, k * 10 + 8),
                }
            };
            lib.add_highlight(
                &b.book_id,
                anchor,
                "yellow",
                None,
                Some("吾輩は猫である"),
                &me.id,
            )
            .unwrap();
        }
    }
    // 他の端末 2 台: 偶数番目の本は自分より新しい位置と、ハイライト 1 つ（新規）を持つ
    for (d, dev) in ["b0b0b0b0b0b0b0b0", "c0c0c0c0c0c0c0c0"].iter().enumerate() {
        let mut recs = Records::new();
        for (i, b) in books.iter().enumerate() {
            let newer = i % 2 == 0;
            let t = if newer {
                now + 60_000 + d as i64
            } else {
                now - 60_000
            };
            recs.insert(
                b.book_id.clone(),
                BookRecord {
                    title: Some(b.title.clone()),
                    position: Some(ReadingPosition {
                        locator: Locator::Page {
                            page: 1,
                            x: None,
                            y: 0.5,
                        },
                        progress: 0.6,
                        updated_at: t,
                        device: (*dev).into(),
                    }),
                    settings: None,
                    highlights: vec![Highlight {
                        id: format!("{dev}{i:016}"),
                        anchor: HighlightAnchor::Pdf {
                            page: 0,
                            start: 1,
                            end: 5,
                            rects: vec![],
                        },
                        color: "blue".into(),
                        note: Some("他の端末のメモ".into()),
                        text: None,
                        created_at: t,
                        updated_at: t,
                        device: (*dev).into(),
                        deleted: false,
                    }],
                },
            );
        }
        let f = SyncFile::new(
            DeviceRef {
                id: (*dev).into(),
                name: Some(format!("端末{d}")),
            },
            now,
            recs,
        );
        let dir = sync_dir(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{dev}.json")), f.to_json().unwrap()).unwrap();
    }
    println!(
        "{} 冊に位置とハイライト 2 つを付け、他の端末 2 台分の同期ファイルを置いた",
        books.len()
    );
}

fn measure(lib: &Library, folder: &Path, me: &str) {
    let ids: BTreeSet<_> = lib
        .books(&BookQuery::default())
        .unwrap()
        .into_iter()
        .map(|b| b.book_id)
        .collect();
    for _ in 0..5 {
        let t0 = Instant::now();
        let read = read_folder(folder, me).unwrap();
        let t_read = t0.elapsed();
        let t1 = Instant::now();
        let local = lib.records(&ids).unwrap();
        let t_local = t1.elapsed();
        let t2 = Instant::now();
        let merged = merge(&local, read.files.iter().map(|f| &f.file.books));
        let t_merge = t2.elapsed();
        let t3 = Instant::now();
        let changes = diff(&local, &merged);
        let t_diff = t3.elapsed();
        println!(
            "files={} read_parse_ms={:.1} local_records_ms={:.1} merge_ms={:.1} diff_ms={:.1} changes={}",
            read.files.len(),
            t_read.as_secs_f64() * 1000.0,
            t_local.as_secs_f64() * 1000.0,
            t_merge.as_secs_f64() * 1000.0,
            t_diff.as_secs_f64() * 1000.0,
            changes.len()
        );
    }
}
