//! Self-update for installer copies (plan 0.3 §1.2): checks GitHub daily, installs only on a click.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use tauri::menu::MenuItem;
use tauri::{AppHandle, Manager, Wry};
use tauri_plugin_updater::{Update, UpdaterExt};

const DAY: Duration = Duration::from_secs(24 * 3600);
const CHECK_TEXT: &str = "Check for updates";

/// Due when never checked, or a day of wall-clock time has passed (a clock that went
/// backwards counts as due once; `last_check` then resets).
pub fn check_due(now: SystemTime, last_check: Option<SystemTime>, enabled: bool) -> bool {
    enabled && last_check.is_none_or(|l| now.duration_since(l).map_or(true, |d| d >= DAY))
}

/// Only installer copies update: NSIS puts `uninstall.exe` beside the exe; `cargo install` doesn't.
pub fn installed_by_installer(exe_dir: &Path) -> bool {
    exe_dir.join("uninstall.exe").is_file()
}

/// Whether `HKCU\<subkey>` has the value `name`. Start-at-login repair looks at the Run value
/// itself: the autostart plugin's `is_enabled()` is also false when the user switched Stride off
/// in Settings > Startup apps, and repairing then would override them.
pub fn login_entry_exists(subkey: &str, name: &str) -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_ANY, RegGetValueW};
    use windows::core::HSTRING;
    unsafe { RegGetValueW(HKEY_CURRENT_USER, &HSTRING::from(subkey), &HSTRING::from(name), RRF_RT_ANY, None, None, None) }
        .is_ok()
}

/// Turn start-at-login (back) on unless the user turned it off in the tray. A manual
/// reinstall with "Uninstall before installing" deletes the Run value; this repairs it.
pub fn should_enable_autostart(marker: Option<&str>, enabled: bool) -> bool {
    !enabled && marker.is_none_or(|m| m.trim() != "off")
}

#[derive(Default)]
pub struct Updates {
    pub item: OnceLock<MenuItem<Wry>>,
    found: Mutex<Option<Update>>,
    busy: AtomicBool,
    last_check: Mutex<Option<SystemTime>>,
}

/// The version of an update that is ready to install, for the panel's line.
pub fn available(app: &AppHandle) -> Option<String> {
    app.state::<Updates>().found.lock().unwrap().as_ref().map(|u| u.version.clone())
}

fn set_text(app: &AppHandle, text: &str, enabled: bool) {
    if let Some(item) = app.state::<Updates>().item.get() {
        let _ = item.set_text(text);
        let _ = item.set_enabled(enabled);
    }
}

/// Show a short result, then go back to "Check for updates".
fn flash(app: &AppHandle, text: &str) {
    set_text(app, text, true);
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(3));
        if available(&app).is_none() {
            set_text(&app, CHECK_TEXT, true);
        }
    });
}

async fn check(app: &AppHandle, by_click: bool) {
    let tray_app = app.clone();
    let result = match app
        .updater_builder()
        // No timeout by default: a request stalled by sleep or a Wi-Fi change would hold `busy`
        // (and the tray item) until Stride restarts.
        .timeout(Duration::from_secs(30))
        // The installer is started and Stride exits right away; don't leave a ghost tray icon.
        .on_before_exit(move || {
            if let Some(t) = tray_app.tray_by_id("main") {
                let _ = t.set_visible(false);
            }
        })
        .build()
    {
        Ok(updater) => updater.check().await,
        Err(e) => Err(e),
    };
    let s = app.state::<Updates>();
    match result {
        Ok(found) => {
            *s.last_check.lock().unwrap() = Some(SystemTime::now());
            match found {
                Some(u) => {
                    let text = format!("Update to {}", u.version);
                    *s.found.lock().unwrap() = Some(u); // before the text, so a pending flash can't reset it
                    set_text(app, &text, true);
                }
                None if by_click => flash(app, "Stride is up to date"),
                None => {}
            }
        }
        Err(e) => {
            eprintln!("update check failed: {e}");
            if by_click {
                flash(app, "Couldn't check for updates");
            }
        }
    }
}

