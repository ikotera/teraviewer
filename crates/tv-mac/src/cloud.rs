//! iCloud Drive（「最適化」で中身が手元に無いファイル）の状態とダウンロード（S10。R-005）。
//!
//! - 状態は NSURL の資源の値（`NSURLIsUbiquitousItemKey`・`NSURLUbiquitousItemDownloadingStatusKey`・
//!   `NSURLUbiquitousItemIsDownloadingKey`・`NSURLUbiquitousItemDownloadingErrorKey`）で読む。中身は読まない
//!   （読むと OS がダウンロードを始める）。
//! - ダウンロードは `NSFileManager startDownloadingUbiquitousItemAtURL:error:`（始めるだけで待たない）。進み具合は
//!   呼ぶ側が [`status`] と、ファイルが実際に持つブロックの数（[`local_bytes`]）を見て出す。
//! - 手元から消す（evict）関数は持たない（利用者のファイルの状態を変えるのは、開くためのダウンロードだけ）。
//!   試験で自分の見本を「手元に無い」状態にするのは、docs/steps/S10.md の Swift の台本で行う。
//! - macOS 以外では [`CloudStatus::NotUbiquitous`] を返し、ダウンロードは [`tv_core::Error::Unsupported`]。

use std::path::Path;

use tv_core::Result;

/// iCloud Drive の項目の状態。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloudStatus {
    /// iCloud の項目ではない（ローカルのファイル・SMB 等）。
    NotUbiquitous,
    /// 手元に無い（ダウンロードされていない）。`downloading` はダウンロード中か。
    NotDownloaded {
        /// ダウンロード中。
        downloading: bool,
        /// ダウンロードの失敗（あれば、その説明）。
        error: Option<String>,
    },
    /// 手元にある（古い版の可能性がある）。
    Downloaded,
    /// 手元にあり最新。
    Current,
}

impl CloudStatus {
    /// 中身が手元にあるか（iCloud の項目でなければ真）。
    pub fn is_local(&self) -> bool {
        !matches!(self, CloudStatus::NotDownloaded { .. })
    }
}

/// 項目の状態（中身は読まない）。読めなければ [`CloudStatus::NotUbiquitous`]。
pub fn status(path: &Path) -> CloudStatus {
    imp::status(path)
}

/// ダウンロードを始める（待たない）。iCloud の項目でなければ何もしない。
pub fn start_download(path: &Path) -> Result<()> {
    imp::start_download(path)
}

/// ファイルが実際にディスクに持つバイト数（`st_blocks × 512`。ダウンロードの進み具合の目安）。
pub fn local_bytes(path: &Path) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::symlink_metadata(path).map_or(0, |m| m.blocks().saturating_mul(512))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        0
    }
}

#[cfg(target_os = "macos")]
mod imp {
    // Foundation の資源のキー（extern の static）を読むため、このモジュールだけ unsafe を許す。
    // 理由: objc2-foundation は NSURLUbiquitousItemDownloadingStatusKey 等の定数を extern の static として公開し、
    // Rust では extern の static を読むのが unsafe。メソッドの呼び出し自体は safe。
    #![allow(unsafe_code)]

    use std::path::Path;

    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2_foundation::{
        NSArray, NSDictionary, NSError, NSFileManager, NSNumber, NSString, NSURL,
        NSURLIsUbiquitousItemKey, NSURLResourceKey, NSURLUbiquitousItemDownloadingErrorKey,
        NSURLUbiquitousItemDownloadingStatusCurrent, NSURLUbiquitousItemDownloadingStatusDownloaded,
        NSURLUbiquitousItemDownloadingStatusKey, NSURLUbiquitousItemIsDownloadingKey,
    };

    use super::CloudStatus;
    use tv_core::{Error, Result};

    fn url(path: &Path) -> Option<Retained<NSURL>> {
        let s = path.to_str()?;
        Some(NSURL::fileURLWithPath(&NSString::from_str(s)))
    }

    fn bool_of(d: &NSDictionary<NSURLResourceKey, AnyObject>, k: &NSURLResourceKey) -> Option<bool> {
        d.objectForKey(k)?
            .downcast::<NSNumber>()
            .ok()
            .map(|n| n.boolValue())
    }

    fn err_text(e: &NSError) -> String {
        e.localizedDescription().to_string()
    }

    pub fn status(path: &Path) -> CloudStatus {
        let Some(u) = url(path) else {
            return CloudStatus::NotUbiquitous;
        };
        // SAFETY: Foundation が定義する定数の static を読むだけ
        let (k_ubi, k_status, k_dl, k_err, v_current, v_downloaded) = unsafe {
            (
                NSURLIsUbiquitousItemKey,
                NSURLUbiquitousItemDownloadingStatusKey,
                NSURLUbiquitousItemIsDownloadingKey,
                NSURLUbiquitousItemDownloadingErrorKey,
                NSURLUbiquitousItemDownloadingStatusCurrent,
                NSURLUbiquitousItemDownloadingStatusDownloaded,
            )
        };
        let keys = NSArray::from_slice(&[k_ubi, k_status, k_dl, k_err]);
        let Ok(d) = u.resourceValuesForKeys_error(&keys) else {
            return CloudStatus::NotUbiquitous;
        };
        if bool_of(&d, k_ubi) != Some(true) {
            return CloudStatus::NotUbiquitous;
        }
        let st = d
            .objectForKey(k_status)
            .and_then(|o| o.downcast::<NSString>().ok());
        match st {
            Some(s) if &*s == v_current => CloudStatus::Current,
            Some(s) if &*s == v_downloaded => CloudStatus::Downloaded,
            _ => CloudStatus::NotDownloaded {
                downloading: bool_of(&d, k_dl).unwrap_or(false),
                error: d
                    .objectForKey(k_err)
                    .and_then(|o| o.downcast::<NSError>().ok())
                    .map(|e| err_text(&e)),
            },
        }
    }

    pub fn start_download(path: &Path) -> Result<()> {
        let u = url(path).ok_or_else(|| Error::InvalidPath(path.display().to_string()))?;
        if matches!(status(path), CloudStatus::NotUbiquitous) {
            return Ok(());
        }
        NSFileManager::defaultManager()
            .startDownloadingUbiquitousItemAtURL_error(&u)
            .map_err(|e| Error::Io(std::io::Error::other(format!("iCloud のダウンロードを始められない: {}", err_text(&e)))))
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use std::path::Path;

    use super::CloudStatus;
    use tv_core::{Error, Result};

    pub fn status(_path: &Path) -> CloudStatus {
        CloudStatus::NotUbiquitous
    }

    pub fn start_download(path: &Path) -> Result<()> {
        Err(Error::Unsupported(format!(
            "iCloud のダウンロードは macOS だけ: {}",
            path.display()
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_files_are_not_ubiquitous() {
        let p = std::env::temp_dir();
        assert_eq!(status(&p), CloudStatus::NotUbiquitous);
        assert!(status(&p).is_local());
        assert!(start_download(&p.join("no-such-file-tv-s10")).is_ok());
        assert!(
            !CloudStatus::NotDownloaded {
                downloading: false,
                error: None
            }
            .is_local()
        );
    }
}