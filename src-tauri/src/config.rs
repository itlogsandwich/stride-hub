use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use toml::{Table, Value};

/// The owner's defaults, with a comment on every setting (spec §8). `Config::default()` is
/// parsed from this text, so the file written on first run and the built-in values can't drift.
pub const DEFAULT_TOML: &str = include_str!("../default-config.toml");

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Insert,
    Normal,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all(serialize = "camelCase"))]
pub struct Config {
    pub hotkey: String,
    pub start_mode: Mode,
    pub behavior: Behavior,
    pub keys: Keys,
    pub theme: Theme,
    pub search: Search,
    pub updates: Updates,
    pub run: Run,
    pub files: Files,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all(serialize = "camelCase"))]
pub struct Files {
    /// Searched with "/", on top of Desktop, Documents, Downloads, Pictures, Music and Videos.
    pub folders: Vec<String>,
    /// Folder names never searched, anywhere.
    pub skip: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all(serialize = "camelCase"))]
pub struct Run {
    /// The shell Ctrl+Enter runs a `>` command in: cmd, powershell or pwsh.
    pub shell: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all(serialize = "camelCase"))]
pub struct Updates {
    /// Check GitHub for a newer Stride once a day (installer copies only).
    pub check: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all(serialize = "camelCase"))]
pub struct Search {
    /// Web search URL with `{}` for the query; "" turns the web row off.
    pub web: String,
    /// `yt cats` searches YouTube: keyword (lowercase) → URL with `{}` (plan 0.4 §4.4).
    pub shortcuts: std::collections::BTreeMap<String, String>,
}

fn valid_web_template(t: &str) -> bool {
    (t.starts_with("https://") || t.starts_with("http://")) && t.contains("{}")
}

/// The user's `[search.shortcuts]` over the defaults, entry by entry: `""` removes a built-in,
/// a bad entry is dropped on its own with an error, and new keywords are never "unknown".
fn apply_shortcuts(map: &mut std::collections::BTreeMap<String, String>, user: &Value, errors: &mut Vec<String>) {
    let Some(table) = user.as_table() else {
        errors.push("config.toml [search.shortcuts] must be a table of keyword = \"URL\" (using defaults)".into());
        return;
    };
    for (k, v) in table {
        let key = k.to_lowercase();
        let bad_key = key.is_empty() || key == "w" || key.contains([' ', ':']) || key.starts_with(['>', '=', '/']);
        match v.as_str() {
            Some("") if !bad_key => {
                map.remove(&key);
            }
            Some(url) if !bad_key && valid_web_template(url) => {
                map.insert(key, url.to_string());
            }
            _ => errors.push(format!(
                "config.toml [search.shortcuts] {k}: needs a one-word keyword (not w, no : or spaces) and an http(s):// URL containing {{}} (ignored)"
            )),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all(serialize = "camelCase"))]
pub struct Behavior {
    pub max_results: usize,
    pub show_hints: bool,
    pub exclude: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all(serialize = "camelCase"))]
pub struct Keys {
    pub normal_sequence: String,
    pub sequence_timeout_ms: u64,
    pub insert: HashMap<String, Vec<String>>,
    pub normal: HashMap<String, Vec<String>>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all(serialize = "camelCase"))]
pub struct Theme {
    pub width: u32,
    pub radius: u32,
    pub blur: bool,
    pub opacity: f64,
    pub background: String,
    pub text: String,
    pub muted: String,
    pub selected: String,
    pub insert_accent: String,
    pub normal_accent: String,
    pub font: String,
    pub mono_font: String,
    pub query_size: u32,
}