/// Download and run the installer (passive). On success the plugin exits Stride and the
/// installer relaunches it; on failure the update stays stored so the next click retries.
async fn install(app: &AppHandle, mut update: Update) {
    set_text(app, "Downloading update\u{2026}", false);
    update.timeout = Some(Duration::from_secs(600)); // the check's timeout isn't carried over
    if let Err(e) = update.download_and_install(|_, _| {}, || {}).await {
        eprintln!("update failed: {e}");
        // on_before_exit hid the tray before the installer failed to start: bring it back.
        if let Some(t) = app.tray_by_id("main") {
            let _ = t.set_visible(true);
        }
        set_text(app, "Update failed: try again", true);
    }
}

/// The tray item: install the stored update, or check now. Runs off the UI thread.
pub fn clicked(app: &AppHandle) {
    if app.state::<Updates>().busy.swap(true, SeqCst) {
        flash(app, "Checking for updates…"); // the hourly check is running: say so
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let found = app.state::<Updates>().found.lock().unwrap().clone();
        match found {
            Some(u) => install(&app, u).await,
            None => check(&app, true).await,
        }
        app.state::<Updates>().busy.store(false, SeqCst);
    });
}

/// Background checks: a minute after start, then hourly asks whether a daily check is due.
pub fn start(app: AppHandle) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(60));
        loop {
            let enabled = app.state::<crate::AppState>().loaded.lock().unwrap().config.updates.check;
            let s = app.state::<Updates>();
            if !s.busy.swap(true, SeqCst) {
                let due = check_due(SystemTime::now(), *s.last_check.lock().unwrap(), enabled);
                if due && s.found.lock().unwrap().is_none() {
                    tauri::async_runtime::block_on(check(&app, false));
                }
                s.busy.store(false, SeqCst);
            }
            std::thread::sleep(Duration::from_secs(3600));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    const H: u64 = 3600;

    #[test]
    fn no_check_yet_is_due() {
        assert!(check_due(SystemTime::now(), None, true));
    }

    #[test]
    fn due_after_24h_of_wall_clock() {
        let now = SystemTime::now();
        assert!(!check_due(now, Some(now - Duration::from_secs(23 * H)), true));
        assert!(check_due(now, Some(now - Duration::from_secs(25 * H)), true));
    }

    #[test]
    fn clock_moved_backwards_is_due() {
        let now = SystemTime::now();
        assert!(check_due(now, Some(now + Duration::from_secs(H)), true));
    }

    #[test]
    fn disabled_is_never_due() {
        let now = SystemTime::now();
        assert!(!check_due(now, None, false));
        assert!(!check_due(now, Some(now - Duration::from_secs(48 * H)), false));
    }

    #[test]
    fn installed_by_installer_needs_uninstall_exe() {
        let dir = std::env::temp_dir().join(format!("stride-inst-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!installed_by_installer(&dir));
        std::fs::write(dir.join("uninstall.exe"), b"").unwrap();
        assert!(installed_by_installer(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn login_entry_is_the_run_value_itself() {
        let key = format!(r"Software\StrideTest{}", std::process::id());
        let reg = |args: &[&str]| std::process::Command::new("reg").args(args).output().unwrap().status.success();
        let full = format!(r"HKCU\{key}");
        assert!(!login_entry_exists(&key, "Stride"));
        assert!(reg(&["add", &full, "/v", "Stride", "/d", "x", "/f"]));
        assert!(login_entry_exists(&key, "Stride"));
        assert!(!login_entry_exists(&key, "Other"));
        assert!(reg(&["delete", &full, "/f"]));
    }

    #[test]
    fn autostart_repaired_unless_turned_off() {
        assert!(should_enable_autostart(None, false));
        assert!(should_enable_autostart(Some("on"), false));
        assert!(should_enable_autostart(Some(""), false)); // 0.1–0.2 wrote an empty marker
        assert!(!should_enable_autostart(Some("off"), false));
        assert!(!should_enable_autostart(Some("on"), true));
        assert!(!should_enable_autostart(None, true));
    }
}
