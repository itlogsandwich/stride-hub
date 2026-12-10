// No console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod apps;
mod calc;
mod config;
mod files;
mod hotkey;
mod paths;
mod query;
mod search;
mod tray;
mod units;
mod update;
mod window;
mod wins;

use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::time::{SystemTime, UNIX_EPOCH};

use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
use windows::core::w;

use config::{Loaded, Watcher};
use files::{FileHit, FileSearch};
use query::Id;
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
        }
        // Cleared first and emitted after every scan, so a failed first scan turns "Finding
        // your apps…" into "No apps found". The page refreshes only if it shows no rows.
        state.refreshing.store(false, SeqCst);
        let _ = app.emit("index_updated", ());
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
    #[serde(rename = "updateAvailable")]
    update_available: Option<String>,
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
    let mut loaded = state.loaded.lock().unwrap().clone();
    // Folders file search will skip (network, relative): said once per open, like config errors.
    loaded.warnings.extend(files::known_roots(&loaded.config.files.folders).1);
    Panel { loaded, css, update_available: update::available(&app) }
}

/// `%VAR%` → its value, like Win+R. Unknown variables stay as typed.
fn expand_env(text: &str) -> String {
    use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
    let src = windows::core::HSTRING::from(text);
    let mut buf = vec![0u16; 32_768];
    let n = unsafe { ExpandEnvironmentStringsW(&src, Some(&mut buf)) } as usize;
    if n == 0 || n > buf.len() {
        return text.to_string();
    }
    String::from_utf16_lossy(&buf[..n - 1]) // n counts the terminating NUL
}

