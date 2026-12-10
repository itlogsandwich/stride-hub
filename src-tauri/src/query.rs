//! What the search box is asking for (spec 0.2 §1.1), plus the pure helpers behind web
//! search and running commands.

use std::collections::BTreeMap;

/// Which kind of search a query is. Prefixes are fixed: `w ` windows, `>` run, `=` calculator.
#[derive(Debug, Clone, PartialEq)]
pub enum Route {
    Apps(String),
    Windows(String),
    Command(String),
    Calc(String),
    /// `/name`: files and folders by name (plan 0.4 §4.1).
    Files(String),
}

impl Route {
    /// The name the page gets, for its count label and empty text.
    pub fn name(&self) -> &'static str {
        match self {
            Route::Apps(_) => "apps",
            Route::Windows(_) => "windows",
            Route::Command(_) => "command",
            Route::Calc(_) => "calc",
            Route::Files(_) => "files",
        }
    }
}

pub fn route(query: &str) -> Route {
    let q = query.trim_start();
    // `w` needs its space, so `w` alone and `whatsapp` stay app searches.
    if let Some(rest) = q.strip_prefix("w ").or_else(|| q.strip_prefix("W ")) {
        return Route::Windows(rest.trim().to_string());
    }
    if let Some(rest) = q.strip_prefix('>') {
        return Route::Command(rest.trim().to_string());
    }
    if let Some(rest) = q.strip_prefix('/') {
        return Route::Files(rest.trim().to_string());
    }
    if let Some(rest) = q.strip_prefix('=') {
        return Route::Calc(rest.trim().to_string());
    }
    Route::Apps(q.trim().to_string())
}

/// UTF-8 percent-encoding that keeps only RFC 3986 unreserved characters.
pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The search URL: the config template with `{}` replaced by the encoded query.
pub fn web_url(template: &str, query: &str) -> String {
    template.replace("{}", &percent_encode(query))
}

/// The engine's host, shown as the web row's detail line.
pub fn web_host(template: &str) -> String {
    let rest = template.split_once("://").map_or(template, |(_, r)| r);
    rest.split(['/', '?', '#']).next().unwrap_or("").to_string()
}

