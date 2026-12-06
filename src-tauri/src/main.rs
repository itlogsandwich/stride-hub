// No console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod apps;
mod config;
mod hotkey;
mod paths;
mod search;
mod tray;
mod window;

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::time::{SystemTime, UNIX_EPOCH};

use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
use windows::core::w;

use config::{Loaded, Watcher};
use search::{App, History, Row};

const MIN_BUILD: u32 = 22621; // Windows 11 22H2 (spec §5.6)

struct AppState {
    index: Mutex<Vec<App>>,
    refreshing: AtomicBool,
    history: Mutex<History>,
    history_path: PathBuf,
    loaded: Mutex<Loaded>,
    watcher: Mutex<Watcher>,
    /// Pipe to the hotkey helper process; a line sets a new hotkey.
    helper: Mutex<Option<std::process::ChildStdin>>,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn windows_build() -> u32 {
    let mut v = OSVERSIONINFOW { dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32, ..Default::default() };
    // RtlGetVersion, unlike GetVersionEx, is not lied to by compatibility shims.
    let _ = unsafe { RtlGetVersion(&mut v) };
    v.dwBuildNumber
}

/// Re-scan the Apps folder in the background. The next search sees the new list, so the
/// rows never shift under the user mid-view (spec §6.4).
fn refresh_index(app: &AppHandle) {
    let state = app.state::<AppState>();
    if state.refreshing.swap(true, SeqCst) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        let exclude = state.loaded.lock().unwrap().config.behavior.exclude.clone();
        let icons = paths::cache_dir().join("icons");
        let scanned = apps::enumerate(&icons);
        // Stride's own logo for its settings row; inside the icon cache so the page may load it.
        let logo = icons.join("stride-settings.png");
        const LOGO: &[u8] = include_bytes!("../icons/64x64.png");
        if std::fs::read(&logo).ok().as_deref() != Some(LOGO) {
            let _ = std::fs::write(&logo, LOGO); // also refreshes it after a logo change
        }
        if let Some(apps) = search::filter_scan(scanned, &exclude, logo.exists().then_some(logo)) {
            *state.index.lock().unwrap() = apps;
            // The page refreshes only if it shows no rows yet (first run), never under the user.
            let _ = app.emit("index_updated", ());
        }
        state.refreshing.store(false, SeqCst);
    });
}

/// Start the hotkey helper process (see `hotkey::run_helper`), restarting it if it dies.
fn start_helper(app: &AppHandle) {
    static RESTARTS: AtomicU32 = AtomicU32::new(0);
    let state = app.state::<AppState>();
    let hotkey = state.loaded.lock().unwrap().config.hotkey.clone();
    let (fire, again) = (app.clone(), app.clone());
    let pipe = hotkey::spawn_helper(
        &hotkey,
        move || {
            let h = fire.clone();
            let _ = fire.run_on_main_thread(move || window::toggle(&h));
        },
        move || {
            // ponytail: gives up after 5 restarts; a helper that keeps dying needs a real log.
            if RESTARTS.fetch_add(1, SeqCst) < 5 {
                eprintln!("hotkey helper exited; restarting");
                std::thread::sleep(std::time::Duration::from_secs(1));
                start_helper(&again);
            }
        },
    );
    match pipe {
        Ok(p) => *state.helper.lock().unwrap() = Some(p),
        Err(e) => eprintln!("hotkey helper failed to start: {e}"),
    }
}

/// Push a (re)loaded config into the parts that live outside the page.
fn apply_config(app: &AppHandle, loaded: &Loaded) {
    if let Some(pipe) = app.state::<AppState>().helper.lock().unwrap().as_mut() {
        use std::io::Write;
        let _ = writeln!(pipe, "{}", loaded.config.hotkey);
    }
    window::apply_effects(app, loaded.config.theme.blur);
    for w in &loaded.warnings {
        eprintln!("{w}");
    }
}

/// What the page gets on every open: the config plus the user's `style.css`.
#[derive(serde::Serialize)]
struct Panel {
    #[serde(flatten)]
    loaded: Loaded,
    css: String,
}

