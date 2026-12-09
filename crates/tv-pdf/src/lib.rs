//! teraviewer の PDF（R-035・R-036・R-038・R-039・R-040・R-043。PLAN §8.9）。
//!
//! PDFium（`pdfium-render`）でページの描画・しおり・リンク・ページラベル・文字と文字ごとの矩形・
//! 検索・注釈・余白の検出を行う。PDFium のライブラリ（`libpdfium.dylib`）は実行時に読み込む
//! （[`library_candidates`] の順に探す。開発では `scripts/fetch_pdfium.sh` が `vendor/pdfium/` に置く）。
//!
//! tv-core から分けた理由: (1) tv-core は OS に依存させず、外部のライブラリを実行時に読み込む仕組み
//! （OS ごとに置き場所・リンクの仕方が違う。iOS は静的リンク）を入れない、(2) PDFium の関数の束縛は
//! プロセスに 1 つでスレッド安全でないため、専用のスレッドを持つ層を独立させる、(3) tv-core の
//! テストを外部のライブラリなしで速く回す。このクレートも `unsafe` を書かない（`pdfium-render` の
//! 安全な API だけを使う）。
//!
//! 使い方:
//!
//! ```no_run
//! use tv_pdf::{OpenOptions, PdfDoc, RenderOptions};
//! let doc = PdfDoc::open_local("book.pdf".as_ref(), &OpenOptions::default())?;
//! let page = doc.render(0, &RenderOptions::width(1920))?;
//! println!("{}×{}", page.image.width, page.image.height);
//! # Ok::<(), tv_core::Error>(())
//! ```
//!
//! 座標は表示の向きのページの点（左上が原点。[`types`]）。本のファイルは読み取り専用で開く（PLAN §4.1）。

mod doc;
mod engine;
mod handler;
mod ops;
pub mod types;

#[cfg(test)]
pub(crate) mod testpdf;
#[cfg(test)]
mod tests;

pub use doc::{OpenOptions, PdfDoc, PdfTextIndex, is_pdf, is_pdf_local};
pub use engine::{LIBRARY_ENV, PdfEngine, engine, find_library, library_candidates};
pub use handler::PdfiumHandler;
pub use types::{
    Annotation, CharBox, ContentCrop, Dest, DocInfo, Link, LinkTarget, OutlineEntry, PageSize,
    PageText, PdfSearchHit, RectF, RenderOptions, RenderedPage, TextAt,
};
