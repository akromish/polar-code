use gpui::{App, KeyBinding, Menu, MenuItem, NativeView, SystemMenuType, actions};

use crate::ui;
use crate::{
    GoBack, GoForward, NewChat, Quit, SearchChats, ToggleDictation, TogglePanel, ToggleQuran,
    ToggleSidebar, about, panel,
};

actions!(
    menu_bar,
    [
        About,
        OpenSettings,
        OpenUsage,
        Hide,
        HideOthers,
        ShowAll,
        CloseTab,
        CloseWindow,
        FullScreen,
        Minimize,
        Zoom,
        Help,
        ReportIssue,
        PrivacyPolicy,
        TermsOfUse
    ]
);

const HOME_PAGE: &str = "https://github.com/akromish/polar-code";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-w", CloseTab, None),
        KeyBinding::new("cmd-shift-w", CloseWindow, None),
        KeyBinding::new("ctrl-cmd-f", FullScreen, None),
        KeyBinding::new("cmd-m", Minimize, None),
    ]);
}

pub fn reserve(page: &NativeView) {
    page.reserve_action::<OpenSettings>();
    page.reserve_action::<Hide>();
    page.reserve_action::<HideOthers>();
    page.reserve_action::<CloseTab>();
    page.reserve_action::<CloseWindow>();
    page.reserve_action::<FullScreen>();
    page.reserve_action::<Minimize>();
}

pub fn handle(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &About, _| about::show());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Help, cx| cx.open_url(&format!("{HOME_PAGE}#readme")));
    cx.on_action(|_: &ReportIssue, cx| cx.open_url(&format!("{HOME_PAGE}/issues")));
    cx.on_action(|_: &PrivacyPolicy, cx| cx.open_url(&format!("{HOME_PAGE}/blob/main/PRIVACY.md")));
    cx.on_action(|_: &TermsOfUse, cx| cx.open_url(&format!("{HOME_PAGE}/blob/main/TERMS.md")));
}

pub fn menus() -> [Menu; 6] {
    [
        Menu::new("Polar Code").items([
            MenuItem::action("About Polar Code", About),
            MenuItem::separator(),
            MenuItem::action("Settings\u{2026}", OpenSettings),
            MenuItem::action("Usage\u{2026}", OpenUsage),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("Hide Polar Code", Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action("Quit Polar Code", Quit),
        ]),
        Menu::new("File").items([
            MenuItem::action("New Chat", NewChat),
            MenuItem::action("New Side Chat", panel::ShowSideChat),
            MenuItem::action("Search Chats", SearchChats),
            MenuItem::separator(),
            MenuItem::action("Dictate", ToggleDictation),
            MenuItem::separator(),
            MenuItem::action("Close Tab", CloseTab),
            MenuItem::action("Close Window", CloseWindow),
        ]),
        ui::edit_menu(),
        Menu::new("View").items([
            MenuItem::action("Toggle Sidebar", ToggleSidebar),
            MenuItem::action("Toggle Panel", TogglePanel),
            MenuItem::action("Toggle Quran", ToggleQuran),
            MenuItem::separator(),
            MenuItem::action("Go Back", GoBack),
            MenuItem::action("Go Forward", GoForward),
            MenuItem::separator(),
            MenuItem::action("Changes", panel::ShowChanges),
            MenuItem::action("Browser", panel::ShowBrowser),
            MenuItem::action("Files", panel::ShowFiles),
            MenuItem::action("Terminal", panel::ShowTerminal),
            MenuItem::separator(),
            MenuItem::action("Toggle Full Screen", FullScreen),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Zoom", Zoom),
        ]),
        Menu::new("Help").items([
            MenuItem::action("Polar Code Help", Help),
            MenuItem::action("Report an Issue", ReportIssue),
            MenuItem::separator(),
            MenuItem::action("Privacy Policy", PrivacyPolicy),
            MenuItem::action("Terms of Use", TermsOfUse),
        ]),
    ]
}
