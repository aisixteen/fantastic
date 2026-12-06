//! THE MENUS: the home model's default bar (`fantastic_home::menu`, from an
//! empty `Home`) with the items only the Home page used taken out. What stays
//! is the native roles and File ▸ Open Folder…; no other menu content lives in
//! the shell.
//!
//! ```text
//!   Home::menu ──validate · for_os(MENU_OS) · app_items · roles──▶ build ──▶ app.set_menu
//!   a click ──Clicks──▶ ask_folder ──▶ intents::open
//! ```
//!
//! Fullscreen mode applies no menu at all.

use std::collections::HashMap;
use std::sync::Mutex;

use fantastic_home::menu::{Item, Menu as Spec, Os, Pick, Role, Submenu as SpecMenu};
use fantastic_home::{Config, Home, Mode};
use tauri::menu::{Menu, MenuItemBuilder, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, Wry};

use crate::open::Target;
use crate::{intents, shell, sys};

/// What each action item asks the OS for, by id.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Clicks(HashMap<String, Pick>);

impl Clicks {
    /// Every action of `spec` that picks, nested menus walked.
    pub fn of(spec: &Spec) -> Clicks {
        fn walk(items: &[Item], out: &mut HashMap<String, Pick>) {
            for item in items {
                match item {
                    Item::Action {
                        id, pick: Some(p), ..
                    } => {
                        out.insert(id.clone(), *p);
                    }
                    Item::Submenu(s) => walk(&s.items, out),
                    _ => {}
                }
            }
        }
        let mut out = HashMap::new();
        for s in &spec.bar {
            walk(&s.items, &mut out);
        }
        Clicks(out)
    }

    pub fn get(&self, id: &str) -> Option<Pick> {
        self.0.get(id).copied()
    }
}

/// What the applied menu's items do.
#[derive(Default)]
pub struct Applied {
    clicks: Mutex<Clicks>,
}

/// Can `os` build a native `role` (muda 0.20 `items/predefined.rs`)? GTK 3 has
/// no undo, redo, hide, minimize, maximize or quit; muda performs cut, copy,
/// paste and select-all on GTK through libxdo, which tauri links without — such
/// an item would take the key from the webview and do nothing.
pub fn supported(role: Role, os: Os) -> bool {
    match role {
        Role::About => true,
        Role::Undo
        | Role::Redo
        | Role::Hide
        | Role::Minimize
        | Role::Maximize
        | Role::Quit
        | Role::Cut
        | Role::Copy
        | Role::Paste
        | Role::SelectAll => os != Os::Linux,
        Role::Services
        | Role::HideOthers
        | Role::ShowAll
        | Role::BringAllToFront
        | Role::Fullscreen => os == Os::Macos,
    }
}

/// Every role `spec` (already for `os`) holds is one `os` can build.
pub fn check_roles(spec: &Spec, os: Os) -> Result<(), String> {
    fn walk(items: &[Item], os: Os) -> Result<(), String> {
        for item in items {
            match item {
                Item::Role { role, .. } if !supported(*role, os) => {
                    return Err(format!(
                        "menu: the role {role:?} has no native item on {os:?}"
                    ))
                }
                Item::Submenu(s) => walk(&s.items, os)?,
                _ => {}
            }
        }
        Ok(())
    }
    spec.bar.iter().try_for_each(|s| walk(&s.items, os))
}

/// The menu `os` shows: the default bar validated, for `os`, with only the app's
/// items ([`app_items`]), every role one `os` can build.
pub fn spec(os: Os) -> Result<Spec, String> {
    let full = Home::new(Config::new(Mode::Lock)).menu();
    full.validate()?;
    let spec = app_items(&full.for_os(os));
    check_roles(&spec, os)?;
    Ok(spec)
}

