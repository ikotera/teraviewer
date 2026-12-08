//! 本の種類の判定と、ライブラリに載せる情報（題名・著者・ページ数）・表紙の画像の取り出し（R-008）。
//!
//! PDF は PDFium を使う別のクレート（tv-pdf）が読むので、tv-core は [`PdfHandler`] を受け取る形にした
//! （依存の向き: tv-pdf → tv-core。PLAN §8.1）。受け取らなければ、PDF の題名はファイル名、ページ数と
//! 表紙は無しになる。

use std::sync::Arc;

use crate::book::{self, Limits};
use crate::epub::{Epub, EpubLimits};
use crate::error::{Error, Result};
use crate::img::{DecodeOptions, DecodedImage, decode, detect};
use crate::storage::{EntryKind, Storage};

/// 本の種類（ライブラリに書く値）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BookFormat {
    /// EPUB（zip か展開済みのフォルダ）。
    Epub,
    /// PDF。
    Pdf,
    /// 画像の zip（cbz）。
    Zip,
    /// 画像の rar（cbr）。
    Rar,
    /// 画像のフォルダ。
    Folder,
    /// 単体の画像。
    Image,
}

impl BookFormat {
    /// データベース・CLI に書く名前。
    pub fn as_str(self) -> &'static str {
        match self {
            BookFormat::Epub => "epub",
            BookFormat::Pdf => "pdf",
            BookFormat::Zip => "zip",
            BookFormat::Rar => "rar",
            BookFormat::Folder => "folder",
            BookFormat::Image => "image",
        }
    }

    /// 名前から戻す。
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "epub" => BookFormat::Epub,
            "pdf" => BookFormat::Pdf,
            "zip" => BookFormat::Zip,
            "rar" => BookFormat::Rar,
            "folder" => BookFormat::Folder,
            "image" => BookFormat::Image,
            _ => return None,
        })
    }

    /// 読書位置がページで表されるか（PDF・画像）。EPUB は CFI。
    pub fn is_paged(self) -> bool {
        self != BookFormat::Epub
    }
}

/// PDF の情報。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PdfMeta {
    /// 題名（Info の `/Title`）。
    pub title: Option<String>,
    /// 著者（Info の `/Author`）。
    pub author: Option<String>,
    /// ページ数。
    pub pages: u32,
}

/// PDF を読む仕組み（tv-pdf が実装する）。
pub trait PdfHandler: Send + Sync {
    /// 題名・著者・ページ数を読む。
    fn inspect(&self, storage: &dyn Storage, path: &str) -> Result<PdfMeta>;
    /// 1 ページ目を、長い辺が `max_side` 画素に収まるように描く。
    fn render_cover(
        &self,
        storage: &dyn Storage,
        path: &str,
        max_side: u32,
    ) -> Result<DecodedImage>;
}

/// ライブラリに載せる情報。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookInfo {
    /// 種類。
    pub format: BookFormat,
    /// 題名（無ければ呼んだ側がファイル名にする）。
    pub title: Option<String>,
    /// 著者。
    pub authors: Vec<String>,
    /// ページ数（EPUB は page-list があればその数、無ければ無し）。
    pub pages: Option<u32>,
}

/// 先頭のバイトで種類を判定する（拡張子は見ない）。フォルダは EPUB（`META-INF/container.xml`）か
/// 画像のフォルダ。判定できなければ `None`。
pub fn detect_format(storage: &dyn Storage, path: &str) -> Result<Option<BookFormat>> {
    let meta = storage.metadata(path)?;
    if meta.kind == EntryKind::Dir {
        return Ok(Some(if crate::epub::is_epub(storage, path) {
            BookFormat::Epub
        } else {
            BookFormat::Folder
        }));
    }
    let head = storage.read_range(path, 0, 1024)?;
    if head.windows(5).any(|w| w == b"%PDF-") {
        return Ok(Some(BookFormat::Pdf));
    }
    if head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06") {
        return Ok(Some(if crate::epub::is_epub(storage, path) {
            BookFormat::Epub
        } else {
            BookFormat::Zip
        }));
    }
    if head.starts_with(b"Rar!\x1a\x07") {
        return Ok(Some(BookFormat::Rar));
    }
    if detect(&head).is_some() {
        return Ok(Some(BookFormat::Image));
    }
    Ok(None)
}

fn page_count(n: usize) -> Option<u32> {
    u32::try_from(n).ok()
}

/// 題名・著者・ページ数を読む。
pub fn inspect(
    storage: Arc<dyn Storage>,
    path: &str,
    format: BookFormat,
    pdf: Option<&dyn PdfHandler>,
) -> Result<BookInfo> {
    let mut info = BookInfo {
        format,
        title: None,
        authors: Vec::new(),
        pages: None,
    };
    match format {
        BookFormat::Epub => {
            let e = Epub::open(storage, path, EpubLimits::default())?;
            let m = e.metadata();
            info.title = m.title.clone().filter(|t| !t.trim().is_empty());
            info.authors = m.creators.clone();
            let n = e.navigation().page_list.len();
            info.pages = if n > 0 { page_count(n) } else { None };
        }
        BookFormat::Pdf => {
            if let Some(h) = pdf {
                let m = h.inspect(storage.as_ref(), path)?;
                info.title = m.title.filter(|t| !t.trim().is_empty());
                info.authors = m
                    .author
                    .into_iter()
                    .filter(|a| !a.trim().is_empty())
                    .collect();
                info.pages = Some(m.pages);
            }
        }
        BookFormat::Zip | BookFormat::Rar | BookFormat::Folder | BookFormat::Image => {
            let b = book::open(storage, path, Limits::default())?;
            info.pages = page_count(b.len());
        }
    }
    Ok(info)
}

