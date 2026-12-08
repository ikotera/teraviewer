//! 表紙のサムネイルとディスクのキャッシュ（R-008）。
//!
//! - サムネイルは長い辺 [`COVER_SIZE`] 画素の JPEG（品質 [`JPEG_QUALITY`]。透明な所は白で塗る）。
//!   PNG より小さく（1 冊 20〜60 KB 程度）、ライブラリの窓に 1,000 冊並べても軽い。
//! - キャッシュは書籍 ID ごとのファイル（`<書籍 ID>.jpg`）。作れなかった本は空の `<書籍 ID>.none` を置き、
//!   走査のたびに作り直さない（[`CoverCache::forget_missing`] で消せる）。
//! - 合計の大きさの上限を超えたら、最後に使った時刻（ファイルの更新時刻。読むたびに今にする）が古いものから
//!   消して、上限の 9 割まで減らす。
//! - 書き込みは一時ファイル→rename の原子的な置き換え（PLAN §5）。作り直せるので `fsync` は省く
//!   （[`crate::fsutil::write_atomic_unsynced`]）。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use image::imageops::FilterType;

use crate::bookid::BookId;
use crate::error::{Error, Result};
use crate::fsutil::write_atomic_unsynced;
use crate::img::DecodedImage;

/// サムネイルの長い辺（画素）。
pub const COVER_SIZE: u32 = 512;
/// JPEG の品質。
pub const JPEG_QUALITY: u8 = 80;
/// キャッシュの合計の上限の既定（バイト）。
pub const DEFAULT_MAX_BYTES: u64 = 256 * 1024 * 1024;

/// キャッシュの中の状態。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoverState {
    /// サムネイルのファイル。
    Cached(PathBuf),
    /// 作れなかった（表紙なし）。
    NoCover,
}

/// 整理の結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PruneReport {
    /// 消したファイルの数。
    pub removed: usize,
    /// 整理の後の合計（バイト）。
    pub total_bytes: u64,
}

/// 表紙のキャッシュ。
#[derive(Debug)]
pub struct CoverCache {
    dir: PathBuf,
    max_bytes: u64,
    /// 合計の大きさ（最初に要るときに数える）。
    total: Mutex<Option<u64>>,
}

/// RGBA の画像をサムネイルの JPEG にする（長い辺が `max_side` を超えれば縮小する）。
pub fn encode_thumbnail(img: &DecodedImage, max_side: u32) -> Result<Vec<u8>> {
    let (w, h) = (img.width, img.height);
    if w == 0 || h == 0 || img.rgba.len() != w as usize * h as usize * 4 {
        return Err(Error::Corrupt("画素の数が寸法と合わない".into()));
    }
    let long = w.max(h);
    let resized;
    let (rgba, w, h) = if long > max_side {
        let s = f64::from(max_side) / f64::from(long);
        let tw = ((f64::from(w) * s).round() as u32).max(1);
        let th = ((f64::from(h) * s).round() as u32).max(1);
        let src = image::RgbaImage::from_raw(w, h, img.rgba.clone())
            .ok_or_else(|| Error::Corrupt("画素の数が寸法と合わない".into()))?;
        resized = image::imageops::resize(&src, tw, th, FilterType::Triangle).into_raw();
        (&resized[..], tw, th)
    } else {
        (&img.rgba[..], w, h)
    };
    // 透明な所を白の上に重ねて RGB にする
    let mut rgb = Vec::with_capacity(w as usize * h as usize * 3);
    for px in rgba.chunks_exact(4) {
        let a = u16::from(px[3]);
        for &c in &px[..3] {
            rgb.push(((u16::from(c) * a + 255 * (255 - a) + 127) / 255) as u8);
        }
    }
    let (w16, h16) = (
        u16::try_from(w).map_err(|_| Error::Limit("サムネイルが大きすぎる".into()))?,
        u16::try_from(h).map_err(|_| Error::Limit("サムネイルが大きすぎる".into()))?,
    );
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, JPEG_QUALITY)
        .encode(&rgb, w16, h16, jpeg_encoder::ColorType::Rgb)
        .map_err(|e| Error::Io(std::io::Error::other(format!("JPEG の書き出し: {e}"))))?;
    Ok(out)
}

