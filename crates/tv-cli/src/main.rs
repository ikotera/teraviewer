//! teraviewer のコアを操作する CLI（`tv`）。
//! S1 以降で `info`・`page`・`toc`・`text`・`cover` を足す（PLAN §8.2）。

use std::process::ExitCode;

fn main() -> ExitCode {
    let arg = std::env::args().nth(1);
    match arg.as_deref() {
        Some("--version" | "-V") => {
            println!("tv {}", tv_core::VERSION);
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("使い方: tv --version（サブコマンドは S1 以降で足す）");
            ExitCode::from(2)
        }
    }
}