/// A config plus what went wrong reading it. This is also what `get_config` sends the UI.
#[derive(Serialize, Clone, Debug)]
pub struct Loaded {
    pub config: Config,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

impl Default for Config {
    fn default() -> Config {
        toml::from_str(DEFAULT_TOML).expect("embedded default-config.toml is valid")
    }
}

/// Overlay `user` onto `default`, warning about keys the defaults don't have.
fn merge(default: &Value, user: &Value, path: &str, warnings: &mut Vec<String>) -> Value {
    match (default, user) {
        (Value::Table(d), Value::Table(u)) => {
            let mut out = d.clone();
            for (k, v) in u {
                let p = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
                match d.get(k) {
                    Some(dv) => {
                        out.insert(k.clone(), merge(dv, v, &p, warnings));
                    }
                    None => warnings.push(format!("config.toml: unknown setting `{p}` ignored")),
                }
            }
            Value::Table(out)
        }
        _ => user.clone(),
    }
}

fn range<T: PartialOrd + std::fmt::Display>(name: &str, v: T, lo: T, hi: T) -> Result<(), String> {
    if v < lo || v > hi { Err(format!("{name} must be {lo}-{hi}")) } else { Ok(()) }
}

/// Read one top-level part; a wrong type or value resets only that part (spec §8).
fn part<T: DeserializeOwned>(
    name: &str,
    defaults: &Table,
    user: &Table,
    warnings: &mut Vec<String>,
    errors: &mut Vec<String>,
    check: impl Fn(&T) -> Result<(), String>,
) -> Option<T> {
    let user_value = user.get(name)?;
    let merged = merge(&defaults[name], user_value, name, warnings);
    let label = if defaults[name].is_table() { format!("[{name}]") } else { name.to_string() };
    match merged.try_into::<T>().map_err(|e| e.to_string()).and_then(|v| check(&v).map(|_| v)) {
        Ok(v) => Some(v),
        Err(e) => {
            errors.push(format!("config.toml {label}: {} (using defaults)", e.lines().next().unwrap_or("").trim()));
            None
        }
    }
}

pub fn parse(text: &str) -> Loaded {
    let mut config = Config::default();
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let mut user: Table = match toml::from_str(text) {
        Ok(t) => t,
        Err(e) => {
            let line = e.span().map(|s| text[..s.start].matches('\n').count() + 1).unwrap_or(1);
            errors.push(format!("config.toml line {line}: {} (using defaults)", e.message().trim()));
            return Loaded { config, errors, warnings };
        }
    };
    let defaults: Table = toml::from_str(DEFAULT_TOML).expect("embedded default-config.toml is valid");
    for k in user.keys().filter(|k| !defaults.contains_key(*k)) {
        warnings.push(format!("config.toml: unknown setting `{k}` ignored"));
    }
    let (w, e) = (&mut warnings, &mut errors);
    if let Some(v) = part("hotkey", &defaults, &user, w, e, |h: &String| crate::hotkey::parse(h).map(|_| ())) {
        config.hotkey = v;
    }
    if let Some(v) = part("start_mode", &defaults, &user, w, e, |_: &Mode| Ok(())) {
        config.start_mode = v;
    }
    if let Some(v) = part("behavior", &defaults, &user, w, e, |b: &Behavior| range("max_results", b.max_results, 1, 20)) {
        config.behavior = v;
    }
    if let Some(v) = part("keys", &defaults, &user, w, e, |k: &Keys| {
        range("normal_sequence length", k.normal_sequence.chars().count(), 1, 4)?;
        range("sequence_timeout_ms", k.sequence_timeout_ms, 50, 2000)
    }) {
        config.keys = v;
    }
    if let Some(v) = part("theme", &defaults, &user, w, e, |t: &Theme| {
        range("width", t.width, 300, 1600)?;
        range("opacity", t.opacity, 0.0, 1.0)
    }) {
        config.theme = v;
    }
    // Shortcuts are checked one by one below, so one bad entry never resets `web`.
    let user_shortcuts = user.get_mut("search").and_then(Value::as_table_mut).and_then(|t| t.remove("shortcuts"));
    let (w, e) = (&mut warnings, &mut errors);
    if let Some(v) = part("search", &defaults, &user, w, e, |s: &Search| {
        let ok = s.web.is_empty() || valid_web_template(&s.web);
        if ok { Ok(()) } else { Err("web must be an http(s):// URL containing {}, or \"\" to turn it off".into()) }
    }) {
        config.search = v;
    }
    if let Some(v) = user_shortcuts {
        apply_shortcuts(&mut config.search.shortcuts, &v, &mut errors);
    }
    let (w, e) = (&mut warnings, &mut errors);
    if let Some(v) = part("updates", &defaults, &user, w, e, |_: &Updates| Ok(())) {
        config.updates = v;
    }
    if let Some(v) = part("files", &defaults, &user, w, e, |_: &Files| Ok(())) {
        config.files = v;
    }
    if let Some(v) = part("run", &defaults, &user, w, e, |r: &Run| {
        if ["cmd", "powershell", "pwsh"].contains(&r.shell.as_str()) { Ok(()) } else { Err("shell must be cmd, powershell or pwsh".into()) }
    }) {
        config.run = v;
    }
    Loaded { config, errors, warnings }
}

fn read(path: &Path) -> Loaded {
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text),
        Err(e) => Loaded { config: Config::default(), errors: vec![format!("config.toml: can't read it ({e}); using defaults")], warnings: vec![] },
    }
}

