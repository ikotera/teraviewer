//! EPUB の解析（S2。R-014・R-015・R-018・R-026）。
//!
//! - 入れ物（OCF）: zip（[`crate::storage::Storage`] の範囲の読み出しで開く）と、展開済みのフォルダ。
//!   `mimetype` → `META-INF/container.xml` → rootfile（OPF）の順にたどる。
//! - OPF（[`opf`]）: metadata・manifest・spine・rendition（固定レイアウト・見開き）。EPUB 2.0・3.0。
//! - 目次（[`nav`]）: EPUB 3 の nav（toc・page-list・landmarks）と EPUB 2 の NCX を同じ型に。
//! - 書字方向（[`direction`]）: CSS の writing-mode と page-progression-direction から推定。
//! - 難読化フォント（[`crypto`]）: IDPF・Adobe 方式を復号。それ以外の暗号化は DRM として断る。
//! - 資源（[`Epub::resource`]）: 本の中のパスから中身と MIME 型を返す。S7 で Tauri のカスタム URL
//!   スキームから呼ぶ。返すときに付ける CSP は [`path::CONTENT_SECURITY_POLICY`]。
//! - 本文の文字（[`text`]）: 検索用。ルビ（rt・rp）を除き、NFKC で正規化して探す。
//!
//! 外から来る本は信用しない（PLAN §5）: XML の外部実体・DTD を展開しない、大きさ・入れ子・節の数・
//! 項目の数に上限、本の外を指すパスは拒否、壊れた所はエラーか置き換え（警告に記録）で続ける。
//! 本のファイルは読み取り専用で、書き込まない（PLAN §4.1）。

pub mod crypto;
pub mod direction;
pub mod lang;
pub(crate) mod markup;
pub mod nav;
pub mod opf;
pub mod path;
pub mod spread;
pub mod text;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::io::Read;
use std::path::Path as FsPath;
use std::sync::{Arc, Mutex, PoisonError};

use crate::error::{Error, Result};
use crate::natord::nfc;
use crate::storage::{EntryKind, LocalStorage, ReadSeek, Storage, read_limited};

pub use crypto::{Encryption, Obfuscation};
pub use direction::{Direction, DirectionSource, WritingMode};
pub use nav::{NavSource, Navigation, Target, TocEntry};
pub use opf::{
    Layout, ManifestItem, Metadata, Package, PageProgression, PageSpread, Rendition, SpineItem,
    Spread,
};
pub use path::{CONTENT_SECURITY_POLICY, Href};
pub use text::{ChapterText, SearchHit, TextAnchor, TextIndex};

use markup::{ParseLimits, decode_text, parse_tree};

/// 安全のための上限。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EpubLimits {
    /// zip の項目・manifest・spine の項目の数。
    pub max_entries: usize,
    /// 資源 1 つの展開後の大きさ（バイト）。
    pub max_resource_bytes: u64,
    /// XML・XHTML 1 つの大きさ（バイト）。
    pub max_xml_bytes: u64,
    /// 要素の入れ子の深さ。
    pub max_depth: usize,
    /// 文書 1 つの節（要素・文字）の数。
    pub max_nodes: usize,
    /// 書字方向を調べるときに読む CSS 1 つの大きさ（バイト）。
    pub max_css_bytes: u64,
    /// 書字方向を調べるために見る本文の文書の数。
    pub direction_samples: usize,
}

impl Default for EpubLimits {
    fn default() -> Self {
        Self {
            max_entries: 100_000,
            max_resource_bytes: 256 * 1024 * 1024,
            max_xml_bytes: 32 * 1024 * 1024,
            max_depth: 256,
            max_nodes: 2_000_000,
            max_css_bytes: 2 * 1024 * 1024,
            direction_samples: 12,
        }
    }
}

impl EpubLimits {
    fn parse(&self) -> ParseLimits {
        ParseLimits {
            max_bytes: usize::try_from(self.max_xml_bytes).unwrap_or(usize::MAX),
            max_depth: self.max_depth,
            max_nodes: self.max_nodes,
        }
    }
}

