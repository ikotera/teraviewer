//! 端末 ID（同期ファイルの名前と、記録を書いた端末の印。PLAN §4.3）。
//!
//! 初めて使うときに乱数の 16 進 16 桁（64 ビット）で作り、アプリのデータの場所の `device.json` に置く
//! （同期されない場所。ここを iCloud 等で同期すると 2 台が同じ ID になる）。端末の名前は表示用で、
//! 併合には使わない。

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::fsutil::{now_ms, random_hex, write_atomic};
use crate::record::is_valid_device_id;

/// 端末 ID を置くファイルの名前（アプリのデータの場所の中）。
pub const DEVICE_FILE: &str = "device.json";

/// 端末の情報。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    /// 端末 ID（英小文字の 16 進 16 桁）。
    pub id: String,
    /// 表示用の名前（ホスト名等。無くてもよい）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// 作った時刻。
    #[serde(default)]
    pub created_at: i64,
}

/// `data_dir/device.json` を読む。無ければ作る（`name` は作るときだけ使う）。
pub fn load_or_create(data_dir: &Path, name: Option<&str>) -> Result<DeviceInfo> {
    let path = data_dir.join(DEVICE_FILE);
    match std::fs::read(&path) {
        Ok(bytes) => {
            let info: DeviceInfo = serde_json::from_slice(&bytes)?;
            if !is_valid_device_id(&info.id) {
                return Err(Error::Corrupt(format!(
                    "{} の端末 ID の形が不正: {}",
                    path.display(),
                    info.id
                )));
            }
            Ok(info)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir_all(data_dir)?;
            let info = DeviceInfo {
                id: random_hex(8),
                name: name.map(|n| n.chars().take(100).collect()),
                created_at: now_ms(),
            };
            write_atomic(&path, &serde_json::to_vec_pretty(&info)?)?;
            Ok(info)
        }
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn creates_once_and_reuses() -> Result<()> {
        let dir = TempDir::new("device")?;
        let a = load_or_create(&dir.path().join("data"), Some("mac"))?;
        let b = load_or_create(&dir.path().join("data"), Some("other"))?;
        assert_eq!(a, b);
        assert_eq!(a.id.len(), 16);
        assert!(is_valid_device_id(&a.id));
        assert_eq!(b.name.as_deref(), Some("mac"));
        let other = load_or_create(&dir.path().join("data2"), None)?;
        assert_ne!(a.id, other.id);
        std::fs::write(
            dir.path().join("data2").join(DEVICE_FILE),
            br#"{"id":"../x"}"#,
        )?;
        assert!(load_or_create(&dir.path().join("data2"), None).is_err());
        Ok(())
    }
}
