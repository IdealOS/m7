//! The Mac's menus: Tauri's usual ones, with the window's own commands added, so they can
//! be found. The window is told the id of the one picked, and does it
//! (`src/commands.ts`). It gets keys first, so a menu sees only those it has no use for.

use tauri::menu::{IsMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::{App, Emitter, Wry};

/// Where each command goes, as its menu, id, name and keys. An empty id is a line.
const ITEMS: [(&str, &str, &str, &str); 9] = [
    ("File", "new", "New To-Do or Note", "Cmd+N"),
    ("File", "", "", ""),
    ("Edit", "", "", ""),
    ("Edit", "check-task", "Check or Uncheck Box in Note", "Shift+Cmd+U"),
    ("View", "bigger", "Make Text Bigger", "Cmd+NumpadAdd"),
    ("View", "smaller", "Make Text Smaller", "Cmd+-"),
    ("View", "usual-size", "Usual Text Size", "Cmd+0"),
    ("View", "sidebar", "Show or Hide Sidebar", "Ctrl+Cmd+S"),
    ("View", "", "", ""),
];

/// Give `app` its menus.
pub fn set(app: &App) -> tauri::Result<()> {
    let menu = Menu::default(app.handle())?;
    for item in menu.items()? {
        let Some(submenu) = item.as_submenu() else { continue };
        let name = submenu.text()?;
        let mut items: Vec<Box<dyn IsMenuItem<Wry>>> = Vec::new();
        for (_, id, text, keys) in ITEMS.iter().filter(|(of, ..)| *of == name) {
            items.push(if id.is_empty() {
                Box::new(PredefinedMenuItem::separator(app)?)
            } else {
                Box::new(MenuItem::with_id(app, *id, text, true, Some(*keys))?)
            });
        }
        let items: Vec<&dyn IsMenuItem<Wry>> = items.iter().map(|i| &**i).collect();
        add(submenu, &name, &items)?;
    }
    app.set_menu(menu)?;
    app.on_menu_event(|app, event| {
        let id = event.id().as_ref();
        if ITEMS.iter().any(|(_, of, ..)| !of.is_empty() && *of == id) {
            let _ = app.emit("menu", id);
        }
    });
    Ok(())
}

/// Edit's come after Undo, Copy and the rest; the others' before Close and Full Screen.
fn add(submenu: &Submenu<Wry>, name: &str, items: &[&dyn IsMenuItem<Wry>]) -> tauri::Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    if name == "Edit" { submenu.append_items(items) } else { submenu.prepend_items(items) }
}