/// 本の中の資源（中身と MIME 型）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resource {
    /// 本の根からのパス。
    pub path: String,
    /// MIME 型。
    pub mime: String,
    /// 中身（難読化されたフォントは復号済み）。
    pub data: Vec<u8>,
}

/// EPUB の入れ物（zip か展開済みのフォルダ）。
enum Source {
    Zip {
        archive: Mutex<zip::ZipArchive<Box<dyn ReadSeek>>>,
        /// NFC にした名前 → 項目の番号。
        names: HashMap<String, usize>,
        /// 小文字にした名前 → 項目の番号（大文字小文字を取り違えた本のための予備）。
        lower: HashMap<String, usize>,
    },
    Folder {
        storage: Arc<dyn Storage>,
        root: String,
    },
}

impl Source {
    fn zip(reader: Box<dyn ReadSeek>, limits: &EpubLimits) -> Result<Self> {
        let mut archive = zip::ZipArchive::new(reader)?;
        if archive.len() > limits.max_entries {
            return Err(Error::Limit(format!(
                "zip の項目が {} を超えた（{}）",
                limits.max_entries,
                archive.len()
            )));
        }
        let mut names = HashMap::new();
        let mut lower = HashMap::new();
        for i in 0..archive.len() {
            let f = archive.by_index_raw(i)?;
            if f.is_dir() {
                continue;
            }
            let Ok(raw) = f.name() else { continue };
            // 本の外を指す名前（`..`・絶対パス）は無視する
            let Ok(norm) = path::normalize_path(&raw.replace('\\', "/")) else {
                continue;
            };
            if raw.starts_with('/') || norm.is_empty() {
                continue;
            }
            let key = nfc(&norm);
            lower.entry(key.to_lowercase()).or_insert(i);
            names.entry(key).or_insert(i);
        }
        Ok(Source::Zip {
            archive: Mutex::new(archive),
            names,
            lower,
        })
    }

    fn zip_index(
        names: &HashMap<String, usize>,
        lower: &HashMap<String, usize>,
        path: &str,
    ) -> Option<usize> {
        let key = nfc(path);
        names
            .get(&key)
            .or_else(|| lower.get(&key.to_lowercase()))
            .copied()
    }

    fn exists(&self, path: &str) -> bool {
        match self {
            Source::Zip { names, lower, .. } => Self::zip_index(names, lower, path).is_some(),
            Source::Folder { storage, root } => storage
                .metadata(&path::join(root, path))
                .is_ok_and(|m| m.kind == EntryKind::File),
        }
    }

    /// 展開後の大きさ（申告。読まずに分かるもの。無ければ `None`）。
    fn size(&self, path: &str) -> Option<u64> {
        match self {
            Source::Zip {
                archive,
                names,
                lower,
            } => {
                let i = Self::zip_index(names, lower, path)?;
                let mut a = archive.lock().unwrap_or_else(PoisonError::into_inner);
                a.by_index_raw(i).ok().map(|f| f.size())
            }
            Source::Folder { storage, root } => storage
                .metadata(&path::join(root, path))
                .ok()
                .filter(|m| m.kind == EntryKind::File)
                .map(|m| m.size),
        }
    }

    /// 全部読む（`max` を超えたら [`Error::Limit`]）。`prefix` があればその長さまでだけ読む。
    fn read(&self, path: &str, max: u64, prefix: Option<usize>) -> Result<Vec<u8>> {
        match self {
            Source::Zip {
                archive,
                names,
                lower,
            } => {
                let i = Self::zip_index(names, lower, path)
                    .ok_or_else(|| Error::NotFound(format!("本の中に無い: {path}")))?;
                let mut a = archive.lock().unwrap_or_else(PoisonError::into_inner);
                let mut f = a.by_index(i)?;
                if f.encrypted() {
                    return Err(Error::Unsupported(format!(
                        "暗号化された zip の項目: {path}"
                    )));
                }
                if let Some(n) = prefix {
                    let mut buf = Vec::new();
                    (&mut f).take(n as u64).read_to_end(&mut buf)?;
                    return Ok(buf);
                }
                if f.size() > max {
                    return Err(Error::Limit(format!(
                        "{path} の展開後の大きさ {} が上限 {max} を超えた",
                        f.size()
                    )));
                }
                // 申告の大きさが嘘でも、上限を超えて展開しない
                read_limited(&mut f, max, path)
            }
            Source::Folder { storage, root } => {
                let p = path::join(root, path);
                match prefix {
                    Some(n) => storage.read_range(&p, 0, n),
                    None => storage.read_all(&p, max),
                }
            }
        }
    }

