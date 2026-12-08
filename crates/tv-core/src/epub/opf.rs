//! OPF（パッケージ文書）の解析: metadata・manifest・spine・rendition・guide（EPUB 2.0・3.0）。

use std::collections::HashMap;

use super::markup::Element;
use super::path::{Href, resolve_href};
use crate::error::{Error, Result};

/// ページの進む向き（spine の `page-progression-direction`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageProgression {
    /// 左から右（左開き。横書きの本）。
    Ltr,
    /// 右から左（右開き。縦書きの日本語の本・漫画）。
    Rtl,
}

/// レイアウト（`rendition:layout`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// リフロー（文字の大きさに合わせてページを割る）。
    Reflowable,
    /// 固定レイアウト（`pre-paginated`）。
    PrePaginated,
}

/// 見開きの指定（`rendition:spread`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spread {
    /// 指定なし・`auto`。
    Auto,
    /// 見開きにしない。
    None,
    /// 横向きのときだけ見開き。
    Landscape,
    /// 縦向きでも見開き（EPUB 3.3 で非推奨。`both` と同じ扱い）。
    Portrait,
    /// どちらの向きでも見開き。
    Both,
}

/// 見開きの中での位置（itemref の `page-spread-left/right`・`rendition:page-spread-center`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageSpread {
    /// 指定なし。
    Auto,
    /// 左のページ。
    Left,
    /// 右のページ。
    Right,
    /// 中央（見開きにしない）。
    Center,
}

/// 本の metadata。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Metadata {
    /// 題名（EPUB 3 の `title-type` が `main` のもの、無ければ最初の `dc:title`）。
    pub title: Option<String>,
    /// すべての `dc:title`。
    pub titles: Vec<String>,
    /// 著者（`dc:creator`）。
    pub creators: Vec<String>,
    /// 言語（`dc:language`）。
    pub languages: Vec<String>,
    /// すべての `dc:identifier`。
    pub identifiers: Vec<String>,
    /// 一意の識別子（package の `unique-identifier` が指す `dc:identifier`）。
    pub unique_identifier: Option<String>,
    /// 出版者。
    pub publisher: Option<String>,
    /// 日付（`dc:date`）。
    pub date: Option<String>,
    /// 更新日時（`dcterms:modified`）。
    pub modified: Option<String>,
    /// `<meta name="primary-writing-mode">`（Kindle 等が使う書字方向の指定）。
    pub primary_writing_mode: Option<String>,
}

/// manifest の項目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestItem {
    /// id。
    pub id: String,
    /// 書かれたままの href。
    pub href: String,
    /// 本の根からのパス（本の外・`http:` 等を指すものは `None`）。
    pub path: Option<String>,
    /// 申告の MIME 型。
    pub media_type: String,
    /// `properties`（`nav`・`cover-image`・`scripted` 等）。
    pub properties: Vec<String>,
    /// `fallback` の id。
    pub fallback: Option<String>,
}

impl ManifestItem {
    /// `properties` に `p` があるか。
    pub fn has_property(&self, p: &str) -> bool {
        self.properties.iter().any(|x| x == p)
    }

    /// 本文として読める文書（XHTML・HTML）か。
    pub fn is_html(&self) -> bool {
        let t = self.media_type.to_ascii_lowercase();
        t == "application/xhtml+xml" || t == "text/html" || t == "application/x-dtbook+xml"
    }
}

/// spine の項目（読む順の 1 つ）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpineItem {
    /// manifest の id。
    pub idref: String,
    /// manifest の項目の番号。
    pub manifest_index: usize,
    /// 本の根からのパス。
    pub path: Option<String>,
    /// MIME 型（manifest の申告）。
    pub media_type: String,
    /// `linear="no"` でなければ真（本文の流れに入る）。
    pub linear: bool,
    /// 見開きの中での位置。
    pub page_spread: PageSpread,
    /// この項目だけのレイアウトの指定（`rendition:layout-*`）。
    pub layout: Option<Layout>,
    /// この項目だけの見開きの指定（`rendition:spread-*`）。
    pub spread: Option<Spread>,
    /// `properties` のすべて。
    pub properties: Vec<String>,
}

