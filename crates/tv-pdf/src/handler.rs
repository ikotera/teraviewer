//! tv-core のライブラリ（走査・表紙）に PDF を読む仕組みを渡す（[`tv_core::inspect::PdfHandler`]）。
//!
//! tv-core は tv-pdf に依存しない（依存の向き: tv-pdf → tv-core。PLAN §8.1）ので、走査・表紙の作成を
//! 呼ぶ側（CLI・アプリ）が [`PdfiumHandler`] を渡す。

use tv_core::Result;
use tv_core::img::DecodedImage;
use tv_core::inspect::{PdfHandler, PdfMeta};
use tv_core::storage::Storage;

use crate::doc::{OpenOptions, PdfDoc};
use crate::types::RenderOptions;

/// PDFium で PDF を読む [`PdfHandler`]。
#[derive(Debug, Clone, Default)]
pub struct PdfiumHandler {
    /// 開くときの設定（パスワードは付けない。パスワード付きの PDF は題名・表紙なしになる）。
    pub open: OpenOptions,
}

impl PdfHandler for PdfiumHandler {
    fn inspect(&self, storage: &dyn Storage, path: &str) -> Result<PdfMeta> {
        let doc = PdfDoc::open(storage, path, &self.open)?;
        let info = doc.info();
        Ok(PdfMeta {
            title: info.title.clone(),
            author: info.author.clone(),
            pages: u32::try_from(info.pages.len()).unwrap_or(u32::MAX),
        })
    }

    fn render_cover(
        &self,
        storage: &dyn Storage,
        path: &str,
        max_side: u32,
    ) -> Result<DecodedImage> {
        let doc = PdfDoc::open(storage, path, &self.open)?;
        let page = doc.render(
            0,
            &RenderOptions {
                width: Some(max_side),
                height: Some(max_side),
                ..RenderOptions::default()
            },
        )?;
        Ok(page.image)
    }
}