    /// `.opf` の名前（container.xml が無いときの予備。浅いものから）。
    fn find_opf(&self) -> Option<String> {
        match self {
            Source::Zip { names, .. } => {
                let mut v: Vec<&String> = names
                    .keys()
                    .filter(|n| n.to_ascii_lowercase().ends_with(".opf"))
                    .collect();
                v.sort_by_key(|n| (n.matches('/').count(), n.to_string()));
                v.first().map(|s| s.to_string())
            }
            Source::Folder { .. } => None,
        }
    }
}

/// 開いた EPUB。`Send + Sync`（資源の読み出しは複数のスレッドから呼べる。zip は 1 本ずつ）。
pub struct Epub {
    source: Source,
    package: Package,
    navigation: Navigation,
    direction: Direction,
    encryption: Encryption,
    spine_map: HashMap<String, usize>,
    warnings: Vec<String>,
    limits: EpubLimits,
}

impl std::fmt::Debug for Epub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Epub")
            .field("package", &self.package.path)
            .field("title", &self.package.metadata.title)
            .finish_non_exhaustive()
    }
}

/// EPUB らしいか（中身で判定する）。フォルダは `META-INF/container.xml` があるか、ファイルは zip で
/// `mimetype` が `application/epub+zip` か `META-INF/container.xml` を持つか。
pub fn is_epub(storage: &dyn Storage, path: &str) -> bool {
    let Ok(meta) = storage.metadata(path) else {
        return false;
    };
    if meta.kind == EntryKind::Dir {
        return storage
            .metadata(&path::join(path, "META-INF/container.xml"))
            .is_ok_and(|m| m.kind == EntryKind::File);
    }
    let Ok(head) = storage.read_range(path, 0, 128) else {
        return false;
    };
    if !head.starts_with(b"PK\x03\x04") {
        return false;
    }
    // 最初の項目（局所ヘッダー）の名前が `mimetype` で、中身が `application/epub+zip` か（OCF の決まり）。
    // 先頭の 128 バイトのどこかにあるかで見ると、EPUB を無圧縮で最初に入れた zip（S8b。書庫の中の EPUB）を
    // EPUB と取り違える
    let u16_at = |i: usize| {
        head.get(i..i + 2)
            .map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])))
    };
    if let (Some(n), Some(x)) = (u16_at(26), u16_at(28))
        && head.get(30..30 + n) == Some(&b"mimetype"[..])
        && head
            .get(30 + n + x..)
            .is_some_and(|d| d.starts_with(b"application/epub+zip"))
    {
        return true;
    }
    let Ok(r) = storage.open(path) else {
        return false;
    };
    zip::ZipArchive::new(r).is_ok_and(|mut a| a.by_name("META-INF/container.xml").is_ok())
}

/// ローカルのパスが EPUB らしいか。
pub fn is_epub_local(p: &FsPath) -> bool {
    LocalStorage::for_path(p).is_ok_and(|(s, rel)| is_epub(&s, &rel))
}

