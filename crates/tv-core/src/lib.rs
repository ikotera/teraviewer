//! teraviewer のコア（GUI・OS 非依存）。
//!
//! - [`storage`] — 保管場所の抽象（一覧・メタデータ・全体と範囲の読み出し）。今はローカルのファイルシステム
//! - [`book`] — 本の入れ物（単体の画像・フォルダ・zip・rar）。展開してディスクに書かず、ページごとに読む
//! - [`natord`] — 自然順の並べ替え（NFC に正規化してから比べる）
//! - [`img`] — 画像の形式の判定・寸法・縮小しながらの復号
//! - [`crop`] — 余白の検出（画像と PDF で共通）
//! - [`cache`] — 先読みのキャッシュ（上限つきの LRU と裏のスレッド）
//! - [`epub`] — EPUB の解析（OPF・目次・書字方向・難読化フォント・資源・本文の抽出と検索）
//! - [`textsearch`] — 検索用の正規化（NFKC）と照合（EPUB・PDF で共通）
//! - [`bookid`] — 書籍 ID（大きさ＋先頭と末尾の一部のハッシュ。衝突は全体のハッシュで判定し直す）
//! - [`inspect`] — 本の種類の判定、題名・著者・ページ数、表紙の画像（PDF は [`inspect::PdfHandler`] で受ける）
//! - [`cover`] — 表紙のサムネイル（JPEG）とディスクのキャッシュ（合計の上限つき）
//! - [`cfi`] — EPUB CFI の解析・比較
//! - [`record`] — 読書位置・本ごとの表示設定・ハイライトの型
//! - [`library`] — ライブラリ（SQLite）: フォルダ・走査・一覧・読書の記録
//! - [`sync`] — 同期ファイル（`.teraviewer/sync/<端末 ID>.json`）の形式・読み書き・併合
//! - [`device`] — 端末 ID
//! - [`view`] — 画像・PDF の表示の決まりごと（見開きの組み合わせ・開きの向き・拡大の解像度・先読みの範囲）
//! - [`pages`] — 「ページの画像を返すもの」（画像の本。S8 で PDF も）と余白を除いた描画
//! - [`adjust`] — 画像の色調補正とフィルター（S9。縮小して復号した後の RGBA に掛ける）
//!
//! PDF は PDFium を実行時に読み込むため別のクレート（`tv-pdf`）にした（PLAN §8.9）。

pub mod adjust;
pub mod archive;
pub mod book;
pub mod bookid;
pub mod cache;
pub mod cfi;
pub mod cover;
pub mod crop;
pub mod device;
pub mod epub;
pub mod error;
pub mod fsutil;
pub mod img;
pub mod inspect;
pub mod library;
pub mod natord;
pub mod pages;
pub mod record;
pub mod remote;
pub mod storage;
pub mod sync;
pub mod textsearch;
pub mod view;

#[cfg(test)]
mod testutil;

pub use error::{Error, Result};

/// アプリの版（ワークスペースの `Cargo.toml` が唯一の正本）。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_semver() {
        let parts: Vec<&str> = VERSION.split('.').collect();
        assert_eq!(parts.len(), 3);
        assert!(parts.iter().all(|p| p.parse::<u32>().is_ok()));
    }
}