/// 表紙の候補として見るページの数（画像の束で、先頭のページが復号できないとき）。
const COVER_PAGE_TRIES: usize = 8;

/// 表紙の画像を作る（長い辺を `max_side` に縮小）。作れない本（表紙の無い EPUB、HEIC だけの束、
/// 壊れた本、パスワード付きの PDF、PDF を読む仕組みが無い）は `Ok(None)`。
pub fn cover_image(
    storage: Arc<dyn Storage>,
    path: &str,
    format: BookFormat,
    max_side: u32,
    pdf: Option<&dyn PdfHandler>,
) -> Result<Option<DecodedImage>> {
    let opts = DecodeOptions::fit(max_side, max_side);
    let r = (|| -> Result<Option<DecodedImage>> {
        match format {
            BookFormat::Epub => {
                let e = Epub::open(storage, path, EpubLimits::default())?;
                match e.read_cover()? {
                    Some(res) => Ok(Some(decode(&res.data, &opts)?)),
                    None => Ok(None),
                }
            }
            BookFormat::Pdf => match pdf {
                Some(h) => Ok(Some(h.render_cover(storage.as_ref(), path, max_side)?)),
                None => Ok(None),
            },
            BookFormat::Zip | BookFormat::Rar | BookFormat::Folder | BookFormat::Image => {
                let mut b = book::open(storage, path, Limits::default())?;
                for i in 0..b.len().min(COVER_PAGE_TRIES) {
                    let head = b.read_page_prefix(i, 64)?;
                    if !detect(&head).is_some_and(|f| f.decodable()) {
                        continue;
                    }
                    match decode(&b.read_page(i)?, &opts) {
                        Ok(img) => return Ok(Some(img)),
                        Err(e) if is_no_cover(&e) => continue,
                        Err(e) => return Err(e),
                    }
                }
                Ok(None)
            }
        }
    })();
    match r {
        Err(e) if is_no_cover(&e) => Ok(None),
        other => other,
    }
}

/// 「表紙は作れない」とみなす失敗か（作り直しても変わらないもの）。入出力・時間切れ・ライブラリの
/// 欠け等は一時的な失敗として呼んだ側に返す。
fn is_no_cover(e: &Error) -> bool {
    matches!(
        e,
        Error::Unsupported(_)
            | Error::Corrupt(_)
            | Error::Limit(_)
            | Error::Empty
            | Error::OutOfRange { .. }
            | Error::Drm(_)
            | Error::Password(_)
            | Error::NotFound(_)
            | Error::InvalidPath(_)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::LocalStorage;
    use crate::testutil::{TempDir, jpeg, png, tiny_heic, zip};

    #[test]
    fn detects_formats_by_content() -> Result<()> {
        let dir = TempDir::new("inspect")?;
        let d = dir.path();
        std::fs::write(d.join("a.cbz"), zip(&[("1.jpg", &jpeg(8, 8, 1))], false))?;
        std::fs::write(d.join("b.pdf"), b"%PDF-1.7\n%...")?;
        std::fs::write(d.join("c.bin"), b"hello")?;
        std::fs::write(d.join("d.zip.jpg"), jpeg(8, 8, 2))?;
        std::fs::create_dir_all(d.join("f"))?;
        let s = LocalStorage::new(d);
        assert_eq!(detect_format(&s, "a.cbz")?, Some(BookFormat::Zip));
        assert_eq!(detect_format(&s, "b.pdf")?, Some(BookFormat::Pdf));
        assert_eq!(detect_format(&s, "c.bin")?, None);
        assert_eq!(detect_format(&s, "d.zip.jpg")?, Some(BookFormat::Image));
        assert_eq!(detect_format(&s, "f")?, Some(BookFormat::Folder));
        for f in [
            BookFormat::Epub,
            BookFormat::Pdf,
            BookFormat::Zip,
            BookFormat::Rar,
            BookFormat::Folder,
            BookFormat::Image,
        ] {
            assert_eq!(BookFormat::parse(f.as_str()), Some(f));
        }
        Ok(())
    }

    #[test]
    fn covers_from_image_books_skip_heic_and_pdf_without_handler() -> Result<()> {
        let dir = TempDir::new("inspect-cover")?;
        let d = dir.path();
        let heic = tiny_heic(0);
        let big = png(1200, 1600, |x, _| [(x % 256) as u8, 0, 0, 255]);
        std::fs::write(
            d.join("a.cbz"),
            zip(&[("001.heic", &heic), ("002.png", &big)], false),
        )?;
        std::fs::write(d.join("h.cbz"), zip(&[("001.heic", &heic)], false))?;
        std::fs::write(d.join("b.pdf"), b"%PDF-1.7\n")?;
        let s: Arc<dyn Storage> = Arc::new(LocalStorage::new(d));
        let img =
            cover_image(s.clone(), "a.cbz", BookFormat::Zip, 512, None)?.expect("2 ページ目の PNG");
        assert_eq!((img.width, img.height), (384, 512));
        assert!(cover_image(s.clone(), "h.cbz", BookFormat::Zip, 512, None)?.is_none());
        assert!(cover_image(s.clone(), "b.pdf", BookFormat::Pdf, 512, None)?.is_none());
        let info = inspect(s.clone(), "a.cbz", BookFormat::Zip, None)?;
        assert_eq!(info.pages, Some(2));
        let pdf = inspect(s, "b.pdf", BookFormat::Pdf, None)?;
        assert_eq!((pdf.title, pdf.pages), (None, None));
        Ok(())
    }
}