impl Epub {
    /// 保管場所の中の EPUB（zip のファイルか、展開済みのフォルダ）を開く。
    pub fn open(storage: Arc<dyn Storage>, path: &str, limits: EpubLimits) -> Result<Self> {
        let meta = storage.metadata(path)?;
        let source = if meta.kind == EntryKind::Dir {
            Source::Folder {
                storage,
                root: path.to_string(),
            }
        } else {
            let head = storage.read_range(path, 0, 4)?;
            if !(head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06")) {
                return Err(Error::Unsupported(format!("EPUB（zip）ではない: {path}")));
            }
            Source::zip(storage.open(path)?, &limits)?
        };
        Self::load(source, limits)
    }

    /// ローカルのパスから開く（既定の上限）。
    pub fn open_local(p: &FsPath) -> Result<Self> {
        let (storage, rel) = LocalStorage::for_path(p)?;
        Self::open(Arc::new(storage), &rel, EpubLimits::default())
    }

    /// 読み手（zip）から開く。
    pub fn from_reader(reader: Box<dyn ReadSeek>, limits: EpubLimits) -> Result<Self> {
        Self::load(Source::zip(reader, &limits)?, limits)
    }

    fn read_xml(source: &Source, path: &str, limits: &EpubLimits) -> Result<markup::Element> {
        let bytes = source.read(path, limits.max_xml_bytes, None)?;
        let (doc, _) = parse_tree(&decode_text(&bytes), false, limits.parse())?;
        Ok(doc)
    }

    fn load(source: Source, limits: EpubLimits) -> Result<Self> {
        let mut warnings = Vec::new();

        // mimetype（無くても続ける）
        match source.read("mimetype", 1024, None) {
            Ok(m) if decode_text(&m).trim() == "application/epub+zip" => {}
            Ok(_) => warnings.push("mimetype の中身が application/epub+zip でない".into()),
            Err(_) => warnings.push("mimetype が無い".into()),
        }

        // 暗号化（DRM なら開かない）
        let encryption = if source.exists("META-INF/encryption.xml") {
            let doc = Self::read_xml(&source, "META-INF/encryption.xml", &limits)?;
            crypto::parse_encryption(&doc)
        } else {
            Encryption::default()
        };
        if encryption.is_drm() {
            let (alg, p) = &encryption.drm[0];
            return Err(Error::Drm(format!(
                "暗号化された資源が {} 個（例: {p}、方式 {alg}）",
                encryption.drm.len()
            )));
        }

        // container.xml → OPF
        let opf_path = if source.exists("META-INF/container.xml") {
            let doc = Self::read_xml(&source, "META-INF/container.xml", &limits)?;
            let mut rootfiles = Vec::new();
            doc.descendants("rootfile", &mut rootfiles);
            let chosen = rootfiles
                .iter()
                .find(|r| {
                    r.attr("media-type").map(str::trim) == Some("application/oebps-package+xml")
                })
                .or_else(|| rootfiles.first())
                .and_then(|r| r.attr("full-path"));
            match chosen {
                Some(p) => path::normalize_path(&path::percent_decode(p.trim())?)?,
                None => {
                    warnings.push("container.xml に rootfile が無い".into());
                    source
                        .find_opf()
                        .ok_or_else(|| Error::Corrupt("OPF が見つからない".into()))?
                }
            }
        } else {
            warnings.push("META-INF/container.xml が無い".into());
            source.find_opf().ok_or_else(|| {
                Error::Corrupt("container.xml も OPF も無い（EPUB ではない）".into())
            })?
        };
        if !source.exists(&opf_path) {
            return Err(Error::Corrupt(format!("OPF が無い: {opf_path}")));
        }
        let opf_doc = Self::read_xml(&source, &opf_path, &limits)?;
        let mut package =
            opf::parse_package(&opf_doc, &opf_path, limits.max_entries, &mut warnings)?;
        drop(opf_doc);

        // EPUB 2 の固定レイアウト（Apple の display-options）
        if package.rendition.layout == Layout::Reflowable
            && source.exists("META-INF/com.apple.ibooks.display-options.xml")
            && let Ok(doc) = Self::read_xml(
                &source,
                "META-INF/com.apple.ibooks.display-options.xml",
                &limits,
            )
        {
            let mut opts = Vec::new();
            doc.descendants("option", &mut opts);
            if opts
                .iter()
                .any(|o| o.attr("name") == Some("fixed-layout") && o.text() == "true")
            {
                package.rendition.layout = Layout::PrePaginated;
            }
        }

        let mut spine_map = HashMap::new();
        for (i, s) in package.spine.iter().enumerate() {
            if let Some(p) = &s.path {
                spine_map.entry(p.clone()).or_insert(i);
            }
        }

        let navigation =
            Self::load_navigation(&source, &package, &spine_map, &limits, &mut warnings);
        let direction = Self::detect_direction(&source, &package, &limits);

        Ok(Self {
            source,
            package,
            navigation,
            direction,
            encryption,
            spine_map,
            warnings,
            limits,
        })
    }