/// 本全体の表示の指定（rendition）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendition {
    /// レイアウト。
    pub layout: Layout,
    /// 見開き。
    pub spread: Spread,
    /// 向き（`rendition:orientation`。`auto`・`landscape`・`portrait`）。
    pub orientation: Option<String>,
}

/// EPUB 2 の guide の項目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuideRef {
    /// 種類（`cover`・`toc`・`text` 等）。
    pub kind: String,
    /// 題。
    pub title: String,
    /// 書かれたままの href。
    pub href: String,
}

/// パッケージ文書（OPF）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    /// OPF のパス（本の根から）。
    pub path: String,
    /// `version`（`2.0`・`3.0` 等）。
    pub version: String,
    /// metadata。
    pub metadata: Metadata,
    /// manifest。
    pub manifest: Vec<ManifestItem>,
    /// spine。
    pub spine: Vec<SpineItem>,
    /// `page-progression-direction`（`default`・指定なしは `None`）。
    pub page_progression: Option<PageProgression>,
    /// 本全体の表示の指定。
    pub rendition: Rendition,
    /// spine の `toc`（NCX の manifest の id）。
    pub ncx_id: Option<String>,
    /// guide（EPUB 2）。
    pub guide: Vec<GuideRef>,
    /// 表紙の画像の manifest の番号。
    pub cover: Option<usize>,
}

impl Package {
    /// manifest の id から番号を引く。
    pub fn manifest_index(&self, id: &str) -> Option<usize> {
        self.manifest.iter().position(|m| m.id == id)
    }

    /// パスから manifest の項目を引く。
    pub fn item_by_path(&self, path: &str) -> Option<&ManifestItem> {
        self.manifest
            .iter()
            .find(|m| m.path.as_deref() == Some(path))
    }
}

fn tokens(s: Option<&str>) -> Vec<String> {
    s.unwrap_or("")
        .split_ascii_whitespace()
        .map(str::to_string)
        .collect()
}

fn parse_layout(v: &str) -> Option<Layout> {
    match v.trim() {
        "pre-paginated" => Some(Layout::PrePaginated),
        "reflowable" => Some(Layout::Reflowable),
        _ => None,
    }
}

fn parse_spread(v: &str) -> Option<Spread> {
    match v.trim() {
        "none" => Some(Spread::None),
        "landscape" => Some(Spread::Landscape),
        "portrait" => Some(Spread::Portrait),
        "both" => Some(Spread::Both),
        "auto" => Some(Spread::Auto),
        _ => None,
    }
}

