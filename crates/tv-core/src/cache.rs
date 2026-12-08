//! 先読みのキャッシュ（R-034）。
//!
//! - 復号済みのページを、バイト数の上限つきの LRU（最も長く使われていないものから捨てる）で持つ。
//! - 裏のスレッド（既定 2 本）が、今のページ・先のページ・前のページの順に復号する。
//! - ページを飛ばした（[`PageCache::request`] を呼び直した）ら、まだ始まっていない古い依頼は取り消す。
//!   復号中の依頼は途中で止められないが、終わった結果が新しい範囲の外なら捨てる。
//! - 本の読み出しは `Mutex` で1本ずつ、復号は並行に行う。

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::book::Container;
use crate::error::{Error, Result};
use crate::img::decode::{DecodeOptions, DecodedImage, decode};

/// 先読みのキャッシュの設定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheOptions {
    /// 復号済みの画素の合計の上限（バイト）。既定 96 MiB（1920×1080 の RGBA で約 12 枚、1920×2716 で約 4.6 枚）。
    pub max_bytes: usize,
    /// 今のページより先を何枚読むか。
    pub ahead: usize,
    /// 今のページより前を何枚読むか。
    pub behind: usize,
    /// 復号のスレッドの数。
    pub workers: usize,
    /// 復号の設定（画面の大きさ）。
    pub decode: DecodeOptions,
}

impl Default for CacheOptions {
    fn default() -> Self {
        Self {
            max_bytes: 96 * 1024 * 1024,
            ahead: 3,
            behind: 1,
            workers: 2,
            decode: DecodeOptions::default(),
        }
    }
}

type Slot = std::result::Result<Arc<DecodedImage>, Arc<Error>>;

struct Entry {
    value: Slot,
    tick: u64,
    bytes: usize,
}

struct State {
    entries: HashMap<usize, Entry>,
    bytes: usize,
    tick: u64,
    queue: VecDeque<usize>,
    in_flight: Vec<usize>,
    /// 今の先読みの範囲（この外の結果は捨てる）。
    window: (usize, usize),
    shutdown: bool,
    decode: DecodeOptions,
}

