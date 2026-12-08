//! teraviewer のコアを操作する CLI（`tv`）。
//!
//! ```text
//! tv --version
//! tv info <パス>                                   種類・ページ数・各ページの名前と寸法（EPUB なら題名・著者・書字方向等）
//! tv page <パス> <番号> -o <出力.png> [--width N] [--height N] [--crop]
//! tv flip <パス> [--width N] [--height N] [--count N] [--interval-ms N]
//! tv toc <epub|pdf>                                目次（PDF はしおり）・ページ番号の一覧・ランドマーク
//! tv text <epub|pdf> [--chapter N] [--page N]      本文の文字（EPUB はルビを除く）
//! tv search <epub|pdf> <語> [--max N]              本文の検索（NFKC・大文字小文字を同一視）
//! tv cover <epub> -o <出力>                        表紙の画像をそのまま書き出す
//! tv links <pdf> [--page N]                        PDF のリンク（矩形と行き先）
//! tv annots <pdf> [--page N]                       PDF の注釈（種類・矩形・内容）
//! tv lib add|folders|scan|ls …                     ライブラリ（S4。library_cmd.rs）
//! tv pos get|set <本> …                            読書位置・表示設定
//! tv hl add|ls|rm <本> …                           ハイライト
//! tv sync <フォルダ> [--dry-run]                    同期ファイルの書き出しと併合を 1 回
//! ```
//!
//! PDF には `--password <パスワード>` を付けられる。`tv page` の PDF は `--no-annots` で注釈を描かない。
//! 番号は 1 始まり。環境変数 `TERAVIEWER_MEASURE=1` で、時間の内訳を標準エラーに出す。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use tv_core::book::{self, Container, Limits};
use tv_core::cache::{CacheOptions, PageCache};
use tv_core::crop::{CropOptions, detect_content};
use tv_core::epub::{self, Epub, TocEntry};
use tv_core::img::{self, DecodeOptions};
use tv_pdf::{LinkTarget, OpenOptions, OutlineEntry, PdfDoc, RectF, RenderOptions};

mod library_cmd;

const USAGE: &str = "使い方:
  tv --version
  tv info <パス>
  tv page <パス> <番号> -o <出力.png> [--width N] [--height N] [--crop]
  tv flip <パス> [--width N] [--height N] [--count N] [--interval-ms N]
  tv toc <epub|pdf>
  tv text <epub|pdf> [--chapter N] [--page N]
  tv search <epub|pdf> <語> [--max N]
  tv cover <epub> -o <出力>
  tv links <pdf> [--page N]
  tv annots <pdf> [--page N]
  tv lib add <フォルダ>... | tv lib folders | tv lib scan [--covers]
  tv lib ls [--sort title|author|added|opened|path] [--reverse] [--folder N] [--find 語] [--hide-missing] [--limit N] [--ids]
  tv pos get <本>
  tv pos set <本> (--page N [--y 割合] [--x 割合] | --cfi CFI [--chapter N] [--chapter-progress 割合]) [--progress %]
             [--layout single|spread|continuous|auto] [--direction rtl|ltr|auto] [--writing vertical|horizontal|auto] [--crop on|off|auto]
  tv hl add <本> (--cfi 範囲 | --page N --start A --end B [--rect x,y,w,h]) [--color 色] [--note メモ] [--text 抜き書き]
  tv hl ls <本> [--all] | tv hl rm <本> <ID>
  tv sync <フォルダ> [--dry-run]
lib・pos・hl・sync には --data-dir <フォルダ> を付けられる（無ければ $TERAVIEWER_DATA_DIR、既定は
~/Library/Application Support/teraviewer）。<本> はパスか書籍 ID。
番号は 1 始まり。<パス> は画像・フォルダ・zip（cbz）・rar（cbr）・EPUB（zip か展開済みのフォルダ）・PDF。
PDF には --password <パスワード> を付けられる。tv page の PDF は既定で幅 1920、--no-annots で注釈を描かない。";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("--version" | "-V") => {
            println!("tv {}", tv_core::VERSION);
            Ok(())
        }
        Some("info") => cmd_info(&args[1..]),
        Some("page") => cmd_page(&args[1..]),
        Some("flip") => cmd_flip(&args[1..]),
        Some("toc") => cmd_toc(&args[1..]),
        Some("text") => cmd_text(&args[1..]),
        Some("search") => cmd_search(&args[1..]),
        Some("cover") => cmd_cover(&args[1..]),
        Some("links") => cmd_links(&args[1..]),
        Some("annots") => cmd_annots(&args[1..]),
        Some("lib") => library_cmd::cmd_lib(&args[1..]),
        Some("pos") => library_cmd::cmd_pos(&args[1..]),
        Some("hl") => library_cmd::cmd_hl(&args[1..]),
        Some("sync") => library_cmd::cmd_sync(&args[1..]),
        Some("--help" | "-h") => {
            println!("{USAGE}");
            Ok(())
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(CliError::Usage(m)) => {
            eprintln!("{m}\n{USAGE}");
            ExitCode::from(2)
        }
        Err(CliError::Core(e)) => {
            eprintln!("tv: {e}");
            ExitCode::FAILURE
        }
    }
}

