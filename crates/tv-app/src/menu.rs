//! macOS のメニューバー（teraviewer・ファイル・編集・表示・ウインドウ・ヘルプ）。
//!
//! 並びとキー割り当てはブック・Finder に合わせた（PLAN §3）。文言は辞書（[`crate::strings`]）から取る。
//! アプリ独自の項目の ID は [`ids`]。押されたときの処理は `lib.rs` の `on_menu`。

use tauri::menu::{
    AboutMetadataBuilder, CheckMenuItem, CheckMenuItemBuilder, Menu, MenuBuilder, MenuItem,
    MenuItemBuilder, PredefinedMenuItem, SubmenuBuilder,
};
use tauri::{AppHandle, Runtime};

use crate::state::{SortKey, ThemeMode, UiState, ViewMode};
use crate::strings::Strings;

/// メニューの項目の ID。
pub mod ids {
    /// 設定（⌘,）。
    pub const SETTINGS: &str = "settings";
    /// 終了（⌘Q。状態を書いてから終わる）。
    pub const QUIT: &str = "quit";
    /// フォルダを追加（⌘O）。
    pub const ADD_FOLDER: &str = "add-folder";
    /// サーバーへ接続（⌘K。S10。Finder と同じキー）。
    pub const CONNECT_SERVER: &str = "connect-server";
    /// 選んでいる本を開く（⌘↓。Enter・ダブルクリックと同じ）。
    pub const OPEN: &str = "open";
    /// ライブラリを更新（⌘R）。
    pub const RESCAN: &str = "rescan";
    /// 更新を中止（⌘.）。
    pub const CANCEL_SCAN: &str = "cancel-scan";
    /// 選んでいるフォルダを外す（確認の窓を出す。S10a）。
    pub const REMOVE_FOLDER: &str = "remove-folder";
    /// 右クリックのメニュー（S10a）: そのフォルダを読み直す（`ctx-refresh:<番号>`。`all` なら全部）。
    pub const CTX_REFRESH_PREFIX: &str = "ctx-refresh:";
    /// 右クリックのメニュー（S10a）: そのフォルダを外す（`ctx-remove:<番号>`。確認の窓を出す）。
    pub const CTX_REMOVE_PREFIX: &str = "ctx-remove:";
    /// 検索（⌘F）。
    pub const FIND: &str = "find";
    /// グリッド（⌘1）。
    pub const VIEW_GRID: &str = "view-grid";
    /// リスト（⌘2）。
    pub const VIEW_LIST: &str = "view-list";
    /// 逆順。
    pub const SORT_REVERSE: &str = "sort-reverse";
    /// サイドバー（⌃⌘S）。
    pub const SIDEBAR: &str = "toggle-sidebar";
    /// ライブラリの窓（⌘0）。
    pub const LIBRARY: &str = "library";
    /// 並べ方（`sort-<キー>`）の接頭辞。
    pub const SORT_PREFIX: &str = "sort-";
    /// 外観（`theme-<名前>`）の接頭辞。
    pub const THEME_PREFIX: &str = "theme-";
    /// 読書の窓の項目の接頭辞（押されたら前面の読書の窓の画面に送る）。
    pub const READER_PREFIX: &str = "r-";
    /// 並べ方（`r-layout-<single|spread|continuous|auto>`）。
    pub const R_LAYOUT_PREFIX: &str = "r-layout-";
    /// 右開き。
    pub const R_RTL: &str = "r-dir-rtl";
    /// 左開き。
    pub const R_LTR: &str = "r-dir-ltr";
    /// 表紙を単独で。
    pub const R_COVER: &str = "r-cover";
    /// 余白を自動で削除。
    pub const R_CROP: &str = "r-crop";
    /// 実際のサイズ（⌘0）。
    pub const R_ZOOM_ACTUAL: &str = "r-zoom-actual";
    /// 全体を表示（⌘9）。
    pub const R_ZOOM_FIT: &str = "r-zoom-fit";
    /// 幅に合わせる。
    pub const R_ZOOM_WIDTH: &str = "r-zoom-width";
    /// 拡大（⌘+）。
    pub const R_ZOOM_IN: &str = "r-zoom-in";
    /// 縮小（⌘-）。
    pub const R_ZOOM_OUT: &str = "r-zoom-out";
    /// サムネイル（⌥⌘2）。
    pub const R_THUMBS: &str = "r-thumbs";
    /// 次のページ。
    pub const R_NEXT: &str = "r-next";
    /// 前のページ。
    pub const R_PREV: &str = "r-prev";
    /// 最初のページ。
    pub const R_FIRST: &str = "r-first";
    /// 最後のページ。
    pub const R_LAST: &str = "r-last";
    /// PDF: 本の中を検索（⌘F。S8）。
    pub const R_FIND: &str = "r-find";
    /// PDF: 次を検索（⌘G）。
    pub const R_FIND_NEXT: &str = "r-find-next";
    /// PDF: 前を検索（⇧⌘G）。
    pub const R_FIND_PREV: &str = "r-find-prev";
    /// PDF: 目次（⌥⌘3。サイドバーをサムネールと切り替える）。
    pub const R_TOC: &str = "r-toc";
    /// PDF: 注釈を表示。
    pub const R_ANNOTS: &str = "r-annots";
    /// PDF: ページへ移動（⌥⌘G）。
    pub const R_GOTO: &str = "r-goto";
    /// PDF: 戻る（リンクで移る前の位置。⌘[）。
    pub const R_BACK: &str = "r-back";
    /// EPUB: 縦書き・横書き・本の指定（`r-e-wm-<vertical|horizontal|auto>`。S7）。
    pub const E_WM_PREFIX: &str = "r-e-wm-";
    /// EPUB: 本文の配色（`r-e-theme-<auto|light|sepia|dark>`）。
    pub const E_THEME_PREFIX: &str = "r-e-theme-";
    /// EPUB: 文字を大きく（⌘+）。
    pub const E_BIGGER: &str = "r-e-bigger";
    /// EPUB: 文字を小さく（⌘-）。
    pub const E_SMALLER: &str = "r-e-smaller";
    /// EPUB: 文字の大きさを戻す（⌘0）。
    pub const E_RESET: &str = "r-e-reset";
    /// EPUB: 目次（⌥⌘3）。
    pub const E_TOC: &str = "r-e-toc";
    /// EPUB: 表示の設定（⌥⌘T）。
    pub const E_PREFS: &str = "r-e-prefs";
    /// EPUB: 時計。
    pub const E_CLOCK: &str = "r-e-clock";
    /// EPUB: 本の CSS を使う。
    pub const E_BOOK_CSS: &str = "r-e-bookcss";
    /// EPUB: 本の中を検索（⌘F）。
    pub const E_FIND: &str = "r-e-find";
    /// EPUB: 次の章。
    pub const E_NEXT_CHAPTER: &str = "r-e-next-chapter";
    /// EPUB: 前の章。
    pub const E_PREV_CHAPTER: &str = "r-e-prev-chapter";
    /// EPUB: 戻る（リンクで移動する前の位置。⌘[）。
    pub const E_BACK: &str = "r-e-back";
    /// 選んだ文字をハイライト（S9。EPUB・PDF。最後に使った色）。
    pub const R_HIGHLIGHT: &str = "r-hl";
    /// メモを足す（S9。選んだ文字か、押したハイライト）。
    pub const R_NOTE: &str = "r-hl-note";
    /// ハイライトとメモの一覧（S9。サイドバー）。
    pub const R_HL_LIST: &str = "r-hl-list";
    /// カラーを調整（S9。画像の本と PDF。プレビューの「ツール ▸ カラーを調整…」）。
    pub const R_ADJUST: &str = "r-adjust";
}

