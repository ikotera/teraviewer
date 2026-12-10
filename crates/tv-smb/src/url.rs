//! `smb://` の URL（S10）。
//!
//! 形: `smb://[[ドメイン;]ユーザー@]ホスト[:ポート]/共有[/パス…]`。ユーザーが無ければゲスト（認証なし）。
//! パスワードは URL に入れない（`ユーザー:パスワード@` は拒む。キーチェーンに置く。PLAN §5）。
//!
//! 入力（利用者が打つ・Finder から写す）は `%xx` を戻して読む。ライブラリに保存する正規の形（[`SmbUrl::to_string`]）
//! は名前の文字をそのまま書き、`%`・`?`・`#` だけを `%xx` にする（保存した形を読み直しても名前が変わらない）。
//! 名前の正規化（NFC/NFD）はしない（サーバーの名前のまま。比べるときに NFC にする）。

use std::fmt;

use tv_core::{Error, Result};

/// SMB の既定のポート。
pub const DEFAULT_PORT: u16 = 445;

/// SMB の URL。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SmbUrl {
    /// ホスト（名前か IP アドレス。IPv6 は `[...]` の中身）。
    pub host: String,
    /// ポート。
    pub port: u16,
    /// ユーザー（`None` はゲスト）。
    pub user: Option<String>,
    /// ドメイン（`ドメイン;ユーザー` の形のとき）。
    pub domain: Option<String>,
    /// 共有の名前。
    pub share: String,
    /// 共有の中のフォルダ（部分の並び。空なら共有の根）。
    pub path: Vec<String>,
}

fn decode(s: &str) -> Result<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
                .ok_or_else(|| Error::InvalidPath(format!("URL の %xx が不正: {s}")))?;
            out.push(h);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| Error::InvalidPath(format!("URL が UTF-8 ではない: {s}")))
}

fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '%' => out.push_str("%25"),
            '?' => out.push_str("%3F"),
            '#' => out.push_str("%23"),
            c => out.push(c),
        }
    }
    out
}

fn bad(m: impl Into<String>) -> Error {
    Error::InvalidPath(m.into())
}

impl SmbUrl {
    /// URL を読む。`smb://` で始まらない・ホストや共有が無い・パスワードを含む・`..` を含むものは
    /// [`Error::InvalidPath`]。
    pub fn parse(s: &str) -> Result<Self> {
        let s = s.trim();
        let rest = tv_core::remote::is_remote(s)
            .then(|| &s[tv_core::remote::SMB_SCHEME.len()..])
            .ok_or_else(|| bad(format!("smb:// で始まらない: {s}")))?;
        if rest.contains(['?', '#', '\\', '\0']) {
            return Err(bad(format!("URL に使えない文字（? # \\）: {s}")));
        }
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let (userinfo, hostport) = match authority.rsplit_once('@') {
            Some((u, h)) => (Some(u), h),
            None => (None, authority),
        };
        let (mut user, mut domain) = (None, None);
        if let Some(u) = userinfo {
            if u.contains(':') {
                return Err(bad("URL にパスワードを入れない（パスワードは別に入力する）"));
            }
            let u = decode(u)?;
            let (d, name) = match u.split_once(';') {
                Some((d, n)) => (Some(d.to_string()), n.to_string()),
                None => (None, u),
            };
            if !name.is_empty() && !name.eq_ignore_ascii_case("guest") {
                user = Some(name);
                domain = d.filter(|d| !d.is_empty());
            }
        }
        let (host, port) = if let Some(h) = hostport.strip_prefix('[') {
            let (h, p) = h
                .split_once(']')
                .ok_or_else(|| bad(format!("IPv6 のアドレスが閉じていない: {s}")))?;
            (h.to_string(), p.strip_prefix(':'))
        } else {
            match hostport.rsplit_once(':') {
                Some((h, p)) => (h.to_string(), Some(p)),
                None => (hostport.to_string(), None),
            }
        };
        let port = match port {
            Some(p) => p
                .parse::<u16>()
                .ok()
                .filter(|p| *p != 0)
                .ok_or_else(|| bad(format!("ポートが不正: {s}")))?,
            None => DEFAULT_PORT,
        };
        let host = decode(&host)?;
        if host.is_empty()
            || !host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'))
        {
            return Err(bad(format!("ホストが不正: {s}")));
        }
        let mut parts = Vec::new();
        for p in path.split('/') {
            let p = decode(p)?;
            match p.as_str() {
                "" | "." => {}
                ".." => return Err(bad(format!("URL に .. を使わない: {s}"))),
                _ if p.contains(['/', '\\', '\0']) => {
                    return Err(bad(format!("名前に使えない文字: {s}")));
                }
                _ => parts.push(p),
            }
        }
        if parts.is_empty() {
            return Err(bad(format!("共有の名前が無い（smb://ホスト/共有/フォルダ）: {s}")));
        }
        let share = parts.remove(0);
        Ok(Self {
            host: host.to_ascii_lowercase(),
            port,
            user,
            domain,
            share,
            path: parts,
        })
    }