/// The user's optional `style.css` next to config.toml, applied over Stride's own styles.
/// Missing or unreadable means no custom styles; CSS can only change looks, never break Stride.
pub fn read_style(dir: &Path) -> String {
    let css = std::fs::read_to_string(dir.join("style.css")).unwrap_or_default();
    css.strip_prefix('\u{feff}').map(str::to_string).unwrap_or(css)
}

/// Load the config, writing the commented defaults first if the file doesn't exist.
/// The bool is true when the file was just created (first run).
pub fn load_or_create(path: &Path) -> (Loaded, bool) {
    let created = !path.exists() && std::fs::write(path, DEFAULT_TOML).is_ok();
    (read(path), created)
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Reloads the file when its modified time changes; checked each time the panel opens.
pub struct Watcher {
    path: PathBuf,
    mtime: Option<SystemTime>,
}

impl Watcher {
    pub fn new(path: PathBuf) -> Watcher {
        let mtime = modified(&path);
        Watcher { path, mtime }
    }

    pub fn reload_if_changed(&mut self) -> Option<Loaded> {
        let now = modified(&self.path);
        if now == self.mtime {
            return None;
        }
        self.mtime = now;
        Some(read(&self.path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_defaults_parse_clean() {
        let l = parse(DEFAULT_TOML);
        assert!(l.errors.is_empty(), "{:?}", l.errors);
        assert!(l.warnings.is_empty(), "{:?}", l.warnings);
        assert_eq!(l.config.behavior.max_results, 8);
        assert_eq!(l.config.keys.normal_sequence, "jk");
        assert_eq!(l.config.keys.sequence_timeout_ms, 300);
        assert_eq!(l.config.hotkey, "win+space");
        assert_eq!(l.config.start_mode, Mode::Insert);
        assert_eq!(l.config.keys.normal["open"], ["l", "Right", "Enter"]);
        assert_eq!(l.config.keys.normal["settings"], [","]);
        assert!(l.config.theme.blur);
    }

    #[test]
    fn defaults_include_web_template() {
        assert_eq!(parse(DEFAULT_TOML).config.search.web, "https://www.google.com/search?q={}");
    }

    #[test]
    fn web_template_must_be_http_with_placeholder() {
        for t in ["[search]
web = \"ftp://x/{}\"", "[search]
web = \"https://example.com/?q=\"", "[search]
web = \"notepad {}\""] {
            let l = parse(t);
            assert_eq!(l.config.search.web, "https://www.google.com/search?q={}", "{t}");
            assert!(l.errors[0].contains("search"), "{t}: {:?}", l.errors);
        }
        let ok = parse("[search]
web = \"https://duckduckgo.com/?q={}\"");
        assert!(ok.errors.is_empty());
        assert_eq!(ok.config.search.web, "https://duckduckgo.com/?q={}");
    }

    #[test]
    fn empty_web_template_turns_row_off() {
        let l = parse("[search]
web = \"\"");
        assert!(l.errors.is_empty(), "{:?}", l.errors);
        assert_eq!(l.config.search.web, "");
    }

    #[test]
    fn old_config_gets_search_section() {
        let l = parse("[theme]
width = 600
");
        assert!(l.errors.is_empty() && l.warnings.is_empty());
        assert_eq!(l.config.search.web, "https://www.google.com/search?q={}");
    }

    #[test]
    fn config_updates_section_defaults_and_old_files() {
        assert!(parse(DEFAULT_TOML).config.updates.check);
        let old = parse("[theme]
width = 600
");
        assert!(old.errors.is_empty() && old.warnings.is_empty());
        assert!(old.config.updates.check);
        let off = parse("[updates]
check = false
");
        assert!(off.errors.is_empty(), "{:?}", off.errors);
        assert!(!off.config.updates.check);
        let bad = parse("[updates]
check = \"no\"
");
        assert!(bad.config.updates.check);
        assert!(bad.errors[0].contains("updates"), "{:?}", bad.errors);
    }

    #[test]
    fn run_shell_validated() {
        assert_eq!(parse(DEFAULT_TOML).config.run.shell, "cmd");
        let ok = parse("[run]
shell = \"pwsh\"
");
        assert!(ok.errors.is_empty(), "{:?}", ok.errors);
        assert_eq!(ok.config.run.shell, "pwsh");
        let bad = parse("[run]
shell = \"bash\"
");
        assert_eq!(bad.config.run.shell, "cmd");
        assert!(bad.errors[0].contains("run"), "{:?}", bad.errors);
    }

    #[test]
    fn shortcuts_defaults_user_added_and_removed() {
        assert!(parse(DEFAULT_TOML).config.search.shortcuts.contains_key("yt"));
        let l = parse("[search.shortcuts]
DDG = \"https://duckduckgo.com/?q={}\"
yt = \"\"
");
        assert!(l.errors.is_empty() && l.warnings.is_empty(), "{:?} {:?}", l.errors, l.warnings);
        let s = &l.config.search.shortcuts;
        assert!(s.contains_key("ddg") && !s.contains_key("yt") && s.contains_key("gh"), "{s:?}");
        assert_eq!(l.config.search.web, "https://www.google.com/search?q={}");
    }

    #[test]
    fn bad_shortcut_dropped_alone() {
        let l = parse("[search]
web = \"https://duckduckgo.com/?q={}\"
[search.shortcuts]
bad = \"ftp://x/{}\"
\"a:b\" = \"https://x.test/?q={}\"
w = \"https://x.test/?q={}\"
ok = \"https://ok.test/?q={}\"
");
        let s = &l.config.search.shortcuts;
        assert!(s.contains_key("ok") && !s.contains_key("bad") && !s.contains_key("a:b") && !s.contains_key("w"), "{s:?}");
        assert_eq!(l.errors.len(), 3, "{:?}", l.errors);
        assert!(l.errors.iter().any(|e| e.contains("bad")), "{:?}", l.errors);
        assert_eq!(l.config.search.web, "https://duckduckgo.com/?q={}", "a bad shortcut never resets web");
    }

    #[test]
    fn empty_file_is_all_defaults() {
        let l = parse("");
        assert!(l.errors.is_empty());
        assert_eq!(l.config.theme.width, 580);
        assert_eq!(l.config.behavior.exclude, ["Uninstall*"]);
    }

    #[test]
    fn partial_section_keeps_other_defaults() {
        let l = parse("[theme]\nwidth = 700\n");
        assert!(l.errors.is_empty());
        assert_eq!(l.config.theme.width, 700);
        assert_eq!(l.config.theme.radius, 16);
    }

    #[test]
    fn partial_key_map_keeps_other_actions() {
        let l = parse("[keys.normal]\ndown = [\"n\"]\n");
        assert!(l.errors.is_empty());
        assert_eq!(l.config.keys.normal["down"], ["n"]);
        assert_eq!(l.config.keys.normal["up"], ["k", "Up"]);
    }

    // 0.1.0 config files have no `settings` key; it comes from the defaults.
    #[test]
    fn old_config_without_settings_key_gets_default() {
        let l = parse("[keys.normal]
down = [\"j\"]
");
        assert!(l.errors.is_empty() && l.warnings.is_empty(), "{:?} {:?}", l.errors, l.warnings);
        assert_eq!(l.config.keys.normal["settings"], [","]);
    }

    #[test]
    fn syntax_error_gives_defaults_and_line() {
        let l = parse("[theme\nwidth = 1");
        assert_eq!(l.config.theme.width, 580);
        assert_eq!(l.errors.len(), 1);
        assert!(l.errors[0].contains("line 1"), "{}", l.errors[0]);
    }

    #[test]
    fn bad_value_resets_only_its_section() {
        let l = parse("[theme]\nwidth = \"wide\"\n[behavior]\nmax_results = 5\n");
        assert_eq!(l.config.theme.width, 580);
        assert_eq!(l.config.behavior.max_results, 5);
        assert_eq!(l.errors.len(), 1);
        assert!(l.errors[0].contains("theme"), "{}", l.errors[0]);
    }

    #[test]
    fn out_of_range_values_rejected() {
        for t in [
            "[behavior]\nmax_results = 0",
            "[theme]\nopacity = 1.5",
            "[keys]\nsequence_timeout_ms = 10",
            "[theme]\nwidth = 100",
            "[keys]\nnormal_sequence = \"\"",
        ] {
            let l = parse(t);
            assert!(!l.errors.is_empty(), "{t}");
            assert_eq!(l.config.behavior.max_results, 8, "{t}");
        }
    }

    #[test]
    fn bad_start_mode_falls_back() {
        let l = parse("start_mode = \"visual\"");
        assert_eq!(l.config.start_mode, Mode::Insert);
        assert!(l.errors[0].contains("start_mode"), "{}", l.errors[0]);
    }

    #[test]
    fn bad_hotkey_falls_back() {
        let l = parse("hotkey = \"win+banana\"");
        assert_eq!(l.config.hotkey, "win+space");
        assert!(l.errors[0].contains("hotkey"), "{}", l.errors[0]);
    }

    #[test]
    fn unknown_keys_are_warnings() {
        let l = parse("colour = 1\n[theme]\nwdth = 3\n");
        assert!(l.errors.is_empty(), "{:?}", l.errors);
        assert_eq!(l.warnings.len(), 2, "{:?}", l.warnings);
    }

    #[test]
    fn utf8_bom_is_accepted() {
        let l = parse("\u{feff}[theme]\nwidth = 600\n");
        assert!(l.errors.is_empty(), "{:?}", l.errors);
        assert_eq!(l.config.theme.width, 600);
    }

    #[test]
    fn read_style_missing_or_present() {
        let dir = std::env::temp_dir().join(format!("stride-style-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(read_style(&dir), "");
        std::fs::write(dir.join("style.css"), ".row { padding: 12px }").unwrap();
        assert_eq!(read_style(&dir), ".row { padding: 12px }");
        // Notepad's "UTF-8 with BOM": the BOM would glue onto the first selector and break it.
        std::fs::write(dir.join("style.css"), "\u{feff}.row { padding: 12px }").unwrap();
        assert_eq!(read_style(&dir), ".row { padding: 12px }");
        std::fs::write(dir.join("style.css"), [0xff, 0xfe, 0x00]).unwrap(); // not UTF-8
        assert_eq!(read_style(&dir), "");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_or_create_writes_defaults_once() {
        let dir = std::env::temp_dir().join(format!("wah-config-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let (l, created) = load_or_create(&path);
        assert!(created);
        assert!(l.errors.is_empty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), DEFAULT_TOML);
        let (_, created_again) = load_or_create(&path);
        assert!(!created_again);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn watcher_reloads_only_after_change() {
        let dir = std::env::temp_dir().join(format!("wah-watch-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "[theme]\nwidth = 600\n").unwrap();
        let mut w = Watcher::new(path.clone());
        assert!(w.reload_if_changed().is_none());
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&path, "[theme]\nwidth = 640\n").unwrap();
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(2)).unwrap();
        assert_eq!(w.reload_if_changed().unwrap().config.theme.width, 640);
        assert!(w.reload_if_changed().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