/// 読書の窓のメニューのチェックに使う状態。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReaderMenuState {
    /// 並べ方（`None` は自動）。
    pub layout: Option<tv_core::record::PageLayout>,
    /// 右開きか。
    pub rtl: bool,
    /// 表紙を単独で。
    pub cover_single: bool,
    /// 余白を自動で削除。
    pub crop: bool,
    /// サムネイルを出しているか。
    pub thumbs: bool,
    /// 画像の本か PDF か（仮の画面では項目を使えなくする）。
    pub enabled: bool,
    /// PDF か（S8。検索・目次・注釈・ページへ移動・戻るを使えるようにする）。
    pub pdf: bool,
    /// 目次を出しているか（PDF）。
    pub toc: bool,
    /// 注釈を描いているか（PDF）。
    pub annots: bool,
}

/// チェックの付く項目（状態が変わったら付け直す）。
pub struct MenuChecks<R: Runtime> {
    /// ファイル ▸ 再読み込み（文言を選んでいる項目に合わせる。S10a）。
    rescan: MenuItem<R>,
    /// ファイル ▸ フォルダを外す（フォルダを選んでいるときだけ使える。S10a）。
    remove_folder: MenuItem<R>,
    /// 再読み込みの文言（全部・フォルダ）。
    rescan_texts: (String, String),
    grid: CheckMenuItem<R>,
    list: CheckMenuItem<R>,
    sorts: Vec<(SortKey, CheckMenuItem<R>)>,
    reverse: CheckMenuItem<R>,
    themes: Vec<(ThemeMode, CheckMenuItem<R>)>,
}

impl<R: Runtime> MenuChecks<R> {
    /// 状態に合わせてチェックを付け直す。
    pub fn sync(&self, st: &UiState) {
        let folder = st.section.starts_with("folder:");
        let _ = self.rescan.set_text(if folder {
            &self.rescan_texts.1
        } else {
            &self.rescan_texts.0
        });
        let _ = self.remove_folder.set_enabled(folder);
        let _ = self.grid.set_checked(st.view == ViewMode::Grid);
        let _ = self.list.set_checked(st.view == ViewMode::List);
        for (k, item) in &self.sorts {
            let _ = item.set_checked(*k == st.sort);
        }
        let _ = self.reverse.set_checked(st.reverse);
        for (t, item) in &self.themes {
            let _ = item.set_checked(*t == st.theme);
        }
    }
}