/// `spec` (already for one OS) without the Home's actions: an action stays only
/// when it asks the OS for folders (Open Folder…). A separator that would lead,
/// trail or follow another goes, and so does a menu left empty.
pub fn app_items(spec: &Spec) -> Spec {
    fn tidy(items: &[Item]) -> Vec<Item> {
        let mut out: Vec<Item> = Vec::new();
        for item in items {
            match item {
                Item::Action { pick: None, .. } => {}
                Item::Separator { .. } => {
                    if out
                        .last()
                        .is_some_and(|l| !matches!(l, Item::Separator { .. }))
                    {
                        out.push(item.clone());
                    }
                }
                Item::Submenu(s) => {
                    if let Some(s) = menu(s) {
                        out.push(Item::Submenu(s));
                    }
                }
                _ => out.push(item.clone()),
            }
        }
        if matches!(out.last(), Some(Item::Separator { .. })) {
            out.pop();
        }
        out
    }
    fn menu(s: &SpecMenu) -> Option<SpecMenu> {
        let items = tidy(&s.items);
        (!items.is_empty()).then(|| SpecMenu { items, ..s.clone() })
    }
    Spec {
        bar: spec.bar.iter().filter_map(menu).collect(),
    }
}

/// Build and set this OS's menu (on the main thread, from `setup`).
pub fn apply(app: &AppHandle) -> Result<(), String> {
    let spec = spec(sys::MENU_OS)?;
    let (menu, systems) = build(app, &spec)?;
    app.set_menu(menu).map_err(|e| format!("menu: {e}"))?;
    for (submenu, system) in systems {
        sys::system_menu(&submenu, system).map_err(|e| format!("menu: {e}"))?;
    }
    *shell::shell(app)
        .menu
        .clicks
        .lock()
        .expect("the clicks are poisoned") = Clicks::of(&spec);
    Ok(())
}

/// The submenus that are NSApp's Window or Help menu, set once the menu is.
pub type Systems = Vec<(Submenu<Wry>, fantastic_home::menu::System)>;

/// The native menu for `spec` (already for this OS), and its system menus.
pub fn build(app: &AppHandle, spec: &Spec) -> Result<(Menu<Wry>, Systems), String> {
    let menu = Menu::new(app).map_err(err)?;
    let mut systems = Vec::new();
    for s in &spec.bar {
        let sub = submenu(app, s, &mut systems)?;
        menu.append(&sub).map_err(err)?;
    }
    Ok((menu, systems))
}

fn err(e: tauri::Error) -> String {
    format!("menu: {e}")
}

fn submenu(app: &AppHandle, s: &SpecMenu, systems: &mut Systems) -> Result<Submenu<Wry>, String> {
    let sub = Submenu::new(app, &s.label, true).map_err(err)?;
    for item in &s.items {
        match item {
            Item::Action {
                id,
                label,
                accelerator,
                enabled,
                ..
            } => {
                let mut b = MenuItemBuilder::with_id(id.as_str(), label).enabled(*enabled);
                if let Some(a) = accelerator {
                    b = b.accelerator(a);
                }
                let built = b.build(app).map_err(|e| format!("menu: \"{id}\": {e}"))?;
                sub.append(&built).map_err(err)?;
            }
            Item::Role { role, .. } => sub.append(&predefined(app, *role)?).map_err(err)?,
            Item::Separator { .. } => sub
                .append(&PredefinedMenuItem::separator(app).map_err(err)?)
                .map_err(err)?,
            Item::Submenu(inner) => sub.append(&submenu(app, inner, systems)?).map_err(err)?,
        }
    }
    if let Some(system) = s.system {
        systems.push((sub.clone(), system));
    }
    Ok(sub)
}

