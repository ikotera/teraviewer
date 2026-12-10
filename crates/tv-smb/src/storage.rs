//! SMB の共有のフォルダを保管場所（`tv_core::storage::Storage`）として読む（S10）。
//!
//! - 接続（[`Connection`]）は共有ごとに 1 つで、使い回す。smb2 は非同期なので、専用の実行環境（作業のスレッド
//!   1 本）で待つ。呼ぶのは裏のスレッド（走査・表紙・先読み・Tauri の blocking）で、画面のスレッドからは呼ばない。
//! - 操作には時間の上限がある（接続 10 秒、1 回の要求 30 秒。NAS の眠ったディスクが起きるのを待つ分）。
//!   接続が切れたら smb2 の自動の再接続（読み出し・一覧・stat は再送される）に任せ、それでも「切れた」が返れば
//!   接続を作り直して 1 回だけやり直す。時間切れの接続は捨てる（次の操作で作り直す）。
//! - 範囲の読み出しは開いたファイルの位置指定の読み出し（`read_at`）。開いたファイルは 256 KiB ずつ先に読む。
//! - 書き込みは `.teraviewer/` の中だけ（[`Storage::write_app_file`]。一時ファイル→rename）。本のファイルを
//!   書く・消す・名前を変える手段は持たない（PLAN §4.1）。一覧ではシンボリックリンク等（reparse point）を除き、
//!   `.teraviewer`・`sync` がリンクなら書かない（共有の外を指しうる）。
//! - 名前は一覧の綴りのまま使う。フォルダの URL の名前がサーバーの綴り（NFC/NFD）と違えば、親の一覧を NFC で
//!   比べて実際の綴りに直す（knowledge-base「SMB共有のUnicode正規化」）。

use std::collections::HashMap;
use std::future::Future;
use std::io::{self, Read, Seek, SeekFrom};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, SystemTime};

use smb2::{ClientConfig, ErrorKind, RenameOptions, SmbClient, Tree};
use tv_core::remote::RemoteStorages;
use tv_core::storage::{
    Entry, EntryKind, Metadata, ReadSeek, Storage, check_app_path, split_rel_path,
};
use tv_core::{Error, Result};
use unicode_normalization::UnicodeNormalization;

use crate::url::SmbUrl;

/// 接続（TCP・ネゴシエート・認証・共有への接続）の時間の上限。
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// 1 回の要求の時間の上限。
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// 開いたファイルを先に読む量。
pub const READ_AHEAD: usize = 256 * 1024;

/// 認証の情報（ゲストは空）。`Debug` はパスワードを出さない。
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Credentials {
    /// ユーザー（空ならゲスト）。
    pub user: String,
    /// ドメイン。
    pub domain: String,
    /// パスワード。
    pub password: String,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials")
            .field("user", &self.user)
            .field("domain", &self.domain)
            .field("password", &"***")
            .finish()
    }
}

impl Credentials {
    /// ゲスト（認証なし）。
    pub fn guest() -> Self {
        Self::default()
    }

    /// URL のユーザーとパスワード。
    pub fn for_url(url: &SmbUrl, password: &str) -> Self {
        Self {
            user: url.user.clone().unwrap_or_default(),
            domain: url.domain.clone().unwrap_or_default(),
            password: password.to_string(),
        }
    }
}

/// smb2 の実行環境（作業のスレッド 1 本。smb2 の受信の仕事もここで動く）。
fn runtime() -> Result<&'static tokio::runtime::Runtime> {
    static RT: OnceLock<std::result::Result<tokio::runtime::Runtime, String>> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("tv-smb")
            .enable_all()
            .build()
            .map_err(|e| e.to_string())
    })
    .as_ref()
    .map_err(|e| Error::Io(io::Error::other(format!("SMB の実行環境を作れない: {e}"))))
}

