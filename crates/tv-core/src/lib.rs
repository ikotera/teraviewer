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
//!
//! PDF は PDFium を実行時に読み込むため別のクレート（`tv-pdf`）にした（PLAN §8.9）。
//! ライブラリ・読書位置・同期の併合は S4 以降で足す（PLAN §8.2）。

pub mod book;
pub mod cache;
pub mod crop;
pub mod epub;
pub mod error;
pub mod img;
pub mod natord;
pub mod storage;
pub mod textsearch;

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
