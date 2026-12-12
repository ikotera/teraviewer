//! SMB の共有への接続と、iCloud Drive の手元に無い本のダウンロード（S10。R-005）。
//!
//! - 接続（[`RemoteService::connect`]）は「Connect to Server」の窓から呼ぶ。つないで、フォルダがあるか確かめ、
//!   使い回す接続に加える。パスワードは「キーチェーンに覚える」ならキーチェーン（tv-mac）、覚えないならこの起動の
//!   間だけメモリに置く。設定ファイル・ライブラリ・ログには書かない。
//! - 保管場所を作るもの（[`RemoteService::connector`]）は走査・表紙・本を開くのに渡す。名前付きのユーザーの
//!   パスワードは、メモリ → キーチェーン（このアプリの項目だけ。Finder の項目は読まない）の順に探す。
//! - どれも数秒かかりうるので、画面のスレッドでは呼ばない（Tauri の blocking・裏のスレッド）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tv_core::{Error, Result};
use tv_smb::{Connection, Credentials, SmbConnector, SmbStorage, SmbUrl};

/// 接続の画面が送るもの（パスワードは `Debug` に出さない）。
#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub struct ConnectRequest {
    /// サーバーのアドレス（`smb://ホスト/共有/フォルダ`）。
    pub url: String,
    /// ゲストとしてつなぐ。
    pub guest: bool,
    /// ユーザー（登録ユーザーのとき）。
    pub user: String,
    /// パスワード（登録ユーザーのとき）。
    pub password: String,
    /// キーチェーンに覚える。
    pub remember: bool,
}

impl std::fmt::Debug for ConnectRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectRequest")
            .field("url", &self.url)
            .field("guest", &self.guest)
            .field("user", &self.user)
            .field("password", &"***")
            .field("remember", &self.remember)
            .finish()
    }
}

/// 接続の結果（画面に返す）。
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ConnectResult {
    /// 加えたフォルダの URL（正規の形。パスワードは含まない）。
    pub url: String,
    /// 表示名。
    pub name: String,
}

/// 接続の失敗の種類（画面が文言を選ぶ）。
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ConnectFailure {
    /// アドレスの形が違う。
    BadUrl,
    /// 認証が要る・違う（ゲストが断られた・パスワードが違う）。
    Auth,
    /// サーバーにつながらない・時間切れ。
    Network,
    /// 共有・フォルダが無い。
    NotFound,
    /// キーチェーンに保存できない。
    Keychain,
    /// そのほか。
    Other,
}

impl ConnectFailure {
    /// tv-core の失敗から。
    pub fn of(e: &Error) -> Self {
        match e {
            Error::InvalidPath(_) => Self::BadUrl,
            Error::Auth(_) => Self::Auth,
            Error::Network(_) | Error::Timeout(_) => Self::Network,
            Error::NotFound(_) => Self::NotFound,
            _ => Self::Other,
        }
    }

    /// 文言の辞書のキー。
    pub fn key(self) -> &'static str {
        match self {
            Self::BadUrl => "connect.error.badUrl",
            Self::Auth => "connect.error.auth",
            Self::Network => "connect.error.network",
            Self::NotFound => "connect.error.notFound",
            Self::Keychain => "connect.error.keychain",
            Self::Other => "connect.error.other",
        }
    }
}

/// パスワードの置き場所（キーチェーン。試験では置き換える）。
pub trait PasswordStore: Send + Sync {
    /// 読む。
    fn get(&self, account: &str) -> Option<String>;
    /// 保存する。
    fn set(&self, account: &str, password: &str) -> Result<()>;
    /// 消す（無ければ何もしない。S10a: フォルダを外すとき、利用者が選んだら）。
    fn delete(&self, account: &str) -> Result<()>;
}

/// macOS のキーチェーン（このアプリの汎用パスワードの項目だけ）。
#[derive(Debug, Default)]
pub struct Keychain;

impl PasswordStore for Keychain {
    fn get(&self, account: &str) -> Option<String> {
        tv_mac::keychain::password(account)
    }
    fn set(&self, account: &str, password: &str) -> Result<()> {
        tv_mac::keychain::set_password(account, password)
    }
    fn delete(&self, account: &str) -> Result<()> {
        tv_mac::keychain::delete_password(account)
    }
}

/// SMB の接続とパスワード。
pub struct RemoteService {
    connector: Arc<SmbConnector>,
    /// 覚えないと選んだパスワード（この起動の間だけ。アカウントごと）。
    session: Arc<Mutex<HashMap<String, String>>>,
    store: Arc<dyn PasswordStore>,
}

impl std::fmt::Debug for RemoteService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteService").finish_non_exhaustive()
    }
}