/// メニューを作る。
pub fn build<R: Runtime>(
    app: &AppHandle<R>,
    s: &Strings,
    st: &UiState,
) -> tauri::Result<(MenuSet<R>, MenuChecks<R>)> {
    let version = env!("CARGO_PKG_VERSION");
    let about = PredefinedMenuItem::about(
        app,
        Some(&s.t("menu.app.about")),
        Some(
            AboutMetadataBuilder::new()
                .name(Some(s.t("app.name")))
                .version(Some(version))
                .short_version(Some(version))
                .build(),
        ),
    )?;
    let app_menu = SubmenuBuilder::new(app, s.t("app.name"))
        .item(&about)
        .separator()
        .item(
            &MenuItemBuilder::with_id(ids::SETTINGS, s.t("menu.app.settings"))
                .accelerator("CmdOrCtrl+,")
                .build(app)?,
        )
        .separator()
        .item(&PredefinedMenuItem::services(
            app,
            Some(&s.t("menu.app.services")),
        )?)
        .separator()
        .item(&PredefinedMenuItem::hide(app, Some(&s.t("menu.app.hide")))?)
        .item(&PredefinedMenuItem::hide_others(
            app,
            Some(&s.t("menu.app.hideOthers")),
        )?)
        .item(&PredefinedMenuItem::show_all(
            app,
            Some(&s.t("menu.app.showAll")),
        )?)
        .separator()
        .item(
            &MenuItemBuilder::with_id(ids::QUIT, s.t("menu.app.quit"))
                .accelerator("CmdOrCtrl+Q")
                .build(app)?,
        )
        .build()?;

    // ⌘R は選んでいるフォルダだけ（「All」等なら全部）。文言は選んでいる項目に合わせる（S10a。R-064）
    let folder_selected = st.section.starts_with("folder:");
    let rescan = MenuItemBuilder::with_id(
        ids::RESCAN,
        s.t(if folder_selected {
            "menu.file.rescanFolder"
        } else {
            "menu.file.rescan"
        }),
    )
    .accelerator("CmdOrCtrl+R")
    .build(app)?;
    let remove_folder = MenuItemBuilder::with_id(ids::REMOVE_FOLDER, s.t("menu.file.removeFolder"))
        .enabled(folder_selected)
        .build(app)?;
    let file = SubmenuBuilder::new(app, s.t("menu.file"))
        .item(
            &MenuItemBuilder::with_id(ids::ADD_FOLDER, s.t("menu.file.addFolder"))
                .accelerator("CmdOrCtrl+O")
                .build(app)?,
        )
        .item(
            &MenuItemBuilder::with_id(ids::CONNECT_SERVER, s.t("menu.file.connectServer"))
                .accelerator("CmdOrCtrl+K")
                .build(app)?,
        )
        .item(
            &MenuItemBuilder::with_id(ids::OPEN, s.t("menu.file.open"))
                .accelerator("CmdOrCtrl+Down")
                .build(app)?,
        )
        .separator()
        .item(&rescan)
        .item(
            &MenuItemBuilder::with_id(ids::CANCEL_SCAN, s.t("menu.file.cancelScan"))
                .accelerator("CmdOrCtrl+.")
                .build(app)?,
        )
        .item(&remove_folder)
        .separator()
        .item(&PredefinedMenuItem::close_window(
            app,
            Some(&s.t("menu.file.close")),
        )?)
        .build()?;

    let edit = SubmenuBuilder::new(app, s.t("menu.edit"))
        .item(&PredefinedMenuItem::undo(
            app,
            Some(&s.t("menu.edit.undo")),
        )?)
        .item(&PredefinedMenuItem::redo(
            app,
            Some(&s.t("menu.edit.redo")),
        )?)
        .separator()
        .item(&PredefinedMenuItem::cut(app, Some(&s.t("menu.edit.cut")))?)
        .item(&PredefinedMenuItem::copy(
            app,
            Some(&s.t("menu.edit.copy")),
        )?)
        .item(&PredefinedMenuItem::paste(
            app,
            Some(&s.t("menu.edit.paste")),
        )?)
        .item(&PredefinedMenuItem::select_all(
            app,
            Some(&s.t("menu.edit.selectAll")),
        )?)
        .separator()
        .item(
            &MenuItemBuilder::with_id(ids::FIND, s.t("menu.edit.find"))
                .accelerator("CmdOrCtrl+F")
                .build(app)?,
        )
        .build()?;

    let grid = CheckMenuItemBuilder::with_id(ids::VIEW_GRID, s.t("menu.view.grid"))
        .accelerator("CmdOrCtrl+1")
        .checked(st.view == ViewMode::Grid)
        .build(app)?;
    let list = CheckMenuItemBuilder::with_id(ids::VIEW_LIST, s.t("menu.view.list"))
        .accelerator("CmdOrCtrl+2")
        .checked(st.view == ViewMode::List)
        .build(app)?;
    let mut sorts = Vec::new();
    let mut sort_menu = SubmenuBuilder::new(app, s.t("menu.view.sort"));
    for k in SortKey::ALL {
        let item = CheckMenuItemBuilder::with_id(
            format!("{}{}", ids::SORT_PREFIX, k.as_str()),
            s.t(&format!("sort.{}", k.as_str())),
        )
        .checked(st.sort == k)
        .build(app)?;
        sort_menu = sort_menu.item(&item);
        sorts.push((k, item));
    }
    let reverse = CheckMenuItemBuilder::with_id(ids::SORT_REVERSE, s.t("menu.view.reverse"))
        .checked(st.reverse)
        .build(app)?;
    let sort_menu = sort_menu.separator().item(&reverse).build()?;
    let mut themes = Vec::new();
    let mut theme_menu = SubmenuBuilder::new(app, s.t("menu.view.appearance"));
    for t in [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark] {
        let item = CheckMenuItemBuilder::with_id(
            format!("{}{}", ids::THEME_PREFIX, t.as_str()),
            s.t(&format!("theme.{}", t.as_str())),
        )
        .checked(st.theme == t)
        .build(app)?;
        theme_menu = theme_menu.item(&item);
        themes.push((t, item));
    }
    let theme_menu = theme_menu.build()?;
    let view = SubmenuBuilder::new(app, s.t("menu.view"))
        .item(&grid)
        .item(&list)
        .separator()
        .item(&sort_menu)
        .item(&theme_menu)
        .separator()
        .item(
            &MenuItemBuilder::with_id(ids::SIDEBAR, s.t("menu.view.sidebar"))
                .accelerator("Ctrl+CmdOrCtrl+S")
                .build(app)?,
        )
        .item(&PredefinedMenuItem::fullscreen(
            app,
            Some(&s.t("menu.view.fullscreen")),
        )?)
        .build()?;

    let window = SubmenuBuilder::new(app, s.t("menu.window"))
        .item(&PredefinedMenuItem::minimize(
            app,
            Some(&s.t("menu.window.minimize")),
        )?)
        .item(&PredefinedMenuItem::maximize(
            app,
            Some(&s.t("menu.window.zoom")),
        )?)
        .separator()
        .item(
            &MenuItemBuilder::with_id(ids::LIBRARY, s.t("menu.window.library"))
                .accelerator("CmdOrCtrl+0")
                .build(app)?,
        )
        .separator()
        .item(&PredefinedMenuItem::bring_all_to_front(
            app,
            Some(&s.t("menu.window.front")),
        )?)
        .build()?;
    let help = SubmenuBuilder::new(app, s.t("menu.help"))
        .item(&PredefinedMenuItem::about(
            app,
            Some(&s.t("menu.help.about")),
            Some(
                AboutMetadataBuilder::new()
                    .name(Some(s.t("app.name")))
                    .version(Some(version))
                    .build(),
            ),
        )?)
        .build()?;
    // ウインドウのメニューに開いている窓を並べ、ヘルプのメニューに検索欄を出す（OS の機能）は
    // MenuSet::activate で行う（読書の窓のメニューと切り替えるたびに知らせ直す）
    let menu = MenuBuilder::new(app)
        .items(&[&app_menu, &file, &edit, &view, &window, &help])
        .build()?;
    Ok((
        MenuSet { menu, window, help },
        MenuChecks {
            rescan,
            remove_folder,
            rescan_texts: (s.t("menu.file.rescan"), s.t("menu.file.rescanFolder")),
            grid,
            list,
            sorts,
            reverse,
            themes,
        },
    ))
}

