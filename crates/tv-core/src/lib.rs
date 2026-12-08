//! teraviewer のコア（GUI・OS 非依存）。
//!
//! 本の入れ物（フォルダ・zip・rar）、EPUB・PDF・画像の解析、ライブラリ、読書位置、
//! 同期の併合をここに置く（PLAN §8.1）。S1 以降で中身を足す。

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