    /// 接続先（`ホスト:ポート`。IPv6 は `[...]`）。
    pub fn addr(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    /// キーチェーンの項目のアカウント名（`[ドメイン;]ユーザー@ホスト[:ポート]`。ゲストは `None`）。
    pub fn account(&self) -> Option<String> {
        let u = self.user.as_ref()?;
        let d = self
            .domain
            .as_ref()
            .map_or_else(String::new, |d| format!("{d};"));
        Some(if self.port == DEFAULT_PORT {
            format!("{d}{u}@{}", self.host)
        } else {
            format!("{d}{u}@{}:{}", self.host, self.port)
        })
    }

    /// 共有の根の URL（接続を使い回す単位）。
    pub fn share_url(&self) -> SmbUrl {
        SmbUrl {
            path: Vec::new(),
            ..self.clone()
        }
    }

    /// 共有の中のフォルダのパス（`/` 区切り。根は空）。
    pub fn share_path(&self) -> String {
        self.path.join("/")
    }

    /// 表示用の名前（最後のフォルダ、無ければ共有の名前）。
    pub fn display_name(&self) -> &str {
        self.path.last().unwrap_or(&self.share)
    }
}

impl fmt::Display for SmbUrl {
    /// 正規の形（パスワードは含まない）。
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(tv_core::remote::SMB_SCHEME)?;
        if let Some(u) = &self.user {
            if let Some(d) = &self.domain {
                write!(f, "{};", encode(d).replace('@', "%40"))?;
            }
            write!(f, "{}@", encode(u).replace('@', "%40").replace(':', "%3A"))?;
        }
        if self.host.contains(':') {
            write!(f, "[{}]", self.host)?;
        } else {
            f.write_str(&self.host)?;
        }
        if self.port != DEFAULT_PORT {
            write!(f, ":{}", self.port)?;
        }
        write!(f, "/{}", encode(&self.share))?;
        for p in &self.path {
            write!(f, "/{}", encode(p))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_prints_the_canonical_form() -> Result<()> {
        let u = SmbUrl::parse("smb://192.168.1.130/share/test")?;
        assert_eq!(u.host, "192.168.1.130");
        assert_eq!((u.port, u.user.as_deref()), (445, None));
        assert_eq!((u.share.as_str(), u.share_path().as_str()), ("share", "test"));
        assert_eq!(u.to_string(), "smb://192.168.1.130/share/test");
        assert_eq!(u.addr(), "192.168.1.130:445");
        assert_eq!(u.account(), None);
        assert_eq!(u.display_name(), "test");

        let u = SmbUrl::parse("SMB://Alice@NAS.local:4455/Books/漫画/My%20Comics/")?;
        assert_eq!(u.host, "nas.local");
        assert_eq!(u.user.as_deref(), Some("Alice"));
        assert_eq!(u.path, ["漫画", "My Comics"]);
        assert_eq!(u.to_string(), "smb://Alice@nas.local:4455/Books/漫画/My Comics");
        assert_eq!(u.account().as_deref(), Some("Alice@nas.local:4455"));
        // 正規の形を読み直しても同じ（% を含む名前も）
        let odd = SmbUrl::parse("smb://h/s/100%25 本")?;
        assert_eq!(odd.path, ["100% 本"]);
        assert_eq!(SmbUrl::parse(&odd.to_string())?, odd);
        assert_eq!(SmbUrl::parse(&u.to_string())?, u);

        let d = SmbUrl::parse("smb://WORK;bob@h/s")?;
        assert_eq!((d.domain.as_deref(), d.user.as_deref()), (Some("WORK"), Some("bob")));
        assert_eq!(d.account().as_deref(), Some("WORK;bob@h"));
        assert_eq!(SmbUrl::parse(&d.to_string())?, d);
        // guest@ はゲスト
        assert_eq!(SmbUrl::parse("smb://guest@h/s")?.user, None);
        let v6 = SmbUrl::parse("smb://[fe80::1]:445/s")?;
        assert_eq!((v6.host.as_str(), v6.addr().as_str()), ("fe80::1", "[fe80::1]:445"));
        Ok(())
    }

    #[test]
    fn rejects_passwords_and_bad_urls() {
        for s in [
            "smb://bob:secret@h/s",
            "http://h/s",
            "smb://h",
            "smb://h/",
            "smb:///s",
            "smb://h/s/../x",
            "smb://h:0/s",
            "smb://h:99999/s",
            "smb://h/s?x",
            "smb://h/s/%zz",
            "smb://h/s/a%2Fb",
            "smb://h o/s",
        ] {
            assert!(SmbUrl::parse(s).is_err(), "{s}");
        }
    }
}
