//! ライブラリ・読書の記録・同期の CLI（S4。PLAN §8.10）。
//!
//! ```text
//! tv lib add <フォルダ>...                  ライブラリにフォルダを加える
//! tv lib folders                            フォルダの一覧
//! tv lib scan [--covers]                    走査（差分）。--covers で表紙のサムネイルも作る
//! tv lib ls [--sort title|author|added|opened|path] [--reverse] [--folder N] [--find 語]
//!           [--hide-missing] [--limit N] [--ids]
//! tv pos get <本>                           読書位置・表示設定・ハイライトの数
//! tv pos set <本> (--page N [--y 割合] [--x 割合] | --cfi CFI [--chapter N] [--chapter-progress 割合])
//!           [--progress %] [--layout single|spread|continuous|auto] [--direction rtl|ltr|auto]
//!           [--writing vertical|horizontal|auto] [--crop on|off|auto]
//! tv hl add <本> (--cfi 範囲 | --page N --start A --end B [--rect x,y,w,h]...) [--color 色] [--note メモ] [--text 抜き書き]
//! tv hl ls <本> [--all]
//! tv hl rm <本> <ID>
//! tv sync <フォルダ> [--dry-run]            同期ファイルの書き出しと併合を 1 回
//! ```
//!
//! どれにも `--data-dir <フォルダ>` を付けられる（無ければ環境変数 `TERAVIEWER_DATA_DIR`、それも無ければ
//! 既定の `~/Library/Application Support/teraviewer`）。`<本>` はファイル・フォルダのパスか書籍 ID。
//! ページ・章の番号は 1 始まり。

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use tv_core::bookid::{self, BookId};
use tv_core::cover::{COVER_SIZE, CoverCache, CoverState, DEFAULT_MAX_BYTES};
use tv_core::device::{self, DeviceInfo};
use tv_core::inspect::{self, PdfHandler};
use tv_core::library::{BookQuery, BookSort, Library, ScanOptions, ScanPhase, default_data_dir};
use tv_core::record::{
    BookSettings, HighlightAnchor, Locator, PageLayout, ReadingDirection, WritingModeOverride,
};
use tv_core::storage::LocalStorage;
use tv_core::sync::Change;

use crate::{CliError, CliResult, measuring, ms};

/// 位置の引数と `--名前 [値]` の引数。
struct Opts {
    positional: Vec<String>,
    values: Vec<(String, String)>,
    flags: BTreeSet<String>,
}

/// 値を取らないオプション。
const FLAGS: [&str; 7] = [
    "--covers",
    "--reverse",
    "--hide-missing",
    "--ids",
    "--all",
    "--dry-run",
    "--quiet",
];

fn parse(args: &[String], allowed: &[&str]) -> CliResult<Opts> {
    let mut o = Opts {
        positional: Vec::new(),
        values: Vec::new(),
        flags: BTreeSet::new(),
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a.starts_with("--") {
            if !allowed.contains(&a.as_str()) && a != "--data-dir" {
                return Err(CliError::Usage(format!("知らないオプション: {a}")));
            }
            if FLAGS.contains(&a.as_str()) {
                o.flags.insert(a.clone());
            } else {
                let v = it
                    .next()
                    .ok_or_else(|| CliError::Usage(format!("{a} の値が無い")))?;
                o.values.push((a.clone(), v.clone()));
            }
        } else {
            o.positional.push(a.clone());
        }
    }
    Ok(o)
}