enum CliError {
    Usage(String),
    Core(tv_core::Error),
}

impl From<tv_core::Error> for CliError {
    fn from(e: tv_core::Error) -> Self {
        CliError::Core(e)
    }
}

type CliResult<T> = Result<T, CliError>;

/// 位置の引数と `--名前 値` の引数。
#[derive(Default)]
struct Args {
    positional: Vec<String>,
    output: Option<PathBuf>,
    width: Option<u32>,
    height: Option<u32>,
    count: Option<usize>,
    interval_ms: Option<u64>,
    crop: bool,
    chapter: Option<usize>,
    max: Option<usize>,
    page: Option<usize>,
    password: Option<String>,
    no_annots: bool,
}

fn parse(args: &[String]) -> CliResult<Args> {
    let mut a = Args::default();
    let mut it = args.iter();
    let num = |name: &str, v: Option<&String>| -> CliResult<u64> {
        let v = v.ok_or_else(|| CliError::Usage(format!("{name} の値が無い")))?;
        v.parse::<u64>()
            .map_err(|_| CliError::Usage(format!("{name} は 0 以上の整数: {v}")))
    };
    let px = |v: u64| u32::try_from(v).unwrap_or(u32::MAX);
    while let Some(s) = it.next() {
        match s.as_str() {
            "-o" | "--output" => {
                let v = it
                    .next()
                    .ok_or_else(|| CliError::Usage("-o の値が無い".into()))?;
                a.output = Some(PathBuf::from(v));
            }
            "--width" => a.width = Some(px(num("--width", it.next())?)),
            "--height" => a.height = Some(px(num("--height", it.next())?)),
            "--count" => {
                a.count = Some(usize::try_from(num("--count", it.next())?).unwrap_or(usize::MAX))
            }
            "--interval-ms" => a.interval_ms = Some(num("--interval-ms", it.next())?),
            "--crop" => a.crop = true,
            "--chapter" => {
                let n = usize::try_from(num("--chapter", it.next())?).unwrap_or(usize::MAX);
                if n == 0 {
                    return Err(CliError::Usage("--chapter は 1 以上".into()));
                }
                a.chapter = Some(n);
            }
            "--max" => {
                a.max = Some(usize::try_from(num("--max", it.next())?).unwrap_or(usize::MAX))
            }
            "--page" => {
                let n = usize::try_from(num("--page", it.next())?).unwrap_or(usize::MAX);
                if n == 0 {
                    return Err(CliError::Usage("--page は 1 以上".into()));
                }
                a.page = Some(n);
            }
            "--password" => {
                let v = it
                    .next()
                    .ok_or_else(|| CliError::Usage("--password の値が無い".into()))?;
                a.password = Some(v.clone());
            }
            "--no-annots" => a.no_annots = true,
            other if other.starts_with('-') && other.len() > 1 => {
                return Err(CliError::Usage(format!("知らないオプション: {other}")));
            }
            other => a.positional.push(other.to_string()),
        }
    }
    if a.width == Some(0) || a.height == Some(0) {
        return Err(CliError::Usage("--width・--height は 1 以上".into()));
    }
    Ok(a)
}

