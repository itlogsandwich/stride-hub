//! Tray icon and menu (spec §10): Open, Edit config, Start at login, Quit.

use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager};
use tauri_plugin_autostart::ManagerExt;

use crate::{apps, paths, update, window};

/// `installed`: an installer copy, which gets the "Check for updates" item.
pub fn create(app: &AppHandle, installed: bool) -> tauri::Result<()> {
    let enabled = app.autolaunch().is_enabled().unwrap_or(false);
    let open = MenuItem::with_id(app, "open", "Open", true, None::<&str>)?;
    let edit = MenuItem::with_id(app, "edit", "Edit config", true, None::<&str>)?;
    let login = CheckMenuItem::with_id(app, "login", "Start at login", true, enabled, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &edit, &login, &PredefinedMenuItem::separator(app)?, &quit])?;
    if installed {
        let item = MenuItem::with_id(app, "update", "Check for updates", true, None::<&str>)?;
        menu.insert(&item, 3)?;
        let _ = app.state::<update::Updates>().item.set(item);
    }
    let mut tray = TrayIconBuilder::with_id("main").tooltip("Stride").menu(&menu);
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.on_menu_event(move |app, event| match event.id().as_ref() {
        "open" => window::show(app),
        "edit" => {
            let _ = apps::shell_open(&paths::config_dir().join("config.toml").to_string_lossy());
        }
        "login" => {
            let auto = app.autolaunch();
            let _ = if auto.is_enabled().unwrap_or(false) { auto.disable() } else { auto.enable() };
            // Show what actually happened, not what the click toggled to.
            let on = auto.is_enabled().unwrap_or(false);
            let _ = login.set_checked(on);
            // Remembered so a reinstall that removes the login entry doesn't override the user.
            let _ = std::fs::write(paths::config_dir().join(".autostart-set"), if on { "on" } else { "off" });
        }
        "update" => update::clicked(app),
        "quit" => app.exit(0), // the hotkey helper exits when its pipe closes
        _ => {}
    })
    .build(app)?;
    Ok(())
}