struct Shared {
    state: Mutex<State>,
    /// 依頼が来た・結果が出たことを知らせる。
    cv: Condvar,
    book: Mutex<Box<dyn Container>>,
    page_count: usize,
    max_bytes: usize,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // 復号のスレッドが panic しても、キャッシュの状態は壊れない作りなので毒を無視する
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// 先読みのキャッシュ。落とすと裏のスレッドを止めて待つ。
pub struct PageCache {
    shared: Arc<Shared>,
    workers: Vec<JoinHandle<()>>,
    opts: CacheOptions,
}

impl PageCache {
    /// 本を受け取ってキャッシュと裏のスレッドを作る。
    pub fn new(book: Box<dyn Container>, opts: CacheOptions) -> Self {
        let page_count = book.len();
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                entries: HashMap::new(),
                bytes: 0,
                tick: 0,
                queue: VecDeque::new(),
                in_flight: Vec::new(),
                window: (0, 0),
                shutdown: false,
                decode: opts.decode,
            }),
            cv: Condvar::new(),
            book: Mutex::new(book),
            page_count,
            max_bytes: opts.max_bytes,
        });
        let workers = (0..opts.workers.max(1))
            .filter_map(|i| {
                let s = Arc::clone(&shared);
                std::thread::Builder::new()
                    .name(format!("tv-prefetch-{i}"))
                    .spawn(move || worker(&s))
                    .ok()
            })
            .collect();
        Self {
            shared,
            workers,
            opts,
        }
    }

    /// ページ数。
    pub fn page_count(&self) -> usize {
        self.shared.page_count
    }

    /// 復号済みならすぐ返す（無ければ `None`。待たない）。
    pub fn get(&self, index: usize) -> Option<Result<Arc<DecodedImage>>> {
        let mut st = lock(&self.shared.state);
        st.tick += 1;
        let tick = st.tick;
        st.entries.get_mut(&index).map(|e| {
            e.tick = tick;
            slot_to_result(&e.value)
        })
    }

    /// 今のページを `index` にして、先読みの依頼を出し直す（古い依頼は取り消す）。
    pub fn request(&self, index: usize) {
        let n = self.shared.page_count;
        if n == 0 {
            return;
        }
        let index = index.min(n - 1);
        let lo = index.saturating_sub(self.opts.behind);
        let hi = (index + self.opts.ahead).min(n - 1);
        let mut order = vec![index];
        order.extend(index + 1..=hi);
        order.extend((lo..index).rev());
        let mut st = lock(&self.shared.state);
        st.window = (lo, hi);
        st.queue.clear();
        for i in order {
            if !st.entries.contains_key(&i) && !st.in_flight.contains(&i) {
                st.queue.push_back(i);
            }
        }
        drop(st);
        self.shared.cv.notify_all();
    }

    /// `index` を今のページにして、復号が終わるまで待つ（最大 `timeout`）。
    pub fn get_blocking(&self, index: usize, timeout: Duration) -> Result<Arc<DecodedImage>> {
        if index >= self.shared.page_count {
            return Err(Error::OutOfRange {
                index,
                len: self.shared.page_count,
            });
        }
        if let Some(r) = self.get(index) {
            return r;
        }
        self.request(index);
        let deadline = Instant::now() + timeout;
        let mut st = lock(&self.shared.state);
        loop {
            if let Some(e) = st.entries.get(&index) {
                return slot_to_result(&e.value);
            }
            if st.shutdown {
                return Err(Error::Cancelled);
            }
            // ほかの依頼で今のページが範囲の外に出て、取り消されたなら出し直す
            if !st.queue.contains(&index) && !st.in_flight.contains(&index) {
                let (lo, hi) = st.window;
                if index < lo || index > hi {
                    return Err(Error::Cancelled);
                }
                st.queue.push_front(index);
                self.shared.cv.notify_all();
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(Error::Cancelled);
            }
            st = self
                .shared
                .cv
                .wait_timeout(st, deadline - now)
                .map(|(g, _)| g)
                .unwrap_or_else(|e| e.into_inner().0);
        }
    }

    /// 復号の設定（画面の大きさ）を変える。持っている画像は捨てる。
    pub fn set_decode_options(&self, decode: DecodeOptions) {
        let mut st = lock(&self.shared.state);
        st.decode = decode;
        st.entries.clear();
        st.bytes = 0;
        st.queue.clear();
    }

    /// 持っている画素の合計（バイト）。
    pub fn cached_bytes(&self) -> usize {
        lock(&self.shared.state).bytes
    }

    /// 持っているページの番号（昇順）。
    pub fn cached_pages(&self) -> Vec<usize> {
        let st = lock(&self.shared.state);
        let mut v: Vec<usize> = st.entries.keys().copied().collect();
        v.sort_unstable();
        v
    }

    /// 本の入れ物に直接触る（寸法の一覧を作る等。裏のスレッドの読み出しとは順番に行う）。
    pub fn with_book<T>(&self, f: impl FnOnce(&mut dyn Container) -> T) -> T {
        let mut b = lock(&self.shared.book);
        f(b.as_mut())
    }
}

impl Drop for PageCache {
    fn drop(&mut self) {
        lock(&self.shared.state).shutdown = true;
        self.shared.cv.notify_all();
        for w in self.workers.drain(..) {
            let _ = w.join();
        }
    }
}

fn slot_to_result(s: &Slot) -> Result<Arc<DecodedImage>> {
    match s {
        Ok(img) => Ok(Arc::clone(img)),
        Err(e) => Err(match e.as_ref() {
            Error::Limit(m) => Error::Limit(m.clone()),
            Error::Unsupported(m) => Error::Unsupported(m.clone()),
            Error::Empty => Error::Empty,
            Error::OutOfRange { index, len } => Error::OutOfRange {
                index: *index,
                len: *len,
            },
            other => Error::Corrupt(other.to_string()),
        }),
    }
}

