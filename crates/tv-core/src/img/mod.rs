//! 画像: 形式の判定（[`format`]）、復号せずに寸法を読む（[`probe`]）、縮小しながらの復号（[`decode`]）。

pub mod decode;
pub mod format;
pub mod probe;

pub use decode::{DecodeOptions, DecodedImage, decode};
pub use format::{ImageFormat, detect};
pub use probe::{ImageInfo, PROBE_PREFIX, probe};

use crate::book::Container;
use crate::error::{Error, Result};

/// 本のページの形式と寸法を、復号せずに読む。先頭の一部で足りなければ全体を読む。
pub fn probe_page(book: &mut dyn Container, index: usize) -> Result<ImageInfo> {
    let head = book.read_page_prefix(index, PROBE_PREFIX)?;
    match probe(&head) {
        Ok(info) => Ok(info),
        Err(e @ (Error::Unsupported(_) | Error::Limit(_))) => Err(e),
        Err(first) => {
            let size = book.pages().get(index).map(|p| p.size).unwrap_or(0);
            if head.len() < PROBE_PREFIX && (size == 0 || head.len() as u64 >= size) {
                // 先頭の一部がそのまま全体だった
                return Err(first);
            }
            probe(&book.read_page(index)?)
        }
    }
}