/// サイドバーの項目の右クリックのメニュー（S10a。R-061・R-063）。フォルダなら「Refresh Folder」と
/// 「Remove from Library…」、「All」「Recently Opened」なら「Refresh Library」。押されたら `on_menu` が受ける。
pub fn folder_context<R: Runtime>(
    app: &AppHandle<R>,
    s: &Strings,
    folder: Option<i64>,
) -> tauri::Result<Menu<R>> {
    match folder {
        Some(id) => MenuBuilder::new(app)
            .item(
                &MenuItemBuilder::with_id(
                    format!("{}{id}", ids::CTX_REFRESH_PREFIX),
                    s.t("ctx.refreshFolder"),
                )
                .build(app)?,
            )
            .separator()
            .item(
                &MenuItemBuilder::with_id(
                    format!("{}{id}", ids::CTX_REMOVE_PREFIX),
                    s.t("ctx.removeFolder"),
                )
                .build(app)?,
            )
            .build(),
        None => MenuBuilder::new(app)
            .item(
                &MenuItemBuilder::with_id(
                    format!("{}all", ids::CTX_REFRESH_PREFIX),
                    s.t("ctx.refreshLibrary"),
                )
                .build(app)?,
            )
            .build(),
    }
}

/// 読書の窓のメニューのチェックの付く項目。
pub struct ReaderChecks<R: Runtime> {
    layouts: Vec<(Option<tv_core::record::PageLayout>, CheckMenuItem<R>)>,
    rtl: CheckMenuItem<R>,
    ltr: CheckMenuItem<R>,
    cover: CheckMenuItem<R>,
    crop: CheckMenuItem<R>,
    thumbs: CheckMenuItem<R>,
    themes: Vec<(ThemeMode, CheckMenuItem<R>)>,
    others: Vec<tauri::menu::MenuItem<R>>,
    toc: CheckMenuItem<R>,
    annots: CheckMenuItem<R>,
    pdf_items: Vec<tauri::menu::MenuItem<R>>,
}

impl<R: Runtime> ReaderChecks<R> {
    /// 状態に合わせてチェックを付け直す。
    pub fn sync(&self, st: &ReaderMenuState, theme: ThemeMode) {
        for (l, item) in &self.layouts {
            let _ = item.set_checked(*l == st.layout);
            let _ = item.set_enabled(st.enabled);
        }
        let _ = self.rtl.set_checked(st.rtl);
        let _ = self.ltr.set_checked(!st.rtl);
        let _ = self.cover.set_checked(st.cover_single);
        let _ = self.crop.set_checked(st.crop);
        let _ = self.thumbs.set_checked(st.thumbs);
        for i in [&self.rtl, &self.ltr, &self.cover, &self.crop, &self.thumbs] {
            let _ = i.set_enabled(st.enabled);
        }
        for i in &self.others {
            let _ = i.set_enabled(st.enabled);
        }
        let _ = self.toc.set_checked(st.pdf && st.toc);
        let _ = self.annots.set_checked(st.annots);
        for i in [&self.toc, &self.annots] {
            let _ = i.set_enabled(st.pdf);
        }
        for i in &self.pdf_items {
            let _ = i.set_enabled(st.pdf);
        }
        for (t, item) in &self.themes {
            let _ = item.set_checked(*t == theme);
        }
    }
}

/// EPUB の読書の窓のメニューのチェックに使う状態（S7）。
#[derive(Debug, Clone, PartialEq)]
pub struct EpubMenuState {
    /// 並べ方（`None` は自動）。
    pub layout: Option<tv_core::record::PageLayout>,
    /// 右開きか。
    pub rtl: bool,
    /// 書字方向の上書き（`None` は本の指定）。
    pub writing: Option<tv_core::record::WritingModeOverride>,
    /// 本文の表示の好み。
    pub prefs: crate::state::ReaderPrefs,
    /// 目次を出しているか。
    pub toc: bool,
}

