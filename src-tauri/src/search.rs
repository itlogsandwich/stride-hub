use std::collections::HashMap;
use std::path::{Path, PathBuf};

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config as MatcherConfig, Matcher, Utf32Str};
use serde::{Deserialize, Serialize};

/// One launchable entry from the shell's Apps folder.
#[derive(Clone, Debug)]
pub struct App {
    /// Shell parsing name: an AUMID for Store apps, a path or known-folder id for desktop apps.
    pub id: String,
    pub name: String,
    pub detail: String,
    pub icon: Option<PathBuf>,
}

/// What the UI receives for each result row.
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub id: String,
    pub name: String,
    pub detail: String,
    pub icon: Option<String>,
}

impl From<&App> for Row {
    fn from(a: &App) -> Row {
        Row { id: a.id.clone(), name: a.name.clone(), detail: a.detail.clone(), icon: a.icon.as_ref().map(|p| p.to_string_lossy().into_owned()) }
    }
}

/// Case-insensitive glob where `*` matches any run of characters (used for `behavior.exclude`).
pub fn wildcard(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let (mut pi, mut ti) = (0, 0);
    let mut star: Option<(usize, usize)> = None; // (pattern index after *, text index it matched from)
    while ti < t.len() {
        if pi < p.len() && p[pi] == '*' {
            star = Some((pi + 1, ti));
            pi += 1;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some((sp, st)) = star {
            pi = sp;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default)]
pub struct Entry {
    pub count: u32,
    /// Unix seconds of the latest launch.
    pub last: u64,
}

/// Launch counts per app id, stored as history.json.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct History {
    pub entries: HashMap<String, Entry>,
}

impl History {
    pub fn record(&mut self, id: &str, now: u64) {
        let e = self.entries.entry(id.to_string()).or_default();
        e.count = e.count.saturating_add(1);
        e.last = now;
    }

    /// A missing or corrupt file is an empty history: losing rankings never blocks launching.
    pub fn load(path: &Path) -> History {
        std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) {
        if let Ok(s) = serde_json::to_string(self) {
            let _ = std::fs::write(path, s);
        }
    }

    fn frecency(&self, id: &str, now: u64) -> f64 {
        if id == SETTINGS_ID {
            return 0.0; // 0.1.1 recorded settings opens; they must not pin the row to the top
        }
        let Some(e) = self.entries.get(id) else { return 0.0 };
        let age = now.saturating_sub(e.last);
        let w = match age {
            a if a < 86_400 => 1.0,
            a if a < 7 * 86_400 => 0.7,
            a if a < 30 * 86_400 => 0.5,
            _ => 0.25,
        };
        e.count as f64 * w
    }
}

/// Id of the built-in "Stride settings" entry; `launch` opens config.toml for it.
pub const SETTINGS_ID: &str = "stride:settings";

/// The new index from a fresh scan plus the built-in settings entry, minus `behavior.exclude`;
/// `None` when the scan found nothing (it failed), so the caller keeps the list it has.
pub fn filter_scan(mut scanned: Vec<App>, exclude: &[String], settings_icon: Option<PathBuf>) -> Option<Vec<App>> {
    if scanned.is_empty() {
        return None;
    }
    let (name, detail) = ("Stride settings".into(), "Edit config.toml".into());
    // Stride's own Start menu entry: opening Stride from Stride does nothing useful. The
    // installer registers it under the app identifier from tauri.conf.json.
    scanned.retain(|a| a.id != "dev.stride.launcher" && !a.id.to_ascii_lowercase().ends_with(r"\stride.exe"));
    scanned.push(App { id: SETTINGS_ID.into(), name, detail, icon: settings_icon });
    scanned.retain(|a| !exclude.iter().any(|p| wildcard(p, &a.name)));
    Some(scanned)
}

/// Best matches first (spec §6.3). History adds at most +50% to a match score, so it
/// reorders close matches but cannot lift a poor match over a good one.
pub fn rank<'a>(apps: &'a [App], query: &str, history: &History, now: u64, limit: usize) -> Vec<&'a App> {
    let by_name = |a: &&App, b: &&App| a.name.to_lowercase().cmp(&b.name.to_lowercase());
    if query.trim().is_empty() {
        let mut all: Vec<(&App, f64)> = apps.iter().map(|a| (a, history.frecency(&a.id, now))).collect();
        all.sort_by(|x, y| y.1.total_cmp(&x.1).then_with(|| by_name(&x.0, &y.0)));
        return all.into_iter().take(limit).map(|(a, _)| a).collect();
    }
    let mut matcher = Matcher::new(MatcherConfig::DEFAULT);
    let pattern = Pattern::parse(query, CaseMatching::Ignore, Normalization::Smart);
    let mut buf = Vec::new();
    let mut hits: Vec<(&App, f64)> = apps
        .iter()
        .filter_map(|a| {
            let score = pattern.score(Utf32Str::new(&a.name, &mut buf), &mut matcher)? as f64;
            let f = history.frecency(&a.id, now);
            Some((a, score * (1.0 + 0.5 * f / (f + 5.0))))
        })
        .collect();
    hits.sort_by(|x, y| y.1.total_cmp(&x.1).then_with(|| by_name(&x.0, &y.0)));
    hits.into_iter().take(limit).map(|(a, _)| a).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000;
    const DAY: u64 = 86_400;

    fn app(id: &str, name: &str) -> App {
        App { id: id.into(), name: name.into(), detail: String::new(), icon: None }
    }

    fn names(r: Vec<&App>) -> Vec<&str> {
        r.into_iter().map(|a| a.name.as_str()).collect()
    }

    fn h0() -> History {
        History::default()
    }

    #[test]
    fn scan_filters_excluded_apps() {
        let kept = filter_scan(vec![app("1", "Uninstall Foo"), app("2", "Foo")], &["Uninstall*".into()], None).unwrap();
        assert_eq!(names(kept.iter().collect()), ["Foo", "Stride settings"]);
    }

    #[test]
    fn filter_scan_adds_settings_entry() {
        let apps = filter_scan(vec![app("1", "Firefox")], &[], None).unwrap();
        let settings: Vec<_> = apps.iter().filter(|a| a.id == SETTINGS_ID).collect();
        assert_eq!(settings.len(), 1);
        assert_eq!(settings[0].name, "Stride settings");
        assert_eq!(settings[0].detail, "Edit config.toml");
    }

    #[test]
    fn settings_entry_found_by_stride() {
        let apps = filter_scan(vec![app("1", "Firefox"), app("2", "Settings")], &[], None).unwrap();
        assert_eq!(rank(&apps, "stride", &h0(), NOW, 8)[0].id, SETTINGS_ID);
    }

    // 0.1.1 recorded settings opens in history.json; they must not pin the row to the top.
    #[test]
    fn settings_never_ranks_by_history() {
        let apps = filter_scan(vec![app("1", "Zed")], &[], None).unwrap();
        let mut h = History::default();
        for _ in 0..6 {
            h.record(SETTINGS_ID, NOW - 60 * DAY);
        }
        h.record("1", NOW - 60 * DAY);
        assert_eq!(names(rank(&apps, "", &h, NOW, 8)), ["Zed", "Stride settings"]);
    }

    // Launching Stride from Stride does nothing useful; its own Start menu entry is left out.
    #[test]
    fn stride_itself_is_left_out() {
        let me = App { id: r"{6D809377-6AF0-444B-8957-A3773F02200E}\Stride\stride.exe".into(), name: "Stride".into(), detail: String::new(), icon: None };
        let installed = App { id: "dev.stride.launcher".into(), name: "Stride".into(), detail: String::new(), icon: None };
        let apps = filter_scan(vec![me, installed, app("1", "Firefox")], &[], None).unwrap();
        assert!(apps.iter().all(|a| a.name != "Stride"));
        assert_eq!(rank(&apps, "stride", &h0(), NOW, 8)[0].id, SETTINGS_ID);
    }

    // Users' exclude patterns apply to it like any app.
    #[test]
    fn exclude_can_hide_settings_entry() {
        let apps = filter_scan(vec![app("1", "Firefox")], &["Stride*".into()], None).unwrap();
        assert!(apps.iter().all(|a| a.id != SETTINGS_ID));
    }

    // A failed scan (Apps folder unavailable) must not replace a good index with nothing.
    #[test]
    fn empty_scan_keeps_the_old_index() {
        assert!(filter_scan(vec![], &[], None).is_none());
    }

    #[test]
    fn wildcard_basics() {
        assert!(wildcard("Uninstall*", "uninstall Foo"));
        assert!(!wildcard("Uninstall*", "Foo Uninstall"));
        assert!(wildcard("*help*", "Help Center"));
        assert!(wildcard("Notepad", "notepad"));
        assert!(!wildcard("Notepad", "Notepad++"));
        assert!(wildcard("a*b*c", "aXXbYYc"));
        assert!(!wildcard("a*b*c", "aXXbYY"));
        assert!(wildcard("*", ""));
    }

    #[test]
    fn better_match_wins_without_history() {
        let a = [app("1", "Figma"), app("2", "Firefox"), app("3", "Notepad")];
        assert_eq!(names(rank(&a, "fire", &h0(), NOW, 8)), ["Firefox"]);
    }

    #[test]
    fn history_breaks_close_matches() {
        let a = [app("1", "Figma"), app("2", "Firefox")];
        let mut h = History::default();
        for _ in 0..10 {
            h.record("1", NOW);
        }
        assert_eq!(names(rank(&a, "fi", &h, NOW, 8))[0], "Figma");
        let mut h2 = History::default();
        for _ in 0..10 {
            h2.record("2", NOW);
        }
        assert_eq!(names(rank(&a, "fi", &h2, NOW, 8))[0], "Firefox");
    }

    #[test]
    fn history_does_not_rescue_bad_matches() {
        let a = [app("1", "Notepad"), app("2", "Firefox")];
        let mut h = History::default();
        for _ in 0..50 {
            h.record("1", NOW);
        }
        assert_eq!(names(rank(&a, "firefox", &h, NOW, 8)), ["Firefox"]);
    }

    #[test]
    fn old_launches_count_less() {
        let a = [app("1", "Zed"), app("2", "Arc")];
        let mut h = History::default();
        for _ in 0..3 {
            h.record("1", NOW - 60 * DAY);
        }
        h.record("2", NOW);
        assert_eq!(names(rank(&a, "", &h, NOW, 8)), ["Arc", "Zed"]);
    }

    #[test]
    fn empty_query_by_frecency_then_alpha() {
        let a = [app("1", "Zed"), app("2", "arc"), app("3", "Mail")];
        let mut h = History::default();
        h.record("1", NOW);
        assert_eq!(names(rank(&a, "", &h, NOW, 8)), ["Zed", "arc", "Mail"]);
    }

    #[test]
    fn limit_respected() {
        let a: Vec<_> = (0..30).map(|i| app(&i.to_string(), &format!("App{i}"))).collect();
        assert_eq!(rank(&a, "app", &h0(), NOW, 8).len(), 8);
        assert_eq!(rank(&a, "", &h0(), NOW, 8).len(), 8);
    }

    #[test]
    fn accents_match_plain_query() {
        let a = [app("1", "Café")];
        assert_eq!(rank(&a, "cafe", &h0(), NOW, 8).len(), 1);
    }

    #[test]
    fn same_name_apps_both_kept() {
        let a = [app("x", "Python 3.12"), app("y", "Python 3.12")];
        let r = rank(&a, "py", &h0(), NOW, 8);
        assert_eq!(r.len(), 2);
        assert_ne!(r[0].id, r[1].id);
    }

    #[test]
    fn no_match_is_empty() {
        let a = [app("1", "Firefox")];
        assert!(rank(&a, "zzzz", &h0(), NOW, 8).is_empty());
    }

    #[test]
    fn empty_index_is_empty() {
        assert!(rank(&[], "x", &h0(), NOW, 8).is_empty());
        assert!(rank(&[], "", &h0(), NOW, 8).is_empty());
    }

    #[test]
    fn history_roundtrip_and_corrupt_file() {
        let path = std::env::temp_dir().join(format!("wah-history-test-{}.json", std::process::id()));
        let mut h = History::default();
        h.record("a", NOW);
        h.record("a", NOW + 5);
        h.save(&path);
        let back = History::load(&path);
        assert_eq!(back.entries["a"].count, 2);
        assert_eq!(back.entries["a"].last, NOW + 5);
        std::fs::write(&path, "not json").unwrap();
        assert!(History::load(&path).entries.is_empty());
        let _ = std::fs::remove_file(&path);
        assert!(History::load(&path).entries.is_empty());
    }
}
