//! アプリのデータを書くための小さな道具（原子的な置き換え・時刻・乱数の ID）。
//!
//! 本のファイルには使わない（PLAN §4.1）。書く先はアプリのデータの場所と、同期用の隠しフォルダ
//! `.teraviewer/` の中だけ（PLAN §4.3・§5）。

use std::collections::hash_map::RandomState;
use std::fs::{self, File};
use std::hash::{BuildHasher, Hasher};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use crate::error::{Error, Result};

/// 今の時刻（UNIX 時間のミリ秒）。時計が 1970 年より前なら 0。
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// `SystemTime` を UNIX 時間のミリ秒にする（1970 年より前は負）。
pub fn system_time_ms(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_millis()).unwrap_or(i64::MAX),
        Err(e) => -i64::try_from(e.duration().as_millis()).unwrap_or(i64::MAX),
    }
}

/// ファイルを原子的に置き換える: 同じフォルダの一時ファイルに書いて `fsync` し、`rename` で置き換える。
///
/// 一時ファイルの名前は `.` で始め、`.tmp` で終える（同期の読み手・走査は `.` で始まる名前を読まない）。
/// 失敗したら一時ファイルを消す。読み手は古い中身か新しい中身のどちらかだけを見る。
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    write_atomic_with(path, data, true)
}

/// [`write_atomic`] の `fsync` を省いたもの。作り直せるキャッシュ（表紙）に使う: 読み手が書きかけを
/// 見ないことは rename で保たれるが、電源断の直後には空や古い中身が残りうる。macOS の `fsync` は
/// 1 回数 ms かかり、表紙 1,000 枚では秒単位になるため。
pub fn write_atomic_unsynced(path: &Path, data: &[u8]) -> Result<()> {
    write_atomic_with(path, data, false)
}

fn write_atomic_with(path: &Path, data: &[u8], sync: bool) -> Result<()> {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| Error::InvalidPath(path.display().to_string()))?;
    let tmp = dir.join(format!(
        ".{name}.{}-{}.tmp",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| -> Result<()> {
        let mut f = File::create(&tmp)?;
        f.write_all(data)?;
        if sync {
            f.sync_all()?;
        }
        drop(f);
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// 乱数の 16 進の文字列（`bytes` バイト分。最大 32）。
///
/// 依存を増やさないため、OS の乱数で種を決める標準の `RandomState` 2 つと時刻・連番・プロセス番号を
/// SHA-256 に通して作る。暗号の鍵には使わない（端末 ID・ハイライトの ID の衝突を避けるためだけ）。
pub fn random_hex(bytes: usize) -> String {
    static N: AtomicU64 = AtomicU64::new(0);
    let mut h = Sha256::new();
    for _ in 0..2 {
        let mut s = RandomState::new().build_hasher();
        s.write_u64(N.fetch_add(1, Ordering::Relaxed));
        h.update(s.finish().to_le_bytes());
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    h.update(nanos.to_le_bytes());
    h.update(std::process::id().to_le_bytes());
    h.update(N.fetch_add(1, Ordering::Relaxed).to_le_bytes());
    hex(&h.finalize()[..bytes.min(32)])
}

/// バイト列を小文字の 16 進にする。
pub fn hex(bytes: &[u8]) -> String {
    const D: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(D[usize::from(b >> 4)] as char);
        s.push(D[usize::from(b & 15)] as char);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn atomic_write_replaces_and_leaves_no_temp() -> Result<()> {
        let dir = TempDir::new("fsutil")?;
        let p = dir.path().join("a.json");
        write_atomic(&p, b"one")?;
        write_atomic(&p, b"two")?;
        assert_eq!(fs::read(&p)?, b"two");
        let names: Vec<String> = fs::read_dir(dir.path())?
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["a.json".to_string()]);
        // 書けない場所では一時ファイルを残さずに失敗する
        assert!(write_atomic(&dir.path().join("no/such/x.json"), b"x").is_err());
        Ok(())
    }

    #[test]
    fn random_hex_is_unique_and_sized() {
        let a = random_hex(8);
        let b = random_hex(8);
        assert_eq!(a.len(), 16);
        assert_ne!(a, b);
        assert!(
            a.bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
        assert_eq!(hex(&[0, 0xab, 0x0f]), "00ab0f");
    }
}
