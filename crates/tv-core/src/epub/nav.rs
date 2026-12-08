//! 目次（R-015）: EPUB 3 の nav 文書（toc・page-list・landmarks）と EPUB 2 の NCX（navMap・
//! pageList）、guide を同じ木の型（[`TocEntry`]）にする。

use std::collections::HashMap;

use super::markup::Element;
use super::opf::GuideRef;
use super::path::{Href, resolve_href};

/// 目次の行き先。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// 本の根からのパス。
    pub path: String,
    /// `#` の後ろ。
    pub fragment: Option<String>,
    /// spine の位置（0 始まり。spine に無い文書なら `None`）。
    pub spine_index: Option<usize>,
}

/// 目次の 1 項目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TocEntry {
    /// 表示する名前（ルビの rt・rp を除く）。
    pub label: String,
    /// 書かれたままの href（無い見出しもある）。
    pub href: Option<String>,
    /// 解決した行き先（本の外のリンク・解決できないものは `None`）。
    pub target: Option<Target>,
    /// 種類（landmarks の `epub:type`、guide の `type`）。
    pub kind: Option<String>,
    /// 子の項目。
    pub children: Vec<TocEntry>,
}

impl TocEntry {
    /// 子孫を含めた項目の数。
    pub fn count(entries: &[TocEntry]) -> usize {
        entries.iter().map(|e| 1 + Self::count(&e.children)).sum()
    }
}

/// 目次がどこから来たか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavSource {
    /// EPUB 3 の nav 文書。
    Nav,
    /// EPUB 2 の NCX。
    Ncx,
    /// 目次が無い。
    None,
}

/// 本の目次・ページ番号の一覧・ランドマーク。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Navigation {
    /// 目次。
    pub toc: Vec<TocEntry>,
    /// ページ番号の一覧（紙の本のページ。R-024）。
    pub page_list: Vec<TocEntry>,
    /// ランドマーク（表紙・本文の始まり・目次 等）。
    pub landmarks: Vec<TocEntry>,
    /// 目次の出どころ。
    pub source: NavSource,
}

/// パス → spine の位置。
pub(crate) type SpineMap = HashMap<String, usize>;

fn target(base: &str, href: &str, spine: &SpineMap) -> Option<Target> {
    match resolve_href(base, href) {
        Ok(Href::Internal { path, fragment }) => Some(Target {
            spine_index: spine.get(&path).copied(),
            path,
            fragment,
        }),
        _ => None,
    }
}

fn epub_types(e: &Element) -> Vec<String> {
    let mut v: Vec<String> = e
        .attr_prefixed("type")
        .unwrap_or("")
        .split_ascii_whitespace()
        .map(str::to_string)
        .collect();
    // ARIA の role（`doc-toc`・`doc-pagelist`）も見る
    if let Some(role) = e.attr("role") {
        for r in role.split_ascii_whitespace() {
            match r {
                "doc-toc" => v.push("toc".into()),
                "doc-pagelist" => v.push("page-list".into()),
                _ => {}
            }
        }
    }
    v
}

/// nav 文書を解析する（`nav_path` は nav 文書の本の根からのパス）。
pub(crate) fn parse_nav(
    doc: &Element,
    nav_path: &str,
    spine: &SpineMap,
) -> (Vec<TocEntry>, Vec<TocEntry>, Vec<TocEntry>) {
    let mut navs = Vec::new();
    doc.descendants("nav", &mut navs);
    let (mut toc, mut pages, mut marks) = (Vec::new(), Vec::new(), Vec::new());
    for nav in navs {
        let types = epub_types(nav);
        let Some(ol) = nav.find("ol") else { continue };
        let entries = parse_ol(ol, nav_path, spine);
        if types.iter().any(|t| t == "toc") && toc.is_empty() {
            toc = entries;
        } else if types.iter().any(|t| t == "page-list") && pages.is_empty() {
            pages = entries;
        } else if types.iter().any(|t| t == "landmarks") && marks.is_empty() {
            marks = entries;
        }
    }
    (toc, pages, marks)
}

fn parse_ol(ol: &Element, base: &str, spine: &SpineMap) -> Vec<TocEntry> {
    let mut out = Vec::new();
    for li in ol.children_named("li") {
        let label_el = li
            .elements()
            .find(|e| e.is("a") || e.is("span"))
            .or_else(|| li.find("a"));
        let mut label = label_el.map(Element::text).unwrap_or_default();
        if label.is_empty()
            && let Some(t) = label_el.and_then(|e| e.attr("title"))
        {
            label = t.trim().to_string();
        }
        let href = label_el
            .filter(|e| e.is("a"))
            .and_then(|e| e.attr("href"))
            .map(|h| h.trim().to_string());
        let kind = label_el
            .and_then(|e| e.attr_prefixed("type"))
            .map(|s| s.trim().to_string());
        let children = li
            .child("ol")
            .map(|o| parse_ol(o, base, spine))
            .unwrap_or_default();
        if label.is_empty() && href.is_none() && children.is_empty() {
            continue;
        }
        out.push(TocEntry {
            target: href.as_deref().and_then(|h| target(base, h, spine)),
            label,
            href,
            kind,
            children,
        });
    }
    out
}

/// NCX を解析する（目次とページ番号の一覧）。
pub(crate) fn parse_ncx(
    doc: &Element,
    ncx_path: &str,
    spine: &SpineMap,
) -> (Vec<TocEntry>, Vec<TocEntry>) {
    let Some(ncx) = doc.child("ncx") else {
        return (Vec::new(), Vec::new());
    };
    let toc = ncx
        .child("navMap")
        .map(|m| ncx_points(m, "navPoint", ncx_path, spine))
        .unwrap_or_default();
    let pages = ncx
        .child("pageList")
        .map(|m| ncx_points(m, "pageTarget", ncx_path, spine))
        .unwrap_or_default();
    (toc, pages)
}

fn ncx_points(parent: &Element, name: &str, base: &str, spine: &SpineMap) -> Vec<TocEntry> {
    parent
        .children_named(name)
        .map(|p| {
            let label = p
                .child("navLabel")
                .and_then(|l| l.child("text"))
                .map(Element::text)
                .unwrap_or_default();
            let href = p
                .child("content")
                .and_then(|c| c.attr("src"))
                .map(|s| s.trim().to_string());
            TocEntry {
                target: href.as_deref().and_then(|h| target(base, h, spine)),
                label,
                href,
                kind: p.attr("type").map(str::to_string),
                children: ncx_points(p, name, base, spine),
            }
        })
        .collect()
}

/// EPUB 2 の guide をランドマークにする。
pub(crate) fn guide_landmarks(
    guide: &[GuideRef],
    opf_path: &str,
    spine: &SpineMap,
) -> Vec<TocEntry> {
    guide
        .iter()
        .map(|g| TocEntry {
            label: if g.title.is_empty() {
                g.kind.clone()
            } else {
                g.title.clone()
            },
            href: Some(g.href.clone()),
            target: target(opf_path, &g.href, spine),
            kind: Some(g.kind.clone()),
            children: Vec::new(),
        })
        .collect()
}