/// smb2 の失敗を tv-core の失敗にする。
pub fn map_err(e: smb2::Error, what: &str) -> Error {
    let m = format!("{what}: {e}");
    match e.kind() {
        ErrorKind::AuthRequired
        | ErrorKind::AccessDenied
        | ErrorKind::SigningRequired
        | ErrorKind::GuestSessionRefused => Error::Auth(m),
        ErrorKind::NotFound => Error::NotFound(m),
        ErrorKind::TimedOut => Error::Timeout(m),
        ErrorKind::ConnectionLost
        | ErrorKind::SessionExpired
        | ErrorKind::HostLookupFailed
        | ErrorKind::Io => Error::Network(m),
        _ => Error::Io(io::Error::other(m)),
    }
}

/// 接続を作り直せば直りうる失敗か。
fn is_connection_error(e: &smb2::Error) -> bool {
    matches!(
        e.kind(),
        ErrorKind::ConnectionLost | ErrorKind::SessionExpired | ErrorKind::Io
    ) || matches!(e, smb2::Error::HandleInvalidated { .. })
}

/// 共有への接続（クライアントと共有）。
struct Session {
    client: SmbClient,
    tree: Tree,
}

type BoxFut<'a, T> = Pin<Box<dyn Future<Output = smb2::Result<T>> + Send + 'a>>;

/// 共有への接続を保つもの（共有ごとに 1 つ。複数のフォルダ・スレッドで使い回す）。
pub struct Connection {
    url: SmbUrl,
    creds: Credentials,
    session: Mutex<Option<Session>>,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("url", &self.url.share_url().to_string())
            .finish_non_exhaustive()
    }
}

impl Connection {
    /// 共有（`url` の共有の部分）につなぐ。つながらなければ・認証が違えばエラー。
    pub fn connect(url: &SmbUrl, creds: Credentials) -> Result<Arc<Self>> {
        let c = Arc::new(Self {
            url: url.share_url(),
            creds,
            session: Mutex::new(None),
        });
        {
            let mut g = c.lock();
            *g = Some(c.open_session()?);
        }
        Ok(c)
    }

    fn lock(&self) -> MutexGuard<'_, Option<Session>> {
        self.session.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn open_session(&self) -> Result<Session> {
        let rt = runtime()?;
        let cfg = ClientConfig {
            addr: self.url.addr(),
            timeout: CONNECT_TIMEOUT,
            username: self.creds.user.clone(),
            password: self.creds.password.clone(),
            domain: self.creds.domain.clone(),
            auto_reconnect: true,
            response_timeout: Some(REQUEST_TIMEOUT),
            ..ClientConfig::default()
        };
        let share = self.url.share.clone();
        let what = self.url.share_url().to_string();
        let r = rt.block_on(async move {
            tokio::time::timeout(CONNECT_TIMEOUT + Duration::from_secs(5), async move {
                let mut client = SmbClient::connect(cfg).await?;
                let tree = client.connect_share(&share).await?;
                Ok::<_, smb2::Error>(Session { client, tree })
            })
            .await
        });
        match r {
            Ok(Ok(s)) => Ok(s),
            Ok(Err(e)) => Err(map_err(e, &what)),
            Err(_) => Err(Error::Timeout(format!("{what} に {}秒でつながらない", CONNECT_TIMEOUT.as_secs()))),
        }
    }