/// Icons for programs seen in window mode, extracted once each on a background thread.
/// `exe`: a program's path, or `ext:pdf` / `ext:<folder>` for a kind of file (file search).
/// `icon_only`: no content thumbnails (file search).
fn request_icon(exe: String, icons: PathBuf, icon_only: bool) {
    // Programs being extracted, or that failed: each is tried once per run of Stride.
    static TRIED: Mutex<Vec<String>> = Mutex::new(Vec::new());
    if !remember_tried(&mut TRIED.lock().unwrap(), &exe) {
        return;
    }
    std::thread::spawn(move || {
        // Done only if the cache file is fresh now: a failed refresh keeps the exe here, so it
        // isn't retried on every keystroke.
        let made = match exe.strip_prefix("ext:") {
            Some(ext) => apps::extension_icon(ext, &icons),
            None => apps::icon_for_path(&exe, &icons, icon_only),
        };
        let fresh = made
            .and_then(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
            .is_some_and(|m| !apps::icon_is_stale(m, SystemTime::now()));
        if fresh {
            TRIED.lock().unwrap().retain(|e| *e != exe);
        }
    });
}

/// Add `exe` to the tried list; false if it's already there. Capped at 500, oldest out, so a
/// long-running Stride can't grow it without bound.
fn remember_tried(tried: &mut Vec<String>, exe: &str) -> bool {
    if tried.iter().any(|e| e == exe) {
        return false;
    }
    if tried.len() >= 500 {
        tried.remove(0);
    }
    tried.push(exe.to_string());
    true
}

/// The open windows as rows: the one the user came from first (plan 0.2 §1.4).
fn window_rows(state: &AppState) -> Vec<Row> {
    let icons = paths::cache_dir().join("icons");
    let listed = wins::list();
    let index = state.index.lock().unwrap();
    listed
        .into_iter()
        .map(|w| {
            // Store apps and apps with an app ID reuse the index's name and icon.
            let app = w.app_id.as_ref().and_then(|id| index.iter().find(|a| &a.id == id));
            let icon = app.and_then(|a| a.icon.clone()).or_else(|| {
                let cached = apps::icon_path(&w.exe, &icons);
                let modified = std::fs::metadata(&cached).and_then(|m| m.modified()).ok();
                // Missing or a week old: extract in the background; a stale icon still shows now.
                if !w.exe.is_empty() && modified.is_none_or(|m| apps::icon_is_stale(m, SystemTime::now())) {
                    request_icon(w.exe.clone(), icons.clone(), false); // shows from the next keystroke
                }
                modified.map(|_| cached)
            });
            Row {
                id: format!("win:{}:{}", w.hwnd, w.pid),
                detail: wins::detail_for(&w.exe, app.map(|a| a.name.as_str())),
                name: w.title,
                icon: icon.map(|p| p.to_string_lossy().into_owned()),
                kind: "window",
            }
        })
        .collect()
}

/// What the page gets for a query: which route it took (for labels) and the rows.
#[derive(serde::Serialize)]
struct SearchResult {
    route: &'static str,
    rows: Vec<Row>,
    /// The first app scan is still running: the page says "Finding your apps…" (or, for
    /// files, "Searching your files…").
    loading: bool,
    /// File search hit its 100,000-name cap: the count says the list is partial.
    capped: bool,
}

/// The icon for a file row: a program's, shortcut's or icon file's own icon, else the icon for
/// its kind of file. Only an icon already cached is returned; anything missing or a week old
/// is extracted in the background, so a keystroke never waits (plan 0.4 A9).
fn file_icon(hit: &FileHit, icons: &Path) -> Option<String> {
    let ext = Path::new(&hit.name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    // Own icons only for local, downloaded files: reading a cloud-only file would download it.
    let own = !hit.dir
        && ["exe", "lnk", "ico", "url"].contains(&ext.as_str())
        && std::fs::metadata(&hit.path).is_ok_and(|m| !apps::skip_target(&hit.path, m.file_attributes()));
    let key = if own { hit.path.clone() } else if hit.dir { "ext:<folder>".into() } else { format!("ext:{ext}") };
    let cached = apps::icon_path(&key, icons);
    let modified = std::fs::metadata(&cached).and_then(|m| m.modified()).ok();
    if modified.is_none_or(|m| apps::icon_is_stale(m, SystemTime::now())) {
        request_icon(key, icons.to_path_buf(), true);
    }
    modified.map(|_| cached.to_string_lossy().into_owned())
}

/// Rows for a `/` search, plus (capped, loading). A lone `/` never touches file search, so it
/// builds nothing and starts no thread (plan 0.4 A10).
fn file_rows(fs: &Arc<FileSearch>, q: &str, cfg: &config::Files, max: usize, on_built: impl FnOnce() + Send + 'static) -> (Vec<Row>, bool, bool) {
    if files::is_blank(q) {
        return (Vec::new(), false, false);
    }
    let (roots, _) = files::known_roots(&cfg.folders);
    let answer = fs.query(q, &roots, &cfg.skip, max, on_built);
    let icons = paths::cache_dir().join("icons");
    let profile = std::env::var("USERPROFILE").unwrap_or_default();
    let rows = answer
        .hits
        .iter()
        .map(|h| Row {
            id: format!("file:{}", h.path),
            name: h.name.clone(),
            detail: files::parent_label(&h.path, &profile),
            icon: file_icon(h, &icons),
            kind: "file",
        })
        .collect();
    (rows, answer.capped, answer.loading)
}

// async: listing windows does real work per keystroke; it must never block the panel.
#[tauri::command(async)]
fn search(query: String, app: AppHandle, state: State<AppState>, files: State<Arc<FileSearch>>) -> SearchResult {
    let route = query::route(&query);
    let (max, web, shortcuts) = {
        let loaded = state.loaded.lock().unwrap();
        let search = &loaded.config.search;
        (loaded.config.behavior.max_results, search.web.clone(), search.shortcuts.clone())
    };
    let (mut loading, mut capped) = (false, false);
    let apps = match &route {
        query::Route::Files(q) => {
            let cfg = state.loaded.lock().unwrap().config.files.clone();
            let emit = move || {
                let _ = app.emit("index_updated", ()); // fills a "Searching your files…" panel
            };
            let (rows, c, l) = file_rows(&files, q, &cfg, max, emit);
            (capped, loading) = (c, l);
            rows
        }
        query::Route::Apps(q) => {
            let index = state.index.lock().unwrap();
            loading = index.is_empty() && state.refreshing.load(SeqCst);
            let history = state.history.lock().unwrap();
            search::rank(&index, q, &history, now(), max).into_iter().map(Row::from).collect()
        }
        _ => Vec::new(),
    };
    let windows = match &route {
        query::Route::Windows(_) => window_rows(&state),
        _ => Vec::new(),
    };
    let commands = match &route {
        query::Route::Command(_) => state.history.lock().unwrap().commands.clone(),
        _ => Vec::new(),
    };
    SearchResult { route: route.name(), rows: query::assemble(&route, apps, &web, &shortcuts, windows, &commands, max), loading, capped }
}

// async: runs off the main thread, so a slow shell launch never freezes the panel.
#[tauri::command(async)]
/// `alt`: the second action (Ctrl+Enter). Rows without one do what Enter does.
fn launch(id: String, alt: Option<bool>, app: AppHandle, state: State<AppState>) -> Result<(), String> {
    let alt = alt.unwrap_or(false);
    match query::parse_id(&id).ok_or_else(|| "That can't be opened".to_string())? {
        // Checked before any index lookup, so `,` works even before the first scan finishes.
        Id::Settings => {
            let config = paths::config_dir().join("config.toml");
            apps::shell_open(&config.to_string_lossy()).map_err(|_| "Couldn't open config.toml".to_string())?;
        }
        Id::App(id) => {
            let name = state.index.lock().unwrap().iter().find(|a| a.id == id).map(|a| a.name.clone());
            let name = name.ok_or_else(|| "That app is no longer installed".to_string())?;
            apps::shell_open(&format!(r"shell:AppsFolder\{id}")).map_err(|_| format!("Couldn't open {name}"))?;
            let mut history = state.history.lock().unwrap();
            history.record(&id, now());
            history.save(&state.history_path);
        }
        // The URL is rebuilt from the config template; the page only supplies the words.
        Id::Web(q) => {
            let template = state.loaded.lock().unwrap().config.search.web.clone();
            if template.is_empty() {
                return Err("Web search is turned off in config.toml".into());
            }
            apps::shell_open(&query::web_url(&template, &q)).map_err(|_| "Couldn't open your browser".to_string())?;
        }
        // Only what file search just showed may be opened; file opens aren't kept in history.
        Id::File(path) => {
            if !app.state::<Arc<FileSearch>>().allowed(&path) {
                return Err("That file isn't in your search anymore".into());
            }
            if alt { apps::reveal(&path)? } else { apps::shell_open(&path).map_err(|_| format!("Couldn't open {path}"))? }
        }
        Id::Site { key, q } => {
            let template = state.loaded.lock().unwrap().config.search.shortcuts.get(&key).cloned();
            let template = template.ok_or_else(|| "That shortcut is gone".to_string())?;
            apps::shell_open(&query::web_url(&template, &q)).map_err(|_| "Couldn't open your browser".to_string())?;
        }
        Id::Window { hwnd, pid } => wins::switch_to(hwnd, pid)?,
        Id::Command(typed) => {
            // Run with no lock held: a UAC prompt or a slow network path must not freeze search.
            let record = if alt {
                // In a terminal that stays open, so the output can be read (plan 0.4 §4.2).
                let shell = state.loaded.lock().unwrap().config.run.shell.clone();
                let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
                let expanded = expand_env(&typed);
                if expanded.trim().is_empty() {
                    return Err("Type a command to run".into());
                }
                let (program, args) = query::terminal_command(&shell, expanded.trim(), &root);
                apps::run_command(&program, &args).map_err(|_| format!("Couldn't open {shell}"))?;
                typed.trim().to_string()
            } else {
                let exists = |p: &str| std::path::Path::new(p).exists();
                query::run_recorded(&typed, expand_env, exists, apps::run_command)?
            };
            let mut history = state.history.lock().unwrap();
            history.record_command(&record);
            history.save(&state.history_path);
        }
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
        .plugin(tauri_plugin_updater::Builder::new().build())
        .invoke_handler(tauri::generate_handler![get_config, search, launch, hide])
        .setup(|app| {
            let config_path = paths::config_dir().join("config.toml");
            let (loaded, _) = config::load_or_create(&config_path);
            let history_path = paths::config_dir().join("history.json");
            app.manage(Arc::new(FileSearch::new(files::IDLE, std::time::Duration::ZERO)));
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
            app.manage(update::Updates::default());
            let installed = std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(update::installed_by_installer))
                .unwrap_or(false);
            // Start at login is on by default (spec §10) and repaired if a reinstall removed the
            // Run value, unless the tray toggle turned it off. Before the tray, so its checkmark
            // shows the result. Dev builds skip it so target\debug never lands in the login items.
            let marker = paths::config_dir().join(".autostart-set");
            let present = update::login_entry_exists(r"Software\Microsoft\Windows\CurrentVersion\Run", &app.package_info().name);
            if !cfg!(debug_assertions)
                && update::should_enable_autostart(std::fs::read_to_string(&marker).ok().as_deref(), present)
                && app.autolaunch().enable().is_ok()
            {
                let _ = std::fs::write(&marker, "on");
            }
            tray::create(&handle, installed)?;
            if installed {
                update::start(handle.clone());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lone_slash_never_touches_file_search() {
        let fs = Arc::new(FileSearch::new(std::time::Duration::from_millis(10), std::time::Duration::ZERO));
        let cfg = config::parse(config::DEFAULT_TOML).config.files;
        for q in ["", "/", r" / \ "] {
            let (rows, capped, loading) = file_rows(&fs, q, &cfg, 8, || {});
            assert!(rows.is_empty() && !capped && !loading, "{q}");
        }
        assert!(!fs.has_list() && !fs.building.load(SeqCst) && !fs.dropper.load(SeqCst));
    }

    #[test]
    fn tried_list_is_capped() {
        let mut tried = Vec::new();
        for i in 0..501 {
            assert!(remember_tried(&mut tried, &format!("p{i}")));
        }
        assert_eq!(tried.len(), 500);
        assert!(!tried.contains(&"p0".to_string()));
        assert!(!remember_tried(&mut tried, "p500"));
    }
}