impl CoverCache {
    /// `dir` をキャッシュの場所にする（無ければ作る）。
    pub fn new(dir: impl Into<PathBuf>, max_bytes: u64) -> Result<Self> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        Ok(Self {
            dir,
            max_bytes,
            total: Mutex::new(None),
        })
    }

    /// キャッシュの場所。
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn jpg(&self, id: &BookId) -> PathBuf {
        self.dir.join(format!("{id}.jpg"))
    }

    fn none(&self, id: &BookId) -> PathBuf {
        self.dir.join(format!("{id}.none"))
    }

    /// キャッシュにあれば返す（あれば最後に使った時刻を今にする）。無ければ `None`。
    pub fn get(&self, id: &BookId) -> Option<CoverState> {
        let p = self.jpg(id);
        if p.is_file() {
            // 最後に使った時刻（整理の順に使う）。失敗しても困らない
            if let Ok(f) = fs::File::options().append(true).open(&p) {
                let _ = f.set_modified(SystemTime::now());
            }
            return Some(CoverState::Cached(p));
        }
        if self.none(id).is_file() {
            return Some(CoverState::NoCover);
        }
        None
    }

    /// キャッシュの状態を見るだけ（[`CoverCache::get`] と違い、最後に使った時刻を変えない）。
    /// 一覧の全冊について「表紙があるか」を調べるときに使う（S5）。
    pub fn peek(&self, id: &BookId) -> Option<CoverState> {
        let p = self.jpg(id);
        if p.is_file() {
            Some(CoverState::Cached(p))
        } else if self.none(id).is_file() {
            Some(CoverState::NoCover)
        } else {
            None
        }
    }

    /// キャッシュにあれば返し、無ければ `make` で画像を作ってサムネイルにして置く。
    /// `make` が `Ok(None)` なら「表紙なし」を覚える。`make` の失敗は覚えずに返す（次の機会に作り直す）。
    pub fn get_or_create(
        &self,
        id: &BookId,
        make: impl FnOnce() -> Result<Option<DecodedImage>>,
    ) -> Result<CoverState> {
        if let Some(s) = self.get(id) {
            return Ok(s);
        }
        match make()? {
            Some(img) => {
                let bytes = encode_thumbnail(&img, COVER_SIZE)?;
                let p = self.jpg(id);
                write_atomic_unsynced(&p, &bytes)?;
                self.add_bytes(bytes.len() as u64)?;
                Ok(CoverState::Cached(p))
            }
            None => {
                write_atomic_unsynced(&self.none(id), b"")?;
                Ok(CoverState::NoCover)
            }
        }
    }

    /// 「表紙なし」の印を全部消す（表紙を作る仕組みが増えたとき等に作り直させる）。
    pub fn forget_missing(&self) -> Result<usize> {
        let mut n = 0;
        for e in fs::read_dir(&self.dir)? {
            let p = e?.path();
            if p.extension().is_some_and(|x| x == "none") {
                fs::remove_file(&p)?;
                n += 1;
            }
        }
        Ok(n)
    }

    fn entries(&self) -> Result<Vec<(PathBuf, u64, SystemTime)>> {
        let mut out = Vec::new();
        for e in fs::read_dir(&self.dir)? {
            let e = e?;
            let p = e.path();
            if p.extension().is_none_or(|x| x != "jpg") {
                continue;
            }
            let m = e.metadata()?;
            out.push((p, m.len(), m.modified().unwrap_or(SystemTime::UNIX_EPOCH)));
        }
        Ok(out)
    }

    /// サムネイルの合計の大きさ（バイト）。
    pub fn total_bytes(&self) -> Result<u64> {
        let mut g = self
            .total
            .lock()
            .map_err(|_| Error::Io(std::io::Error::other("表紙のキャッシュの鍵が壊れた")))?;
        if let Some(t) = *g {
            return Ok(t);
        }
        let t = self.entries()?.iter().map(|e| e.1).sum();
        *g = Some(t);
        Ok(t)
    }

    fn add_bytes(&self, n: u64) -> Result<()> {
        let total = self.total_bytes()? + n;
        if let Ok(mut g) = self.total.lock() {
            *g = Some(total);
        }
        if total > self.max_bytes {
            self.prune()?;
        }
        Ok(())
    }

    /// 合計が上限を超えていれば、古いものから消して上限の 9 割まで減らす。
    pub fn prune(&self) -> Result<PruneReport> {
        let mut entries = self.entries()?;
        let mut total: u64 = entries.iter().map(|e| e.1).sum();
        let mut removed = 0;
        if total > self.max_bytes {
            let target = self.max_bytes / 10 * 9;
            entries.sort_by_key(|e| e.2);
            for (p, size, _) in entries {
                if total <= target {
                    break;
                }
                fs::remove_file(&p)?;
                total -= size;
                removed += 1;
            }
        }
        if let Ok(mut g) = self.total.lock() {
            *g = Some(total);
        }
        Ok(PruneReport {
            removed,
            total_bytes: total,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bookid::quick_id_of_bytes;
    use crate::testutil::TempDir;

    fn img(w: u32, h: u32, seed: u8) -> DecodedImage {
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                rgba.extend_from_slice(&[
                    (x as u8) ^ seed,
                    y as u8,
                    seed,
                    if x < 4 { 0 } else { 255 },
                ]);
            }
        }
        DecodedImage {
            width: w,
            height: h,
            rgba,
            source_width: w,
            source_height: h,
        }
    }

    #[test]
    fn thumbnail_is_jpeg_of_bounded_size() -> Result<()> {
        let j = encode_thumbnail(&img(1000, 1500, 1), COVER_SIZE)?;
        assert!(j.starts_with(&[0xff, 0xd8]));
        let info = crate::img::probe(&j)?;
        assert_eq!((info.width, info.height), (341, 512));
        // 小さい画像は拡大しない
        let small = encode_thumbnail(&img(100, 50, 2), COVER_SIZE)?;
        let info = crate::img::probe(&small)?;
        assert_eq!((info.width, info.height), (100, 50));
        Ok(())
    }

    #[test]
    fn caches_remembers_no_cover_and_prunes_oldest() -> Result<()> {
        let dir = TempDir::new("cover")?;
        let ids: Vec<BookId> = (0..6u8).map(|i| quick_id_of_bytes(&[i])).collect();
        let c = CoverCache::new(dir.path().join("covers"), u64::MAX)?;
        let mut calls = 0;
        let s = c.get_or_create(&ids[0], || {
            calls += 1;
            Ok(Some(img(600, 800, 1)))
        })?;
        assert!(matches!(s, CoverState::Cached(ref p) if p.is_file()));
        // 2 回目は作らない
        c.get_or_create(&ids[0], || {
            calls += 1;
            Ok(None)
        })?;
        assert_eq!(calls, 1);
        assert_eq!(c.get_or_create(&ids[1], || Ok(None))?, CoverState::NoCover);
        assert_eq!(c.get(&ids[1]), Some(CoverState::NoCover));
        // 失敗は覚えない
        assert!(
            c.get_or_create(&ids[2], || Err(Error::Timeout("x".into())))
                .is_err()
        );
        assert_eq!(c.get(&ids[2]), None);
        assert_eq!(c.forget_missing()?, 1);
        assert_eq!(c.get(&ids[1]), None);

        // 上限: 1 枚分の大きさ × 2.5 にして、4 枚作ると古いものから消える
        let one = encode_thumbnail(&img(600, 800, 1), COVER_SIZE)?.len() as u64;
        let c2 = CoverCache::new(dir.path().join("c2"), one * 5 / 2)?;
        for (i, id) in ids.iter().take(4).enumerate() {
            c2.get_or_create(id, || Ok(Some(img(600, 800, 1))))?;
            // 更新時刻の順を確実にする
            let t = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000 + i as u64);
            fs::File::options()
                .append(true)
                .open(c2.dir().join(format!("{id}.jpg")))?
                .set_modified(t)?;
        }
        let r = c2.prune()?;
        assert!(r.total_bytes <= one * 5 / 2);
        assert!(c2.get(&ids[3]).is_some(), "新しいものは残る");
        assert_eq!(c2.get(&ids[0]), None, "古いものから消える");
        Ok(())
    }
}