    /// 接続を使って 1 つの操作をする（時間の上限つき。切れていたら作り直して 1 回だけやり直す）。
    fn call<T: Send>(
        &self,
        what: &str,
        mut f: impl for<'a> FnMut(&'a mut Session) -> BoxFut<'a, T>,
    ) -> Result<T> {
        let rt = runtime()?;
        let mut g = self.lock();
        for attempt in 0..2 {
            if g.is_none() {
                *g = Some(self.open_session()?);
            }
            let Some(s) = g.as_mut() else {
                continue;
            };
            // timeout の時計は実行環境の中で作る（block_on の外で作ると「reactor が無い」で落ちる）
            let fut = f(s);
            match rt.block_on(async move { tokio::time::timeout(REQUEST_TIMEOUT, fut).await }) {
                Ok(Ok(v)) => return Ok(v),
                Ok(Err(e)) if attempt == 0 && is_connection_error(&e) => {
                    *g = None;
                }
                Ok(Err(e)) => return Err(map_err(e, what)),
                Err(_) => {
                    // 応答の無い接続は捨てる（次の操作で作り直す）
                    *g = None;
                    return Err(Error::Timeout(format!(
                        "{what}: {}秒で応答が無い",
                        REQUEST_TIMEOUT.as_secs()
                    )));
                }
            }
        }
        Err(Error::Network(format!("{what}: つなぎ直せない")))
    }

    fn list_raw(&self, path: &str) -> Result<Vec<smb2::DirectoryEntry>> {
        let p = path.to_string();
        self.call(&format!("一覧 {path}"), move |s| {
            let p = p.clone();
            Box::pin(async move { s.client.list_directory(&mut s.tree, &p).await })
        })
    }

    fn stat_raw(&self, path: &str) -> Result<smb2::FileInfo> {
        let p = path.to_string();
        self.call(&format!("属性 {path}"), move |s| {
            let p = p.clone();
            Box::pin(async move { s.client.stat(&mut s.tree, &p).await })
        })
    }

    fn open_reader(&self, path: &str) -> Result<smb2::FileReader> {
        let p = path.to_string();
        self.call(&format!("開く {path}"), move |s| {
            let p = p.clone();
            Box::pin(async move { s.client.open_file_reader(&s.tree, &p).await })
        })
    }

    /// 共有の中のパス（`a/b`）の実際の綴りを探す（NFC で比べる）。見つからなければ [`Error::NotFound`]。
    fn resolve_dir(&self, parts: &[String]) -> Result<String> {
        let joined = parts.join("/");
        if parts.is_empty() {
            return Ok(joined);
        }
        match self.stat_raw(&joined) {
            Ok(i) if i.is_directory && !i.is_link() => return Ok(joined),
            Ok(_) => return Err(Error::NotFound(format!("フォルダではない: {joined}"))),
            Err(Error::NotFound(_)) => {}
            Err(e) => return Err(e),
        }
        let mut cur: Vec<String> = Vec::new();
        for want in parts {
            let w: String = want.nfc().collect();
            let found = self
                .list_raw(&cur.join("/"))?
                .into_iter()
                .find(|e| e.is_directory && !e.is_link() && e.name.nfc().eq(w.chars()))
                .ok_or_else(|| Error::NotFound(format!("{}/{want}", cur.join("/"))))?;
            cur.push(found.name);
        }
        Ok(cur.join("/"))
    }
}

/// SMB の共有の中のフォルダを根にした保管場所。
#[derive(Clone)]
pub struct SmbStorage {
    conn: Arc<Connection>,
    /// 共有の中の根のフォルダ（サーバーの綴り。根は空）。
    base: String,
    /// 根のフォルダの URL（正規の形。表示と一時領域の名前）。
    url: String,
}

impl std::fmt::Debug for SmbStorage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SmbStorage").field("url", &self.url).finish()
    }
}

fn system_time(t: impl Into<Option<SystemTime>>) -> Option<SystemTime> {
    t.into()
}

impl SmbStorage {
    /// 接続 `conn` の共有の中の、`url` のフォルダを根にする（綴りの違いは直す。無ければ・フォルダでなければエラー）。
    pub fn open(conn: Arc<Connection>, url: &SmbUrl) -> Result<Self> {
        let base = conn.resolve_dir(&url.path)?;
        Ok(Self {
            conn,
            base,
            url: url.to_string(),
        })
    }

    /// つないで開く（[`Connection::connect`] ＋ [`SmbStorage::open`]）。
    pub fn connect(url: &SmbUrl, creds: Credentials) -> Result<Self> {
        Self::open(Connection::connect(url, creds)?, url)
    }

    /// 同じ接続（同じ共有）の別のフォルダを根にした保管場所。
    pub fn open_at(&self, url: &SmbUrl) -> Result<Self> {
        if url.share_url() != self.conn.url {
            return Err(Error::InvalidPath(format!("別の共有: {url}")));
        }
        Self::open(Arc::clone(&self.conn), url)
    }

    /// 根のフォルダの URL。
    pub fn url(&self) -> &str {
        &self.url
    }

    fn full(&self, path: &str) -> Result<String> {
        let parts = split_rel_path(path)?;
        let mut all: Vec<&str> = Vec::new();
        if !self.base.is_empty() {
            all.push(&self.base);
        }
        all.extend(parts);
        Ok(all.join("/"))
    }