fn measuring() -> bool {
    std::env::var_os("TERAVIEWER_MEASURE").is_some_and(|v| v == "1")
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn open(path: &str) -> CliResult<Box<dyn Container>> {
    Ok(book::open_local(Path::new(path), Limits::default())?)
}

fn cmd_info(args: &[String]) -> CliResult<()> {
    let a = parse(args)?;
    let [path] = a.positional.as_slice() else {
        return Err(CliError::Usage("tv info <パス>".into()));
    };
    if tv_pdf::is_pdf_local(Path::new(path)) {
        return pdf_info(path, &a);
    }
    if epub::is_epub_local(Path::new(path)) {
        return epub_info(path);
    }
    let t0 = Instant::now();
    let mut b = open(path)?;
    let opened = t0.elapsed();
    let mut out = std::io::stdout().lock();
    // 出力の先が閉じられた（`| head` 等）ら、そこで黙って終える
    let mut emit = |line: String| writeln!(out, "{line}").is_ok();
    if !emit(format!("種類: {}", b.kind().name())) || !emit(format!("ページ数: {}", b.len()))
    {
        return Ok(());
    }
    for i in 0..b.len() {
        let name = b.pages()[i].name.clone();
        let line = match img::probe_page(b.as_mut(), i) {
            Ok(info) => format!(
                "{:>5}  {}×{}  {}  {}",
                i + 1,
                info.width,
                info.height,
                info.format.name(),
                name
            ),
            Err(e) => format!("{:>5}  ?  ?  {}  （{}）", i + 1, name, e),
        };
        if !emit(line) {
            return Ok(());
        }
    }
    if measuring() {
        eprintln!(
            "measure: open_ms={:.1} total_ms={:.1}",
            ms(opened),
            ms(t0.elapsed())
        );
    }
    Ok(())
}

fn cmd_page(args: &[String]) -> CliResult<()> {
    let a = parse(args)?;
    let [path, number] = a.positional.as_slice() else {
        return Err(CliError::Usage(
            "tv page <パス> <番号> -o <出力.png>".into(),
        ));
    };
    let Some(out) = a.output.clone() else {
        return Err(CliError::Usage("-o <出力.png> が要る".into()));
    };
    let n: usize = number
        .parse()
        .ok()
        .filter(|n| *n >= 1)
        .ok_or_else(|| CliError::Usage(format!("番号は 1 以上: {number}")))?;
    if tv_pdf::is_pdf_local(Path::new(path)) {
        return pdf_page(path, n, &out, &a);
    }
    let t0 = Instant::now();
    let mut b = open(path)?;
    let t_open = t0.elapsed();
    let bytes = b.read_page(n - 1)?;
    let t_read = t0.elapsed();
    let opts = DecodeOptions {
        max_width: a.width,
        max_height: a.height,
        ..DecodeOptions::default()
    };
    let mut decoded = img::decode(&bytes, &opts)?;
    let t_decode = t0.elapsed();
    let mut crop_note = String::new();
    if a.crop {
        if let Some(r) = detect_content(
            &decoded.rgba,
            decoded.width,
            decoded.height,
            &CropOptions::default(),
        ) {
            crop_note = format!(
                "。余白を切り抜いた（{}×{} の x={} y={} から {}×{}）",
                decoded.width, decoded.height, r.x, r.y, r.width, r.height
            );
            decoded = decoded.crop(r);
        } else {
            crop_note = "。余白は検出されなかった".into();
        }
    }
    let t_crop = t0.elapsed();
    let (w, h) = (decoded.width, decoded.height);
    let png = decoded.to_png()?;
    // 書くのは利用者が -o で指定した出力のファイルだけ（本のファイルには書かない）
    std::fs::write(&out, png).map_err(|e| CliError::Core(tv_core::Error::from(e)))?;
    println!(
        "{n} ページ目を {w}×{h} で {} に書いた{crop_note}",
        out.display()
    );
    if measuring() {
        eprintln!(
            "measure: open_ms={:.1} read_ms={:.1} decode_ms={:.1} crop_ms={:.1} first_page_ms={:.1} total_ms={:.1}",
            ms(t_open),
            ms(t_read - t_open),
            ms(t_decode - t_read),
            ms(t_crop - t_decode),
            ms(t_decode),
            ms(t0.elapsed())
        );
    }
    Ok(())
}

/// 先読みのキャッシュを使ってページを順にめくる（計測用）。めくりごとの待ち時間を出す。
fn cmd_flip(args: &[String]) -> CliResult<()> {
    let a = parse(args)?;
    let [path] = a.positional.as_slice() else {
        return Err(CliError::Usage("tv flip <パス>".into()));
    };
    let t0 = Instant::now();
    let b = open(path)?;
    let n = b.len();
    let count = a.count.unwrap_or(n).min(n);
    let interval = Duration::from_millis(a.interval_ms.unwrap_or(0));
    let opts = CacheOptions {
        decode: DecodeOptions {
            max_width: a.width,
            max_height: a.height,
            ..DecodeOptions::default()
        },
        ..CacheOptions::default()
    };
    let cache = PageCache::new(b, opts);
    let mut waits = Vec::with_capacity(count);
    let mut first_ms = 0.0;
    let mut max_cached = 0usize;
    let mut errors = 0usize;
    for i in 0..count {
        let t = Instant::now();
        let r = cache.get_blocking(i, Duration::from_secs(60));
        cache.request(i);
        let w = t.elapsed();
        if r.is_err() {
            errors += 1;
        }
        if i == 0 {
            first_ms = ms(t0.elapsed());
        }
        waits.push(ms(w));
        max_cached = max_cached.max(cache.cached_bytes());
        if !interval.is_zero() {
            std::thread::sleep(interval);
        }
    }
    let total = t0.elapsed();
    let mut sorted = waits.clone();
    sorted.sort_by(f64::total_cmp);
    let pct = |p: f64| {
        let i = ((sorted.len().saturating_sub(1)) as f64 * p).round() as usize;
        sorted.get(i).copied().unwrap_or(0.0)
    };
    let fast = waits.iter().filter(|w| **w < 1.0).count();
    println!(
        "めくり {count} 回: 最初のページまで {first_ms:.1} ms、待ちの中央値 {:.2} ms・p95 {:.2} ms・最大 {:.2} ms、1 ms 未満 {fast} 回、失敗 {errors} 回、キャッシュの最大 {:.1} MiB、全体 {:.2} 秒",
        pct(0.5),
        pct(0.95),
        pct(1.0),
        max_cached as f64 / (1024.0 * 1024.0),
        total.as_secs_f64()
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// EPUB

fn open_epub(path: &str) -> CliResult<(Epub, Duration)> {
    let t0 = Instant::now();
    let e = Epub::open_local(Path::new(path))?;
    Ok((e, t0.elapsed()))
}

fn epub_info(path: &str) -> CliResult<()> {
    let (e, opened) = open_epub(path)?;
    let md = e.metadata();
    let none = || "（なし）".to_string();
    let linear = e.spine().iter().filter(|s| s.linear).count();
    let nav = e.navigation();
    let nav_src = match nav.source {
        epub::NavSource::Nav => "EPUB 3 の nav",
        epub::NavSource::Ncx => "EPUB 2 の NCX",
        epub::NavSource::None => "なし",
    };
    let layout = if e.is_fixed_layout() {
        format!(
            "固定レイアウト（pre-paginated、見開き {:?}）",
            e.rendition().spread
        )
    } else {
        "リフロー（固定レイアウトではない）".to_string()
    };
    println!("種類: EPUB");
    println!(
        "EPUB の版: {}",
        if e.version().is_empty() {
            "?"
        } else {
            e.version()
        }
    );
    println!("題名: {}", md.title.clone().unwrap_or_else(none));
    println!(
        "著者: {}",
        if md.creators.is_empty() {
            none()
        } else {
            md.creators.join("、")
        }
    );
    println!(
        "言語: {}",
        if md.languages.is_empty() {
            none()
        } else {
            md.languages.join("、")
        }
    );
    println!(
        "識別子: {}",
        md.unique_identifier.clone().unwrap_or_else(none)
    );
    println!("書字方向: {}", e.direction().describe());
    println!("レイアウト: {layout}");
    println!("章数（spine）: {}（linear {linear}）", e.spine().len());
    println!(
        "目次: {} 項目（{nav_src}）、ページ番号の一覧 {}、ランドマーク {}",
        TocEntry::count(&nav.toc),
        nav.page_list.len(),
        nav.landmarks.len()
    );
    match e.cover() {
        Some(c) => println!(
            "表紙: {}（{}）",
            c.path.clone().unwrap_or_else(|| c.href.clone()),
            c.media_type
        ),
        None => println!("表紙: なし"),
    }
    let obf = &e.encryption().obfuscated;
    if !obf.is_empty() {
        println!("難読化されたフォント: {} 個", obf.len());
    }
    for w in e.warnings() {
        println!("注意: {w}");
    }
    if measuring() {
        eprintln!("measure: open_ms={:.1}", ms(opened));
    }
    Ok(())
}

fn print_toc(entries: &[TocEntry], depth: usize, out: &mut impl Write) -> bool {
    for t in entries {
        let place = match &t.target {
            Some(tg) => {
                let spine = tg
                    .spine_index
                    .map_or_else(|| "spine 外".to_string(), |i| format!("章 {}", i + 1));
                let frag = tg
                    .fragment
                    .as_deref()
                    .map(|f| format!("#{f}"))
                    .unwrap_or_default();
                format!("（{spine}: {}{frag}）", tg.path)
            }
            None => match &t.href {
                Some(h) => format!("（{h}）"),
                None => String::new(),
            },
        };
        let kind = t
            .kind
            .as_deref()
            .map(|k| format!("[{k}] "))
            .unwrap_or_default();
        if writeln!(out, "{}{kind}{}{place}", "  ".repeat(depth), t.label).is_err() {
            return false;
        }
        if !print_toc(&t.children, depth + 1, out) {
            return false;
        }
    }
    true
}

fn cmd_toc(args: &[String]) -> CliResult<()> {
    let a = parse(args)?;
    let [path] = a.positional.as_slice() else {
        return Err(CliError::Usage("tv toc <epub|pdf>".into()));
    };
    if tv_pdf::is_pdf_local(Path::new(path)) {
        return pdf_toc(path, &a);
    }
    let (e, _) = open_epub(path)?;
    let nav = e.navigation();
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "目次（{} 項目）:", TocEntry::count(&nav.toc));
    if !print_toc(&nav.toc, 1, &mut out) {
        return Ok(());
    }
    if !nav.page_list.is_empty() {
        let _ = writeln!(out, "ページ番号の一覧（{} 項目）:", nav.page_list.len());
        if !print_toc(&nav.page_list, 1, &mut out) {
            return Ok(());
        }
    }
    if !nav.landmarks.is_empty() {
        let _ = writeln!(out, "ランドマーク（{} 項目）:", nav.landmarks.len());
        print_toc(&nav.landmarks, 1, &mut out);
    }
    Ok(())
}

fn cmd_text(args: &[String]) -> CliResult<()> {
    let a = parse(args)?;
    let [path] = a.positional.as_slice() else {
        return Err(CliError::Usage(
            "tv text <epub|pdf> [--chapter N] [--page N]".into(),
        ));
    };
    if tv_pdf::is_pdf_local(Path::new(path)) {
        return pdf_text(path, &a);
    }
    let (e, opened) = open_epub(path)?;
    let t0 = Instant::now();
    let range = match a.chapter {
        Some(n) => (n - 1)..n,
        None => 0..e.spine().len(),
    };
    let mut out = std::io::stdout().lock();
    let mut chars = 0usize;
    for i in range {
        let c = e.chapter_text(i)?;
        chars += c.char_len;
        if a.chapter.is_none()
            && writeln!(out, "=== 章 {}（{}、{} 字） ===", i + 1, c.path, c.char_len).is_err()
        {
            return Ok(());
        }
        if writeln!(out, "{}", c.text).is_err() {
            return Ok(());
        }
    }
    if measuring() {
        eprintln!(
            "measure: open_ms={:.1} extract_ms={:.1} chars={chars}",
            ms(opened),
            ms(t0.elapsed())
        );
    }
    Ok(())
}

fn cmd_search(args: &[String]) -> CliResult<()> {
    let a = parse(args)?;
    let [path, query] = a.positional.as_slice() else {
        return Err(CliError::Usage(
            "tv search <epub|pdf> <語> [--max N]".into(),
        ));
    };
    if tv_pdf::is_pdf_local(Path::new(path)) {
        return pdf_search(path, query, &a);
    }
    let (e, opened) = open_epub(path)?;
    let t0 = Instant::now();
    let idx = e.text_index();
    let t_index = t0.elapsed();
    let max = a.max.unwrap_or(100);
    let hits = idx.search(query, max, 12);
    let t_search = t0.elapsed() - t_index;
    let mut out = std::io::stdout().lock();
    let _ = writeln!(
        out,
        "「{query}」: {} 件{}（{} 章・{} 字から）",
        hits.len(),
        if hits.len() >= max {
            "以上（--max で打ち切り）"
        } else {
            ""
        },
        idx.chapters.len(),
        idx.char_len()
    );
    for h in &hits {
        let id = h
            .anchor
            .as_ref()
            .and_then(|a| a.id.as_deref())
            .map(|i| format!(" #{i}"))
            .unwrap_or_default();
        if writeln!(
            out,
            "  章 {} の {} 字目{id}: …{}【{}】{}…",
            h.spine_index + 1,
            h.char_offset + 1,
            h.before,
            h.matched,
            h.after
        )
        .is_err()
        {
            return Ok(());
        }
    }
    for (i, err) in &idx.errors {
        let _ = writeln!(out, "  （章 {} は読めなかった: {err}）", i + 1);
    }
    if measuring() {
        eprintln!(
            "measure: open_ms={:.1} index_ms={:.1} search_ms={:.2} chars={}",
            ms(opened),
            ms(t_index),
            ms(t_search),
            idx.char_len()
        );
    }
    Ok(())
}

fn cmd_cover(args: &[String]) -> CliResult<()> {
    let a = parse(args)?;
    let [path] = a.positional.as_slice() else {
        return Err(CliError::Usage("tv cover <epub> -o <出力>".into()));
    };
    let Some(out) = a.output.clone() else {
        return Err(CliError::Usage("-o <出力> が要る".into()));
    };
    let (e, _) = open_epub(path)?;
    let Some(r) = e.read_cover()? else {
        return Err(CliError::Core(tv_core::Error::NotFound(
            "表紙の画像".into(),
        )));
    };
    // 書くのは利用者が -o で指定した出力のファイルだけ（本のファイルには書かない）
    std::fs::write(&out, &r.data).map_err(|e| CliError::Core(tv_core::Error::from(e)))?;
    println!(
        "表紙（{}、{}、{} バイト）を {} に書いた",
        r.path,
        r.mime,
        r.data.len(),
        out.display()
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// PDF

fn open_pdf(path: &str, a: &Args) -> CliResult<(PdfDoc, Duration)> {
    let t0 = Instant::now();
    let opts = OpenOptions {
        password: a.password.clone(),
        ..OpenOptions::default()
    };
    let d = PdfDoc::open_local(Path::new(path), &opts)?;
    Ok((d, t0.elapsed()))
}

fn fmt_rect(r: &RectF) -> String {
    format!(
        "x={:.1} y={:.1} 幅={:.1} 高さ={:.1}",
        r.x, r.y, r.width, r.height
    )
}

/// 「3（iii）」のようにページの番号とラベル（番号と違うときだけ）を書く。
fn page_name(d: &PdfDoc, i: usize) -> String {
    match d.page_label(i) {
        Ok(Some(l)) if l != (i + 1).to_string() => format!("{}（{l}）", i + 1),
        _ => format!("{}", i + 1),
    }
}

/// `--page` の指定（無ければ全ページ）。
fn page_range(d: &PdfDoc, a: &Args) -> CliResult<std::ops::Range<usize>> {
    match a.page {
        Some(n) if n > d.page_count() => Err(CliError::Core(tv_core::Error::OutOfRange {
            index: n - 1,
            len: d.page_count(),
        })),
        Some(n) => Ok((n - 1)..n),
        None => Ok(0..d.page_count()),
    }
}

fn pdf_info(path: &str, a: &Args) -> CliResult<()> {
    let (d, opened) = open_pdf(path, a)?;
    let i = d.info();
    let none = || "（なし）".to_string();
    let t_outline = Instant::now();
    let outline = d.outline()?;
    let outline_ms = ms(t_outline.elapsed());
    let t_labels = Instant::now();
    let labels = d.page_labels()?.to_vec();
    let labels_ms = ms(t_labels.elapsed());
    let mut out = std::io::stdout().lock();
    let head = [
        "種類: PDF".to_string(),
        format!(
            "PDF の版: {}",
            if i.version.is_empty() {
                "?"
            } else {
                &i.version
            }
        ),
        format!("題名: {}", i.title.clone().unwrap_or_else(none)),
        format!("著者: {}", i.author.clone().unwrap_or_else(none)),
        format!("ページ数: {}", d.page_count()),
        format!("しおり: {} 項目", OutlineEntry::count(&outline)),
        format!(
            "ページラベル: {}",
            if labels.iter().any(Option::is_some) {
                "あり"
            } else {
                "なし"
            }
        ),
    ];
    for line in head {
        if writeln!(out, "{line}").is_err() {
            return Ok(());
        }
    }
    for (k, s) in i.pages.iter().enumerate() {
        let label = labels[k]
            .as_deref()
            .map(|l| format!("  ラベル {l}"))
            .unwrap_or_default();
        if writeln!(
            out,
            "{:>5}  {:.1}×{:.1} 点{label}",
            k + 1,
            s.width,
            s.height
        )
        .is_err()
        {
            return Ok(());
        }
    }
    if measuring() {
        eprintln!(
            "measure: open_ms={:.1} outline_ms={outline_ms:.1} labels_ms={labels_ms:.1}",
            ms(opened)
        );
    }
    Ok(())
}

fn pdf_page(path: &str, n: usize, out: &Path, a: &Args) -> CliResult<()> {
    let t0 = Instant::now();
    let (d, t_open) = open_pdf(path, a)?;
    let (width, height) = match (a.width, a.height) {
        (None, None) => (Some(1920), None),
        wh => wh,
    };
    let opts = RenderOptions {
        width,
        height,
        annotations: !a.no_annots,
        crop: a.crop.then(CropOptions::default),
        ..RenderOptions::default()
    };
    let t1 = Instant::now();
    let p = d.render(n - 1, &opts)?;
    let t_render = t1.elapsed();
    let png = p.image.to_png()?;
    // 書くのは利用者が -o で指定した出力のファイルだけ（本のファイルには書かない）
    std::fs::write(out, png).map_err(|e| CliError::Core(tv_core::Error::from(e)))?;
    let crop_note = match &p.crop {
        Some(c) => format!("。余白を切り抜いた（ページの {}）", fmt_rect(&c.rect)),
        None if a.crop => "。余白は検出されなかった".into(),
        None => String::new(),
    };
    println!(
        "{n} ページ目{}を {}×{} で {} に書いた（{:.3} 倍、ページ {:.1}×{:.1} 点{}）{crop_note}",
        d.page_label(n - 1)
            .ok()
            .flatten()
            .map(|l| format!("（ラベル {l}）"))
            .unwrap_or_default(),
        p.image.width,
        p.image.height,
        out.display(),
        p.scale,
        p.page_size.width,
        p.page_size.height,
        if a.no_annots { "、注釈なし" } else { "" }
    );
    if measuring() {
        eprintln!(
            "measure: open_ms={:.1} render_ms={:.1} total_ms={:.1}",
            ms(t_open),
            ms(t_render),
            ms(t0.elapsed())
        );
    }
    Ok(())
}

fn print_outline(d: &PdfDoc, entries: &[OutlineEntry], depth: usize, out: &mut impl Write) -> bool {
    for e in entries {
        let place = match (&e.dest, &e.uri) {
            (Some(dst), _) => {
                let y = dst
                    .y
                    .map(|y| format!("、上から {y:.0} 点"))
                    .unwrap_or_default();
                format!("（p. {}{y}）", page_name(d, dst.page))
            }
            (None, Some(u)) => format!("（{u}）"),
            (None, None) => String::new(),
        };
        if writeln!(out, "{}{}{place}", "  ".repeat(depth), e.label).is_err() {
            return false;
        }
        if !print_outline(d, &e.children, depth + 1, out) {
            return false;
        }
    }
    true
}

fn pdf_toc(path: &str, a: &Args) -> CliResult<()> {
    let (d, opened) = open_pdf(path, a)?;
    let t0 = Instant::now();
    let o = d.outline()?;
    let t_outline = t0.elapsed();
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "しおり（{} 項目）:", OutlineEntry::count(&o));
    print_outline(&d, &o, 1, &mut out);
    if measuring() {
        eprintln!(
            "measure: open_ms={:.1} outline_ms={:.1}",
            ms(opened),
            ms(t_outline)
        );
    }
    Ok(())
}

fn pdf_text(path: &str, a: &Args) -> CliResult<()> {
    let (d, opened) = open_pdf(path, a)?;
    let t0 = Instant::now();
    let range = page_range(&d, a)?;
    let mut out = std::io::stdout().lock();
    let mut chars = 0usize;
    for i in range {
        let t = d.page_plain_text(i)?;
        chars += t.chars().count();
        if a.page.is_none()
            && writeln!(
                out,
                "=== ページ {}（{} 字） ===",
                page_name(&d, i),
                t.chars().count()
            )
            .is_err()
        {
            return Ok(());
        }
        if writeln!(out, "{t}").is_err() {
            return Ok(());
        }
    }
    if measuring() {
        eprintln!(
            "measure: open_ms={:.1} extract_ms={:.1} chars={chars}",
            ms(opened),
            ms(t0.elapsed())
        );
    }
    Ok(())
}

fn pdf_search(path: &str, query: &str, a: &Args) -> CliResult<()> {
    let (d, opened) = open_pdf(path, a)?;
    let t0 = Instant::now();
    let idx = d.text_index()?;
    let t_index = t0.elapsed();
    let max = a.max.unwrap_or(100);
    let t1 = Instant::now();
    let hits = d.search(&idx, query, max, 12)?;
    let t_search = t1.elapsed();
    let mut out = std::io::stdout().lock();
    let _ = writeln!(
        out,
        "「{query}」: {} 件{}（{} ページ・{} 字から）",
        hits.len(),
        if hits.len() >= max {
            "以上（--max で打ち切り）"
        } else {
            ""
        },
        idx.pages.len(),
        idx.char_len()
    );
    for h in &hits {
        let rect = h
            .rects
            .first()
            .map(|r| {
                format!(
                    "  [{}{}]",
                    fmt_rect(r),
                    if h.rects.len() > 1 {
                        format!(" ほか {} 行", h.rects.len() - 1)
                    } else {
                        String::new()
                    }
                )
            })
            .unwrap_or_default();
        if writeln!(
            out,
            "  p. {} の {} 字目: …{}【{}】{}…{rect}",
            page_name(&d, h.page),
            h.char_offset + 1,
            h.before,
            h.matched,
            h.after
        )
        .is_err()
        {
            return Ok(());
        }
    }
    for (i, err) in &idx.errors {
        let _ = writeln!(out, "  （ページ {} は読めなかった: {err}）", i + 1);
    }
    if measuring() {
        eprintln!(
            "measure: open_ms={:.1} index_ms={:.1} search_ms={:.2} chars={}",
            ms(opened),
            ms(t_index),
            ms(t_search),
            idx.char_len()
        );
    }
    Ok(())
}

fn cmd_links(args: &[String]) -> CliResult<()> {
    let a = parse(args)?;
    let [path] = a.positional.as_slice() else {
        return Err(CliError::Usage("tv links <pdf> [--page N]".into()));
    };
    let (d, _) = open_pdf(path, &a)?;
    let mut out = std::io::stdout().lock();
    let mut total = 0usize;
    for i in page_range(&d, &a)? {
        for l in d.links(i)? {
            total += 1;
            let target = match &l.target {
                LinkTarget::Dest(dst) => {
                    let y = dst
                        .y
                        .map(|y| format!("、上から {y:.0} 点"))
                        .unwrap_or_default();
                    format!("p. {}{y}", page_name(&d, dst.page))
                }
                LinkTarget::Uri(u) => u.clone(),
                LinkTarget::Other(k) => format!("（対応しない動作: {k}）"),
            };
            if writeln!(
                out,
                "p. {}  [{}] → {target}",
                page_name(&d, i),
                fmt_rect(&l.rect)
            )
            .is_err()
            {
                return Ok(());
            }
        }
    }
    let _ = writeln!(out, "リンク: {total} 個");
    Ok(())
}

fn cmd_annots(args: &[String]) -> CliResult<()> {
    let a = parse(args)?;
    let [path] = a.positional.as_slice() else {
        return Err(CliError::Usage("tv annots <pdf> [--page N]".into()));
    };
    let (d, _) = open_pdf(path, &a)?;
    let mut out = std::io::stdout().lock();
    let mut total = 0usize;
    for i in page_range(&d, &a)? {
        for an in d.annotations(i)? {
            total += 1;
            let mut extra = String::new();
            if let Some(au) = &an.author {
                extra.push_str(&format!("  作者: {au}"));
            }
            if let Some(c) = &an.contents {
                extra.push_str(&format!("  内容: {}", c.replace(['\r', '\n'], " ")));
            }
            if !an.quads.is_empty() {
                extra.push_str(&format!("  四辺形 {} 個", an.quads.len()));
            }
            if let Some(c) = an.color {
                extra.push_str(&format!("  色 #{:02x}{:02x}{:02x}", c[0], c[1], c[2]));
            }
            if an.hidden {
                extra.push_str("  （隠す指定）");
            }
            if writeln!(
                out,
                "p. {}  {}  [{}]{extra}",
                page_name(&d, i),
                an.kind,
                fmt_rect(&an.rect)
            )
            .is_err()
            {
                return Ok(());
            }
        }
    }
    let _ = writeln!(out, "注釈: {total} 個");
    Ok(())
}