    fn load_navigation(
        source: &Source,
        package: &Package,
        spine_map: &HashMap<String, usize>,
        limits: &EpubLimits,
        warnings: &mut Vec<String>,
    ) -> Navigation {
        let mut nav = Navigation {
            toc: Vec::new(),
            page_list: Vec::new(),
            landmarks: Vec::new(),
            source: NavSource::None,
        };
        // EPUB 3 の nav
        if let Some(item) = package.manifest.iter().find(|m| m.has_property("nav"))
            && let Some(p) = &item.path
        {
            match source
                .read(p, limits.max_xml_bytes, None)
                .and_then(|b| Ok(parse_tree(&decode_text(&b), true, limits.parse())?.0))
            {
                Ok(doc) => {
                    let (toc, pages, marks) = nav::parse_nav(&doc, p, spine_map);
                    if !toc.is_empty() {
                        nav.source = NavSource::Nav;
                    }
                    nav.toc = toc;
                    nav.page_list = pages;
                    nav.landmarks = marks;
                }
                Err(e) => warnings.push(format!("nav 文書が読めない（{p}）: {e}")),
            }
        }
        // EPUB 2 の NCX（nav の目次が無いとき）
        if nav.toc.is_empty() || nav.page_list.is_empty() {
            let ncx = package
                .ncx_id
                .as_deref()
                .and_then(|id| package.manifest.iter().find(|m| m.id == id))
                .or_else(|| {
                    package
                        .manifest
                        .iter()
                        .find(|m| m.media_type == "application/x-dtbncx+xml")
                });
            if let Some(item) = ncx
                && let Some(p) = &item.path
            {
                match Self::read_xml(source, p, limits) {
                    Ok(doc) => {
                        let (toc, pages) = nav::parse_ncx(&doc, p, spine_map);
                        if nav.toc.is_empty() && !toc.is_empty() {
                            nav.toc = toc;
                            nav.source = NavSource::Ncx;
                        }
                        if nav.page_list.is_empty() {
                            nav.page_list = pages;
                        }
                    }
                    Err(e) => warnings.push(format!("NCX が読めない（{p}）: {e}")),
                }
            }
        }
        if nav.landmarks.is_empty() {
            nav.landmarks = nav::guide_landmarks(&package.guide, &package.path, spine_map);
        }
        if nav.toc.is_empty() {
            warnings.push("目次（nav・NCX）が無い".into());
        }
        nav
    }

