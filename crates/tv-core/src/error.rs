//! tv-core の失敗を表す独自のエラー型。
//!
//! 外部から来るファイル（壊れた・悪意のある zip・rar・画像・EPUB）を解釈するので、失敗は panic せずに
//! すべてこの型で返す（PLAN §5）。

use std::fmt;
use std::io;

/// tv-core の結果型。
pub type Result<T> = std::result::Result<T, Error>;

/// tv-core の失敗。
#[derive(Debug)]
pub enum Error {
    /// 入出力の失敗（ファイルが読めない等）。
    Io(io::Error),
    /// 保管場所の中に、指定したパスが無い。
    NotFound(String),
    /// パスが不正（`..`・絶対パス等、保管場所の外を指す）。
    InvalidPath(String),
    /// 対応していない形式・機能（HEIC の復号、暗号化された rar 等）。
    Unsupported(String),
    /// ファイルが壊れている、または形式に従っていない。
    Corrupt(String),
    /// 安全のための上限を超えた（項目数・展開後の大きさ・画素数）。
    Limit(String),
    /// 本にページ（画像）が1つも無い。
    Empty,
    /// ページの番号が範囲の外。
    OutOfRange {
        /// 指定した番号（0 始まり）。
        index: usize,
        /// ページ数。
        len: usize,
    },
    /// 先読みの依頼が取り消された、または先読みのスレッドが止まった。
    Cancelled,
    /// DRM 付きの本（PLAN §2 で対象外）。
    Drm(String),
    /// パスワードで保護されている（パスワードが無い・違う）。
    Password(String),
    /// 時間の上限を超えた（PDF の描画等）。
    Timeout(String),
    /// 外部のライブラリ（PDFium）が無い・読み込めない。
    Library(String),
    /// ライブラリのデータベース（SQLite）の失敗。
    Database(String),
    /// 保管場所（SMB）の認証が要る・違う（S10）。
    Auth(String),
    /// 保管場所（SMB）につながらない・接続が切れた（S10）。
    Network(String),
    /// 中身が手元に無い（iCloud Drive の「最適化」でダウンロードされていない。S10）。
    Offline(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "入出力の失敗: {e}"),
            Error::NotFound(p) => write!(f, "見つからない: {p}"),
            Error::InvalidPath(p) => write!(f, "不正なパス: {p}"),
            Error::Unsupported(m) => write!(f, "未対応: {m}"),
            Error::Corrupt(m) => write!(f, "壊れたファイル: {m}"),
            Error::Limit(m) => write!(f, "上限を超えた: {m}"),
            Error::Empty => write!(f, "ページ（画像）が無い"),
            Error::OutOfRange { index, len } => {
                // 表示は 1 始まり（利用者に見せる番号に合わせる）
                write!(
                    f,
                    "ページの番号が範囲の外: {} ページ目（ページ数 {len}）",
                    index + 1
                )
            }
            Error::Cancelled => write!(f, "取り消された"),
            Error::Drm(m) => write!(f, "DRM 付きの本は対象外: {m}"),
            Error::Password(m) => write!(f, "パスワードで保護されている: {m}"),
            Error::Timeout(m) => write!(f, "時間の上限を超えた: {m}"),
            Error::Library(m) => write!(f, "ライブラリを使えない: {m}"),
            Error::Database(m) => write!(f, "データベースの失敗: {m}"),
            Error::Auth(m) => write!(f, "認証が要る・違う: {m}"),
            Error::Network(m) => write!(f, "接続できない: {m}"),
            Error::Offline(m) => write!(f, "中身が手元に無い（ダウンロードされていない）: {m}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        if e.kind() == io::ErrorKind::NotFound {
            Error::NotFound(e.to_string())
        } else {
            Error::Io(e)
        }
    }
}

impl From<zip::result::ZipError> for Error {
    fn from(e: zip::result::ZipError) -> Self {
        use zip::result::ZipError;
        match e {
            ZipError::Io(io) => Error::from(io),
            ZipError::UnsupportedArchive(m) => Error::Unsupported(format!("zip: {m}")),
            ZipError::FileNotFound => Error::NotFound("zip の項目".into()),
            other => Error::Corrupt(format!("zip: {other}")),
        }
    }
}

impl From<image::ImageError> for Error {
    fn from(e: image::ImageError) -> Self {
        use image::ImageError;
        match e {
            ImageError::IoError(io) => Error::from(io),
            ImageError::Limits(l) => Error::Limit(format!("画像: {l}")),
            ImageError::Unsupported(u) => Error::Unsupported(format!("画像: {u}")),
            other => Error::Corrupt(format!("画像: {other}")),
        }
    }
}

impl From<jpeg_decoder::Error> for Error {
    fn from(e: jpeg_decoder::Error) -> Self {
        match e {
            jpeg_decoder::Error::Io(io) => Error::from(io),
            jpeg_decoder::Error::Unsupported(u) => Error::Unsupported(format!("JPEG: {u:?}")),
            other => Error::Corrupt(format!("JPEG: {other}")),
        }
    }
}

impl From<unrar::error::UnrarError> for Error {
    fn from(e: unrar::error::UnrarError) -> Self {
        Error::Corrupt(format!("rar: {e}"))
    }
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Database(e.to_string())
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        if e.is_io() {
            Error::Io(io::Error::other(e.to_string()))
        } else {
            Error::Corrupt(format!("JSON: {e}"))
        }
    }
}