impl Opts {
    fn get(&self, name: &str) -> Option<&str> {
        self.values
            .iter()
            .rev()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
    fn all(&self, name: &str) -> Vec<&str> {
        self.values
            .iter()
            .filter(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
            .collect()
    }
    fn flag(&self, name: &str) -> bool {
        self.flags.contains(name)
    }
    fn num<T: std::str::FromStr>(&self, name: &str) -> CliResult<Option<T>> {
        self.get(name)
            .map(|v| {
                v.parse::<T>()
                    .map_err(|_| CliError::Usage(format!("{name} の値が数ではない: {v}")))
            })
            .transpose()
    }
    fn unit(&self, name: &str) -> CliResult<Option<f64>> {
        let v: Option<f64> = self.num(name)?;
        if let Some(x) = v
            && !(0.0..=1.0).contains(&x)
        {
            return Err(CliError::Usage(format!("{name} は 0〜1: {x}")));
        }
        Ok(v)
    }
    /// 1 始まりの番号を 0 始まりにする。
    fn index(&self, name: &str) -> CliResult<Option<u32>> {
        match self.num::<u32>(name)? {
            Some(0) => Err(CliError::Usage(format!("{name} は 1 以上"))),
            Some(n) => Ok(Some(n - 1)),
            None => Ok(None),
        }
    }
}

fn data_dir(o: &Opts) -> CliResult<PathBuf> {
    if let Some(d) = o.get("--data-dir") {
        return Ok(PathBuf::from(d));
    }
    if let Some(d) = std::env::var_os("TERAVIEWER_DATA_DIR").filter(|d| !d.is_empty()) {
        return Ok(PathBuf::from(d));
    }
    default_data_dir()
        .ok_or_else(|| CliError::Usage("データの場所が決められない（--data-dir を付ける）".into()))
}

fn open_library(o: &Opts) -> CliResult<Library> {
    Ok(Library::open(&data_dir(o)?)?)
}

fn host_name() -> Option<String> {
    let out = std::process::Command::new("hostname")
        .arg("-s")
        .output()
        .ok()?;
    let s = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (!s.is_empty()).then_some(s)
}

fn this_device(o: &Opts) -> CliResult<DeviceInfo> {
    let dir = data_dir(o)?;
    let name = if dir.join(device::DEVICE_FILE).exists() {
        None
    } else {
        host_name()
    };
    Ok(device::load_or_create(&dir, name.as_deref())?)
}

/// PDFium があれば PDF を読む仕組みを返す（無ければ PDF の題名はファイル名、表紙なし）。
fn pdf_handler() -> Option<tv_pdf::PdfiumHandler> {
    match tv_pdf::engine() {
        Ok(_) => Some(tv_pdf::PdfiumHandler::default()),
        Err(e) => {
            eprintln!("注意: PDF の題名・ページ数・表紙は読まない（{e}）");
            None
        }
    }
}

/// UNIX 時間のミリ秒を `2026-12-09 12:34:56 UTC` にする。
fn time_str(ms_: i64) -> String {
    let secs = ms_.div_euclid(1000);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // 日数から年月日（proleptic Gregorian。Howard Hinnant の civil_from_days）
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC",
        rem / 3600,
        rem / 60 % 60,
        rem % 60
    )
}

fn pct(p: f64) -> String {
    format!("{:.0}%", p * 100.0)
}

/// `<本>`（パスか書籍 ID）から書籍 ID と題名を決める。ライブラリにあればその ID（衝突を判定し直した
/// 全体の ID を含む）、無ければ中身から速い ID を作る。
fn resolve_book(lib: &Library, arg: &str) -> CliResult<(BookId, String)> {
    if let Ok(id) = BookId::parse(arg) {
        let title = lib
            .title_of(&id)?
            .unwrap_or_else(|| "（ライブラリに無い本）".into());
        return Ok((id, title));
    }
    let p = Path::new(arg);
    if let Some(e) = lib.find_by_path(p)? {
        return Ok((e.book_id, e.title));
    }
    let (s, rel) = LocalStorage::for_path(p)?;
    let id = bookid::quick_id(&s, &rel)?;
    let title = lib
        .title_of(&id)?
        .unwrap_or_else(|| format!("{arg}（ライブラリに無い本）"));
    Ok((id, title))
}

// ---------------------------------------------------------------------------
// tv lib

pub(crate) fn cmd_lib(args: &[String]) -> CliResult<()> {
    match args.first().map(String::as_str) {
        Some("add") => lib_add(&args[1..]),
        Some("folders") => lib_folders(&args[1..]),
        Some("scan") => lib_scan(&args[1..]),
        Some("ls") => lib_ls(&args[1..]),
        _ => Err(CliError::Usage(
            "tv lib add <フォルダ>... | tv lib folders | tv lib scan [--covers] | tv lib ls [--sort …]"
                .into(),
        )),
    }
}

fn lib_add(args: &[String]) -> CliResult<()> {
    let o = parse(args, &[])?;
    if o.positional.is_empty() {
        return Err(CliError::Usage("tv lib add <フォルダ>...".into()));
    }
    let lib = open_library(&o)?;
    for p in &o.positional {
        // smb:// の URL はそのまま加える（S10。つなぐのはアプリ。CLI の走査は SMB につながず「つながらない」と出す）
        let f = if tv_core::remote::is_remote(p) {
            lib.add_remote_folder(p)?
        } else {
            lib.add_folder(Path::new(p))?
        };
        println!("フォルダ {}: {}", f.id, f.path.display());
    }
    println!("次に tv lib scan で走査する（SMB のフォルダはアプリで走査する）");
    Ok(())
}

fn lib_folders(args: &[String]) -> CliResult<()> {
    let o = parse(args, &[])?;
    let lib = open_library(&o)?;
    for f in lib.folders()? {
        println!(
            "{:>3}  {}  （最後の走査: {}）",
            f.id,
            f.path.display(),
            f.last_scan.map_or_else(|| "まだ".into(), time_str)
        );
    }
    Ok(())
}

fn lib_scan(args: &[String]) -> CliResult<()> {
    let o = parse(args, &["--covers", "--quiet"])?;
    let lib = open_library(&o)?;
    if lib.folders()?.is_empty() {
        return Err(CliError::Usage(
            "フォルダが無い（先に tv lib add <フォルダ>）".into(),
        ));
    }
    let handler = pdf_handler();
    let pdf: Option<&dyn PdfHandler> = handler.as_ref().map(|h| h as &dyn PdfHandler);
    let extract = tv_core::archive::ExtractCache::for_data_dir(lib.data_dir());
    let opts = ScanOptions {
        pdf,
        extract: Some(&extract),
        ..ScanOptions::default()
    };
    let quiet = o.flag("--quiet");
    let t0 = Instant::now();
    let mut last = Instant::now();
    let report = lib.scan(&opts, &AtomicBool::new(false), &mut |p| {
        if !quiet && p.phase == ScanPhase::Reading && last.elapsed().as_millis() >= 500 {
            last = Instant::now();
            eprintln!("  読んでいる: {}/{} {}", p.done, p.total, p.current);
        }
    })?;
    let t_scan = t0.elapsed();
    println!(
        "見つけた本 {}（新しく {}、読み直し {}、変わらず {}、動いた {}、一覧から消した {}、届かない {}、ID の衝突 {}、手元に無い（iCloud）{}、届かないフォルダ {}）",
        report.found,
        report.added,
        report.updated,
        report.unchanged,
        report.moved,
        report.removed,
        report.unavailable,
        report.collisions,
        report.cloud,
        report.unreachable
    );
    for (rel, e) in &report.errors {
        println!("  読めない: {rel}（{e}）");
    }
    let mut t_cover = None;
    if o.flag("--covers") {
        let t1 = Instant::now();
        let cache = CoverCache::new(lib.covers_dir(), DEFAULT_MAX_BYTES)?;
        let (mut made, mut none, mut failed) = (0, 0, 0);
        let mut per_kind: std::collections::BTreeMap<&str, (usize, f64)> = Default::default();
        for b in lib.books(&BookQuery {
            hide_missing: true,
            ..BookQuery::default()
        })? {
            // 中身が手元に無い iCloud の本（読むとダウンロードが始まる）・SMB の本（CLI はつながない）は飛ばす（S10）
            if b.cloud || b.is_remote() {
                continue;
            }
            let was_cached = cache.get(&b.book_id).is_some();
            let tb = Instant::now();
            let st = cache.get_or_create(&b.book_id, || {
                // 書庫の中の本（S8b）は取り出してから
                let (s, rel) = tv_core::archive::open_book_at(
                    &b.path,
                    b.member.as_deref(),
                    tv_core::archive::MemberLimits::default(),
                    Some(&extract),
                )?;
                inspect::cover_image(s, &rel, b.format, COVER_SIZE, pdf)
            });
            if !was_cached {
                let e = per_kind.entry(b.format.as_str()).or_insert((0usize, 0f64));
                e.0 += 1;
                e.1 += ms(tb.elapsed());
            }
            match st {
                Ok(CoverState::Cached(_)) if !was_cached => made += 1,
                Ok(CoverState::NoCover) if !was_cached => none += 1,
                Ok(_) => {}
                Err(e) => {
                    failed += 1;
                    println!("  表紙を作れない: {}（{e}）", b.rel_path);
                }
            }
        }
        let pr = cache.prune()?;
        t_cover = Some(t1.elapsed());
        if measuring() {
            for (k, (n, t)) in &per_kind {
                eprintln!(
                    "measure: cover kind={k} count={n} total_ms={t:.1} each_ms={:.2}",
                    t / *n as f64
                );
            }
        }
        println!(
            "表紙: 新しく {made}、表紙なし {none}、失敗 {failed}。キャッシュ {} バイト（{}）",
            pr.total_bytes,
            cache.dir().display()
        );
    }
    if measuring() {
        eprintln!(
            "measure: scan_ms={:.1} covers_ms={}",
            ms(t_scan),
            t_cover.map_or_else(|| "-".into(), |d| format!("{:.1}", ms(d)))
        );
    }
    Ok(())
}

fn lib_ls(args: &[String]) -> CliResult<()> {
    let o = parse(
        args,
        &[
            "--sort",
            "--reverse",
            "--folder",
            "--find",
            "--hide-missing",
            "--limit",
            "--ids",
        ],
    )?;
    let sort = match o.get("--sort") {
        Some(s) => BookSort::parse(s).ok_or_else(|| {
            CliError::Usage(format!(
                "--sort は title・author・added・opened・path のどれか: {s}"
            ))
        })?,
        None => BookSort::Title,
    };
    let lib = open_library(&o)?;
    let q = BookQuery {
        sort,
        reverse: o.flag("--reverse"),
        folder: o.num("--folder")?,
        text: o.get("--find").map(str::to_string),
        hide_missing: o.flag("--hide-missing"),
        limit: o.num("--limit")?,
    };
    let t0 = Instant::now();
    let books = lib.books(&q)?;
    let t_query = t0.elapsed();
    let mut out = std::io::stdout().lock();
    use std::io::Write;
    for b in &books {
        let state = if b.missing {
            "  （届かない）"
        } else if b.error.is_some() {
            "  （読めない）"
        } else {
            ""
        };
        let line = format!(
            "{:>5}  {:<6} {:>5}  {}{}  [{}]{}{}",
            b.progress.map_or_else(|| "-".into(), pct),
            b.format.as_str(),
            b.pages.map_or_else(|| "-".into(), |p| p.to_string()),
            b.title,
            b.authors
                .as_deref()
                .map_or_else(String::new, |a| format!(" / {a}")),
            b.rel_path,
            state,
            if o.flag("--ids") {
                format!("  {}", b.book_id)
            } else {
                String::new()
            }
        );
        if writeln!(out, "{line}").is_err() {
            return Ok(());
        }
    }
    let _ = writeln!(out, "{} 冊", books.len());
    if measuring() {
        eprintln!("measure: query_ms={:.2} rows={}", ms(t_query), books.len());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// tv pos

pub(crate) fn cmd_pos(args: &[String]) -> CliResult<()> {
    match args.first().map(String::as_str) {
        Some("get") => pos_get(&args[1..]),
        Some("set") => pos_set(&args[1..]),
        _ => Err(CliError::Usage(
            "tv pos get <本> | tv pos set <本> …".into(),
        )),
    }
}

fn describe_locator(l: &Locator) -> String {
    match l {
        Locator::Epub {
            cfi,
            chapter,
            chapter_progress,
        } => format!(
            "EPUB 第 {} 章{}・{cfi}",
            chapter + 1,
            chapter_progress.map_or_else(String::new, |p| format!("（章の中 {}）", pct(p)))
        ),
        Locator::Page { page, x, y } => format!(
            "{} ページ目（上から {}{}）",
            page + 1,
            pct(*y),
            x.map_or_else(String::new, |x| format!("・左から {}", pct(x)))
        ),
    }
}

fn describe_settings(s: &BookSettings) -> String {
    let mut v = Vec::new();
    if let Some(l) = s.layout {
        v.push(match l {
            PageLayout::Single => "単ページ",
            PageLayout::Spread => "見開き",
            PageLayout::Continuous => "連続",
        });
    }
    if let Some(d) = s.direction {
        v.push(match d {
            ReadingDirection::Rtl => "右開き",
            ReadingDirection::Ltr => "左開き",
        });
    }
    if let Some(w) = s.writing_mode {
        v.push(match w {
            WritingModeOverride::Vertical => "縦書き",
            WritingModeOverride::Horizontal => "横書き",
        });
    }
    if let Some(c) = s.crop {
        v.push(if c {
            "余白削除あり"
        } else {
            "余白削除なし"
        });
    }
    if v.is_empty() {
        "本の指定・既定に従う".into()
    } else {
        v.join("・")
    }
}

fn pos_get(args: &[String]) -> CliResult<()> {
    let o = parse(args, &[])?;
    let [book] = o.positional.as_slice() else {
        return Err(CliError::Usage("tv pos get <本>".into()));
    };
    let lib = open_library(&o)?;
    let (id, title) = resolve_book(&lib, book)?;
    println!("本: {title}（{id}）");
    match lib.position(&id)? {
        Some(p) => {
            println!("位置: {}", describe_locator(&p.locator));
            println!("進み具合: {}", pct(p.progress));
            println!("更新: {}（端末 {}）", time_str(p.updated_at), p.device);
        }
        None => println!("位置: 記録なし"),
    }
    match lib.settings(&id)? {
        Some(s) => println!(
            "表示設定: {}（更新 {}、端末 {}）",
            describe_settings(&s),
            time_str(s.updated_at),
            s.device
        ),
        None => println!("表示設定: 記録なし"),
    }
    let all = lib.highlights(&id, true)?;
    let deleted = all.iter().filter(|h| h.deleted).count();
    println!(
        "ハイライト: {} 件（削除の印 {deleted} 件）",
        all.len() - deleted
    );
    Ok(())
}

fn pos_set(args: &[String]) -> CliResult<()> {
    let o = parse(
        args,
        &[
            "--page",
            "--x",
            "--y",
            "--cfi",
            "--chapter",
            "--chapter-progress",
            "--progress",
            "--layout",
            "--direction",
            "--writing",
            "--crop",
        ],
    )?;
    let [book] = o.positional.as_slice() else {
        return Err(CliError::Usage("tv pos set <本> …".into()));
    };
    let lib = open_library(&o)?;
    let dev = this_device(&o)?;
    let (id, title) = resolve_book(&lib, book)?;
    let progress = match o.num::<f64>("--progress")? {
        Some(p) if (0.0..=100.0).contains(&p) => Some(p / 100.0),
        Some(p) => return Err(CliError::Usage(format!("--progress は 0〜100（%）: {p}"))),
        None => None,
    };
    let locator = match (o.get("--cfi"), o.index("--page")?) {
        (Some(_), Some(_)) => {
            return Err(CliError::Usage("--cfi と --page は一緒に使えない".into()));
        }
        (Some(cfi), None) => {
            let c = tv_core::cfi::Cfi::parse(cfi)?;
            let chapter = match o.index("--chapter")? {
                Some(n) => n,
                None => c
                    .spine_index()
                    .and_then(|i| u32::try_from(i).ok())
                    .unwrap_or(0),
            };
            Some(Locator::Epub {
                cfi: c.to_string(),
                chapter,
                chapter_progress: o.unit("--chapter-progress")?,
            })
        }
        (None, Some(page)) => Some(Locator::Page {
            page,
            x: o.unit("--x")?,
            y: o.unit("--y")?.unwrap_or(0.0),
        }),
        (None, None) => None,
    };
    if let Some(l) = locator {
        let p = lib.set_position(&id, l, progress.unwrap_or(0.0), &dev.id)?;
        println!(
            "位置を記録: {title} — {}・{}（{}）",
            describe_locator(&p.locator),
            pct(p.progress),
            time_str(p.updated_at)
        );
    } else if progress.is_some() {
        return Err(CliError::Usage(
            "--progress は --page か --cfi と一緒に".into(),
        ));
    }
    let wants_settings = ["--layout", "--direction", "--writing", "--crop"]
        .iter()
        .any(|k| o.get(k).is_some());
    if wants_settings {
        let mut s = lib.settings(&id)?.unwrap_or_default();
        let bad = |k: &str, v: &str| CliError::Usage(format!("{k} の値が違う: {v}"));
        if let Some(v) = o.get("--layout") {
            s.layout = match v {
                "single" => Some(PageLayout::Single),
                "spread" => Some(PageLayout::Spread),
                "continuous" => Some(PageLayout::Continuous),
                "auto" => None,
                _ => return Err(bad("--layout", v)),
            };
        }
        if let Some(v) = o.get("--direction") {
            s.direction = match v {
                "rtl" => Some(ReadingDirection::Rtl),
                "ltr" => Some(ReadingDirection::Ltr),
                "auto" => None,
                _ => return Err(bad("--direction", v)),
            };
        }
        if let Some(v) = o.get("--writing") {
            s.writing_mode = match v {
                "vertical" => Some(WritingModeOverride::Vertical),
                "horizontal" => Some(WritingModeOverride::Horizontal),
                "auto" => None,
                _ => return Err(bad("--writing", v)),
            };
        }
        if let Some(v) = o.get("--crop") {
            s.crop = match v {
                "on" => Some(true),
                "off" => Some(false),
                "auto" => None,
                _ => return Err(bad("--crop", v)),
            };
        }
        let s = lib.set_settings(&id, &s, &dev.id)?;
        println!("表示設定を記録: {title} — {}", describe_settings(&s));
    }
    if !wants_settings && o.get("--page").is_none() && o.get("--cfi").is_none() {
        return Err(CliError::Usage(
            "--page・--cfi か --layout・--direction・--writing・--crop のどれかが要る".into(),
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// tv hl

pub(crate) fn cmd_hl(args: &[String]) -> CliResult<()> {
    match args.first().map(String::as_str) {
        Some("add") => hl_add(&args[1..]),
        Some("ls") => hl_ls(&args[1..]),
        Some("rm") => hl_rm(&args[1..]),
        _ => Err(CliError::Usage(
            "tv hl add <本> … | tv hl ls <本> [--all] | tv hl rm <本> <ID>".into(),
        )),
    }
}

fn hl_add(args: &[String]) -> CliResult<()> {
    let o = parse(
        args,
        &[
            "--cfi", "--page", "--start", "--end", "--rect", "--color", "--note", "--text",
        ],
    )?;
    let [book] = o.positional.as_slice() else {
        return Err(CliError::Usage("tv hl add <本> …".into()));
    };
    let anchor = match (o.get("--cfi"), o.index("--page")?) {
        (Some(cfi), None) => HighlightAnchor::Epub {
            cfi: tv_core::cfi::Cfi::parse(cfi)?.to_string(),
        },
        (None, Some(page)) => {
            let start = o
                .num::<u32>("--start")?
                .ok_or_else(|| CliError::Usage("--start が要る".into()))?;
            let end = o
                .num::<u32>("--end")?
                .ok_or_else(|| CliError::Usage("--end が要る".into()))?;
            let mut rects = Vec::new();
            for r in o.all("--rect") {
                let v: Vec<f32> = r.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                let [x, y, w, h] = v.as_slice() else {
                    return Err(CliError::Usage(format!("--rect は x,y,幅,高さ: {r}")));
                };
                rects.push([*x, *y, *w, *h]);
            }
            HighlightAnchor::Pdf {
                page,
                start,
                end,
                rects,
            }
        }
        _ => {
            return Err(CliError::Usage(
                "--cfi（EPUB）か --page・--start・--end（PDF）のどちらか".into(),
            ));
        }
    };
    let lib = open_library(&o)?;
    let dev = this_device(&o)?;
    let (id, title) = resolve_book(&lib, book)?;
    let h = lib.add_highlight(
        &id,
        anchor,
        o.get("--color").unwrap_or("yellow"),
        o.get("--note"),
        o.get("--text"),
        &dev.id,
    )?;
    println!("ハイライトを足した: {title} — {}（{}）", h.id, h.color);
    Ok(())
}

fn hl_ls(args: &[String]) -> CliResult<()> {
    let o = parse(args, &["--all"])?;
    let [book] = o.positional.as_slice() else {
        return Err(CliError::Usage("tv hl ls <本> [--all]".into()));
    };
    let lib = open_library(&o)?;
    let (id, title) = resolve_book(&lib, book)?;
    let hs = lib.highlights(&id, o.flag("--all"))?;
    println!("本: {title}（{id}）");
    for h in &hs {
        let at = match &h.anchor {
            HighlightAnchor::Epub { cfi } => cfi.clone(),
            HighlightAnchor::Pdf {
                page, start, end, ..
            } => format!("{} ページ目 文字 {start}〜{end}", page + 1),
        };
        println!(
            "{}  {:<8} {}{}{}{}",
            h.id,
            h.color,
            at,
            h.text
                .as_deref()
                .map_or_else(String::new, |t| format!("「{t}」")),
            h.note
                .as_deref()
                .map_or_else(String::new, |n| format!(" メモ: {n}")),
            if h.deleted {
                "  （削除の印）"
            } else {
                ""
            }
        );
    }
    println!("{} 件", hs.len());
    Ok(())
}

fn hl_rm(args: &[String]) -> CliResult<()> {
    let o = parse(args, &[])?;
    let [book, hid] = o.positional.as_slice() else {
        return Err(CliError::Usage("tv hl rm <本> <ID>".into()));
    };
    let lib = open_library(&o)?;
    let dev = this_device(&o)?;
    let (id, _) = resolve_book(&lib, book)?;
    let h = lib.delete_highlight(&id, hid, &dev.id)?;
    println!("消した（削除の印を残す）: {}", h.id);
    Ok(())
}

// ---------------------------------------------------------------------------
// tv sync

fn describe_change(c: &Change, lib: &Library) -> String {
    let name = |b: &BookId| -> String {
        lib.title_of(b)
            .ok()
            .flatten()
            .unwrap_or_else(|| b.to_string())
    };
    match c {
        Change::Position { book, position } => format!(
            "位置        {} — {}・{}（端末 {}、{}）",
            name(book),
            describe_locator(&position.locator),
            pct(position.progress),
            position.device,
            time_str(position.updated_at)
        ),
        Change::Settings { book, settings } => format!(
            "表示設定    {} — {}（端末 {}）",
            name(book),
            describe_settings(settings),
            settings.device
        ),
        Change::HighlightAdded { book, highlight } => format!(
            "ハイライト+ {} — {}（{}、端末 {}）",
            name(book),
            highlight.id,
            highlight.color,
            highlight.device
        ),
        Change::HighlightUpdated { book, highlight } => format!(
            "ハイライト~ {} — {}（{}、端末 {}）",
            name(book),
            highlight.id,
            highlight.color,
            highlight.device
        ),
        Change::HighlightDeleted { book, highlight } => format!(
            "ハイライト- {} — {}（端末 {}）",
            name(book),
            highlight.id,
            highlight.device
        ),
    }
}

pub(crate) fn cmd_sync(args: &[String]) -> CliResult<()> {
    let o = parse(args, &["--dry-run"])?;
    let [folder] = o.positional.as_slice() else {
        return Err(CliError::Usage("tv sync <フォルダ> [--dry-run]".into()));
    };
    let lib = open_library(&o)?;
    let dev = this_device(&o)?;
    let dry = o.flag("--dry-run");
    let t0 = Instant::now();
    let r = lib.sync_folder(Path::new(folder), &dev, dry)?;
    let elapsed = t0.elapsed();
    println!(
        "端末: {}{}{}",
        dev.id,
        dev.name
            .as_deref()
            .map_or_else(String::new, |n| format!("（{n}）")),
        if dry {
            "  ※予行（何も書かない）"
        } else {
            ""
        }
    );
    println!("読んだ同期ファイル: {}", r.files.len());
    for (p, device, own, copy) in &r.files {
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        println!(
            "  {name}  端末 {device}{}{}",
            if *own { "（自分）" } else { "" },
            if *copy {
                "（複製。消さずに併合に使う）"
            } else {
                ""
            }
        );
    }
    for p in &r.pending {
        println!(
            "  手元に無い（iCloud。読まない）: {}",
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        );
    }
    for i in &r.issues {
        println!(
            "  読み飛ばし: {} — {}",
            i.path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            i.message
        );
    }
    println!(
        "{}: {}",
        if dry {
            "取り込む変化"
        } else {
            "取り込んだ変化"
        },
        r.changes.len()
    );
    for c in &r.changes {
        println!("  {}", describe_change(c, &lib));
    }
    println!(
        "自分の同期ファイル: {}（{} 冊）— {}",
        r.own_file.display(),
        r.books_in_file,
        match (dry, r.own_file_written) {
            (true, true) => "書き換えることになる",
            (false, true) => "書いた",
            (_, false) => "変わらないので書かない",
        }
    );
    if measuring() {
        eprintln!(
            "measure: sync_ms={:.1} files={} books={} changes={}",
            ms(elapsed),
            r.files.len(),
            r.books_in_file,
            r.changes.len()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_utc_time() {
        assert_eq!(time_str(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(time_str(1_765_250_096_000), "2025-12-09 03:14:56 UTC");
        assert_eq!(time_str(951_782_400_000), "2000-02-29 00:00:00 UTC");
    }
}