    fn ensure_app_dir(&self, dir: &str) -> Result<()> {
        match self.conn.stat_raw(dir) {
            Ok(i) if i.is_link() || !i.is_directory => Err(Error::InvalidPath(format!(
                "{dir} がフォルダではない・リンク（共有の外を指しうるので書かない）"
            ))),
            Ok(_) => Ok(()),
            Err(Error::NotFound(_)) => {
                let d = dir.to_string();
                let r = self.conn.call(&format!("フォルダを作る {dir}"), move |s| {
                    let d = d.clone();
                    Box::pin(async move { s.client.create_directory(&s.tree, &d).await })
                });
                match r {
                    Ok(()) => Ok(()),
                    // 同時に作られた
                    Err(_) if self.conn.stat_raw(dir).is_ok_and(|i| i.is_directory && !i.is_link()) => {
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }
            Err(e) => Err(e),
        }
    }
}

impl Storage for SmbStorage {
    fn list(&self, dir: &str) -> Result<Vec<Entry>> {
        let full = self.full(dir)?;
        let raw = self.conn.list_raw(&full)?;
        Ok(raw
            .into_iter()
            .filter(|e| e.name != "." && e.name != ".." && !e.is_link())
            .map(|e| Entry {
                kind: if e.is_directory {
                    EntryKind::Dir
                } else {
                    EntryKind::File
                },
                size: if e.is_directory { 0 } else { e.size },
                modified: system_time(e.modified.to_system_time()),
                offline: false,
                name: e.name,
            })
            .collect())
    }

    fn metadata(&self, path: &str) -> Result<Metadata> {
        let full = self.full(path)?;
        let i = self.conn.stat_raw(&full)?;
        Ok(Metadata {
            kind: if i.is_directory {
                EntryKind::Dir
            } else {
                EntryKind::File
            },
            size: if i.is_directory { 0 } else { i.size },
            modified: system_time(i.modified.to_system_time()),
            offline: false,
        })
    }

    fn open(&self, path: &str) -> Result<Box<dyn ReadSeek>> {
        let full = self.full(path)?;
        let reader = self.conn.open_reader(&full)?;
        let size = reader.version().size;
        Ok(Box::new(SmbFile {
            conn: Arc::clone(&self.conn),
            path: full,
            reader: Some(reader),
            size,
            pos: 0,
            buf: Vec::new(),
            buf_start: 0,
        }))
    }

    fn read_all(&self, path: &str, max_bytes: u64) -> Result<Vec<u8>> {
        let meta = self.metadata(path)?;
        if meta.kind == EntryKind::Dir {
            return Err(Error::Io(io::Error::other(format!("フォルダは読めない: {path}"))));
        }
        if meta.size > max_bytes {
            return Err(Error::Limit(format!(
                "{path} が {max_bytes} バイトを超えた"
            )));
        }
        let full = self.full(path)?;
        let data = self.conn.call(&format!("読む {path}"), {
            let full = full.clone();
            move |s| {
                let p = full.clone();
                Box::pin(async move { s.client.read_file_pipelined(&mut s.tree, &p).await })
            }
        })?;
        if data.len() as u64 > max_bytes {
            return Err(Error::Limit(format!(
                "{path} が {max_bytes} バイトを超えた"
            )));
        }
        Ok(data)
    }

    fn read_range(&self, path: &str, offset: u64, len: usize) -> Result<Vec<u8>> {
        let full = self.full(path)?;
        let reader = self.conn.open_reader(&full)?;
        let size = reader.version().size;
        let len = (len as u64).min(size.saturating_sub(offset));
        let rt = runtime()?;
        let r = if len == 0 {
            Ok(Vec::new())
        } else {
            match rt.block_on(async { tokio::time::timeout(REQUEST_TIMEOUT, reader.read_at(offset, len)).await }) {
                Ok(Ok(v)) => Ok(v),
                Ok(Err(e)) => Err(map_err(e, &format!("読む {path}"))),
                Err(_) => Err(Error::Timeout(format!("読む {path}"))),
            }
        };
        close_reader(reader);
        r
    }

    fn location(&self, path: &str) -> String {
        tv_core::remote::join_url(&self.url, path)
    }

    fn write_app_file(&self, path: &str, data: &[u8]) -> Result<()> {
        let parts = check_app_path(path)?;
        let (name, dirs) = parts
            .split_last()
            .ok_or_else(|| Error::InvalidPath(path.to_string()))?;
        // `.teraviewer`・`.teraviewer/sync` を順に確かめて作る（リンクなら書かない）
        let mut dir = String::new();
        for d in dirs {
            if !dir.is_empty() {
                dir.push('/');
            }
            dir.push_str(d);
            self.ensure_app_dir(&self.full(&dir)?)?;
        }
        let tmp_rel = format!("{dir}/.{name}.{}.tmp", random_hex());
        let tmp = self.full(&tmp_rel)?;
        let dest = self.full(path)?;
        let bytes = data.to_vec();
        let t2 = tmp.clone();
        self.conn.call(&format!("書く {tmp_rel}"), move |s| {
            let (t, b) = (t2.clone(), bytes.clone());
            Box::pin(async move { s.client.write_file(&s.tree, &t, &b).await })
        })?;
        let (t3, d3) = (tmp.clone(), dest.clone());
        let r = self.conn.call(&format!("置き換える {path}"), move |s| {
            let (t, d) = (t3.clone(), d3.clone());
            Box::pin(async move {
                s.client
                    .rename_with(&s.tree, &t, &d, RenameOptions::new().replace_if_exists(true))
                    .await
            })
        });
        if r.is_err() {
            // 自分の書きかけの一時ファイルだけを消す
            let t4 = tmp.clone();
            let _ = self.conn.call("一時ファイルを消す", move |s| {
                let t = t4.clone();
                Box::pin(async move { s.client.delete_file(&s.tree, &t).await })
            });
        }
        r
    }
}

fn random_hex() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    format!("{:016x}", h.finish())
}

/// 開いたファイルを閉じる（待たない。サーバーの持ち手を手放す）。
fn close_reader(r: smb2::FileReader) {
    if let Ok(rt) = runtime() {
        rt.spawn(async move {
            let _ = r.close().await;
        });
    }
}

/// 開いた SMB のファイル（`Read + Seek`。先に 256 KiB ずつ読む）。
struct SmbFile {
    conn: Arc<Connection>,
    path: String,
    reader: Option<smb2::FileReader>,
    size: u64,
    pos: u64,
    buf: Vec<u8>,
    buf_start: u64,
}

impl SmbFile {
    fn fetch(&mut self, len: usize) -> io::Result<()> {
        let rt = runtime().map_err(io::Error::other)?;
        let want = (len.max(READ_AHEAD) as u64).min(self.size.saturating_sub(self.pos));
        for attempt in 0..2 {
            if self.reader.is_none() {
                self.reader = Some(self.conn.open_reader(&self.path).map_err(io::Error::other)?);
            }
            let Some(reader) = self.reader.as_ref() else {
                continue;
            };
            match rt.block_on(async { tokio::time::timeout(REQUEST_TIMEOUT, reader.read_at(self.pos, want)).await }) {
                Ok(Ok(v)) => {
                    self.buf = v;
                    self.buf_start = self.pos;
                    return Ok(());
                }
                Ok(Err(e)) if attempt == 0 && is_connection_error(&e) => {
                    // 再接続で持ち手が無効になった: 開き直して 1 回だけやり直す
                    if let Some(r) = self.reader.take() {
                        close_reader(r);
                    }
                }
                Ok(Err(e)) => {
                    return Err(io::Error::other(map_err(e, &format!("読む {}", self.path))));
                }
                Err(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        format!("読む {}: {}秒で応答が無い", self.path, REQUEST_TIMEOUT.as_secs()),
                    ));
                }
            }
        }
        Err(io::Error::other(format!("読む {}: 開き直せない", self.path)))
    }
}

