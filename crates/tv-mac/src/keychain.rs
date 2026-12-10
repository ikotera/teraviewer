//! SMB のパスワードを macOS のキーチェーンに置く（S10。PLAN §5・§9.3）。
//!
//! - 汎用パスワード（`kSecClassGenericPassword`）の項目で、サービスは [`SERVICE`]、アカウントは
//!   `[ドメイン;]ユーザー@ホスト[:ポート]`。Finder が保存するインターネットパスワードの項目（`kSecClassInternetPassword`）
//!   とは種類もサービスも違うので、このアプリが Finder の項目を読むことはない。
//! - 設定ファイル・ライブラリ・ログには書かない。
//! - macOS 以外では保存しない（`Unsupported`。読み出しは `None`）。

use tv_core::{Error, Result};

/// キーチェーンの項目のサービス名。
pub const SERVICE: &str = "teraviewer SMB";

/// パスワードを保存する（あれば置き換える）。
pub fn set_password(account: &str, password: &str) -> Result<()> {
    set_password_in(SERVICE, account, password)
}

/// パスワードを読む（無ければ `None`）。
pub fn password(account: &str) -> Option<String> {
    password_in(SERVICE, account)
}

/// パスワードを消す（無ければ何もしない）。
pub fn delete_password(account: &str) -> Result<()> {
    delete_password_in(SERVICE, account)
}

#[cfg(target_os = "macos")]
fn set_password_in(service: &str, account: &str, password: &str) -> Result<()> {
    security_framework::passwords::set_generic_password(service, account, password.as_bytes())
        .map_err(|e| Error::Io(std::io::Error::other(format!("キーチェーンに保存できない: {e}"))))
}

#[cfg(target_os = "macos")]
fn password_in(service: &str, account: &str) -> Option<String> {
    let b = security_framework::passwords::get_generic_password(service, account).ok()?;
    String::from_utf8(b).ok()
}

#[cfg(target_os = "macos")]
fn delete_password_in(service: &str, account: &str) -> Result<()> {
    match security_framework::passwords::delete_generic_password(service, account) {
        Ok(()) => Ok(()),
        // errSecItemNotFound
        Err(e) if e.code() == -25300 => Ok(()),
        Err(e) => Err(Error::Io(std::io::Error::other(format!(
            "キーチェーンから消せない: {e}"
        )))),
    }
}

#[cfg(not(target_os = "macos"))]
fn set_password_in(_service: &str, _account: &str, _password: &str) -> Result<()> {
    Err(Error::Unsupported("キーチェーンは macOS だけ".into()))
}

#[cfg(not(target_os = "macos"))]
fn password_in(_service: &str, _account: &str) -> Option<String> {
    None
}

#[cfg(not(target_os = "macos"))]
fn delete_password_in(_service: &str, _account: &str) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 本物のログインのキーチェーンに試験用の項目（専用のサービス名）を 1 つ作り、読んで、消す。既存の項目は読まない。
    /// キーチェーンがロック中だと OS が尋ねる画面を出しうるので既定では動かさない:
    /// `cargo test -j 4 -p tv-mac keychain -- --ignored`
    #[test]
    #[ignore = "ログインのキーチェーンに試験用の項目を作って消す"]
    fn round_trip_in_the_login_keychain() -> Result<()> {
        let service = format!("teraviewer SMB test {}", std::process::id());
        let account = "tester@127.0.0.1:4455";
        assert_eq!(password_in(&service, account), None);
        set_password_in(&service, account, "first")?;
        assert_eq!(password_in(&service, account).as_deref(), Some("first"));
        set_password_in(&service, account, "second")?;
        assert_eq!(password_in(&service, account).as_deref(), Some("second"));
        delete_password_in(&service, account)?;
        assert_eq!(password_in(&service, account), None);
        delete_password_in(&service, account)?;
        Ok(())
    }
}