fn is_absolute(t: &str) -> bool {
    let b = t.as_bytes();
    t.starts_with(r"\\") || (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/'))
}

/// Split a Win+R-style command into (program, arguments). `exists` says whether a file or
/// folder exists; it's injected so tests don't touch the disk.
pub fn split_command(text: &str, exists: impl Fn(&str) -> bool) -> Option<(String, String)> {
    let t = text.trim();
    if let Some(rest) = t.strip_prefix('"') {
        let (program, args) = match rest.find('"') {
            Some(i) => (&rest[..i], rest[i + 1..].trim()),
            None => (rest, ""), // unclosed quote: the rest is the program
        };
        return (!program.trim().is_empty()).then(|| (program.to_string(), args.to_string()));
    }
    if t.is_empty() {
        return None;
    }
    // Like Win+R, an unquoted absolute path may contain spaces: the longest existing prefix
    // wins. Relative names are left to Windows (PATH, App Paths), never checked on disk here.
    if is_absolute(t) {
        if exists(t) {
            return Some((t.to_string(), String::new()));
        }
        for (i, _) in t.match_indices(' ').collect::<Vec<_>>().into_iter().rev() {
            if exists(&t[..i]) {
                return Some((t[..i].to_string(), t[i + 1..].trim().to_string()));
            }
        }
        // Nothing exists: never split at the first space, or a removed "My Tools/x.exe" could
        // run "My.exe" in the folder above (the unquoted-path trap). The whole text fails instead.
        return Some((t.to_string(), String::new()));
    }
    Some(match t.split_once(' ') {
        Some((p, a)) => (p.to_string(), a.trim().to_string()),
        None => (t.to_string(), String::new()),
    })
}

/// Run a `>` command the way Win+R would: expand `%VAR%` across the whole text first (so it
/// works in the program and the arguments, and before the file checks), split, and run.
/// Returns the text to record in history, only if the command started. The caller records
/// it afterwards, so no lock is held while a command (or its UAC prompt) runs.
pub fn run_recorded(
    typed: &str,
    expand: impl Fn(&str) -> String,
    exists: impl Fn(&str) -> bool,
    run: impl FnOnce(&str, &str) -> Result<(), String>,
) -> Result<String, String> {
    let (program, args) = split_command(&expand(typed), exists).ok_or_else(|| "Type a command to run".to_string())?;
    run(&program, &args)?;
    Ok(typed.trim().to_string())
}

/// Program and arguments that run `typed` in a terminal that stays open (plan 0.4 A1).
/// cmd: `/s /k "<typed>"`, since with `/s` cmd strips exactly the outer quotes and keeps the
/// rest verbatim. PowerShell: `-EncodedCommand`, so argv parsing never sees the text at all.
/// Full paths, so a planted cmd.exe in the working folder can't be picked.
pub fn terminal_command(shell: &str, typed: &str, system_root: &str) -> (String, String) {
    let encoded = || {
        let utf16: Vec<u8> = typed.encode_utf16().flat_map(u16::to_le_bytes).collect();
        format!("-NoExit -EncodedCommand {}", base64(&utf16))
    };
    match shell {
        "powershell" => (format!(r"{system_root}\System32\WindowsPowerShell\v1.0\powershell.exe"), encoded()),
        "pwsh" => ("pwsh.exe".into(), encoded()),
        _ => (format!(r"{system_root}\System32\cmd.exe"), format!(r#"/s /k "{typed}""#)),
    }
}

/// Standard base64 with padding (RFC 4648), for PowerShell's `-EncodedCommand`.
fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | (*b as u32) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= chunk.len() { ABC[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
        }
    }
    out
}

/// `yt cats` → ("yt", "cats") when `yt` is a shortcut keyword (any case). The keyword needs its
/// space and some words after it, so `yt` alone or `ytmusic` stay app searches. Returns the
/// map's own key, so the row id always names a real shortcut.
pub fn shortcut<'a, 'm>(q: &'a str, shortcuts: &'m BTreeMap<String, String>) -> Option<(&'m str, &'a str)> {
    let (word, rest) = q.split_once(' ')?;
    let rest = rest.trim();
    let key = shortcuts.get_key_value(&word.to_lowercase())?.0;
    (!rest.is_empty()).then_some((key.as_str(), rest))
}

/// What `launch` was asked to act on. Calculator and info rows never come here: the page
/// copies calculator answers itself, and info rows do nothing.
#[derive(Debug, Clone, PartialEq)]
pub enum Id {
    App(String),
    Settings,
    Web(String),
    Window { hwnd: isize, pid: u32 },
    Command(String),
    /// A web shortcut: the URL is rebuilt from config, the page only supplies the words.
    Site { key: String, q: String },
    /// A file or folder from file search; launch checks it was really shown.
    File(String),
}

pub fn parse_id(id: &str) -> Option<Id> {
    if id.is_empty() || id.starts_with("calc:") {
        return None;
    }
    if id == crate::search::SETTINGS_ID {
        return Some(Id::Settings);
    }
    if let Some(q) = id.strip_prefix("web:") {
        return (!q.trim().is_empty()).then(|| Id::Web(q.to_string()));
    }
    if let Some(path) = id.strip_prefix("file:") {
        return (!path.is_empty()).then(|| Id::File(path.to_string()));
    }
    if let Some(rest) = id.strip_prefix("site:") {
        let (key, q) = rest.split_once(':')?;
        return (!key.is_empty() && !q.trim().is_empty()).then(|| Id::Site { key: key.into(), q: q.into() });
    }
    if let Some(c) = id.strip_prefix("cmd:") {
        return (!c.trim().is_empty()).then(|| Id::Command(c.to_string()));
    }
    if let Some(w) = id.strip_prefix("win:") {
        let (hwnd, pid) = w.split_once(':')?;
        return Some(Id::Window { hwnd: hwnd.parse().ok()?, pid: pid.parse().ok()? });
    }
    Some(Id::App(id.to_string()))
}

fn row(id: String, name: String, detail: String, kind: &'static str) -> Row {
    Row { id, name, detail, icon: None, kind }
}

/// The final list for a query (plan 0.2 §1.8). Pure: the caller passes the ranked apps, the
/// open windows (the saved one first) and past commands (newest first).
pub fn assemble(
    route: &Route,
    apps: Vec<Row>,
    web_template: &str,
    shortcuts: &BTreeMap<String, String>,
    windows: Vec<Row>,
    commands: &[String],
    max: usize,
) -> Vec<Row> {
    let max = max.max(1);
    match route {
        Route::Apps(q) => {
            let calc = crate::calc::is_calculation(q).then(|| calc_row(q)).flatten().or_else(|| unit_row(q));
            // A web shortcut (`yt cats`) takes the web row's place, at the top (plan 0.4 §4.4).
            if let Some((key, rest)) = shortcut(q, shortcuts) {
                let host = web_host(&shortcuts[key]);
                let site = row(format!("site:{key}:{rest}"), format!("Search {host} for \u{201c}{rest}\u{201d}"), format!("{key} shortcut"), "web");
                let mut rows = vec![site];
                rows.extend(calc);
                let slots = max.saturating_sub(rows.len());
                rows.extend(apps.into_iter().take(slots));
                rows.truncate(max);
                return rows;
            }
            let web = (!q.is_empty() && !web_template.is_empty())
                .then(|| row(format!("web:{q}"), format!("Search the web for \u{201c}{q}\u{201d}"), web_host(web_template), "web"));
            if max == 1 {
                // One slot: the answer if it's maths, else the top app; the web row is a fallback.
                return calc.or_else(|| apps.into_iter().next()).or(web).into_iter().collect();
            }
            let mut rows: Vec<Row> = calc.into_iter().collect();
            let slots = max.saturating_sub(rows.len() + usize::from(web.is_some()));
            rows.extend(apps.into_iter().take(slots));
            rows.extend(web);
            rows
        }
        Route::Calc(expr) => vec![calc_row(expr).or_else(|| unit_row(expr)).unwrap_or_else(|| {
            let msg = if crate::calc::eval(expr).is_some() { "Not a number" } else { "Not a calculation" };
            row(String::new(), msg.into(), String::new(), "info")
        })],
        Route::Windows(rest) => {
            if rest.is_empty() {
                return windows.into_iter().take(max).collect();
            }
            let mut fuzzy = crate::search::Fuzzy::new(rest);
            let mut hits: Vec<(u32, Row)> = windows
                .into_iter()
                .filter_map(|w| fuzzy.score(&format!("{} {}", w.name, w.detail)).map(|s| (s, w)))
                .collect();
            hits.sort_by(|a, b| b.0.cmp(&a.0)); // stable: ties keep the most-recent order
            hits.into_iter().take(max).map(|(_, w)| w).collect()
        }
        // File rows come in ranked through `apps`; an empty `/` only says what to do.
        Route::Files(q) if crate::files::is_blank(q) => vec![row(String::new(), "Type to search your files".into(), String::new(), "info")],
        Route::Files(_) => apps.into_iter().take(max).collect(),
        Route::Command(rest) => {
            let mut rows = Vec::new();
            if !rest.is_empty() {
                rows.push(row(format!("cmd:{rest}"), format!("Run \u{201c}{rest}\u{201d}"), "Enter runs it".into(), "run"));
            }
            let needle = rest.to_lowercase();
            let past = commands
                .iter()
                .filter(|c| c.to_lowercase().contains(&needle) && *c != rest)
                .map(|c| row(format!("cmd:{c}"), c.clone(), "Recent command".into(), "command"));
            let room = max - rows.len();
            rows.extend(past.take(room));
            rows
        }
    }
}

/// A calculator answer row, or None when `expr` has no finite answer.
fn calc_row(expr: &str) -> Option<Row> {
    let v = crate::calc::eval(expr).filter(|v| v.is_finite())?;
    let shown = crate::calc::format(v);
    Some(row(format!("calc:{shown}"), format!("= {shown}"), format!("{expr} \u{00b7} Enter copies"), "calc"))
}

/// A unit conversion shown as the calculator row: Enter copies the number (plan 0.4 §4.3).
fn unit_row(query: &str) -> Option<Row> {
    let (v, unit) = crate::units::convert(query)?;
    let shown = crate::calc::format(v);
    Some(row(format!("calc:{shown}"), format!("= {shown} {unit}"), format!("{} \u{00b7} Enter copies", query.trim()), "calc"))
}

use crate::search::Row;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_apps_by_default() {
        assert_eq!(route("firefox"), Route::Apps("firefox".into()));
        assert_eq!(route(""), Route::Apps("".into()));
    }

    #[test]
    fn route_windows_prefix_needs_its_space() {
        assert_eq!(route("w"), Route::Apps("w".into()));
        assert_eq!(route("whatsapp"), Route::Apps("whatsapp".into()));
        assert_eq!(route("w "), Route::Windows("".into()));
        assert_eq!(route("W viv"), Route::Windows("viv".into()));
    }

    #[test]
    fn route_commands_and_calc() {
        assert_eq!(route(">code ."), Route::Command("code .".into()));
        assert_eq!(route("> notepad"), Route::Command("notepad".into()));
        assert_eq!(route(">"), Route::Command("".into()));
        assert_eq!(route("= 2^10"), Route::Calc("2^10".into()));
        assert_eq!(route("=1+"), Route::Calc("1+".into()));
    }

    #[test]
    fn route_trims_leading_spaces() {
        assert_eq!(route("  w code"), Route::Windows("code".into()));
        assert_eq!(route("  > x"), Route::Command("x".into()));
        assert_eq!(route("  fire "), Route::Apps("fire".into()));
    }

    #[test]
    fn percent_encode_unicode_and_reserved() {
        assert_eq!(percent_encode("a b&c#d+e%f"), "a%20b%26c%23d%2Be%25f");
        assert_eq!(percent_encode("日本"), "%E6%97%A5%E6%9C%AC");
        assert_eq!(percent_encode("🙂"), "%F0%9F%99%82");
        assert_eq!(percent_encode("A-z_0.9~"), "A-z_0.9~");
    }

    #[test]
    fn web_url_fills_template() {
        assert_eq!(web_url("https://www.google.com/search?q={}", "rust & tauri"), "https://www.google.com/search?q=rust%20%26%20tauri");
        assert_eq!(web_host("https://www.google.com/search?q={}"), "www.google.com");
        assert_eq!(web_host("http://example.org"), "example.org");
    }

    fn none(_: &str) -> bool {
        false
    }

    fn split(t: &str, exists: impl Fn(&str) -> bool) -> Option<(String, String)> {
        split_command(t, exists)
    }

    #[test]
    fn split_command_plain() {
        assert_eq!(split("code .", none), Some(("code".into(), ".".into())));
        assert_eq!(split("notepad", none), Some(("notepad".into(), "".into())));
        assert_eq!(split("ms-settings:display", none), Some(("ms-settings:display".into(), "".into())));
    }

    #[test]
    fn split_command_quoted_path() {
        assert_eq!(
            split(r#""C:\Program Files\App\app.exe" --flag x"#, none),
            Some((r"C:\Program Files\App\app.exe".into(), "--flag x".into()))
        );
    }

    #[test]
    fn split_command_absolute_unquoted_with_args() {
        let exists = |p: &str| p == r"C:\Program Files\App\app.exe";
        assert_eq!(
            split(r"C:\Program Files\App\app.exe --flag", exists),
            Some((r"C:\Program Files\App\app.exe".into(), "--flag".into()))
        );
    }

    #[test]
    fn split_command_absolute_folder_whole_text() {
        let exists = |p: &str| p == r"C:\Program Files\App" || p == r"C:\Program Files";
        assert_eq!(split(r"C:\Program Files\App", exists), Some((r"C:\Program Files\App".into(), "".into())));
    }

    #[test]
    fn split_command_relative_never_walks() {
        let exists = |p: &str| p == "notepad foo";
        assert_eq!(split("notepad foo", exists), Some(("notepad".into(), "foo".into())));
    }

    #[test]
    fn split_command_unclosed_quote() {
        assert_eq!(split(r#""C:\My App\x.exe --y"#, none), Some((r"C:\My App\x.exe --y".into(), "".into())));
    }

    // ---- assembly (Task 4) ----

    const WEB: &str = "https://www.google.com/search?q={}";

    /// `assemble` with no web shortcuts, for the tests that predate them.
    fn asm(route: &Route, apps: Vec<Row>, web: &str, windows: Vec<Row>, commands: &[String], max: usize) -> Vec<Row> {
        assemble(route, apps, web, &BTreeMap::new(), windows, commands, max)
    }

    fn shortcuts() -> BTreeMap<String, String> {
        [("yt", "https://www.youtube.com/results?search_query={}"), ("gh", "https://github.com/search?q={}")]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn route_files_prefix() {
        assert_eq!(route("/budget"), Route::Files("budget".into()));
        assert_eq!(route("/"), Route::Files(String::new()));
        assert_eq!(route(" /x "), Route::Files("x".into()));
        assert_eq!(route("/budget").name(), "files");
    }

    #[test]
    fn route_plain_query_is_apps() {
        assert_eq!(route("notepad"), Route::Apps("notepad".into()));
        assert_eq!(route("a/b"), Route::Apps("a/b".into()));
    }

    #[test]
    fn empty_files_query_shows_hint() {
        let rows = asm(&route("/"), vec![], WEB, vec![], &[], 8);
        assert_eq!(kinds(&rows), ["info"]);
        assert_eq!(rows[0].name, "Type to search your files");
        for only_separators in ["//", "/ / ", "/\\"] {
            assert_eq!(kinds(&asm(&route(only_separators), apps(3), WEB, vec![], &[], 8)), ["info"], "{only_separators}");
        }
        let found = asm(&route("/x"), apps(12), WEB, vec![], &[], 8);
        assert_eq!(found.len(), 8, "file rows arrive through the apps parameter, capped at max");
        assert!(found.iter().all(|r| r.kind != "web"), "no web row in file search");
    }

    #[test]
    fn parse_file_id() {
        assert_eq!(parse_id("file:C:/x/a b.txt"), Some(Id::File("C:/x/a b.txt".into())));
        assert_eq!(parse_id("file:"), None);
    }

    #[test]
    fn shortcut_needs_space_and_rest() {
        let s = shortcuts();
        assert_eq!(shortcut("yt cats", &s), Some(("yt", "cats")));
        assert_eq!(shortcut("YT cats and dogs", &s), Some(("yt", "cats and dogs")));
        for q in ["yt", "yt ", "ytmusic", "gh", "maps x", "x yt cats"] {
            assert_eq!(shortcut(q, &s), None, "{q}");
        }
    }

    #[test]
    fn shortcut_row_replaces_web_row_at_top() {
        let rows = assemble(&route("YT cats"), apps(3), WEB, &shortcuts(), vec![], &[], 8);
        assert_eq!(rows[0].id, "site:yt:cats");
        assert_eq!(rows[0].kind, "web");
        assert!(rows[0].name.contains("youtube.com") && rows[0].name.contains("cats"), "{}", rows[0].name);
        assert_eq!(rows.iter().filter(|r| r.kind == "web").count(), 1, "only one web row");
        assert_eq!(kinds(&assemble(&route("yt cats"), apps(3), WEB, &shortcuts(), vec![], &[], 1)), ["web"]);
        // works with web search turned off
        assert_eq!(assemble(&route("yt cats"), vec![], "", &shortcuts(), vec![], &[], 8)[0].id, "site:yt:cats");
        // a shortcut keyword plus maths, with room for two rows, must not underflow
        let mut nums = shortcuts();
        nums.insert("1".into(), "https://x.test/?q={}".into());
        assert_eq!(assemble(&route("1 + 1"), apps(3), WEB, &nums, vec![], &[], 2).len(), 2);
    }

    #[test]
    fn parse_site_id() {
        assert_eq!(parse_id("site:yt:cats: the musical"), Some(Id::Site { key: "yt".into(), q: "cats: the musical".into() }));
        assert_eq!(parse_id("site:yt:"), None);
        assert_eq!(parse_id("site:"), None);
    }

    fn app(name: &str) -> Row {
        Row { id: format!("id:{name}"), name: name.into(), detail: String::new(), icon: None, kind: "app" }
    }

    fn win(title: &str) -> Row {
        Row { id: format!("win:{title}"), name: title.into(), detail: "prog".into(), icon: None, kind: "window" }
    }

    fn kinds(rows: &[Row]) -> Vec<&str> {
        rows.iter().map(|r| r.kind).collect()
    }

    fn names(rows: &[Row]) -> Vec<&str> {
        rows.iter().map(|r| r.name.as_str()).collect()
    }

    fn apps(n: usize) -> Vec<Row> {
        (0..n).map(|i| app(&format!("App{i}"))).collect()
    }

    #[test]
    fn apps_route_calc_first_web_last() {
        let rows = asm(&route("1+1"), apps(2), WEB, vec![], &[], 8);
        assert_eq!(kinds(&rows), ["calc", "app", "app", "web"]);
        assert_eq!(rows[0].id, "calc:2");
        assert_eq!(rows[0].name, "= 2");
        assert_eq!(rows[3].id, "web:1+1");
        assert_eq!(rows[3].detail, "www.google.com");
    }

    #[test]
    fn apps_route_fills_between_within_max_results() {
        assert_eq!(asm(&route("app"), apps(20), WEB, vec![], &[], 8).len(), 8);
        let rows = asm(&route("1*2"), apps(20), WEB, vec![], &[], 8);
        assert_eq!(rows.len(), 8);
        assert_eq!(kinds(&rows)[0], "calc");
        assert_eq!(kinds(&rows)[7], "web");
    }

    #[test]
    fn max_results_one_calc_then_app_then_web() {
        assert_eq!(kinds(&asm(&route("1+1"), apps(3), WEB, vec![], &[], 1)), ["calc"]);
        assert_eq!(kinds(&asm(&route("app"), apps(3), WEB, vec![], &[], 1)), ["app"]);
        assert_eq!(kinds(&asm(&route("zzqx"), vec![], WEB, vec![], &[], 1)), ["web"]);
    }

    #[test]
    fn web_row_needs_non_empty_query_and_template() {
        assert_eq!(kinds(&asm(&route(""), apps(2), WEB, vec![], &[], 8)), ["app", "app"]);
        assert_eq!(kinds(&asm(&route("x"), apps(2), "", vec![], &[], 8)), ["app", "app"]);
        assert_eq!(kinds(&asm(&route("zzqx"), vec![], WEB, vec![], &[], 8)), ["web"]);
    }

    #[test]
    fn calc_route_answer_or_info() {
        let r = asm(&route("= 2^10"), apps(3), WEB, vec![], &[], 8);
        assert_eq!((kinds(&r), r[0].id.as_str()), (vec!["calc"], "calc:1024"));
        let bad = asm(&route("= 1+"), apps(3), WEB, vec![], &[], 8);
        assert_eq!((kinds(&bad), bad[0].name.as_str()), (vec!["info"], "Not a calculation"));
        let nan = asm(&route("=1/0"), apps(3), WEB, vec![], &[], 8);
        assert_eq!((kinds(&nan), nan[0].name.as_str()), (vec!["info"], "Not a number"));
        assert_eq!(nan[0].id, "");
    }

    #[test]
    fn windows_route_pins_saved_only_when_rest_empty() {
        let ws = vec![win("Saved one"), win("Zeta"), win("Alpha")];
        assert_eq!(names(&asm(&route("w "), vec![], WEB, ws.clone(), &[], 8)), ["Saved one", "Zeta", "Alpha"]);
        assert_eq!(names(&asm(&route("w alpha"), vec![], WEB, ws, &[], 8)), ["Alpha"]);
    }

    #[test]
    fn windows_route_typed_sorts_by_score_ties_by_recency() {
        let ws = vec![win("notes b"), win("notes a"), win("my notebook notes")];
        let rows = asm(&route("w notes"), vec![], WEB, ws, &[], 8);
        assert_eq!(rows.len(), 3);
        // the two equally good matches keep their order from the window list
        let a = names(&rows).iter().position(|n| *n == "notes a").unwrap();
        let b = names(&rows).iter().position(|n| *n == "notes b").unwrap();
        assert!(b < a, "{:?}", names(&rows));
        assert_eq!(asm(&route("w x"), vec![], WEB, (0..20).map(|i| win(&format!("x{i}"))).collect(), &[], 8).len(), 8);
    }

    #[test]
    fn command_route_run_row_then_history_without_duplicate() {
        let hist: Vec<String> = vec!["code .".into(), "notepad".into(), "code src".into()];
        let rows = asm(&route("> code"), vec![], WEB, vec![], &hist, 8);
        assert_eq!(names(&rows), ["Run \u{201c}code\u{201d}", "code .", "code src"]);
        assert_eq!(rows[0].id, "cmd:code");
        let dup = asm(&route("> code ."), vec![], WEB, vec![], &hist, 8);
        assert_eq!(names(&dup), ["Run \u{201c}code .\u{201d}"]);
        let recent = asm(&route(">"), vec![], WEB, vec![], &hist, 8);
        assert_eq!(names(&recent), ["code .", "notepad", "code src"]);
    }

    // ---- the calculator must not break anything else (plan §1.9) ----

    #[test]
    fn unit_row_tops_plain_search() {
        let rows = asm(&route("10 km in mi"), apps(2), WEB, vec![], &[], 8);
        assert_eq!(rows[0].kind, "calc");
        assert!(rows[0].id.starts_with("calc:6.21"), "{}", rows[0].id);
        assert!(rows[0].name.ends_with(" mi"), "{}", rows[0].name);
        let calc = asm(&route("= 72 f to c"), vec![], WEB, vec![], &[], 8);
        assert_eq!(calc[0].kind, "calc");
        assert!(calc[0].id.starts_with("calc:22.2"), "{}", calc[0].id);
    }

    #[test]
    fn calc_row_never_reorders_apps() {
        let with_calc = asm(&route("1+1"), apps(5), "", vec![], &[], 8);
        let without = asm(&route("app"), apps(5), "", vec![], &[], 8);
        assert_eq!(names(&with_calc[1..]), names(&without));
    }

    #[test]
    fn app_like_names_rank_app_first_without_calc_row() {
        use crate::search::{rank, App, History};
        let index: Vec<App> = ["7-Zip", "2048", "Notepad++", "Paint (classic)", "1Password", "e-mail"]
            .iter()
            .map(|n| App { id: n.to_string(), name: n.to_string(), detail: String::new(), icon: None })
            .collect();
        for name in ["7-Zip", "2048", "Notepad++", "Paint (classic)", "1Password", "e-mail"] {
            let ranked: Vec<Row> = rank(&index, name, &History::default(), 0, 8).into_iter().map(Row::from).collect();
            let rows = asm(&route(name), ranked, WEB, vec![], &[], 8);
            assert_eq!(rows[0].name, name, "{name}");
            assert!(rows.iter().all(|r| r.kind != "calc"), "{name}");
        }
    }

    #[test]
    fn windows_and_command_routes_never_evaluate() {
        let w = asm(&route("w 1+1"), vec![], WEB, vec![win("1+1 notes")], &[], 8);
        assert!(w.iter().all(|r| r.kind == "window"));
        let c = asm(&route("> 1+1"), vec![], WEB, vec![], &[], 8);
        assert_eq!(kinds(&c), ["run"]);
    }

    #[test]
    fn non_calculation_adds_nothing() {
        let rows = asm(&route("firefox"), apps(2), "", vec![], &[], 8);
        assert!(rows.iter().all(|r| r.kind == "app"));
    }

    // ---- ids (Task 4) ----

    #[test]
    fn id_parse_roundtrip() {
        assert_eq!(parse_id("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"), Some(Id::App("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".into())));
        assert_eq!(parse_id(r"{6D809377}\Stride\app.exe"), Some(Id::App(r"{6D809377}\Stride\app.exe".into())));
        assert_eq!(parse_id("stride:settings"), Some(Id::Settings));
        assert_eq!(parse_id("web:rust tauri"), Some(Id::Web("rust tauri".into())));
        assert_eq!(parse_id("win:1234:56"), Some(Id::Window { hwnd: 1234, pid: 56 }));
        assert_eq!(parse_id("cmd:code ."), Some(Id::Command("code .".into())));
    }

    #[test]
    fn id_rejects_calc_info_and_unknown() {
        for s in ["", "calc:4", "web:", "cmd:", "cmd:   ", "win:abc:1", "win:12", "win:12:x"] {
            assert_eq!(parse_id(s), None, "{s:?}");
        }
    }

    // ---- running commands (Task 6) ----

    fn expand(t: &str) -> String {
        t.replace("%TEMP%", r"C:\T").replace("%USERNAME%", "me")
    }

    #[test]
    fn expand_env_whole_text() {
        let exists = |p: &str| p == r"C:\T\stride test\args.cmd";
        let mut ran = None;
        let typed = r"%TEMP%\stride test\args.cmd %USERNAME% hi";
        let r = run_recorded(typed, expand, exists, |p, a| {
            ran = Some((p.to_string(), a.to_string()));
            Ok(())
        });
        assert_eq!(ran, Some((r"C:\T\stride test\args.cmd".to_string(), "me hi".to_string())));
        assert_eq!(r, Ok(typed.to_string())); // what to record: the text as typed
    }

    // Nothing to record unless the command started; the caller records only on Ok, after
    // the run, so no lock is held while a command (or its UAC prompt) is running.
    #[test]
    fn failed_command_not_recorded() {
        let r = run_recorded("nosuchprogram123", |t| t.to_string(), |_| false, |p, _| Err(format!("Couldn't run {p}")));
        assert_eq!(r, Err("Couldn't run nosuchprogram123".to_string()));
        assert!(run_recorded("   ", |t| t.to_string(), |_| false, |_, _| Ok(())).is_err());
    }

    // The Win+R unquoted-path trap: if `C:\Users\me\My Tools\x.exe` was removed, Stride must
    // never fall back to running `C:\Users\me\My.exe`. With no existing prefix, the whole text
    // is the program, and it fails with "Couldn't run".
    #[test]
    fn split_command_absolute_without_existing_prefix_never_splits() {
        assert_eq!(split(r"C:\Users\me\My Tools\x.exe", none), Some((r"C:\Users\me\My Tools\x.exe".into(), "".into())));
        assert_eq!(split(r"C:\Users\me\My Tools\x.exe --flag", none), Some((r"C:\Users\me\My Tools\x.exe --flag".into(), "".into())));
    }

    #[test]
    fn split_command_empty() {
        assert_eq!(split("", none), None);
        assert_eq!(split("   ", none), None);
        assert_eq!(split(r#""""#, none), None);
    }

    #[test]
    fn terminal_command_per_shell() {
        let (p, a) = terminal_command("cmd", "dir", r"C:\Windows");
        assert_eq!((p.as_str(), a.as_str()), (r"C:\Windows\System32\cmd.exe", r#"/s /k "dir""#));
        let (p, a) = terminal_command("powershell", "ls", r"C:\Windows");
        assert_eq!(p, r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe");
        assert!(a.starts_with("-NoExit -EncodedCommand "), "{a}");
        let (p, a) = terminal_command("pwsh", "ls", r"C:\Windows");
        assert_eq!(p, "pwsh.exe");
        assert!(a.starts_with("-NoExit -EncodedCommand "), "{a}");
    }

    fn system_root() -> String {
        std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())
    }

    /// Runs the same cmd parsing as `/k` (with `/c`, so it exits) and returns what it printed.
    fn through_cmd(typed: &str) -> std::process::Output {
        use std::os::windows::process::CommandExt;
        let (program, args) = terminal_command("cmd", typed, &system_root());
        std::process::Command::new(program).raw_arg(args.replacen("/s /k", "/s /c", 1)).output().unwrap()
    }

    #[test]
    fn cmd_s_switch_keeps_text_verbatim() {
        let out = through_cmd(r#"echo "a & b" && echo second"#);
        let text = String::from_utf8_lossy(&out.stdout);
        let lines: Vec<&str> = text.lines().map(str::trim).collect();
        assert_eq!(lines, [r#""a & b""#, "second"], "{text}");
        let quoted = format!(r#""{}\System32\where.exe" "notepad.exe""#, system_root());
        let out = through_cmd(&quoted);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    fn encoded_command_reaches_powershell_verbatim() {
        let (program, args) = terminal_command("powershell", r#"Write-Output "a & b" "q r""#, &system_root());
        let encoded = args.strip_prefix("-NoExit ").unwrap();
        let out = std::process::Command::new(program)
            .args(["-NoProfile", "-NonInteractive"])
            .args(encoded.split(' '))
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let lines: Vec<&str> = text.lines().map(str::trim).collect();
        assert_eq!(lines, ["a & b", "q r"], "{text}");
    }
}