impl RemoteService {
    /// パスワードの置き場所を渡して作る。
    pub fn new(store: Arc<dyn PasswordStore>) -> Self {
        let session: Arc<Mutex<HashMap<String, String>>> = Arc::default();
        let s2 = Arc::clone(&session);
        let st2 = Arc::clone(&store);
        let connector = SmbConnector::new(Box::new(move |url: &SmbUrl| {
            let account = url.account()?;
            let mem = s2
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&account)
                .cloned();
            let pw = mem.or_else(|| st2.get(&account))?;
            Some(Credentials::for_url(url, &pw))
        }));
        Self {
            connector: Arc::new(connector),
            session,
            store,
        }
    }

    /// 走査・表紙・本を開くのに渡す、URL から保管場所を作るもの。
    pub fn connector(&self) -> &SmbConnector {
        &self.connector
    }

    /// 接続の画面から: つないでフォルダを確かめ、パスワードを置き、加える URL を返す。
    pub fn connect(&self, req: &ConnectRequest) -> std::result::Result<ConnectResult, ConnectFailure> {
        let mut url = SmbUrl::parse(&req.url).map_err(|_| ConnectFailure::BadUrl)?;
        let creds = if req.guest {
            url.user = None;
            url.domain = None;
            Credentials::guest()
        } else {
            let user = req.user.trim();
            if !user.is_empty() {
                let (d, u) = match user.split_once(['\\', ';']) {
                    Some((d, u)) => (Some(d.to_string()), u.to_string()),
                    None => (None, user.to_string()),
                };
                url.user = Some(u);
                url.domain = d.filter(|d| !d.is_empty());
            }
            if url.user.is_none() {
                return Err(ConnectFailure::Auth);
            }
            Credentials::for_url(&url, &req.password)
        };
        let conn = Connection::connect(&url, creds).map_err(|e| ConnectFailure::of(&e))?;
        let st = SmbStorage::open(Arc::clone(&conn), &url).map_err(|e| ConnectFailure::of(&e))?;
        // 一覧が読めるか（共有の権限）
        tv_core::storage::Storage::list(&st, "").map_err(|e| ConnectFailure::of(&e))?;
        self.connector.forget(&url);
        self.connector.insert(&url, conn);
        if let Some(account) = url.account() {
            if req.remember {
                self.store
                    .set(&account, &req.password)
                    .map_err(|_| ConnectFailure::Keychain)?;
                self.session
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&account);
            } else {
                self.session
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(account, req.password.clone());
            }
        }
        Ok(ConnectResult {
            name: url.display_name().to_string(),
            url: url.to_string(),
        })
    }

    /// 使い回している接続を捨てる（フォルダを外したとき）。
    pub fn forget(&self, url: &str) {
        if let Ok(u) = SmbUrl::parse(url) {
            self.connector.forget(&u);
        }
    }

    /// フォルダの URL のキーチェーンのアカウント（`[ドメイン;]ユーザー@ホスト[:ポート]`。ゲストなら無し。S10a）。
    pub fn account_of(url: &str) -> Option<String> {
        SmbUrl::parse(url).ok()?.account()
    }

    /// フォルダの URL のパスワード（キーチェーンの項目と、この起動の間だけ覚えたもの）を消す（S10a。R-061）。
    /// 消すのはこのアプリの項目（サービス「teraviewer SMB」）だけ。ゲストの URL では何もしない。
    pub fn forget_password(&self, url: &str) -> Result<()> {
        let Some(account) = Self::account_of(url) else {
            return Ok(());
        };
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&account);
        self.store.delete(&account)
    }
}

impl tv_core::remote::RemoteStorages for RemoteService {
    fn open_folder(&self, url: &str) -> Result<Arc<dyn tv_core::storage::Storage>> {
        self.connector.open_folder(url)
    }
}

// ---------------------------------------------------------------------------
// iCloud Drive の手元に無い本のダウンロード

/// ダウンロードの進み具合（画面に送る）。
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum DownloadEvent {
    /// ダウンロード中。`fraction` は分かれば 0〜1。
    Progress {
        /// 行。
        row: i64,
        /// 題名。
        title: String,
        /// 進み具合（分からなければ無し）。
        fraction: Option<f64>,
    },
    /// 済んだ（呼ぶ側が本を開く）。
    Done {
        /// 行。
        row: i64,
    },
    /// やめた（OS のダウンロードは裏で続くことがある）。
    Cancelled {
        /// 行。
        row: i64,
    },
    /// 失敗した。
    Failed {
        /// 行。
        row: i64,
        /// 理由（英語の文言）。
        message: String,
    },
}

/// 本の中身が手元に無いか（iCloud Drive の「最適化」。ローカルのファイル・フォルダだけ。SMB は偽）。
pub fn is_offline(path: &Path) -> bool {
    let Ok(m) = std::fs::metadata(path) else {
        return false;
    };
    if m.is_dir() {
        offline_files(path).next().is_some()
    } else {
        tv_core::storage::is_dataless(&m)
    }
}

/// フォルダの本の中の、手元に無いファイル（2 段まで）。
fn offline_files(dir: &Path) -> impl Iterator<Item = PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), 0)];
    while let Some((d, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            match std::fs::metadata(&p) {
                Ok(m) if m.is_dir() && depth < 2 => stack.push((p, depth + 1)),
                Ok(m) if !m.is_dir() && tv_core::storage::is_dataless(&m) => out.push(p),
                _ => {}
            }
        }
    }
    out.into_iter()
}