impl Read for SmbFile {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() || self.pos >= self.size {
            return Ok(0);
        }
        let in_buf = self.pos >= self.buf_start
            && self.pos < self.buf_start + self.buf.len() as u64;
        if !in_buf {
            self.fetch(out.len())?;
            if self.buf.is_empty() {
                return Ok(0);
            }
        }
        let off = usize::try_from(self.pos - self.buf_start).unwrap_or(usize::MAX);
        let n = out.len().min(self.buf.len().saturating_sub(off));
        out[..n].copy_from_slice(&self.buf[off..off + n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for SmbFile {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let p = match to {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::End(d) => self.size.checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        self.pos = p.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "範囲の外へ移動した"))?;
        Ok(self.pos)
    }
}

impl Drop for SmbFile {
    fn drop(&mut self) {
        if let Some(r) = self.reader.take() {
            close_reader(r);
        }
    }
}

/// 認証の情報を返すもの（tv-app はキーチェーンと、この起動の間だけ覚えたパスワードから返す）。
pub type CredentialSource = dyn Fn(&SmbUrl) -> Option<Credentials> + Send + Sync;

/// URL のフォルダから保管場所を作るもの（共有ごとの接続を使い回す。[`RemoteStorages`]）。
pub struct SmbConnector {
    creds: Box<CredentialSource>,
    conns: Mutex<HashMap<String, Arc<Connection>>>,
}

impl std::fmt::Debug for SmbConnector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SmbConnector").finish_non_exhaustive()
    }
}

