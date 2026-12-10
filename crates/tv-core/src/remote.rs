//! 保管場所の「場所」の文字列（S10。PLAN §9.1 Q4）。
//!
//! ライブラリのフォルダは、ローカルの絶対パス（iCloud Drive・`/Volumes` を含む）か、`smb://` の URL
//! （アプリが直に話す SMB の共有の中のフォルダ）のどちらか。tv-core は SMB を話さない（非同期の実行環境と
//! ネットワークの依存を持ち込まないため。実装は tv-smb）。URL から保管場所を作るものを [`RemoteStorages`]
//! として受け取る。URL にパスワードは入れない（キーチェーンに置く。PLAN §5）。

use std::path::Path;
use std::sync::Arc;

use crate::error::{Error, Result};
use crate::storage::{LocalStorage, Storage};

/// SMB の URL の頭。
pub const SMB_SCHEME: &str = "smb://";

/// 場所が SMB の URL か（大文字小文字は区別しない）。
pub fn is_remote(location: &str) -> bool {
    location
        .get(..SMB_SCHEME.len())
        .is_some_and(|h| h.eq_ignore_ascii_case(SMB_SCHEME))
}

/// パス（ライブラリの `PathBuf`）が SMB の URL か。
pub fn is_remote_path(p: &Path) -> bool {
    p.to_str().is_some_and(is_remote)
}

/// フォルダの URL の下の相対パスをつないだ URL（表示と一時領域の名前のため。区切りは `/`）。
pub fn join_url(url: &str, rel: &str) -> String {
    let base = url.trim_end_matches('/');
    let rel = rel.trim_start_matches('/');
    if rel.is_empty() {
        base.to_string()
    } else {
        format!("{base}/{rel}")
    }
}

/// URL（フォルダ）から保管場所を作るもの（tv-app が tv-smb の接続とキーチェーンのパスワードで作る）。
pub trait RemoteStorages: Send + Sync {
    /// `url` のフォルダを根にした保管場所。つながらなければ [`Error::Network`]、認証が要る・違うなら
    /// [`Error::Auth`]。時間の上限は実装が持つ（画面のスレッドからは呼ばない）。
    fn open_folder(&self, url: &str) -> Result<Arc<dyn Storage>>;
}

/// ローカルのフォルダか URL の保管場所を作る。URL なのに `remote` が無ければ [`Error::Unsupported`]。
pub fn open_location(
    location: &str,
    remote: Option<&dyn RemoteStorages>,
) -> Result<Arc<dyn Storage>> {
    if is_remote(location) {
        match remote {
            Some(r) => r.open_folder(location),
            None => Err(Error::Unsupported(format!(
                "SMB を読む仕組みが無い: {location}"
            ))),
        }
    } else {
        Ok(Arc::new(LocalStorage::new(location)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_locations() {
        assert!(is_remote("smb://nas/share"));
        assert!(is_remote("SMB://nas/share"));
        assert!(!is_remote("/Users/x/smb://"));
        assert!(!is_remote("smb:"));
        assert!(is_remote_path(Path::new("smb://h/s/a")));
        assert_eq!(join_url("smb://h/s/", "/a/b.zip"), "smb://h/s/a/b.zip");
        assert_eq!(join_url("smb://h/s", ""), "smb://h/s");
        assert!(matches!(
            open_location("smb://h/s", None),
            Err(Error::Unsupported(_))
        ));
        assert!(open_location("/tmp", None).is_ok());
    }
}
