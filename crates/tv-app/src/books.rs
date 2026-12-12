//! ライブラリの一覧（表紙のグリッドとリストが同じものを使う。R-008・R-009）。
//!
//! 並べ替えと絞り込みは Rust で行い（1,000 冊で数 ms。PLAN §11.2）、画面には表示に要る項目だけを渡す。
//! 表紙は「作ってある・表紙なし・まだ」だけを渡し、画像は URL スキーム（[`crate::covers`]）で別に取る。

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};
use tv_core::Result;
use tv_core::cover::{CoverCache, CoverState};
use tv_core::library::{BookEntry, BookQuery, BookSort, Folder, Library};

use crate::state::SortKey;

/// 一覧の問い合わせ（画面から来る）。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ListQuery {
    /// サイドバーの項目（`all`・`recent`・`folder:<番号>`）。
    pub section: String,
    /// 題名・著者に含む語。
    pub text: Option<String>,
    /// 並べ方。
    pub sort: SortKey,
    /// 逆順。
    pub reverse: bool,
}

/// 画面に渡す本。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BookDto {
    /// 行の番号（開くときに使う）。
    pub row: i64,
    /// 書籍 ID（表紙の URL に使う）。
    pub id: String,
    /// 題名。
    pub title: String,
    /// 著者。
    pub authors: Option<String>,
    /// 種類（`epub`・`pdf`・`zip`・`rar`・`folder`・`image`）。
    pub kind: &'static str,
    /// ページ数。
    pub pages: Option<u32>,
    /// 大きさ（バイト）。
    pub size: u64,
    /// 追加日（UNIX 時間のミリ秒）。
    pub added: i64,
    /// 最後に開いた日。
    pub opened: Option<i64>,
    /// 見つからない。
    pub missing: bool,
    /// 読めない。
    pub error: bool,
    /// 進み具合（0〜1）。
    pub progress: Option<f64>,
    /// 表紙: 0 = まだ作っていない、1 = ある、2 = 表紙なし。
    pub cover: u8,
    /// 中身が手元に無い（iCloud Drive でダウンロードされていない。画面は「In iCloud」の印。S10）。
    pub cloud: bool,
}

/// 一覧の結果。
#[derive(Debug, Clone, Serialize)]
pub struct ListResult {
    /// 本。
    pub books: Vec<BookDto>,
    /// ライブラリの全冊数（絞り込みの前。空のライブラリの表示に使う）。
    pub total: usize,
    /// 実際に使った並べ方（「最近読んだ本」は最近読んだ順に固定）。
    pub sort: SortKey,
    /// 実際に使った逆順。
    pub reverse: bool,
}

/// 画面に渡すフォルダ。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FolderDto {
    /// 番号。
    pub id: i64,
    /// 表示名（フォルダの名前）。
    pub name: String,
    /// 絶対パス。
    pub path: String,
    /// 届かない（Unavailable。外したディスク等）。ローカルはフォルダがあるかをその場で見て、SMB は最後の走査で
    /// つながらなかったか（S10a。その場ではつながない。時間がかかるため）。
    pub missing: bool,
    /// SMB の共有のフォルダ（S10。`path` は URL）。
    pub remote: bool,
}

impl From<&Folder> for FolderDto {
    fn from(f: &Folder) -> Self {
        if f.is_remote() {
            let loc = f.location();
            let name = tv_smb::SmbUrl::parse(&loc)
                .map_or_else(|_| loc.clone(), |u| u.display_name().to_string());
            return Self {
                id: f.id,
                name,
                path: loc,
                missing: f.unavailable,
                remote: true,
            };
        }
        Self {
            id: f.id,
            name: f.path.file_name().map_or_else(
                || f.path.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            ),
            path: f.path.display().to_string(),
            missing: f.unavailable || !f.path.is_dir(),
            remote: false,
        }
    }
}

fn dto(b: BookEntry, covers: Option<&CoverCache>) -> BookDto {
    let cover = match covers.and_then(|c| c.peek(&b.book_id)) {
        Some(CoverState::Cached(_)) => 1,
        Some(CoverState::NoCover) => 2,
        None => 0,
    };
    BookDto {
        row: b.row,
        id: b.book_id.as_str().to_string(),
        title: b.title,
        authors: b.authors,
        kind: b.format.as_str(),
        pages: b.pages,
        size: b.size,
        added: b.added_at,
        opened: b.last_opened,
        missing: b.missing,
        error: b.error.is_some(),
        progress: b.progress,
        cover,
        cloud: b.cloud,
    }
}

/// 一覧を作る。
pub fn list(lib: &Library, covers: Option<&CoverCache>, q: &ListQuery) -> Result<ListResult> {
    let recent = q.section == "recent";
    let folder = q
        .section
        .strip_prefix("folder:")
        .and_then(|n| n.parse::<i64>().ok());
    let (sort, reverse) = if recent {
        (SortKey::Opened, false)
    } else {
        (q.sort, q.reverse)
    };
    let base = match sort {
        SortKey::Author => BookSort::Author,
        SortKey::Added => BookSort::Added,
        SortKey::Opened => BookSort::Opened,
        // 種類・大きさは題名の順に並べてから、安定な並べ替えで並べ直す（同じ種類・大きさは題名の順）
        SortKey::Title | SortKey::Kind | SortKey::Size => BookSort::Title,
    };
    let mut books = lib.books(&BookQuery {
        sort: base,
        reverse: false,
        folder,
        text: q.text.clone().filter(|t| !t.trim().is_empty()),
        hide_missing: false,
        limit: None,
    })?;
    if recent {
        books.retain(|b| b.last_opened.is_some());
    }
    match sort {
        SortKey::Kind => books.sort_by_key(|b| b.format.as_str()),
        SortKey::Size => books.sort_by_key(|b| b.size),
        _ => {}
    }
    if reverse {
        books.reverse();
    }
    Ok(ListResult {
        books: books.into_iter().map(|b| dto(b, covers)).collect(),
        total: lib.book_count()?,
        sort,
        reverse,
    })
}

/// 並べ方どうしの比較（テストで並びを確かめる補助）。
pub fn is_sorted_by(books: &[BookDto], key: SortKey) -> bool {
    books.windows(2).all(|w| {
        let o = match key {
            SortKey::Kind => w[0].kind.cmp(w[1].kind),
            SortKey::Size => w[0].size.cmp(&w[1].size),
            SortKey::Added => w[1].added.cmp(&w[0].added),
            SortKey::Opened => match (w[0].opened, w[1].opened) {
                (Some(a), Some(b)) => b.cmp(&a),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            },
            SortKey::Title | SortKey::Author => Ordering::Equal,
        };
        o != Ordering::Greater
    })
}