/// 本（ファイルかフォルダ）のダウンロードを始めて、済むか・やめるか・失敗するまで待つ（裏のスレッドで呼ぶ）。
/// `on` に 250 ms ごとに進み具合を渡す。進み具合はディスクに実際に持つバイト数 ÷ 大きさ（分からなければ無し）。
pub fn download(
    path: &Path,
    row: i64,
    title: &str,
    cancel: &AtomicBool,
    on: &mut dyn FnMut(DownloadEvent),
) -> DownloadEvent {
    let files: Vec<PathBuf> = if path.is_dir() {
        offline_files(path).collect()
    } else {
        vec![path.to_path_buf()]
    };
    let total: u64 = files
        .iter()
        .map(|f| std::fs::metadata(f).map_or(0, |m| m.len()))
        .sum();
    for f in &files {
        if let Err(e) = tv_mac::cloud::start_download(f) {
            return DownloadEvent::Failed {
                row,
                message: crate::strings::core_error(e),
            };
        }
    }
    loop {
        if cancel.load(Ordering::Relaxed) {
            return DownloadEvent::Cancelled { row };
        }
        let mut done = true;
        for f in &files {
            if let tv_mac::cloud::CloudStatus::NotDownloaded {
                error: Some(m),
                downloading: false,
            } = tv_mac::cloud::status(f)
            {
                return DownloadEvent::Failed { row, message: m };
            }
            if std::fs::metadata(f).is_ok_and(|m| tv_core::storage::is_dataless(&m)) {
                done = false;
            }
        }
        if done {
            return DownloadEvent::Done { row };
        }
        let have: u64 = files.iter().map(|f| tv_mac::cloud::local_bytes(f)).sum();
        let fraction = (total > 0 && have > 0).then(|| (have as f64 / total as f64).min(0.99));
        on(DownloadEvent::Progress {
            row,
            title: title.to_string(),
            fraction,
        });
        // 長すぎる待ちは利用者がやめる（時間の上限は置かない。大きな本・遅い回線がありうる）
        std::thread::sleep(Duration::from_millis(250));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct MemStore(Mutex<HashMap<String, String>>);

    impl PasswordStore for MemStore {
        fn get(&self, account: &str) -> Option<String> {
            self.0.lock().ok()?.get(account).cloned()
        }
        fn set(&self, account: &str, password: &str) -> Result<()> {
            self.0
                .lock()
                .map_err(|_| Error::Io(std::io::Error::other("lock")))?
                .insert(account.into(), password.into());
            Ok(())
        }
        fn delete(&self, account: &str) -> Result<()> {
            self.0
                .lock()
                .map_err(|_| Error::Io(std::io::Error::other("lock")))?
                .remove(account);
            Ok(())
        }
    }

    #[test]
    fn requests_do_not_print_passwords_and_failures_map_to_keys() {
        let r = ConnectRequest {
            url: "smb://h/s".into(),
            password: "hunter2".into(),
            ..ConnectRequest::default()
        };
        assert!(!format!("{r:?}").contains("hunter2"));
        assert_eq!(
            ConnectFailure::of(&Error::Auth("x".into())),
            ConnectFailure::Auth
        );
        assert_eq!(
            ConnectFailure::of(&Error::Timeout("x".into())),
            ConnectFailure::Network
        );
        for f in [
            ConnectFailure::BadUrl,
            ConnectFailure::Auth,
            ConnectFailure::Network,
            ConnectFailure::NotFound,
            ConnectFailure::Keychain,
            ConnectFailure::Other,
        ] {
            assert!(!crate::strings::Strings::english().t(f.key()).starts_with("connect."));
        }
    }

    #[test]
    fn connect_rejects_bad_input_without_touching_the_network() {
        let svc = RemoteService::new(Arc::new(MemStore::default()));
        let bad = |url: &str, guest: bool, user: &str| {
            svc.connect(&ConnectRequest {
                url: url.into(),
                guest,
                user: user.into(),
                ..ConnectRequest::default()
            })
        };
        assert_eq!(bad("http://h/s", true, ""), Err(ConnectFailure::BadUrl));
        assert_eq!(bad("smb://u:***@h/s", true, ""), Err(ConnectFailure::BadUrl));
        // 登録ユーザーなのに名前が無い
        assert_eq!(bad("smb://h/s", false, ""), Err(ConnectFailure::Auth));
        // つながらない（閉じたポート）
        assert_eq!(bad("smb://127.0.0.1:1/s", true, ""), Err(ConnectFailure::Network));
    }

    #[test]
    fn local_files_are_not_offline() {
        let d = std::env::temp_dir();
        assert!(!is_offline(&d.join("no-such-file-tv-s10")));
        let mut seen = Vec::new();
        let r = download(
            &d.join("no-such-file-tv-s10"),
            7,
            "t",
            &AtomicBool::new(false),
            &mut |e| seen.push(e),
        );
        assert_eq!(r, DownloadEvent::Done { row: 7 });
    }
}