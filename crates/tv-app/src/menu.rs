//! macOS のメニューバー（teraviewer・ファイル・編集・表示・ウインドウ・ヘルプ）。
//!
//! 並びとキー割り当てはブック・Finder に合わせた（PLAN §3）。文言は辞書（[`crate::strings`]）から取る。
//! アプリ独自の項目の ID は [`ids`]。押されたときの処理は `lib.rs` の `on_menu`。

use tauri::menu::{
    AboutMetadataBuilder, CheckMenuItem, CheckMenuItemBuilder, Menu, MenuBuilder, MenuItemBuilder,
    PredefinedMenuItem, SubmenuBuilder,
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
    /// 選んでいる本を開く（⌘↓。Enter・ダブルクリックと同じ）。
    pub const OPEN: &str = "open";
    /// ライブラリを更新（⌘R）。
    pub const RESCAN: &str = "rescan";
    /// 更新を中止（⌘.）。
    pub const CANCEL_SCAN: &str = "cancel-scan";
    /// 選んでいるフォルダを外す。
    pub const REMOVE_FOLDER: &str = "remove-folder";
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
}

/// チェックの付く項目（状態が変わったら付け直す）。
pub struct MenuChecks<R: Runtime> {
    grid: CheckMenuItem<R>,
    list: CheckMenuItem<R>,
    sorts: Vec<(SortKey, CheckMenuItem<R>)>,
    reverse: CheckMenuItem<R>,
    themes: Vec<(ThemeMode, CheckMenuItem<R>)>,
}

impl<R: Runtime> MenuChecks<R> {
    /// 状態に合わせてチェックを付け直す。
    pub fn sync(&self, st: &UiState) {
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
) -> tauri::Result<(Menu<R>, MenuChecks<R>)> {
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

    let file = SubmenuBuilder::new(app, s.t("menu.file"))
        .item(
            &MenuItemBuilder::with_id(ids::ADD_FOLDER, s.t("menu.file.addFolder"))
                .accelerator("CmdOrCtrl+O")
                .build(app)?,
        )
        .item(
            &MenuItemBuilder::with_id(ids::OPEN, s.t("menu.file.open"))
                .accelerator("CmdOrCtrl+Down")
                .build(app)?,
        )
        .separator()
        .item(
            &MenuItemBuilder::with_id(ids::RESCAN, s.t("menu.file.rescan"))
                .accelerator("CmdOrCtrl+R")
                .build(app)?,
        )
        .item(
            &MenuItemBuilder::with_id(ids::CANCEL_SCAN, s.t("menu.file.cancelScan"))
                .accelerator("CmdOrCtrl+.")
                .build(app)?,
        )
        .item(
            &MenuItemBuilder::with_id(ids::REMOVE_FOLDER, s.t("menu.file.removeFolder"))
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
        .item(&PredefinedMenuItem::bring_all_to_front(app, None)?)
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
    #[cfg(target_os = "macos")]
    {
        // ウインドウのメニューに開いている窓を並べ、ヘルプのメニューに検索欄を出す（OS の機能）
        window.set_as_windows_menu_for_nsapp()?;
        help.set_as_help_menu_for_nsapp()?;
    }
    let menu = MenuBuilder::new(app)
        .items(&[&app_menu, &file, &edit, &view, &window, &help])
        .build()?;
    Ok((
        menu,
        MenuChecks {
            grid,
            list,
            sorts,
            reverse,
            themes,
        },
    ))
}