impl SmbConnector {
    /// 認証の情報を返すものを渡して作る（ゲストの URL には呼ばない）。
    pub fn new(creds: Box<CredentialSource>) -> Self {
        Self {
            creds,
            conns: Mutex::new(HashMap::new()),
        }
    }

    /// 使い回している接続を捨てる（パスワードを入れ直したとき・フォルダを外したとき）。
    pub fn forget(&self, url: &SmbUrl) {
        let key = url.share_url().to_string();
        self.conns
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&key);
    }

    /// 接続を登録する（接続の画面で確かめた接続をそのまま使う）。
    pub fn insert(&self, url: &SmbUrl, conn: Arc<Connection>) {
        self.conns
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(url.share_url().to_string(), conn);
    }

    /// `url` のフォルダの保管場所。
    pub fn open_url(&self, url: &SmbUrl) -> Result<SmbStorage> {
        let key = url.share_url().to_string();
        let existing = self
            .conns
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .cloned();
        let conn = match existing {
            Some(c) => c,
            None => {
                let creds = if url.user.is_some() {
                    (self.creds)(url).ok_or_else(|| {
                        Error::Auth(format!("パスワードが無い（接続の画面で入力する）: {url}"))
                    })?
                } else {
                    Credentials::guest()
                };
                // ロックを持たずにつなぐ（つなぐのに数秒かかりうる。v0.10.2 の教訓）
                let c = Connection::connect(url, creds)?;
                self.conns
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .entry(key)
                    .or_insert(c)
                    .clone()
            }
        };
        SmbStorage::open(conn, url)
    }
}

impl RemoteStorages for SmbConnector {
    fn open_folder(&self, url: &str) -> Result<Arc<dyn Storage>> {
        let u = SmbUrl::parse(url)?;
        Ok(Arc::new(self.open_url(&u)?))
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refused_connections_fail_fast_with_a_network_error() {
        // 1 番は開いていない（すぐに断られる）
        let url = SmbUrl::parse("smb://127.0.0.1:1/share").unwrap_or_else(|e| panic!("{e}"));
        let t = std::time::Instant::now();
        let r = SmbStorage::connect(&url, Credentials::guest());
        assert!(matches!(r, Err(Error::Network(_) | Error::Timeout(_))), "{r:?}");
        assert!(t.elapsed() < CONNECT_TIMEOUT + Duration::from_secs(6));
    }

    #[test]
    fn credentials_do_not_print_passwords() {
        let c = Credentials {
            user: "u".into(),
            domain: String::new(),
            password: "hunter2".into(),
        };
        assert!(!format!("{c:?}").contains("hunter2"));
    }

    #[test]
    fn connector_requires_a_password_for_named_users() {
        let c = SmbConnector::new(Box::new(|_| None));
        let url = SmbUrl::parse("smb://bob@127.0.0.1:1/share").unwrap_or_else(|e| panic!("{e}"));
        assert!(matches!(c.open_url(&url), Err(Error::Auth(_))));
    }
}