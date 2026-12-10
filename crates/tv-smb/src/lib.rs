//! teraviewer の SMB の保管場所（S10。PLAN §9.1 Q4、R-005）。
//!
//! Finder の接続（`/Volumes`）に頼らず、アプリが `smb://ホスト/共有/フォルダ` を直に読む。SMB2/3 のクライアントは
//! 純 Rust の `smb2`（署名・暗号化・再接続・位置指定の読み出し）。選んだ理由と試作の結果は
//! docs/dependencies.md・docs/steps/S10.md。
//!
//! - [`SmbUrl`]: URL の読み書き（パスワードは入れない）。
//! - [`SmbStorage`]: 共有の中のフォルダを `tv_core::storage::Storage` として読む（一覧・メタデータ・範囲の読み出し。
//!   書くのは `.teraviewer/` の中の同期ファイルだけ）。
//! - [`SmbConnector`]: URL から保管場所を作る（`tv_core::remote::RemoteStorages`。共有ごとの接続を使い回す）。
//!
//! パスワードはこのクレートでは保存しない（tv-app が macOS のキーチェーンから渡す）。ログ・エラーの文にも出さない。

mod storage;
mod url;

pub use storage::{
    CONNECT_TIMEOUT, Connection, CredentialSource, Credentials, READ_AHEAD, REQUEST_TIMEOUT,
    SmbConnector, SmbStorage, map_err,
};
pub use url::{DEFAULT_PORT, SmbUrl};
