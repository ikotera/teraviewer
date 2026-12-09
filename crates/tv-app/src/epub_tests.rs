//! EPUB の読書の窓（S7）の Rust 側の単体テスト。素材（展開済みの EPUB のフォルダ）はテストの中で作り、
//! データの場所は一時フォルダにする（利用者のライブラリには触れない）。
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

use crate::core::AppCore;
use crate::epub::{self, BookResponse, EpubSettingsPatch};
use crate::state::{EnvOverrides, ReaderPrefs, TextPrefs, UiState};
use tv_core::record::{BookSettings, Locator, PageLayout, ReadingDirection, WritingModeOverride};

struct Tmp(PathBuf);
impl Tmp {
    fn new(name: &str) -> Self {
        let d = std::env::temp_dir().join(format!(
            "tv-app-epub-{name}-{}-{}",
            std::process::id(),
            tv_core::fsutil::random_hex(4)
        ));
        std::fs::create_dir_all(&d).unwrap();
        Self(d)
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write(root: &Path, rel: &str, data: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, data).unwrap();
}

/// 展開済みの EPUB 3（縦書き・右開き・目次・page-list・脚注・固定レイアウトのページ 2 枚）。
fn make_epub(dir: &Path) {
    write(
        dir,
        "META-INF/container.xml",
        r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
    );
    write(
        dir,
        "OEBPS/content.opf",
        r##"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid" xml:lang="ja">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="uid">urn:uuid:s7-test</dc:identifier>
<dc:title>試しの本</dc:title><dc:language>ja</dc:language></metadata>
<manifest>
<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
<item id="css" href="book.css" media-type="text/css"/>
<item id="c1" href="ch1.xhtml" media-type="application/xhtml+xml"/>
<item id="c2" href="ch2.xhtml" media-type="application/xhtml+xml"/>
<item id="f1" href="f1.xhtml" media-type="application/xhtml+xml"/>
<item id="f2" href="f2.xhtml" media-type="application/xhtml+xml"/>
</manifest>
<spine page-progression-direction="rtl"><itemref idref="c1"/><itemref idref="c2"/>
<itemref idref="f1" properties="page-spread-right rendition:layout-pre-paginated"/><itemref idref="f2" properties="page-spread-left rendition:layout-pre-paginated"/></spine>
</package>"##,
    );
    write(
        dir,
        "OEBPS/nav.xhtml",
        r##"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><head><title>t</title></head><body>
<nav epub:type="toc"><ol><li><a href="ch1.xhtml">第一章</a><ol><li><a href="ch1.xhtml#s1">一の一</a></li></ol></li><li><a href="ch2.xhtml">第二章</a></li><li><a href="https://example.com/">外</a></li></ol></nav>
<nav epub:type="page-list"><ol><li><a href="ch1.xhtml#pg1">1</a></li><li><a href="ch2.xhtml#pg2">2</a></li></ol></nav></body></html>"##,
    );
    write(dir, "OEBPS/book.css", "html { writing-mode: vertical-rl; }");
    let ch = |body: &str| {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><head><title>x</title><link rel="stylesheet" href="book.css"/></head><body>{body}</body></html>"#
        )
    };
    write(
        dir,
        "OEBPS/ch1.xhtml",
        &ch(
            r##"<h1 id="s1">第一章</h1><p><span epub:type="pagebreak" id="pg1"/>ある日の<ruby>暮方<rt>くれがた</rt></ruby>の事である。<a epub:type="noteref" href="#n1">注</a></p><aside epub:type="footnote" id="n1"><p>脚注</p></aside>"##,
        ),
    );
    write(
        dir,
        "OEBPS/ch2.xhtml",
        &ch(r#"<p id="pg2">羅生門の下で雨やみを待っていた。羅生門。</p>"#),
    );
    write(dir, "OEBPS/f1.xhtml", &ch("<p>1</p>"));
    write(dir, "OEBPS/f2.xhtml", &ch("<p>2</p>"));
}

/// ライブラリに本を入れて開いた中身（行は EPUB の本）。
fn core_with_epub(t: &Tmp) -> (AppCore, i64) {
    let books = t.0.join("books");
    make_epub(&books.join("試し.epub.d"));
    let core = AppCore::open(&t.0.join("data"), EnvOverrides::default(), None).unwrap();
    core.add_folder(&books).unwrap();
    core.scan.start(std::sync::Arc::new(|_| {}));
    core.scan.wait();
    let list = core
        .list_books(&crate::books::ListQuery::default())
        .unwrap();
    let row = list
        .books
        .iter()
        .find(|b| b.kind == "epub")
        .expect("EPUB の本")
        .row;
    (core, row)
}

#[test]
fn open_epub_reader_boot_has_spine_toc_pagelist_and_direction() {
    let t = Tmp::new("boot");
    let (core, row) = core_with_epub(&t);
    let boot = core.open_reader(row).unwrap();
    assert!(boot.sid.is_none(), "EPUB は画像の窓の本を作らない");
    assert!(boot.error.is_none(), "{:?}", boot.error);
    let e = boot.epub.expect("EPUB の情報");
    assert_eq!(e.spine.len(), 4);
    assert_eq!(e.spine[0].path, "OEBPS/ch1.xhtml");
    assert!(e.spine[0].size > 0 && e.spine[0].html && !e.spine[0].fixed);
    assert!(e.spine[2].fixed && e.spine[3].fixed);
    assert_eq!((e.spine[2].spread, e.spine[3].spread), ("right", "left"));
    // 目次: 入れ子・断片・外部のリンク
    assert_eq!(e.toc.len(), 3);
    assert_eq!(e.toc[0].children[0].frag.as_deref(), Some("s1"));
    assert_eq!(e.toc[1].spine, Some(1));
    assert_eq!(e.toc[2].external.as_deref(), Some("https://example.com/"));
    assert_eq!(e.page_list.len(), 2);
    assert_eq!(e.page_list[1].spine, Some(1));
    // 書字方向・開き（S2 の推定）と既定の表示設定
    assert_eq!(e.book_writing_mode, "vertical");
    assert_eq!(e.book_direction, "rtl");
    assert_eq!(e.settings.writing_mode, "vertical");
    assert_eq!(e.settings.direction, ReadingDirection::Rtl);
    assert!(!e.settings.direction_set);
    assert!(e.override_horizontal.contains("horizontal-tb"));
    // 固定レイアウトの見開き（右開き: 2 と 3 が組。リフローの章は単独）
    assert_eq!(e.fixed_spreads_rtl, vec![vec![0], vec![1], vec![2, 3]]);
    assert!(e.start.is_none());
    assert_eq!(core.epub.session_count(), 1);
}

#[test]
fn tvbook_scheme_returns_only_book_resources() {
    let t = Tmp::new("scheme");
    let (core, row) = core_with_epub(&t);
    let sid = core.open_reader(row).unwrap().epub.unwrap().sid;
    match core.epub.answer_now(&format!("/{sid}/OEBPS/ch1.xhtml")) {
        BookResponse::Ok { mime, body } => {
            assert_eq!(mime, "application/xhtml+xml");
            assert!(String::from_utf8(body).unwrap().contains("暮方"));
        }
        r => panic!("{r:?}"),
    }
    // パーセントエンコード・クエリ・断片
    assert!(matches!(
        core.epub
            .answer_now(&format!("/{sid}/OEBPS/book%2Ecss?x=1")),
        BookResponse::Ok { .. }
    ));
    // 本の外へは出られない・無い資源・知らない窓・形の違う URL
    assert_eq!(
        core.epub
            .answer_now(&format!("/{sid}/OEBPS/../../../etc/passwd"))
            .status(),
        400
    );
    assert_eq!(
        core.epub
            .answer_now(&format!("/{sid}/OEBPS/none.png"))
            .status(),
        404
    );
    assert_eq!(
        core.epub.answer_now("/999999/OEBPS/ch1.xhtml").status(),
        404
    );
    for bad in [
        "",
        "/",
        "/x/OEBPS/ch1.xhtml",
        &format!("/{sid}"),
        &format!("/{sid}/"),
    ] {
        assert_eq!(core.epub.answer_now(bad).status(), 400, "{bad}");
    }
    // 窓を閉じたら返さない
    core.epub.close_session(sid);
    assert_eq!(
        core.epub
            .answer_now(&format!("/{sid}/OEBPS/ch1.xhtml"))
            .status(),
        404
    );
    // 列を通した答え（裏のスレッド）
    let sid2 = core.open_reader(row).unwrap().epub.unwrap().sid;
    let (tx, rx) = std::sync::mpsc::channel();
    core.epub.request(
        &format!("/{sid2}/OEBPS/ch2.xhtml"),
        Box::new(move |r| {
            let _ = tx.send(r.status());
        }),
    );
    assert_eq!(
        rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap(),
        200
    );
}

#[test]
fn epub_position_settings_and_search_round_trip() {
    let t = Tmp::new("pos");
    let (core, row) = core_with_epub(&t);
    let sid = core.open_reader(row).unwrap().epub.unwrap().sid;
    // 読書位置: CFI を確かめ、本全体の進み具合は章の大きさの重みで求める
    let p = core
        .save_epub_position(sid, "epubcfi(/6/4[c2]!/4/2/1:3)", 1, 0.5)
        .unwrap();
    assert!(p > 0.0 && p < 1.0, "{p}");
    assert!(
        core.save_epub_position(sid, "epubcfi(/6/2!/4/2/1:3)", 1, 0.5)
            .is_err(),
        "CFI の章と章の番号が違う"
    );
    assert!(core.save_epub_position(sid, "not a cfi", 0, 0.0).is_err());
    // 開き直すと、その位置から
    core.epub.close_session(sid);
    let boot = core.open_reader(row).unwrap().epub.unwrap();
    let st = boot.start.unwrap();
    assert_eq!(
        (st.cfi.as_str(), st.chapter),
        ("epubcfi(/6/4[c2]!/4/2/1:3)", 1)
    );
    assert_eq!(st.chapter_progress, Some(0.5));
    let sid = boot.sid;
    // 表示設定: 横書きに上書きすると開きも左開き（利用者が決めていなければ）
    let e = core
        .save_epub_settings(
            sid,
            &EpubSettingsPatch {
                writing_mode: Some("horizontal".into()),
                layout: Some("single".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(e.writing_mode, "horizontal");
    assert_eq!(e.writing_override, Some(WritingModeOverride::Horizontal));
    assert_eq!(e.direction, ReadingDirection::Ltr);
    assert_eq!(e.layout, Some(PageLayout::Single));
    let e = core
        .save_epub_settings(
            sid,
            &EpubSettingsPatch {
                direction: Some("rtl".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        (e.direction, e.direction_set),
        (ReadingDirection::Rtl, true)
    );
    assert!(
        core.save_epub_settings(
            sid,
            &EpubSettingsPatch {
                writing_mode: Some("diagonal".into()),
                ..Default::default()
            }
        )
        .is_err()
    );
    // 本の指定に戻す
    let e = core
        .save_epub_settings(
            sid,
            &EpubSettingsPatch {
                writing_mode: Some("auto".into()),
                direction: Some("auto".into()),
                layout: Some("auto".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        (e.writing_mode, e.writing_override, e.direction, e.layout),
        ("vertical", None, ReadingDirection::Rtl, None)
    );
    // 検索（S2 の索引。ルビの rt は入らない。位置の手掛かりの道筋を返す）
    let r = core.search_epub(sid, "羅生門", 10).unwrap();
    assert_eq!(r.hits.len(), 2);
    assert!(r.index_ms.is_some());
    assert_eq!(r.hits[0].spine, 1);
    assert_eq!(r.hits[0].steps, vec![4, 2]);
    assert_eq!(r.hits[1].offset - r.hits[1].block_offset, 16);
    assert!(
        core.search_epub(sid, "くれがた", 10)
            .unwrap()
            .hits
            .is_empty()
    );
    let r = core.search_epub(sid, "暮方", 10).unwrap();
    assert_eq!(
        (r.hits.len(), r.index_ms),
        (1, None),
        "索引は 2 回目から作らない"
    );
    let r = core.search_epub(sid, "の", 1).unwrap();
    assert!(r.truncated && r.hits.len() == 1);
}

#[test]
fn settings_patch_and_external_links_are_validated() {
    let mut s = BookSettings::default();
    epub::apply_patch(
        &mut s,
        &EpubSettingsPatch {
            layout: Some("spread".into()),
            direction: Some("ltr".into()),
            writing_mode: Some("vertical".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(s.layout, Some(PageLayout::Spread));
    assert_eq!(s.direction, Some(ReadingDirection::Ltr));
    assert_eq!(s.writing_mode, Some(WritingModeOverride::Vertical));
    for bad in [
        EpubSettingsPatch {
            layout: Some("x".into()),
            ..Default::default()
        },
        EpubSettingsPatch {
            direction: Some("up".into()),
            ..Default::default()
        },
    ] {
        assert!(epub::apply_patch(&mut s, &bad).is_err());
    }
    for ok in [
        "https://example.com/a?b=c#d",
        "http://x.jp",
        "mailto:a@b.jp",
    ] {
        assert!(epub::is_safe_external(ok), "{ok}");
    }
    for bad in [
        "javascript:alert(1)",
        "file:///etc/passwd",
        "tvbook://localhost/1/x",
        "https://a b",
        "https://a\nb",
        "",
        "data:text/html,x",
    ] {
        assert!(!epub::is_safe_external(bad), "{bad}");
    }
    assert_eq!(
        epub::parse_path("/12/OEBPS/a b.xhtml"),
        Some((12, "OEBPS/a b.xhtml"))
    );
    assert_eq!(epub::parse_path("12/x"), None);
}

#[test]
fn page_env_starts_epub_at_chapter_and_bad_epub_reports_error() {
    let t = Tmp::new("env");
    let (_core, row) = core_with_epub(&t);
    drop(_core);
    let env = EnvOverrides {
        page: Some(1),
        ..Default::default()
    };
    let core = AppCore::open(&t.0.join("data"), env, None).unwrap();
    let e = core.open_reader(row).unwrap().epub.unwrap();
    let st = e.start.unwrap();
    assert_eq!(st.chapter, 1);
    assert!(st.cfi.starts_with("epubcfi(/6/4"));
    // 壊れた EPUB（OPF が無い）は窓の本を作らず、理由を返す
    std::fs::remove_file(t.0.join("books/試し.epub.d/OEBPS/content.opf")).unwrap();
    let boot = core.open_reader(row).unwrap();
    assert!(boot.epub.is_none());
    assert!(boot.error.is_some());
    // 位置の記録は章の番号つき
    let _ = Locator::Epub {
        cfi: String::new(),
        chapter: 0,
        chapter_progress: None,
    };
}

#[test]
fn reader_prefs_are_sanitized_and_persisted() {
    let p = ReaderPrefs {
        font: "comic".into(),
        size: 5000,
        line: 9.0,
        margin: 999.0,
        theme: "neon".into(),
        ..ReaderPrefs::default()
    }
    .sanitized();
    assert_eq!(
        (p.font.as_str(), p.size, p.line, p.margin, p.theme.as_str()),
        ("book", 300, 0.0, 40.0, "auto")
    );
    let ok = ReaderPrefs {
        font: "mincho".into(),
        size: 120,
        line: 1.75,
        margin: 72.0,
        theme: "sepia".into(),
        clock: true,
        ..ReaderPrefs::default()
    };
    assert_eq!(ok.clone().sanitized(), ok);
    // 状態のファイルに書いて読み戻す（壊れた値はその項目だけ既定）
    let st = UiState {
        reader: ok.clone(),
        ..Default::default()
    };
    let json = serde_json::to_string(&st).unwrap();
    assert_eq!(UiState::from_json(&json).reader, ok);
    let broken = json.replace("\"sepia\"", "\"neon\"");
    assert_eq!(UiState::from_json(&broken).reader.theme, "auto");
    assert_eq!(
        UiState::from_json("{\"reader\": 3}").reader,
        ReaderPrefs::default()
    );
    // S8a: S7 の余白の名前（s・m・l）は数として読む。OS のフォントの名前は形を確かめる
    let st = UiState::from_json(r#"{"reader":{"margin":"s","font":"f:Avenir Next","line":1.0}}"#);
    assert_eq!(
        (st.reader.margin, st.reader.font.as_str(), st.reader.line),
        (20.0, "f:Avenir Next", 1.0)
    );
    let st = UiState::from_json(r#"{"reader":{"margin":"l","font":"f:x}body{"}}"#);
    assert_eq!((st.reader.margin, st.reader.font.as_str()), (72.0, "book"));
    // 言語ごとの既定: 壊れた項目だけ捨て、空なら無し
    let st = UiState::from_json(r#"{"reader_ja":{"size":130,"line":9},"reader_en":{"size":1}}"#);
    assert_eq!(
        st.reader_ja.as_ref().map(|t| (t.size, t.line)),
        Some((Some(130), None))
    );
    assert!(st.reader_en.is_none());
    let back = UiState::from_json(&serde_json::to_string(&st).unwrap());
    assert_eq!(back.reader_ja, st.reader_ja);
}

#[test]
fn book_text_prefs_and_language_group() {
    let t = Tmp::new("text");
    let (core, row) = core_with_epub(&t);
    let boot = core.open_reader(row).unwrap();
    let e = boot.epub.unwrap();
    // 素材の OPF は dc:language=ja
    assert_eq!((e.settings.lang, e.lang_source), ("ja", "opf"));
    assert_eq!(e.settings.book_writing_mode, "vertical");
    assert!(e.settings.text.is_none());
    let sid = e.sid;
    let patch = |text: Option<TextPrefs>, reset: bool| EpubSettingsPatch {
        text,
        text_reset: reset,
        ..Default::default()
    };
    let r = core
        .save_epub_settings(
            sid,
            &patch(
                Some(TextPrefs {
                    size: Some(130),
                    ..Default::default()
                }),
                false,
            ),
        )
        .unwrap();
    assert_eq!(r.text.as_ref().and_then(|t| t.size), Some(130));
    // 項目ごとに足していく（前の項目は残る）
    let r = core
        .save_epub_settings(
            sid,
            &patch(
                Some(TextPrefs {
                    font: Some("f:Hiragino Mincho ProN".into()),
                    ..Default::default()
                }),
                false,
            ),
        )
        .unwrap();
    let tx = r.text.clone().unwrap();
    assert_eq!(
        (tx.size, tx.font.as_deref()),
        (Some(130), Some("f:Hiragino Mincho ProN"))
    );
    // 形の違う値は断る（CSS に入るので）
    assert!(
        core.save_epub_settings(
            sid,
            &patch(
                Some(TextPrefs {
                    font: Some("f:a\"}".into()),
                    ..Default::default()
                }),
                false
            )
        )
        .is_err()
    );
    // 開き直しても本ごとに残る（ライブラリの SQLite）
    core.epub.close_session(sid);
    let e2 = core.open_reader(row).unwrap().epub.unwrap();
    assert_eq!(e2.settings.text, Some(tx));
    // 既定に戻す
    let r = core.save_epub_settings(e2.sid, &patch(None, true)).unwrap();
    assert!(r.text.is_none());
    // 消してから空の上書きを当てても、空の記録は残さない
    let mut s = BookSettings::default();
    epub::apply_patch(
        &mut s,
        &patch(
            Some(TextPrefs {
                line: Some(1.4),
                ..Default::default()
            }),
            false,
        ),
    )
    .unwrap();
    epub::apply_patch(&mut s, &patch(Some(TextPrefs::default()), true)).unwrap();
    assert!(s.text.is_none(), "空の上書きは残さない");
}

#[test]
fn epub_highlights_are_validated_saved_updated_and_tombstoned() {
    use tv_core::record::HighlightAnchor;
    let t = Tmp::new("hl");
    let (core, row) = core_with_epub(&t);
    let boot = core.open_reader(row).unwrap();
    let sid = boot.epub.as_ref().unwrap().sid;
    assert!(core.highlights("epub", sid).unwrap().is_empty());
    let a = HighlightAnchor::Epub {
        cfi: "epubcfi(/6/4[c2]!/4/2,/1:0,/1:3)".into(),
    };
    let h = core
        .add_highlight("epub", sid, a.clone(), "green", None, Some("羅生門"))
        .unwrap();
    assert_eq!(
        (h.color.as_str(), h.text.as_deref()),
        ("green", Some("羅生門"))
    );
    assert_eq!(core.highlights("epub", sid).unwrap(), vec![h.clone()]);
    // 色とメモ（空文字はメモを消す）
    let h2 = core
        .update_highlight("epub", sid, &h.id, Some("underline"), Some("メモ"))
        .unwrap();
    assert_eq!(
        (h2.color.as_str(), h2.note.as_deref()),
        ("underline", Some("メモ"))
    );
    assert!(h2.updated_at > h.updated_at);
    let h3 = core
        .update_highlight("epub", sid, &h.id, None, Some(""))
        .unwrap();
    assert!(h3.note.is_none() && h3.color == "underline");
    assert!(
        core.update_highlight("epub", sid, &h.id, Some("red"), None)
            .is_err()
    );
    // 範囲を確かめる: 位置だけの CFI・本の外の章・PDF の形・知らない種類
    for bad in [
        HighlightAnchor::Epub {
            cfi: "epubcfi(/6/4!/4/2/1:3)".into(),
        },
        HighlightAnchor::Epub {
            cfi: "epubcfi(/6/40!/4/2,/1:0,/1:3)".into(),
        },
        HighlightAnchor::Pdf {
            page: 0,
            start: 0,
            end: 2,
            rects: vec![],
        },
    ] {
        assert!(
            core.add_highlight("epub", sid, bad.clone(), "yellow", None, None)
                .is_err(),
            "{bad:?}"
        );
    }
    assert!(
        core.add_highlight("pdf", sid, a.clone(), "yellow", None, None)
            .is_err()
    );
    assert!(
        core.add_highlight("image", sid, a.clone(), "yellow", None, None)
            .is_err()
    );
    // 長い抜き書きは切る
    let long = "あ".repeat(tv_core::record::MAX_TEXT_CHARS + 50);
    let hl = core
        .add_highlight("epub", sid, a.clone(), "pink", None, Some(&long))
        .unwrap();
    assert_eq!(
        hl.text.unwrap().chars().count(),
        tv_core::record::MAX_TEXT_CHARS
    );
    // 削除は記録を残す（削除の印。メモ・抜き書きは消す）
    let d = core.delete_highlight("epub", sid, &h.id).unwrap();
    assert!(d.deleted && d.note.is_none() && d.text.is_none());
    let left = core.highlights("epub", sid).unwrap();
    assert_eq!(left.len(), 1);
    assert_ne!(left[0].id, h.id);
    let id = tv_core::bookid::BookId::parse(&boot.info.id).unwrap();
    let lib = tv_core::library::Library::open(&t.0.join("data")).unwrap();
    let all = lib.highlights(&id, true).unwrap();
    assert!(
        all.iter().any(|x| x.id == h.id && x.deleted),
        "削除の印が残る"
    );
    assert!(
        core.update_highlight("epub", sid, &h.id, Some("blue"), None)
            .is_err(),
        "消したものは変えない"
    );
    // 本のフォルダには何も書かない（§4.1）
    let names: Vec<String> = std::fs::read_dir(t.0.join("books/試し.epub.d"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        !names.iter().any(|n| n.starts_with(".teraviewer")),
        "{names:?}"
    );
}