/// EPUB の読書の窓のメニューのチェックの付く項目。
pub struct EpubChecks<R: Runtime> {
    layouts: Vec<(Option<tv_core::record::PageLayout>, CheckMenuItem<R>)>,
    rtl: CheckMenuItem<R>,
    ltr: CheckMenuItem<R>,
    writings: Vec<(
        Option<tv_core::record::WritingModeOverride>,
        CheckMenuItem<R>,
    )>,
    text_themes: Vec<(&'static str, CheckMenuItem<R>)>,
    clock: CheckMenuItem<R>,
    book_css: CheckMenuItem<R>,
    toc: CheckMenuItem<R>,
    themes: Vec<(ThemeMode, CheckMenuItem<R>)>,
}

impl<R: Runtime> EpubChecks<R> {
    /// 状態に合わせてチェックを付け直す。
    pub fn sync(&self, st: &EpubMenuState, theme: ThemeMode) {
        for (l, item) in &self.layouts {
            let _ = item.set_checked(*l == st.layout);
        }
        let _ = self.rtl.set_checked(st.rtl);
        let _ = self.ltr.set_checked(!st.rtl);
        for (w, item) in &self.writings {
            let _ = item.set_checked(*w == st.writing);
        }
        for (t, item) in &self.text_themes {
            let _ = item.set_checked(*t == st.prefs.theme);
        }
        let _ = self.clock.set_checked(st.prefs.clock);
        let _ = self.book_css.set_checked(st.prefs.book_css);
        let _ = self.toc.set_checked(st.toc);
        for (t, item) in &self.themes {
            let _ = item.set_checked(*t == theme);
        }
    }
}

/// EPUB の読書の窓のメニューを作る（S7。ブックの「表示」「移動」に合わせ、画像の本と同じ表示モードを足した）。
pub fn build_epub<R: Runtime>(
    app: &AppHandle<R>,
    s: &Strings,
    theme: ThemeMode,
) -> tauri::Result<(MenuSet<R>, EpubChecks<R>)> {
    use tv_core::record::{PageLayout, WritingModeOverride};
    let item =
        |id: &str, key: &str, acc: Option<&str>| -> tauri::Result<tauri::menu::MenuItem<R>> {
            let mut b = MenuItemBuilder::with_id(id, s.t(key));
            if let Some(a) = acc {
                b = b.accelerator(a);
            }
            b.build(app)
        };
    let check = |id: &str, key: &str, acc: Option<&str>| -> tauri::Result<CheckMenuItem<R>> {
        let mut b = CheckMenuItemBuilder::with_id(id, s.t(key));
        if let Some(a) = acc {
            b = b.accelerator(a);
        }
        b.build(app)
    };
    let app_menu = app_submenu(app, s)?;
    let file = SubmenuBuilder::new(app, s.t("menu.file"))
        .item(
            &MenuItemBuilder::with_id(ids::ADD_FOLDER, s.t("menu.file.addFolder"))
                .accelerator("CmdOrCtrl+O")
                .build(app)?,
        )
        .item(
            &MenuItemBuilder::with_id(ids::CONNECT_SERVER, s.t("menu.file.connectServer"))
                .accelerator("CmdOrCtrl+K")
                .build(app)?,
        )
        .separator()
        .item(&PredefinedMenuItem::close_window(
            app,
            Some(&s.t("menu.file.close")),
        )?)
        .build()?;
    let edit = SubmenuBuilder::new(app, s.t("menu.edit"))
        .item(&PredefinedMenuItem::undo(
            app,
            Some(&s.t("menu.edit.undo")),
        )?)
        .item(&PredefinedMenuItem::redo(
            app,
            Some(&s.t("menu.edit.redo")),
        )?)
        .separator()
        .item(&PredefinedMenuItem::cut(app, Some(&s.t("menu.edit.cut")))?)
        .item(&PredefinedMenuItem::copy(
            app,
            Some(&s.t("menu.edit.copy")),
        )?)
        .item(&PredefinedMenuItem::paste(
            app,
            Some(&s.t("menu.edit.paste")),
        )?)
        .item(&PredefinedMenuItem::select_all(
            app,
            Some(&s.t("menu.edit.selectAll")),
        )?)
        .separator()
        .item(&item(ids::E_FIND, "menu.edit.find", Some("CmdOrCtrl+F"))?)
        .separator()
        .item(&item(
            ids::R_HIGHLIGHT,
            "menu.hl.highlight",
            Some("Ctrl+CmdOrCtrl+H"),
        )?)
        .item(&item(
            ids::R_NOTE,
            "menu.hl.note",
            Some("Ctrl+CmdOrCtrl+N"),
        )?)
        .build()?;

    let mut layouts = Vec::new();
    let mut view = SubmenuBuilder::new(app, s.t("menu.view"));
    for (l, key, acc) in [
        (Some(PageLayout::Continuous), "continuous", "CmdOrCtrl+1"),
        (Some(PageLayout::Single), "single", "CmdOrCtrl+2"),
        (Some(PageLayout::Spread), "spread", "CmdOrCtrl+3"),
        (None, "auto", "CmdOrCtrl+4"),
    ] {
        let it = check(
            &format!("{}{key}", ids::R_LAYOUT_PREFIX),
            &format!("menu.reader.layout.{key}"),
            Some(acc),
        )?;
        view = view.item(&it);
        layouts.push((l, it));
    }
    let rtl = check(ids::R_RTL, "menu.reader.rtl", None)?;
    let ltr = check(ids::R_LTR, "menu.reader.ltr", None)?;
    let mut writings = Vec::new();
    for (w, key) in [
        (Some(WritingModeOverride::Vertical), "vertical"),
        (Some(WritingModeOverride::Horizontal), "horizontal"),
        (None, "auto"),
    ] {
        let it = check(
            &format!("{}{key}", ids::E_WM_PREFIX),
            &format!("menu.epub.wm.{key}"),
            None,
        )?;
        writings.push((w, it));
    }
    let mut text_themes = Vec::new();
    let mut tt_menu = SubmenuBuilder::new(app, s.t("menu.epub.textTheme"));
    for t in ["auto", "light", "sepia", "dark"] {
        let it = check(
            &format!("{}{t}", ids::E_THEME_PREFIX),
            &format!("epub.theme.{t}"),
            None,
        )?;
        tt_menu = tt_menu.item(&it);
        text_themes.push((t, it));
    }
    let tt_menu = tt_menu.build()?;
    let mut themes = Vec::new();
    let mut theme_menu = SubmenuBuilder::new(app, s.t("menu.view.appearance"));
    for t in [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark] {
        let it = CheckMenuItemBuilder::with_id(
            format!("{}{}", ids::THEME_PREFIX, t.as_str()),
            s.t(&format!("theme.{}", t.as_str())),
        )
        .checked(theme == t)
        .build(app)?;
        theme_menu = theme_menu.item(&it);
        themes.push((t, it));
    }
    let theme_menu = theme_menu.build()?;
    let toc = check(ids::E_TOC, "menu.epub.toc", Some("Alt+CmdOrCtrl+3"))?;
    let clock = check(ids::E_CLOCK, "menu.epub.clock", None)?;
    let book_css = check(ids::E_BOOK_CSS, "menu.epub.bookCss", None)?;
    let mut view = view.separator().item(&rtl).item(&ltr).separator();
    for (_, it) in &writings {
        view = view.item(it);
    }
    let view = view
        .separator()
        .item(&item(
            ids::E_BIGGER,
            "menu.epub.bigger",
            Some("CmdOrCtrl+="),
        )?)
        .item(&item(
            ids::E_SMALLER,
            "menu.epub.smaller",
            Some("CmdOrCtrl+-"),
        )?)
        .item(&item(
            ids::E_RESET,
            "menu.epub.resetSize",
            Some("CmdOrCtrl+0"),
        )?)
        .item(&item(
            ids::E_PREFS,
            "menu.epub.prefs",
            Some("Alt+CmdOrCtrl+T"),
        )?)
        .item(&tt_menu)
        .item(&book_css)
        .separator()
        .item(&toc)
        .item(&item(
            ids::R_HL_LIST,
            "menu.hl.list",
            Some("Alt+CmdOrCtrl+4"),
        )?)
        .item(&clock)
        .item(&theme_menu)
        .separator()
        .item(&PredefinedMenuItem::fullscreen(
            app,
            Some(&s.t("menu.view.fullscreen")),
        )?)
        .build()?;
    let go = SubmenuBuilder::new(app, s.t("menu.go"))
        .item(&item(
            ids::R_NEXT,
            "menu.go.next",
            Some("Alt+CmdOrCtrl+Down"),
        )?)
        .item(&item(
            ids::R_PREV,
            "menu.go.prev",
            Some("Alt+CmdOrCtrl+Up"),
        )?)
        .separator()
        .item(&item(ids::E_NEXT_CHAPTER, "menu.epub.nextChapter", None)?)
        .item(&item(ids::E_PREV_CHAPTER, "menu.epub.prevChapter", None)?)
        .separator()
        .item(&item(ids::E_BACK, "menu.epub.back", Some("CmdOrCtrl+["))?)
        .separator()
        .item(&item(
            ids::R_FIRST,
            "menu.epub.first",
            Some("Alt+CmdOrCtrl+Home"),
        )?)
        .item(&item(
            ids::R_LAST,
            "menu.epub.last",
            Some("Alt+CmdOrCtrl+End"),
        )?)
        .build()?;
    let window = SubmenuBuilder::new(app, s.t("menu.window"))
        .item(&PredefinedMenuItem::minimize(
            app,
            Some(&s.t("menu.window.minimize")),
        )?)
        .item(&PredefinedMenuItem::maximize(
            app,
            Some(&s.t("menu.window.zoom")),
        )?)
        .separator()
        .item(
            &MenuItemBuilder::with_id(ids::LIBRARY, s.t("menu.window.library"))
                .accelerator("Shift+CmdOrCtrl+L")
                .build(app)?,
        )
        .separator()
        .item(&PredefinedMenuItem::bring_all_to_front(
            app,
            Some(&s.t("menu.window.front")),
        )?)
        .build()?;
    let help = help_submenu(app, s)?;
    let menu = MenuBuilder::new(app)
        .items(&[&app_menu, &file, &edit, &view, &go, &window, &help])
        .build()?;
    Ok((
        MenuSet { menu, window, help },
        EpubChecks {
            layouts,
            rtl,
            ltr,
            writings,
            text_themes,
            clock,
            book_css,
            toc,
            themes,
        },
    ))
}

/// メニューの組（切り替えるときに、ウインドウとヘルプのメニューを OS に知らせ直す）。
pub struct MenuSet<R: Runtime> {
    /// メニュー。
    pub menu: Menu<R>,
    window: tauri::menu::Submenu<R>,
    help: tauri::menu::Submenu<R>,
}

impl<R: Runtime> MenuSet<R> {
    /// アプリのメニューにする。
    pub fn activate(&self, app: &AppHandle<R>) -> tauri::Result<()> {
        app.set_menu(self.menu.clone())?;
        #[cfg(target_os = "macos")]
        {
            self.window.set_as_windows_menu_for_nsapp()?;
            self.help.set_as_help_menu_for_nsapp()?;
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (&self.window, &self.help);
        }
        Ok(())
    }
}

fn app_submenu<R: Runtime>(
    app: &AppHandle<R>,
    s: &Strings,
) -> tauri::Result<tauri::menu::Submenu<R>> {
    let version = env!("CARGO_PKG_VERSION");
    let about = PredefinedMenuItem::about(
        app,
        Some(&s.t("menu.app.about")),
        Some(
            AboutMetadataBuilder::new()
                .name(Some(s.t("app.name")))
                .version(Some(version))
                .short_version(Some(version))
                .build(),
        ),
    )?;
    SubmenuBuilder::new(app, s.t("app.name"))
        .item(&about)
        .separator()
        .item(
            &MenuItemBuilder::with_id(ids::SETTINGS, s.t("menu.app.settings"))
                .accelerator("CmdOrCtrl+,")
                .build(app)?,
        )
        .separator()
        .item(&PredefinedMenuItem::services(
            app,
            Some(&s.t("menu.app.services")),
        )?)
        .separator()
        .item(&PredefinedMenuItem::hide(app, Some(&s.t("menu.app.hide")))?)
        .item(&PredefinedMenuItem::hide_others(
            app,
            Some(&s.t("menu.app.hideOthers")),
        )?)
        .item(&PredefinedMenuItem::show_all(
            app,
            Some(&s.t("menu.app.showAll")),
        )?)
        .separator()
        .item(
            &MenuItemBuilder::with_id(ids::QUIT, s.t("menu.app.quit"))
                .accelerator("CmdOrCtrl+Q")
                .build(app)?,
        )
        .build()
}

/// 読書の窓のメニューを作る（プレビューの「表示」「移動」に合わせた）。
pub fn build_reader<R: Runtime>(
    app: &AppHandle<R>,
    s: &Strings,
    theme: ThemeMode,
) -> tauri::Result<(MenuSet<R>, ReaderChecks<R>)> {
    use tv_core::record::PageLayout;
    let app_menu = app_submenu(app, s)?;
    let file = SubmenuBuilder::new(app, s.t("menu.file"))
        .item(
            &MenuItemBuilder::with_id(ids::ADD_FOLDER, s.t("menu.file.addFolder"))
                .accelerator("CmdOrCtrl+O")
                .build(app)?,
        )
        .item(
            &MenuItemBuilder::with_id(ids::CONNECT_SERVER, s.t("menu.file.connectServer"))
                .accelerator("CmdOrCtrl+K")
                .build(app)?,
        )
        .separator()
        .item(&PredefinedMenuItem::close_window(
            app,
            Some(&s.t("menu.file.close")),
        )?)
        .build()?;
    let mk = |id: &str, key: &str, acc: Option<&str>| -> tauri::Result<tauri::menu::MenuItem<R>> {
        let mut b = MenuItemBuilder::with_id(id, s.t(key));
        if let Some(a) = acc {
            b = b.accelerator(a);
        }
        b.build(app)
    };
    // PDF だけで使う項目（S8。画像の本では使えなくする）。並びはプレビューの「編集 ▸ 検索」「表示」「移動」
    let find = mk(ids::R_FIND, "menu.edit.find", Some("CmdOrCtrl+F"))?;
    let find_next = mk(ids::R_FIND_NEXT, "menu.pdf.findNext", Some("CmdOrCtrl+G"))?;
    let find_prev = mk(
        ids::R_FIND_PREV,
        "menu.pdf.findPrev",
        Some("Shift+CmdOrCtrl+G"),
    )?;
    let goto = mk(ids::R_GOTO, "menu.pdf.goto", Some("Alt+CmdOrCtrl+G"))?;
    let back = mk(ids::R_BACK, "menu.epub.back", Some("CmdOrCtrl+["))?;
    // ハイライトとメモ（S9。PDF だけ。キーはブックの「ハイライト ⌃⌘H」「メモを追加 ⌃⌘N」に合わせた）
    let hl = mk(
        ids::R_HIGHLIGHT,
        "menu.hl.highlight",
        Some("Ctrl+CmdOrCtrl+H"),
    )?;
    let note = mk(ids::R_NOTE, "menu.hl.note", Some("Ctrl+CmdOrCtrl+N"))?;
    let hl_list = mk(ids::R_HL_LIST, "menu.hl.list", Some("Alt+CmdOrCtrl+4"))?;
    // カラーを調整（S9。画像の本と PDF。プレビューの ⌥⌘C）
    let adjust = mk(ids::R_ADJUST, "menu.reader.adjust", Some("Alt+CmdOrCtrl+C"))?;
    let toc = CheckMenuItemBuilder::with_id(ids::R_TOC, s.t("menu.epub.toc"))
        .accelerator("Alt+CmdOrCtrl+3")
        .build(app)?;
    let annots = CheckMenuItemBuilder::with_id(ids::R_ANNOTS, s.t("menu.pdf.annots"))
        .checked(true)
        .build(app)?;
    let edit = SubmenuBuilder::new(app, s.t("menu.edit"))
        .item(&PredefinedMenuItem::undo(
            app,
            Some(&s.t("menu.edit.undo")),
        )?)
        .item(&PredefinedMenuItem::redo(
            app,
            Some(&s.t("menu.edit.redo")),
        )?)
        .separator()
        .item(&PredefinedMenuItem::cut(app, Some(&s.t("menu.edit.cut")))?)
        .item(&PredefinedMenuItem::copy(
            app,
            Some(&s.t("menu.edit.copy")),
        )?)
        .item(&PredefinedMenuItem::paste(
            app,
            Some(&s.t("menu.edit.paste")),
        )?)
        .item(&PredefinedMenuItem::select_all(
            app,
            Some(&s.t("menu.edit.selectAll")),
        )?)
        .separator()
        .item(&find)
        .item(&find_next)
        .item(&find_prev)
        .separator()
        .item(&hl)
        .item(&note)
        .build()?;

    let mut layouts = Vec::new();
    let mut view = SubmenuBuilder::new(app, s.t("menu.view"));
    for (l, key, acc) in [
        (Some(PageLayout::Continuous), "continuous", "CmdOrCtrl+1"),
        (Some(PageLayout::Single), "single", "CmdOrCtrl+2"),
        (Some(PageLayout::Spread), "spread", "CmdOrCtrl+3"),
        (None, "auto", "CmdOrCtrl+4"),
    ] {
        let item = CheckMenuItemBuilder::with_id(
            format!("{}{key}", ids::R_LAYOUT_PREFIX),
            s.t(&format!("menu.reader.layout.{key}")),
        )
        .accelerator(acc)
        .build(app)?;
        view = view.item(&item);
        layouts.push((l, item));
    }
    let rtl = CheckMenuItemBuilder::with_id(ids::R_RTL, s.t("menu.reader.rtl")).build(app)?;
    let ltr = CheckMenuItemBuilder::with_id(ids::R_LTR, s.t("menu.reader.ltr")).build(app)?;
    let cover = CheckMenuItemBuilder::with_id(ids::R_COVER, s.t("menu.reader.cover")).build(app)?;
    let crop = CheckMenuItemBuilder::with_id(ids::R_CROP, s.t("menu.reader.crop")).build(app)?;
    let thumbs = CheckMenuItemBuilder::with_id(ids::R_THUMBS, s.t("menu.reader.thumbs"))
        .accelerator("Alt+CmdOrCtrl+2")
        .build(app)?;
    let item =
        |id: &str, key: &str, acc: Option<&str>| -> tauri::Result<tauri::menu::MenuItem<R>> {
            let mut b = MenuItemBuilder::with_id(id, s.t(key));
            if let Some(a) = acc {
                b = b.accelerator(a);
            }
            b.build(app)
        };
    let zoom_actual = item(
        ids::R_ZOOM_ACTUAL,
        "menu.reader.zoomActual",
        Some("CmdOrCtrl+0"),
    )?;
    let zoom_fit = item(ids::R_ZOOM_FIT, "menu.reader.zoomFit", Some("CmdOrCtrl+9"))?;
    let zoom_width = item(ids::R_ZOOM_WIDTH, "menu.reader.zoomWidth", None)?;
    let zoom_in = item(ids::R_ZOOM_IN, "menu.reader.zoomIn", Some("CmdOrCtrl+="))?;
    let zoom_out = item(ids::R_ZOOM_OUT, "menu.reader.zoomOut", Some("CmdOrCtrl+-"))?;
    let mut themes = Vec::new();
    let mut theme_menu = SubmenuBuilder::new(app, s.t("menu.view.appearance"));
    for t in [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark] {
        let it = CheckMenuItemBuilder::with_id(
            format!("{}{}", ids::THEME_PREFIX, t.as_str()),
            s.t(&format!("theme.{}", t.as_str())),
        )
        .checked(theme == t)
        .build(app)?;
        theme_menu = theme_menu.item(&it);
        themes.push((t, it));
    }
    let theme_menu = theme_menu.build()?;
    let view = view
        .separator()
        .item(&rtl)
        .item(&ltr)
        .item(&cover)
        .separator()
        .item(&crop)
        .item(&adjust)
        .separator()
        .item(&zoom_actual)
        .item(&zoom_fit)
        .item(&zoom_width)
        .item(&zoom_in)
        .item(&zoom_out)
        .separator()
        .item(&thumbs)
        .item(&toc)
        .item(&hl_list)
        .item(&annots)
        .item(&theme_menu)
        .separator()
        .item(&PredefinedMenuItem::fullscreen(
            app,
            Some(&s.t("menu.view.fullscreen")),
        )?)
        .build()?;
    let next = item(ids::R_NEXT, "menu.go.next", Some("Alt+CmdOrCtrl+Down"))?;
    let prev = item(ids::R_PREV, "menu.go.prev", Some("Alt+CmdOrCtrl+Up"))?;
    let first = item(ids::R_FIRST, "menu.go.first", Some("Alt+CmdOrCtrl+Home"))?;
    let last = item(ids::R_LAST, "menu.go.last", Some("Alt+CmdOrCtrl+End"))?;
    let go = SubmenuBuilder::new(app, s.t("menu.go"))
        .item(&next)
        .item(&prev)
        .separator()
        .item(&first)
        .item(&last)
        .separator()
        .item(&goto)
        .item(&back)
        .build()?;
    let window = SubmenuBuilder::new(app, s.t("menu.window"))
        .item(&PredefinedMenuItem::minimize(
            app,
            Some(&s.t("menu.window.minimize")),
        )?)
        .item(&PredefinedMenuItem::maximize(
            app,
            Some(&s.t("menu.window.zoom")),
        )?)
        .separator()
        .item(
            &MenuItemBuilder::with_id(ids::LIBRARY, s.t("menu.window.library"))
                .accelerator("Shift+CmdOrCtrl+L")
                .build(app)?,
        )
        .separator()
        .item(&PredefinedMenuItem::bring_all_to_front(
            app,
            Some(&s.t("menu.window.front")),
        )?)
        .build()?;
    let help = help_submenu(app, s)?;
    let menu = MenuBuilder::new(app)
        .items(&[&app_menu, &file, &edit, &view, &go, &window, &help])
        .build()?;
    Ok((
        MenuSet { menu, window, help },
        ReaderChecks {
            layouts,
            rtl,
            ltr,
            cover,
            crop,
            thumbs,
            themes,
            others: vec![
                zoom_actual,
                zoom_fit,
                zoom_width,
                zoom_in,
                zoom_out,
                next,
                prev,
                first,
                last,
                adjust,
            ],
            toc,
            annots,
            pdf_items: vec![find, find_next, find_prev, goto, back, hl, note, hl_list],
        },
    ))
}

fn help_submenu<R: Runtime>(
    app: &AppHandle<R>,
    s: &Strings,
) -> tauri::Result<tauri::menu::Submenu<R>> {
    SubmenuBuilder::new(app, s.t("menu.help"))
        .item(&PredefinedMenuItem::about(
            app,
            Some(&s.t("menu.help.about")),
            Some(
                AboutMetadataBuilder::new()
                    .name(Some(s.t("app.name")))
                    .version(Some(env!("CARGO_PKG_VERSION")))
                    .build(),
            ),
        )?)
        .build()
}

// 手書きの Clone（derive だと R: Clone を要求し、Wry が満たさない）。メニューの項目は中で共有の参照を持つので、
// 複製しても同じ項目を指す。ロックを外してからメニューを触るために使う（v0.10.2）。
impl<R: Runtime> Clone for MenuChecks<R> {
    fn clone(&self) -> Self {
        Self {
            rescan: self.rescan.clone(),
            remove_folder: self.remove_folder.clone(),
            rescan_texts: self.rescan_texts.clone(),
            grid: self.grid.clone(),
            list: self.list.clone(),
            sorts: self.sorts.clone(),
            reverse: self.reverse.clone(),
            themes: self.themes.clone(),
        }
    }
}

impl<R: Runtime> Clone for ReaderChecks<R> {
    fn clone(&self) -> Self {
        Self {
            layouts: self.layouts.clone(),
            rtl: self.rtl.clone(),
            ltr: self.ltr.clone(),
            cover: self.cover.clone(),
            crop: self.crop.clone(),
            thumbs: self.thumbs.clone(),
            themes: self.themes.clone(),
            others: self.others.clone(),
            toc: self.toc.clone(),
            annots: self.annots.clone(),
            pdf_items: self.pdf_items.clone(),
        }
    }
}

impl<R: Runtime> Clone for EpubChecks<R> {
    fn clone(&self) -> Self {
        Self {
            layouts: self.layouts.clone(),
            rtl: self.rtl.clone(),
            ltr: self.ltr.clone(),
            writings: self.writings.clone(),
            text_themes: self.text_themes.clone(),
            clock: self.clock.clone(),
            book_css: self.book_css.clone(),
            toc: self.toc.clone(),
            themes: self.themes.clone(),
        }
    }
}