fn worker(shared: &Shared) {
    loop {
        // 依頼を待つ
        let (index, opts) = {
            let mut st = lock(&shared.state);
            loop {
                if st.shutdown {
                    return;
                }
                if let Some(i) = st.queue.pop_front() {
                    st.in_flight.push(i);
                    break (i, st.decode);
                }
                st = shared
                    .cv
                    .wait(st)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
        };
        let bytes = lock(&shared.book).read_page(index);
        let slot: Slot = match bytes.and_then(|b| decode(&b, &opts)) {
            Ok(img) => Ok(Arc::new(img)),
            Err(e) => Err(Arc::new(e)),
        };
        let mut st = lock(&shared.state);
        st.in_flight.retain(|&i| i != index);
        let (lo, hi) = st.window;
        // 範囲の外になった結果・設定が変わった後の結果は捨てる
        if index >= lo && index <= hi && st.decode == opts {
            insert(&mut st, shared.max_bytes, index, slot);
        }
        drop(st);
        shared.cv.notify_all();
    }
}

fn insert(st: &mut State, max_bytes: usize, index: usize, value: Slot) {
    let bytes = value.as_ref().map(|i| i.byte_len()).unwrap_or(0);
    st.tick += 1;
    let tick = st.tick;
    if let Some(old) = st.entries.insert(index, Entry { value, tick, bytes }) {
        st.bytes -= old.bytes;
    }
    st.bytes += bytes;
    // 上限を超えたら古いものから捨てる（入れたばかりのものは残す。1 枚で上限を超える場合もそれだけは持つ）
    while st.bytes > max_bytes {
        let victim = st
            .entries
            .iter()
            .filter(|(k, _)| **k != index)
            .min_by_key(|(_, e)| e.tick)
            .map(|(k, _)| *k);
        let Some(k) = victim else { break };
        if let Some(e) = st.entries.remove(&k) {
            st.bytes -= e.bytes;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{BookKind, PageInfo};
    use crate::testutil::png;

    /// テスト用の本: 単色の PNG を返し、読んだ回数を数える。
    struct FakeBook {
        pages: Vec<PageInfo>,
        reads: Arc<Mutex<Vec<usize>>>,
        delay: Duration,
        broken: Option<usize>,
    }

    impl FakeBook {
        fn new(n: usize, delay: Duration) -> (Self, Arc<Mutex<Vec<usize>>>) {
            let reads = Arc::new(Mutex::new(Vec::new()));
            let pages = (0..n)
                .map(|i| PageInfo {
                    name: format!("{i}.png"),
                    size: 0,
                })
                .collect();
            (
                Self {
                    pages,
                    reads: Arc::clone(&reads),
                    delay,
                    broken: None,
                },
                reads,
            )
        }
    }

    impl Container for FakeBook {
        fn kind(&self) -> BookKind {
            BookKind::Folder
        }
        fn pages(&self) -> &[PageInfo] {
            &self.pages
        }
        fn read_page(&mut self, index: usize) -> Result<Vec<u8>> {
            lock(&self.reads).push(index);
            std::thread::sleep(self.delay);
            if Some(index) == self.broken {
                return Ok(b"broken".to_vec());
            }
            Ok(png(100, 100, move |_, _| [index as u8, 0, 0, 255]))
        }
    }

    const PAGE_BYTES: usize = 100 * 100 * 4;

    #[test]
    fn prefetches_window_and_serves() -> Result<()> {
        let (mut book, _) = FakeBook::new(20, Duration::ZERO);
        book.broken = Some(7);
        let cache = PageCache::new(
            Box::new(book),
            CacheOptions {
                ahead: 2,
                behind: 1,
                ..CacheOptions::default()
            },
        );
        let img = cache.get_blocking(5, Duration::from_secs(10))?;
        assert_eq!(img.rgba[0], 5);
        // 先読みが終わるまで待つ
        let deadline = Instant::now() + Duration::from_secs(10);
        while cache.cached_pages() != vec![4, 5, 6, 7] && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(cache.cached_pages(), vec![4, 5, 6, 7]);
        // 壊れたページはエラーとして持つ
        assert!(matches!(cache.get(7), Some(Err(Error::Unsupported(_)))));
        assert!(matches!(
            cache.get_blocking(99, Duration::from_secs(1)),
            Err(Error::OutOfRange { .. })
        ));
        Ok(())
    }

    #[test]
    fn byte_limit_evicts_lru() -> Result<()> {
        let (book, _) = FakeBook::new(50, Duration::ZERO);
        let opts = CacheOptions {
            max_bytes: PAGE_BYTES * 3,
            ahead: 0,
            behind: 0,
            workers: 1,
            ..CacheOptions::default()
        };
        let cache = PageCache::new(Box::new(book), opts);
        for i in 0..10 {
            cache.get_blocking(i, Duration::from_secs(10))?;
            assert!(cache.cached_bytes() <= PAGE_BYTES * 3);
        }
        assert_eq!(cache.cached_pages(), vec![7, 8, 9]);
        // 使ったものは新しくなる
        let _ = cache.get(7);
        cache.get_blocking(10, Duration::from_secs(10))?;
        assert_eq!(cache.cached_pages(), vec![7, 9, 10]);
        Ok(())
    }

    #[test]
    fn jumping_cancels_old_requests() -> Result<()> {
        let (book, reads) = FakeBook::new(1000, Duration::from_millis(20));
        let opts = CacheOptions {
            ahead: 30,
            behind: 0,
            workers: 1,
            ..CacheOptions::default()
        };
        let cache = PageCache::new(Box::new(book), opts);
        cache.request(0);
        std::thread::sleep(Duration::from_millis(50));
        // 先へ飛ぶ。0 番台の残りの依頼は取り消される
        let img = cache.get_blocking(500, Duration::from_secs(10))?;
        assert_eq!(img.rgba[0], (500 % 256) as u8);
        // 0 番台は数枚しか読んでいない（取り消さなければ 31 枚読む）
        std::thread::sleep(Duration::from_millis(100));
        let low = lock(&reads).iter().filter(|&&i| i < 100).count();
        assert!(low < 10, "0 番台を読んだ回数 {low}");
        // 飛ぶ前に読み終えたものだけが残る（読んだ数より多くは持たない）
        let cached_low = cache.cached_pages().iter().filter(|&&i| i < 100).count();
        assert!(cached_low <= low);
        Ok(())
    }

    #[test]
    fn in_flight_result_outside_window_is_discarded() -> Result<()> {
        let (book, _) = FakeBook::new(1000, Duration::from_millis(200));
        let opts = CacheOptions {
            ahead: 0,
            behind: 0,
            workers: 1,
            ..CacheOptions::default()
        };
        let cache = PageCache::new(Box::new(book), opts);
        cache.request(0);
        // 裏のスレッドが 0 を読み始めるのを待ってから飛ぶ
        std::thread::sleep(Duration::from_millis(50));
        cache.request(500);
        cache.get_blocking(500, Duration::from_secs(10))?;
        assert_eq!(cache.cached_pages(), vec![500]);
        Ok(())
    }

    #[test]
    fn drop_stops_workers_quickly() {
        let (book, _) = FakeBook::new(100, Duration::from_millis(5));
        let cache = PageCache::new(Box::new(book), CacheOptions::default());
        cache.request(0);
        let t = Instant::now();
        drop(cache);
        assert!(t.elapsed() < Duration::from_secs(2));
    }
}