/// Called by the page each time the panel opens: picks up config and style edits (spec §8)
/// and refreshes the app list in the background.
#[tauri::command]
fn get_config(app: AppHandle, state: State<AppState>) -> Panel {
    if let Some(fresh) = state.watcher.lock().unwrap().reload_if_changed() {
        apply_config(&app, &fresh);
        *state.loaded.lock().unwrap() = fresh;
    }
    refresh_index(&app);
    let css = config::read_style(&paths::config_dir());
    Panel { loaded: state.loaded.lock().unwrap().clone(), css }
}

#[tauri::command]
fn search(query: String, state: State<AppState>) -> Vec<Row> {
    let limit = state.loaded.lock().unwrap().config.behavior.max_results;
    let index = state.index.lock().unwrap();
    let history = state.history.lock().unwrap();
    search::rank(&index, &query, &history, now(), limit).into_iter().map(Row::from).collect()
}

// async: runs off the main thread, so a slow shell launch never freezes the panel.
#[tauri::command(async)]
fn launch(id: String, app: AppHandle, state: State<AppState>) -> Result<(), String> {
    if id == search::SETTINGS_ID {
        // Checked before the index lookup, so `,` works even before the first scan finishes.
        let config = paths::config_dir().join("config.toml");
        apps::shell_open(&config.to_string_lossy()).map_err(|_| "Couldn't open config.toml".to_string())?;
    } else {
        let name = state.index.lock().unwrap().iter().find(|a| a.id == id).map(|a| a.name.clone());
        let name = name.ok_or_else(|| "That app is no longer installed".to_string())?;
        apps::shell_open(&format!("shell:AppsFolder\\{id}")).map_err(|_| format!("Couldn't open {name}"))?;
    }
    // Opening settings isn't a launch; counting it would push real apps down the list.
    if id != search::SETTINGS_ID {
        let mut history = state.history.lock().unwrap();
        history.record(&id, now());
        history.save(&state.history_path);
    }
    window::hide(&app);
    Ok(())
}

#[tauri::command]
fn hide(app: AppHandle) {
    window::hide(&app);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--hotkey-helper") {
        hotkey::run_helper(args.get(2).map(String::as_str).unwrap_or("win+space"));
    }
    if windows_build() < MIN_BUILD {
        unsafe { MessageBoxW(None, w!("Requires Windows 11 22H2 or later."), w!("Stride"), MB_OK | MB_ICONERROR) };
        return;
    }
    tauri::Builder::default()
        // Must be first: a second launch just opens the running launcher.
        .plugin(tauri_plugin_single_instance::init(|app, _, _| window::show(app)))
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, None))
        .invoke_handler(tauri::generate_handler![get_config, search, launch, hide])
        .setup(|app| {
            let config_path = paths::config_dir().join("config.toml");
            let (loaded, _) = config::load_or_create(&config_path);
            let history_path = paths::config_dir().join("history.json");
            app.manage(AppState {
                index: Mutex::new(Vec::new()),
                refreshing: AtomicBool::new(false),
                history: Mutex::new(History::load(&history_path)),
                history_path,
                loaded: Mutex::new(loaded.clone()),
                watcher: Mutex::new(Watcher::new(config_path)),
                helper: Mutex::new(None),
            });
            let handle = app.handle().clone();
            start_helper(&handle);
            apply_config(&handle, &loaded);
            refresh_index(&handle);
            tray::create(&handle)?;
            // Start at login is on by default (spec §10): set once, then the tray toggle owns it.
            // Dev builds skip it so target\debug never lands in the login items.
            let marker = paths::config_dir().join(".autostart-set");
            if !cfg!(debug_assertions) && !marker.exists() {
                let _ = app.autolaunch().enable();
                let _ = std::fs::write(&marker, "");
            }
            Ok(())
        })
        .on_window_event(|w, event| {
            if let WindowEvent::Focused(false) = event {
                window::hide_if_focus_left(w.app_handle());
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running the launcher");
}
