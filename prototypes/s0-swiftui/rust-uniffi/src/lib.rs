//! UniFFI 版（比較用）。素の C ABI 版（../rust）と同じ機能。
uniffi::setup_scaffolding!();

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum TvError {
    #[error("io: {0}")]
    Io(String),
    #[error("too large")]
    TooLarge,
}

#[uniffi::export]
pub fn tv_version() -> String {
    concat!("teraviewer S0 SwiftUI (uniffi) ", env!("CARGO_PKG_VERSION")).to_string()
}

#[uniffi::export]
pub fn tv_read_file(path: String) -> Result<Vec<u8>, TvError> {
    let meta = std::fs::metadata(&path).map_err(|e| TvError::Io(e.to_string()))?;
    if meta.len() > 512 * 1024 * 1024 {
        return Err(TvError::TooLarge);
    }
    std::fs::read(&path).map_err(|e| TvError::Io(e.to_string()))
}
