//! teraviewer のコアを操作する CLI（`tv`）。
//!
//! ```text
//! tv --version
//! tv info <パス>                                   種類・ページ数・各ページの名前と寸法
//! tv page <パス> <番号> -o <出力.png> [--width N] [--height N] [--crop]
//! tv flip <パス> [--width N] [--height N] [--count N] [--interval-ms N]
//! ```
//!
//! 番号は 1 始まり。環境変数 `TERAVIEWER_MEASURE=1` で、時間の内訳を標準エラーに出す。
//! `toc`・`text`・`cover` は S2 以降で足す（PLAN §8.2）。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use tv_core::book::{self, Container, Limits};
use tv_core::cache::{CacheOptions, PageCache};
use tv_core::crop::{CropOptions, detect_content};
use tv_core::img::{self, DecodeOptions};

const USAGE: &str = "使い方:
  tv --version
  tv info <パス>
  tv page <パス> <番号> -o <出力.png> [--width N] [--height N] [--crop]
  tv flip <パス> [--width N] [--height N] [--count N] [--interval-ms N]
番号は 1 始まり。<パス> は画像・フォルダ・zip（cbz）・rar（cbr）。";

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