    fn detect_direction(source: &Source, package: &Package, limits: &EpubLimits) -> Direction {
        let docs: Vec<&SpineItem> = package
            .spine
            .iter()
            .filter(|s| s.linear && package.manifest[s.manifest_index].is_html())
            .collect();
        let n = limits.direction_samples.max(1);
        // spine の全体から等間隔に選ぶ（最初の数文書は表紙・扉で横書きのことが多い）
        let picks: Vec<&SpineItem> = if docs.len() <= n {
            docs
        } else {
            (0..n).map(|k| docs[k * docs.len() / n]).collect()
        };
        let mut css_cache: HashMap<String, Vec<direction::ModeRule>> = HashMap::new();
        let mut votes = Vec::new();
        for item in picks {
            let Some(doc_path) = &item.path else { continue };
            let Ok(head_bytes) = source.read(doc_path, limits.max_xml_bytes, Some(64 * 1024))
            else {
                continue;
            };
            let head = direction::scan_head(&decode_text(&head_bytes), limits.parse());
            let mut rules = Vec::new();
            for href in &head.stylesheets {
                let Ok(Href::Internal { path: css_path, .. }) = path::resolve_href(doc_path, href)
                else {
                    continue;
                };
                let r = css_cache.entry(css_path.clone()).or_insert_with(|| {
                    source
                        .read(&css_path, limits.max_css_bytes, None)
                        .map(|b| direction::mode_rules(&decode_text(&b)))
                        .unwrap_or_default()
                });
                rules.extend(r.iter().cloned());
            }
            for s in &head.styles {
                rules.extend(direction::mode_rules(s));
            }
            if let Some(m) = direction::doc_mode(&head, &rules) {
                votes.push(m);
            }
        }
        direction::decide(
            &votes,
            package.metadata.primary_writing_mode.as_deref(),
            package.page_progression,
            package.metadata.languages.first().map(String::as_str),
        )
    }

    /// パッケージ文書（OPF）の全体。
    pub fn package(&self) -> &Package {
        &self.package
    }

    /// metadata。
    pub fn metadata(&self) -> &Metadata {
        &self.package.metadata
    }

    /// EPUB の版（`2.0`・`3.0` 等。OPF の `version`）。
    pub fn version(&self) -> &str {
        &self.package.version
    }

    /// spine（読む順）。
    pub fn spine(&self) -> &[SpineItem] {
        &self.package.spine
    }

    /// manifest。
    pub fn manifest(&self) -> &[ManifestItem] {
        &self.package.manifest
    }

    /// 目次・ページ番号の一覧・ランドマーク。
    pub fn navigation(&self) -> &Navigation {
        &self.navigation
    }

    /// 書字方向とページの進む向き（推定）。
    pub fn direction(&self) -> &Direction {
        &self.direction
    }

    /// 本全体の表示の指定。
    pub fn rendition(&self) -> &Rendition {
        &self.package.rendition
    }

    /// 固定レイアウトか（本全体が `pre-paginated`、または spine のすべてが `pre-paginated`）。
    pub fn is_fixed_layout(&self) -> bool {
        self.package.rendition.layout == Layout::PrePaginated
            || (!self.package.spine.is_empty()
                && self
                    .package
                    .spine
                    .iter()
                    .all(|s| s.layout == Some(Layout::PrePaginated)))
    }

    /// encryption.xml の中身（難読化されたフォントの一覧）。
    pub fn encryption(&self) -> &Encryption {
        &self.encryption
    }

    /// 開くときに受け入れた不具合（壊れた所を飛ばした等）。
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// 表紙の画像の manifest の項目。
    pub fn cover(&self) -> Option<&ManifestItem> {
        self.package.cover.map(|i| &self.package.manifest[i])
    }

    /// 表紙の画像を読む（無ければ `None`）。
    pub fn read_cover(&self) -> Result<Option<Resource>> {
        match self.cover().and_then(|c| c.path.clone()) {
            Some(p) => self.resource(&p).map(Some),
            None => Ok(None),
        }
    }

    /// パスの spine の位置。
    pub fn spine_index_of(&self, path: &str) -> Option<usize> {
        self.spine_map.get(path).copied()
    }

    /// 本の根からのパスの資源を読む。難読化されたフォントは復号して返す。
    ///
    /// `path` は `.`・`..` を畳んでから探す（本の外を指せば [`Error::InvalidPath`]）。
    pub fn resource(&self, book_path: &str) -> Result<Resource> {
        let p = path::normalize_path(book_path)?;
        if p.is_empty() {
            return Err(Error::InvalidPath(book_path.to_string()));
        }
        let mut data = self.source.read(&p, self.limits.max_resource_bytes, None)?;
        if let Some(&method) = self.encryption.obfuscated.get(&p) {
            let md = &self.package.metadata;
            if !crypto::deobfuscate(
                &mut data,
                method,
                md.unique_identifier.as_deref(),
                &md.identifiers,
            ) {
                return Err(Error::Corrupt(format!(
                    "難読化されたフォントの鍵（識別子）が無い: {p}"
                )));
            }
        }
        let manifest_type = self.package.item_by_path(&p).map(|m| m.media_type.as_str());
        Ok(Resource {
            mime: path::mime_for(&p, manifest_type),
            path: p,
            data,
        })
    }

