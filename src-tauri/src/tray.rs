//! Tray icon and menu (spec §10): Open, Edit config, Start at login, Quit.

use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::AppHandle;
use tauri_plugin_autostart::ManagerExt;

use crate::{apps, paths, window};

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let enabled = app.autolaunch().is_enabled().unwrap_or(false);
    let open = MenuItem::with_id(app, "open", "Open", true, None::<&str>)?;
    let edit = MenuItem::with_id(app, "edit", "Edit config", true, None::<&str>)?;
    let login = CheckMenuItem::with_id(app, "login", "Start at login", true, enabled, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &edit, &login, &PredefinedMenuItem::separator(app)?, &quit])?;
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
            let _ = login.set_checked(auto.is_enabled().unwrap_or(false));
        }
        "quit" => app.exit(0), // the hotkey helper exits when its pipe closes
        _ => {}
    })
    .build(app)?;
    Ok(())
}