/// OPF の木を解析する。`opf_path` は OPF の本の根からのパス。
pub(crate) fn parse_package(
    doc: &Element,
    opf_path: &str,
    max_items: usize,
    warnings: &mut Vec<String>,
) -> Result<Package> {
    let pkg = doc
        .child("package")
        .ok_or_else(|| Error::Corrupt("OPF に package 要素が無い".into()))?;
    let version = pkg.attr("version").unwrap_or("").trim().to_string();
    let uid_ref = pkg.attr("unique-identifier").map(str::trim);

    // ---- metadata
    let mut md = Metadata::default();
    let mut layout = Layout::Reflowable;
    let mut spread = Spread::Auto;
    let mut orientation = None;
    let mut cover_meta: Option<String> = None;
    if let Some(meta_el) = pkg.child("metadata") {
        let all = |name: &str| {
            let mut v = Vec::new();
            meta_el.descendants(name, &mut v);
            v
        };
        // EPUB 3 の refines（`#id` → property → 値）
        let mut refines: HashMap<String, Vec<(String, String)>> = HashMap::new();
        for m in all("meta") {
            if let (Some(r), Some(p)) = (m.attr("refines"), m.attr("property")) {
                refines
                    .entry(r.trim().trim_start_matches('#').to_string())
                    .or_default()
                    .push((p.trim().to_string(), m.text()));
            }
        }
        let mut main_title = None;
        for t in all("title") {
            let text = t.text();
            if text.is_empty() {
                continue;
            }
            if let Some(id) = t.attr("id")
                && refines
                    .get(id)
                    .is_some_and(|v| v.iter().any(|(p, val)| p == "title-type" && val == "main"))
                && main_title.is_none()
            {
                main_title = Some(text.clone());
            }
            md.titles.push(text);
        }
        md.title = main_title.or_else(|| md.titles.first().cloned());
        md.creators = all("creator")
            .iter()
            .map(|e| e.text())
            .filter(|s| !s.is_empty())
            .collect();
        md.languages = all("language")
            .iter()
            .map(|e| e.text())
            .filter(|s| !s.is_empty())
            .collect();
        for idel in all("identifier") {
            let text = idel.text();
            if text.is_empty() {
                continue;
            }
            if uid_ref.is_some() && idel.attr("id").map(str::trim) == uid_ref {
                md.unique_identifier = Some(text.clone());
            }
            md.identifiers.push(text);
        }
        if md.unique_identifier.is_none() {
            if uid_ref.is_some() {
                warnings.push("unique-identifier が指す dc:identifier が無い".into());
            }
            md.unique_identifier = md.identifiers.first().cloned();
        }
        md.publisher = all("publisher").first().map(|e| e.text());
        md.date = all("date").first().map(|e| e.text());
        for m in all("meta") {
            if m.attr("refines").is_some() {
                continue;
            }
            // EPUB 2: <meta name="..." content="..."/>
            if let (Some(name), Some(content)) = (m.attr("name"), m.attr("content")) {
                let content = content.trim();
                match name.trim() {
                    "cover" => cover_meta = Some(content.to_string()),
                    "primary-writing-mode" => md.primary_writing_mode = Some(content.to_string()),
                    "fixed-layout" if content.eq_ignore_ascii_case("true") => {
                        layout = Layout::PrePaginated;
                    }
                    _ => {}
                }
            }
            // EPUB 3: <meta property="...">値</meta>
            if let Some(prop) = m.attr("property") {
                let val = m.text();
                match prop.trim() {
                    "rendition:layout" => {
                        if let Some(l) = parse_layout(&val) {
                            layout = l;
                        }
                    }
                    "rendition:spread" => {
                        if let Some(s) = parse_spread(&val) {
                            spread = s;
                        }
                    }
                    "rendition:orientation" => orientation = Some(val),
                    "dcterms:modified" => md.modified = Some(val),
                    _ => {}
                }
            }
        }
    } else {
        warnings.push("OPF に metadata が無い".into());
    }

    // ---- manifest
    let opf_dir_file = opf_path;
    let mut manifest: Vec<ManifestItem> = Vec::new();
    let mut seen_ids: HashMap<String, usize> = HashMap::new();
    if let Some(man) = pkg.child("manifest") {
        for it in man.children_named("item") {
            if manifest.len() >= max_items {
                return Err(Error::Limit(format!(
                    "manifest の項目が {max_items} を超えた"
                )));
            }
            let (Some(id), Some(href)) = (it.attr("id"), it.attr("href")) else {
                warnings.push("id か href の無い manifest の項目を飛ばした".into());
                continue;
            };
            let id = id.trim().to_string();
            if seen_ids.contains_key(&id) {
                warnings.push(format!("manifest の id が重複: {id}"));
                continue;
            }
            let path = match resolve_href(opf_dir_file, href) {
                Ok(Href::Internal { path, .. }) => Some(path),
                Ok(Href::External(_)) => None,
                Err(_) => {
                    warnings.push(format!("本の外を指す manifest の項目を飛ばした: {href}"));
                    None
                }
            };
            seen_ids.insert(id.clone(), manifest.len());
            manifest.push(ManifestItem {
                id,
                href: href.to_string(),
                path,
                media_type: it.attr("media-type").unwrap_or("").trim().to_string(),
                properties: tokens(it.attr("properties")),
                fallback: it.attr("fallback").map(|s| s.trim().to_string()),
            });
        }
    } else {
        warnings.push("OPF に manifest が無い".into());
    }

    // ---- spine
    let mut spine = Vec::new();
    let mut page_progression = None;
    let mut ncx_id = None;
    if let Some(sp) = pkg.child("spine") {
        page_progression = match sp.attr("page-progression-direction").map(str::trim) {
            Some("rtl") => Some(PageProgression::Rtl),
            Some("ltr") => Some(PageProgression::Ltr),
            _ => None,
        };
        ncx_id = sp.attr("toc").map(|s| s.trim().to_string());
        for ir in sp.children_named("itemref") {
            if spine.len() >= max_items {
                return Err(Error::Limit(format!("spine の項目が {max_items} を超えた")));
            }
            let Some(idref) = ir.attr("idref").map(str::trim) else {
                continue;
            };
            let Some(&mi) = seen_ids.get(idref) else {
                warnings.push(format!("spine の idref が manifest に無い: {idref}"));
                continue;
            };
            let props = tokens(ir.attr("properties"));
            let mut page_spread = PageSpread::Auto;
            let mut item_layout = None;
            let mut item_spread = None;
            for p in &props {
                match p.as_str() {
                    "page-spread-left" | "rendition:page-spread-left" => {
                        page_spread = PageSpread::Left;
                    }
                    "page-spread-right" | "rendition:page-spread-right" => {
                        page_spread = PageSpread::Right;
                    }
                    "rendition:page-spread-center" | "page-spread-center" => {
                        page_spread = PageSpread::Center;
                    }
                    p => {
                        if let Some(l) = p.strip_prefix("rendition:layout-") {
                            item_layout = parse_layout(l);
                        } else if let Some(s) = p.strip_prefix("rendition:spread-") {
                            item_spread = parse_spread(s);
                        }
                    }
                }
            }
            let m = &manifest[mi];
            spine.push(SpineItem {
                idref: idref.to_string(),
                manifest_index: mi,
                path: m.path.clone(),
                media_type: m.media_type.clone(),
                linear: ir.attr("linear").map(str::trim) != Some("no"),
                page_spread,
                layout: item_layout,
                spread: item_spread,
                properties: props,
            });
        }
    } else {
        warnings.push("OPF に spine が無い".into());
    }

    // ---- guide（EPUB 2）
    let guide = pkg
        .child("guide")
        .map(|g| {
            g.children_named("reference")
                .filter_map(|r| {
                    Some(GuideRef {
                        kind: r.attr("type")?.trim().to_string(),
                        title: r.attr("title").unwrap_or("").trim().to_string(),
                        href: r.attr("href")?.trim().to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    // ---- 表紙
    let is_image = |m: &ManifestItem| m.media_type.to_ascii_lowercase().starts_with("image/");
    let mut cover = manifest
        .iter()
        .position(|m| m.has_property("cover-image") && is_image(m));
    if cover.is_none()
        && let Some(c) = &cover_meta
    {
        cover = seen_ids
            .get(c.as_str())
            .copied()
            .filter(|&i| is_image(&manifest[i]))
            .or_else(|| {
                // id ではなく href を書いた本がある
                let p = match resolve_href(opf_dir_file, c) {
                    Ok(Href::Internal { path, .. }) => Some(path),
                    _ => None,
                }?;
                manifest
                    .iter()
                    .position(|m| m.path.as_deref() == Some(p.as_str()) && is_image(m))
            });
    }
    if cover.is_none() {
        // 名前に cover を含む画像（推測。最後の手段）
        cover = manifest.iter().position(|m| {
            is_image(m)
                && (m.id.to_ascii_lowercase().contains("cover")
                    || m.href.to_ascii_lowercase().contains("cover"))
        });
    }

    Ok(Package {
        path: opf_path.to_string(),
        version,
        metadata: md,
        manifest,
        spine,
        page_progression,
        rendition: Rendition {
            layout,
            spread,
            orientation,
        },
        ncx_id,
        guide,
        cover,
    })
}