fn predefined(app: &AppHandle, role: Role) -> Result<PredefinedMenuItem<Wry>, String> {
    let item = match role {
        Role::About => PredefinedMenuItem::about(app, None, None),
        Role::Services => PredefinedMenuItem::services(app, None),
        Role::Hide => PredefinedMenuItem::hide(app, None),
        Role::HideOthers => PredefinedMenuItem::hide_others(app, None),
        Role::ShowAll => PredefinedMenuItem::show_all(app, None),
        Role::Quit => PredefinedMenuItem::quit(app, None),
        Role::Undo => PredefinedMenuItem::undo(app, None),
        Role::Redo => PredefinedMenuItem::redo(app, None),
        Role::Cut => PredefinedMenuItem::cut(app, None),
        Role::Copy => PredefinedMenuItem::copy(app, None),
        Role::Paste => PredefinedMenuItem::paste(app, None),
        Role::SelectAll => PredefinedMenuItem::select_all(app, None),
        Role::Minimize => PredefinedMenuItem::minimize(app, None),
        Role::Maximize => PredefinedMenuItem::maximize(app, None),
        Role::Fullscreen => PredefinedMenuItem::fullscreen(app, None),
        Role::BringAllToFront => PredefinedMenuItem::bring_all_to_front(app, None),
    };
    item.map_err(err)
}

/// `RunEvent::MenuEvent`: an item that picks asks for a folder, then opens it.
/// A role's click is handled natively and never reaches here as an action.
pub fn clicked(app: &AppHandle, id: &str) {
    let Some(Pick::Folders) = shell::shell(app)
        .menu
        .clicks
        .lock()
        .expect("the clicks are poisoned")
        .get(id)
    else {
        return;
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let opened = match intents::ask_folder(&app).await {
            Ok(None) => Ok(()),
            Ok(Some(folder)) => intents::open(&app, &Target::Folder(folder)).await,
            Err(e) => Err(e),
        };
        if let Err(e) = opened {
            shell::warn(&app, &e);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use fantastic_home::menu::System;

    fn actions(spec: &Spec) -> Vec<String> {
        fn walk(items: &[Item], out: &mut Vec<String>) {
            for item in items {
                match item {
                    Item::Action { id, .. } => out.push(id.clone()),
                    Item::Submenu(s) => walk(&s.items, out),
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        for s in &spec.bar {
            walk(&s.items, &mut out);
        }
        out
    }

    #[test]
    fn every_os_gets_open_folder_and_no_home_item() {
        for os in Os::ALL {
            let spec = spec(os).unwrap_or_else(|e| panic!("{os:?}: {e}"));
            assert_eq!(actions(&spec), ["open_folder"], "{os:?}");
            assert_eq!(Clicks::of(&spec).get("open_folder"), Some(Pick::Folders));
            assert_eq!(Clicks::of(&spec).get("page:home"), None);
        }
    }

    #[test]
    fn no_separator_leads_trails_or_doubles_and_no_menu_is_empty() {
        fn check(items: &[Item], os: Os) {
            assert!(!items.is_empty(), "{os:?}: an empty menu");
            assert!(
                !matches!(items.first(), Some(Item::Separator { .. })),
                "{os:?}"
            );
            assert!(
                !matches!(items.last(), Some(Item::Separator { .. })),
                "{os:?}"
            );
            for pair in items.windows(2) {
                assert!(
                    !matches!(pair, [Item::Separator { .. }, Item::Separator { .. }]),
                    "{os:?}"
                );
            }
            for item in items {
                if let Item::Submenu(s) = item {
                    check(&s.items, os);
                }
            }
        }
        for os in Os::ALL {
            for s in &spec(os).unwrap().bar {
                check(&s.items, os);
            }
        }
    }

    #[test]
    fn a_role_the_os_cannot_build_is_refused() {
        let spec = Spec {
            bar: vec![SpecMenu {
                label: "Edit".into(),
                os: vec![],
                system: Some(System::Window),
                items: vec![Item::Role {
                    role: Role::Copy,
                    os: vec![],
                }],
            }],
        };
        assert_eq!(check_roles(&spec, Os::Macos), Ok(()));
        assert_eq!(check_roles(&spec, Os::Windows), Ok(()));
        let e = check_roles(&spec, Os::Linux).expect_err("no copy on GTK");
        assert!(e.contains("Copy") && e.contains("Linux"), "{e}");
        assert!(supported(Role::About, Os::Linux));
        assert!(!supported(Role::Quit, Os::Linux));
        assert!(supported(Role::Quit, Os::Windows));
        assert!(!supported(Role::Services, Os::Windows));
        assert!(supported(Role::BringAllToFront, Os::Macos));
    }
}