    /// 資源の展開後の大きさ（読まずに分かる申告の値。無い・本の外なら `None`）。S7 の進み具合の重みに使う。
    pub fn resource_size(&self, book_path: &str) -> Option<u64> {
        let p = path::normalize_path(book_path).ok()?;
        self.source.size(&p)
    }

    /// spine の各項目の大きさ（バイト。分からなければ 0）。
    pub fn spine_sizes(&self) -> Vec<u64> {
        self.package
            .spine
            .iter()
            .map(|s| {
                s.path
                    .as_deref()
                    .and_then(|p| self.resource_size(p))
                    .unwrap_or(0)
            })
            .collect()
    }

    /// カスタム URL スキームの要求のパス（`/OEBPS/a%20b.xhtml?x` 等）から資源を読む。
    pub fn resource_for_url_path(&self, url_path: &str) -> Result<Resource> {
        self.resource(&path::request_path(url_path)?)
    }

    /// spine の `index` 番目の文書の文字（本文でない項目は空の文字）。
    pub fn chapter_text(&self, index: usize) -> Result<ChapterText> {
        let item = self.package.spine.get(index).ok_or(Error::OutOfRange {
            index,
            len: self.package.spine.len(),
        })?;
        let path = item.path.clone().unwrap_or_default();
        let manifest = &self.package.manifest[item.manifest_index];
        if !manifest.is_html() || item.path.is_none() {
            return Ok(ChapterText {
                spine_index: index,
                path,
                text: String::new(),
                char_len: 0,
                anchors: Vec::new(),
                lenient: false,
            });
        }
        let bytes = self.source.read(&path, self.limits.max_xml_bytes, None)?;
        text::extract(&decode_text(&bytes), index, &path, self.limits.parse())
    }

    /// 本の言語の組（S8a。R-054）: `dc:language` の最初のもの、無ければ本文の初めの方（本文の流れの章から
    /// 最大 4,000 字、最大 8 章）の文字から推定する。
    pub fn language_group(&self) -> (lang::LangGroup, lang::LangSource) {
        lang::decide(
            self.metadata().languages.first().map(String::as_str),
            || {
                let mut out = String::new();
                for (i, it) in self.package.spine.iter().enumerate().take(64) {
                    if !it.linear {
                        continue;
                    }
                    if let Ok(t) = self.chapter_text(i) {
                        out.extend(
                            t.text
                                .chars()
                                .filter(|c| !c.is_whitespace())
                                .take(4000 - out.chars().count().min(4000)),
                        );
                    }
                    if out.chars().count() >= 4000 || i >= 8 {
                        break;
                    }
                }
                out
            },
        )
    }

    /// 本全体の文字の索引を作る（読めない章は空にして `errors` に記録する）。
    pub fn text_index(&self) -> TextIndex {
        let mut chapters = Vec::with_capacity(self.package.spine.len());
        let mut errors = Vec::new();
        for i in 0..self.package.spine.len() {
            match self.chapter_text(i) {
                Ok(c) => chapters.push(c),
                Err(e) => {
                    errors.push((i, e.to_string()));
                    chapters.push(ChapterText {
                        spine_index: i,
                        path: self.package.spine[i].path.clone().unwrap_or_default(),
                        text: String::new(),
                        char_len: 0,
                        anchors: Vec::new(),
                        lenient: false,
                    });
                }
            }
        }
        TextIndex::new(chapters, errors)
    }
}
