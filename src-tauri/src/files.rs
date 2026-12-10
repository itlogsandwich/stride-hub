//! File search's name list (plan 0.4 §4.1): names and paths only, packed into one buffer,
//! built by a bounded breadth-first walk. No contents are ever read.

use std::collections::VecDeque;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

/// At most this many names are kept: roughly 15 MB at the most.
pub const CAP: usize = 100_000;

const HIDDEN: u32 = 0x2;
const SYSTEM: u32 = 0x4;
/// A folder whose listing lives in the cloud (OneDrive "online only"): listing it downloads.
pub const RECALL_ON_OPEN: u32 = 0x4_0000;

struct Entry {
    start: u32,
    name_at: u32,
    end: u32,
    dir: bool,
}

/// Every path in one `String`, with offsets beside it: a handful of large allocations, so
/// dropping the list really hands the memory back to Windows (plan 0.4 A5).
pub struct FileList {
    paths: String,
    entries: Vec<Entry>,
    pub capped: bool,
    pub built: Instant,
    /// What it was built from: a config change means a rebuild (plan 0.4 A6).
    pub roots: Vec<PathBuf>,
    pub skip: Vec<String>,
}

impl FileList {
    fn new(roots: &[PathBuf], skip: &[String]) -> FileList {
        FileList { paths: String::new(), entries: Vec::new(), capped: false, built: Instant::now(), roots: roots.to_vec(), skip: skip.to_vec() }
    }

    fn push(&mut self, path: &str, name: &str, dir: bool) {
        let start = self.paths.len() as u32;
        self.paths.push_str(path);
        let end = self.paths.len() as u32;
        self.entries.push(Entry { start, name_at: end - name.len() as u32, end, dir });
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn path(&self, i: usize) -> &str {
        let e = &self.entries[i];
        &self.paths[e.start as usize..e.end as usize]
    }

    pub fn name(&self, i: usize) -> &str {
        let e = &self.entries[i];
        &self.paths[e.name_at as usize..e.end as usize]
    }

    pub fn is_dir(&self, i: usize) -> bool {
        self.entries[i].dir
    }

    pub fn contains(&self, path: &str) -> bool {
        (0..self.len()).any(|i| self.path(i) == path)
    }

    /// Bytes held, for the measurements.
    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.paths.capacity() + self.entries.capacity() * size_of::<Entry>()
    }
}

/// Breadth-first over `roots`, storing what `keep(path, name, is_dir)` accepts, until `cap`
/// entries (then `capped`) or until `stop()` says so (then not finished). Skips hidden and
/// system entries, junctions and symlinks (`is_symlink` is the name-surrogate bit, so
/// OneDrive's own cloud reparse points are still walked) and folders named in `skip`.
/// `skip_cloud_folders`: don't list folders whose listing lives in the cloud (the live walk).
pub fn walk(
    roots: &[PathBuf],
    skip: &[String],
    cap: usize,
    skip_cloud_folders: bool,
    stop: impl Fn() -> bool,
    mut keep: impl FnMut(&str, &str, bool) -> bool,
) -> (FileList, bool) {
    let mut list = FileList::new(roots, skip);
    let mut queue: VecDeque<PathBuf> = roots.iter().cloned().collect();
    while let Some(dir) = queue.pop_front() {
        if stop() {
            return (list, false); // also between folders: a run of empty ones is never stuck
        }
        // The live walk never lists a root whose listing lives in the cloud (children are
        // checked below), so a keystroke can't wait on OneDrive.
        let cloud = || std::fs::metadata(&dir).is_ok_and(|m| m.file_attributes() & RECALL_ON_OPEN != 0);
        if skip_cloud_folders && roots.contains(&dir) && cloud() {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else { continue }; // that folder only
        for entry in entries.flatten() {
            if stop() {
                return (list, false);
            }
            let (Ok(kind), Ok(meta)) = (entry.file_type(), entry.metadata()) else { continue };
            let attrs = meta.file_attributes();
            if kind.is_symlink() || attrs & (HIDDEN | SYSTEM) != 0 {
                continue;
            }
            let path = entry.path();
            let (Some(name), Some(text)) = (entry.file_name().to_str().map(str::to_string), path.to_str()) else { continue };
            let is_dir = kind.is_dir();
            if is_dir && skip.iter().any(|s| s.eq_ignore_ascii_case(&name)) {
                continue;
            }
            if keep(text, &name, is_dir) {
                if list.len() >= cap {
                    list.capped = true;
                    return (list, true);
                }
                list.push(text, &name, is_dir);
            }
            if is_dir && !(skip_cloud_folders && attrs & RECALL_ON_OPEN != 0) {
                queue.push_back(path);
            }
        }
    }
    list.paths.shrink_to_fit();
    list.entries.shrink_to_fit();
    list.built = Instant::now(); // when it was finished: a slow build isn't stale on arrival
    (list, true)
}

/// Nothing to search for: empty, or only separators and spaces (`//`). Shows the hint and
/// never starts file search.
pub fn is_blank(q: &str) -> bool {
    q.trim_matches(['/', '\\', ' ']).is_empty()
}

/// A query with a `\` or `/` matches the whole path (`personal/resume`), else just the name.
/// `/` becomes `\`, since that's how Windows paths are written.
fn path_query(q: &str) -> (String, bool) {
    let by_path = q.contains(['\\', '/']);
    // The matcher reads `\ ` as an escaped space; in a path query it's always a separator.
    (if by_path { q.replace('/', "\\").replace("\\ ", " \\") } else { q.to_string() }, by_path)
}

/// Best matches first: on the name, or on the whole path when the query has a `\` or `/`.
pub fn search(list: &FileList, query: &str, max: usize) -> Vec<usize> {
    let (query, by_path) = path_query(query);
    let mut fuzzy = crate::search::Fuzzy::new(&query);
    let mut hits: Vec<(u32, usize)> = (0..list.len())
        .filter_map(|i| fuzzy.score(if by_path { strip_profile(list.path(i), &PROFILE) } else { list.name(i) }).map(|s| (s, i)))
        .collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    hits.into_iter().take(max).map(|(_, i)| i).collect()
}

/// A list older than this is rebuilt on the next `/` search (the old one answers meanwhile).
const STALE: Duration = Duration::from_secs(10 * 60);
/// Dropped this long after the last `/` search.
pub const IDLE: Duration = Duration::from_secs(30 * 60);
const LIVE_BUDGET: Duration = Duration::from_millis(150);
const LIVE_MAX: usize = 200;

pub struct FileHit {
    pub path: String,
    pub name: String,
    pub dir: bool,
}

pub struct Answer {
    pub hits: Vec<FileHit>,
    pub capped: bool,
    /// The list is still being built and nothing was found yet: "Searching your files…".
    pub loading: bool,
}

static START: LazyLock<Instant> = LazyLock::new(Instant::now);

fn now_ms() -> u64 {
    START.elapsed().as_millis() as u64
}

/// File search's state. Nothing exists until the first `/` search; 30 minutes after the last
/// one the list is dropped and every thread is gone again (plan 0.4 §4.1, A2).
pub struct FileSearch {
    list: Mutex<Option<Arc<FileList>>>,
    pub(crate) building: AtomicBool,
    /// When the last `/` search ran, in ms since START.
    last_used: AtomicU64,
    pub(crate) dropper: AtomicBool,
    /// Paths the newest live walk found, so they can be opened while the list is building.
    pub(crate) live: Mutex<Vec<String>>,
    live_seq: AtomicU64,
    idle: Duration,
    /// Only tests set this: a build slower than the idle time.
    build_delay: Duration,
}

impl FileSearch {
    pub fn new(idle: Duration, build_delay: Duration) -> FileSearch {
        FileSearch {
            list: Mutex::new(None),
            building: AtomicBool::new(false),
            last_used: AtomicU64::new(0),
            dropper: AtomicBool::new(false),
            live: Mutex::new(Vec::new()),
            live_seq: AtomicU64::new(0),
            idle,
            build_delay,
        }
    }

    #[cfg(test)]
    pub fn has_list(&self) -> bool {
        self.list.lock().unwrap().is_some()
    }

    /// Answer a `/` search. `on_built` runs after a (re)build, to refresh a waiting panel.
    pub fn query(
        self: &Arc<Self>,
        q: &str,
        roots: &[PathBuf],
        skip: &[String],
        max: usize,
        on_built: impl FnOnce() + Send + 'static,
    ) -> Answer {
        self.last_used.store(now_ms(), SeqCst);
        let current = self.list.lock().unwrap().clone(); // the lock is never held while searching
        let usable = current.filter(|l| l.roots == roots && l.skip == skip);
        if !usable.as_ref().is_some_and(|l| l.built.elapsed() < STALE) {
            self.start_build(roots, skip, on_built);
        }
        let answer = match &usable {
            Some(list) => Answer { hits: hits(list, &search(list, q, max)), capped: list.capped, loading: false },
            None => {
                let hits = self.live_walk(q, roots, skip, max);
                Answer { loading: hits.is_empty() && self.building.load(SeqCst), hits, capped: false }
            }
        };
        self.arm_drop();
        answer
    }

    /// Whether the page may open `path`: only what this search showed (plan 0.4 §4.1).
    pub fn allowed(&self, path: &str) -> bool {
        self.live.lock().unwrap().iter().any(|p| p == path) || self.list.lock().unwrap().as_ref().is_some_and(|l| l.contains(path))
    }

    /// Up to 150 ms of walking for this keystroke; a newer keystroke stops it (A7).
    fn live_walk(&self, q: &str, roots: &[PathBuf], skip: &[String], max: usize) -> Vec<FileHit> {
        let seq = self.live_seq.fetch_add(1, SeqCst) + 1;
        let deadline = Instant::now() + LIVE_BUDGET;
        let (path_q, by_path) = path_query(q);
        let mut fuzzy = crate::search::Fuzzy::new(&path_q);
        let stop = || Instant::now() > deadline || self.live_seq.load(SeqCst) != seq;
        let (found, _) = walk(roots, skip, LIVE_MAX, true, stop, |path, name, _| fuzzy.score(if by_path { strip_profile(path, &PROFILE) } else { name }).is_some());
        let hits = hits(&found, &search(&found, q, max));
        if self.live_seq.load(SeqCst) == seq {
            *self.live.lock().unwrap() = hits.iter().map(|h| h.path.clone()).collect(); // replaced, never added to
        }
        hits
    }

    fn start_build(self: &Arc<Self>, roots: &[PathBuf], skip: &[String], on_built: impl FnOnce() + Send + 'static) {
        if self.building.swap(true, SeqCst) {
            return; // one walk at a time
        }
        let (me, roots, skip) = (Arc::clone(self), roots.to_vec(), skip.to_vec());
        std::thread::spawn(move || {
            below_normal_priority();
            std::thread::sleep(me.build_delay);
            let (list, _) = walk(&roots, &skip, CAP, false, || false, |_, _, _| true);
            *me.list.lock().unwrap() = Some(Arc::new(list));
            me.building.store(false, SeqCst);
            me.arm_drop(); // a list stored after the dropper left still gets dropped (A2)
            on_built();
        });
    }

    /// At most one sleeping thread, which drops the list `idle` after the last search, then
    /// exits. A search during the drop arms a new one.
    fn arm_drop(self: &Arc<Self>) {
        if self.dropper.swap(true, SeqCst) {
            return;
        }
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let idle = me.idle.as_millis() as u64;
            loop {
                let due = me.last_used.load(SeqCst) + idle;
                let now = now_ms();
                if now < due {
                    std::thread::sleep(Duration::from_millis(due - now));
                    continue;
                }
                {
                    let mut list = me.list.lock().unwrap();
                    if now_ms() < me.last_used.load(SeqCst) + idle {
                        continue; // a search arrived while we woke
                    }
                    *list = None;
                    me.live.lock().unwrap().clear();
                    me.dropper.store(false, SeqCst);
                }
                if now_ms() < me.last_used.load(SeqCst) + idle {
                    me.arm_drop(); // a search slipped in as we let go
                }
                return;
            }
        });
    }
}

fn hits(list: &FileList, indices: &[usize]) -> Vec<FileHit> {
    indices.iter().map(|&i| FileHit { path: list.path(i).to_string(), name: list.name(i).to_string(), dir: list.is_dir(i) }).collect()
}

fn below_normal_priority() {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
}

/// The folder a file is in, for its detail line: `Documents\Finance` inside the profile,
/// otherwise the full folder path.
pub fn parent_label(path: &str, profile: &str) -> String {
    let parent = path.rsplit_once('\\').map_or("", |(p, _)| p);
    strip_profile(parent, profile).to_string()
}

/// `path` without the leading `<profile>\`, if it's inside the profile; else unchanged.
pub fn strip_profile<'a>(path: &'a str, profile: &str) -> &'a str {
    // `get` rather than slicing: the profile's length may fall inside a multi-byte character.
    let inside = !profile.is_empty()
        && path.get(..profile.len()).is_some_and(|p| p.eq_ignore_ascii_case(profile))
        && path.as_bytes().get(profile.len()) == Some(&b'\\');
    if inside { &path[profile.len() + 1..] } else { path }
}

/// The user's profile folder, read once: path searches match below it, like the rows show.
static PROFILE: LazyLock<String> = LazyLock::new(|| std::env::var("USERPROFILE").unwrap_or_default());

/// Desktop, Documents, Downloads, Pictures, Music and Videos (wherever the user moved them),
/// plus `[files] folders`, tidied. Warnings name what was skipped.
pub fn known_roots(extra: &[String]) -> (Vec<PathBuf>, Vec<String>) {
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{
        FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Videos, KF_FLAG_DEFAULT,
        SHGetKnownFolderPath,
    };
    let mut candidates = Vec::new();
    for id in [FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Pictures, FOLDERID_Music, FOLDERID_Videos] {
        if let Ok(p) = unsafe { SHGetKnownFolderPath(&id, KF_FLAG_DEFAULT, None) } {
            if let Ok(s) = unsafe { p.to_string() } {
                candidates.push(PathBuf::from(s));
            }
            unsafe { CoTaskMemFree(Some(p.0 as *const _)) };
        }
    }
    let profile = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
    let candidates = with_profile_folders(candidates, &profile);
    let extra = extra.iter().map(PathBuf::from).collect();
    tidy_roots(candidates, extra, |root| unsafe { GetDriveTypeW(&windows::core::HSTRING::from(root)) })
}

/// The known folders plus the same six under the profile itself. Once OneDrive backs up
/// Documents, Windows points "Documents" at `OneDrive\Documents`, but the old local
/// `%USERPROFILE%\Documents` often still holds files. Missing folders are skipped by the walk.
fn with_profile_folders(mut known: Vec<PathBuf>, profile: &Path) -> Vec<PathBuf> {
    if !profile.as_os_str().is_empty() {
        // A junction here is usually a link to the moved folder itself: walking it would list
        // that tree twice. Like the walk, never follow one.
        let is_link = |p: &PathBuf| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink());
        known.extend(["Desktop", "Documents", "Downloads", "Pictures", "Music", "Videos"].map(|n| profile.join(n)).into_iter().filter(|p| !is_link(p)));
    }
    known
}

const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;
const DRIVE_RAMDISK: u32 = 6;

/// The folders to walk: absolute, local (fixed, removable or RAM drives), each once, none
/// inside another. Everything refused gets a warning line for the panel.
/// Only `extra` (the user's `[files] folders`) ever warns: the built-in folders can't be fixed
/// in config.toml. A drive that isn't there (unplugged: types 0 and 1) is skipped quietly.
pub fn tidy_roots(builtin: Vec<PathBuf>, extra: Vec<PathBuf>, drive_type: impl Fn(&str) -> u32) -> (Vec<PathBuf>, Vec<String>) {
    const DRIVE_UNKNOWN: u32 = 0;
    const DRIVE_NO_ROOT_DIR: u32 = 1;
    let mut warnings = Vec::new();
    let mut ok: Vec<PathBuf> = Vec::new();
    let tagged = builtin.into_iter().map(|p| (p, false)).chain(extra.into_iter().map(|p| (p, true)));
    for (c, configured) in tagged {
        let text = c.to_string_lossy().replace('/', "\\");
        let drive = text.get(..3).filter(|d| d.as_bytes()[0].is_ascii_alphabetic() && &d[1..] == ":\\");
        let kind = drive.map(&drive_type);
        if kind.is_some_and(|k| k == DRIVE_UNKNOWN || k == DRIVE_NO_ROOT_DIR) {
            continue;
        }
        let reason = if text.starts_with("\\\\") {
            Some("network folders aren't searched")
        } else if let Some(k) = kind {
            (![DRIVE_REMOVABLE, DRIVE_FIXED, DRIVE_RAMDISK].contains(&k)).then_some("only local drives are searched")
        } else {
            Some("use a full path, like D:\\Projects")
        };
        if let Some(why) = reason {
            if configured {
                warnings.push(format!("config.toml [files] {text}: {why} (skipped)"));
            }
            continue;
        }
        let lower = |p: &PathBuf| p.to_string_lossy().to_lowercase().trim_end_matches('\\').to_string();
        let new = lower(&PathBuf::from(&text));
        let inside = |outer: &str, inner: &str| inner == outer || inner.starts_with(&format!("{outer}\\"));
        if ok.iter().any(|o| inside(&lower(o), &new)) {
            continue;
        }
        ok.retain(|o| !inside(&new, &lower(o)));
        ok.push(PathBuf::from(text));
    }
    (ok, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    /// A fresh folder tree for one test, removed when dropped.
    struct Tree(PathBuf);

    impl Tree {
        fn new(test: &str) -> Tree {
            let root = std::env::temp_dir().join(format!("stride-files-{}-{test}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            Tree(root)
        }
        fn file(&self, rel: &str) -> PathBuf {
            let p = self.0.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, b"x").unwrap();
            p
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = std::process::Command::new("attrib").args(["-h", "-s"]).arg(&self.0).output();
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn all(roots: &[PathBuf], skip: &[String], cap: usize) -> (FileList, bool) {
        walk(roots, skip, cap, false, || false, |_, _, _| true)
    }

    fn names(list: &FileList) -> Vec<String> {
        let mut v: Vec<String> = (0..list.len()).map(|i| list.name(i).to_string()).collect();
        v.sort();
        v
    }

    fn skip_default() -> Vec<String> {
        ["node_modules", ".git"].map(String::from).to_vec()
    }

    #[test]
    fn walk_finds_files_and_folders() {
        let t = Tree::new("finds");
        t.file(r"Budget 2026.xlsx");
        t.file(r"Finance\notes.md");
        let (list, finished) = all(&[t.0.clone()], &[], CAP);
        assert!(finished);
        assert_eq!(names(&list), ["Budget 2026.xlsx", "Finance", "notes.md"]);
        let i = (0..list.len()).find(|&i| list.name(i) == "Finance").unwrap();
        assert!(list.is_dir(i));
        assert!(list.path(i).ends_with(r"\Finance"), "{}", list.path(i));
        assert!(!list.capped);
    }

    #[test]
    fn walk_skips_configured_folder_names() {
        let t = Tree::new("skips");
        t.file(r"app\node_modules\left-pad\index.js");
        t.file(r"app\.git\HEAD");
        t.file(r"app\main.rs");
        let (list, _) = all(&[t.0.clone()], &skip_default(), CAP);
        assert_eq!(names(&list), ["app", "main.rs"]);
    }

    #[test]
    fn walk_skips_hidden_and_system() {
        let t = Tree::new("hidden");
        let secret = t.file("secret.txt");
        t.file("shown.txt");
        assert!(std::process::Command::new("attrib").arg("+h").arg(&secret).status().unwrap().success());
        let (list, _) = all(&[t.0.clone()], &[], CAP);
        assert_eq!(names(&list), ["shown.txt"]);
    }

    #[test]
    fn hidden_root_is_still_walked() {
        let t = Tree::new("hiddenroot");
        t.file("inside.txt");
        assert!(std::process::Command::new("attrib").arg("+h").arg(&t.0).status().unwrap().success());
        let (list, _) = all(&[t.0.clone()], &[], CAP);
        assert_eq!(names(&list), ["inside.txt"]);
    }

    #[test]
    fn walk_skips_junction_loop() {
        let t = Tree::new("loop");
        t.file(r"sub\a.txt");
        let link = t.0.join(r"sub\loop");
        let made = std::process::Command::new("cmd").arg("/c").arg("mklink").arg("/J").arg(&link).arg(&t.0).output().unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stdout));
        let (list, finished) = all(&[t.0.clone()], &[], CAP);
        assert!(finished);
        assert_eq!(names(&list), ["a.txt", "sub"], "the junction is neither listed nor followed");
        let _ = std::fs::remove_dir(&link);
    }

    #[test]
    fn walk_stops_at_cap() {
        let t = Tree::new("cap");
        for i in 0..20 {
            t.file(&format!("f{i}.txt"));
        }
        let (list, _) = all(&[t.0.clone()], &[], 5);
        assert_eq!(list.len(), 5);
        assert!(list.capped);
    }

    #[test]
    fn walk_respects_stop() {
        let t = Tree::new("stop");
        t.file("a.txt");
        let (list, finished) = walk(&[t.0.clone()], &[], CAP, false, || true, |_, _, _| true);
        assert!(!finished);
        assert_eq!(list.len(), 0);
    }

    #[test]
    fn walk_keeps_only_what_keep_accepts() {
        let t = Tree::new("keep");
        t.file(r"docs\report.pdf");
        t.file(r"docs\photo.jpg");
        let (list, _) = walk(&[t.0.clone()], &[], CAP, false, || false, |_, name, _| name.ends_with(".pdf"));
        assert_eq!(names(&list), ["report.pdf"], "folders are still walked even when not kept");
    }

    #[test]
    fn search_ranks_by_name() {
        let t = Tree::new("search");
        t.file(r"budget\other.txt");
        t.file(r"x\Budget 2026.xlsx");
        t.file(r"x\notes.md");
        let (list, _) = all(&[t.0.clone()], &[], CAP);
        let hits: Vec<&str> = search(&list, "budget 2026", 10).into_iter().map(|i| list.name(i)).collect();
        assert_eq!(hits.first(), Some(&"Budget 2026.xlsx"), "{hits:?}");
        assert!(!hits.contains(&"other.txt"), "names are matched, not folders on the path");
    }

    #[test]
    fn search_with_backslash_matches_path() {
        let t = Tree::new("pathsearch");
        t.file(r"finance\notes.md");
        t.file(r"travel\notes.md");
        let (list, _) = all(&[t.0.clone()], &[], CAP);
        let hits: Vec<&str> = search(&list, r"finance\notes", 10).into_iter().map(|i| list.path(i)).collect();
        assert!(hits[0].ends_with(r"finance\notes.md"), "{hits:?}");
    }

    #[test]
    fn search_with_forward_slash_matches_path() {
        let t = Tree::new("slashsearch");
        t.file(r"Personal\Resume\Tiu_Resume_2026.pdf");
        t.file(r"Work\Resume\old.pdf");
        let (list, _) = all(&[t.0.clone()], &[], CAP);
        let hits: Vec<&str> = search(&list, "personal/resume", 10).into_iter().map(|i| list.path(i)).collect();
        assert!(hits.first().is_some_and(|p| p.contains(r"Personal\Resume")), "{hits:?}");
        let fs = searcher(60_000, 0);
        let live = fs.query("personal/resume/tiu", &[t.0.clone()], &[], 8, || {});
        assert_eq!(live.hits.first().map(|h| h.name.as_str()), Some("Tiu_Resume_2026.pdf"), "the live walk reads / too");
    }

    #[test]
    fn local_profile_folders_join_the_known_ones() {
        let me = Path::new(r"C:\Users\me");
        let known = vec![PathBuf::from(r"C:\Users\me\OneDrive\Documents"), PathBuf::from(r"C:\Users\me\Downloads")];
        let all = with_profile_folders(known, me);
        assert!(all.contains(&PathBuf::from(r"C:\Users\me\OneDrive\Documents")), "{all:?}");
        assert!(all.contains(&PathBuf::from(r"C:\Users\me\Documents")), "OneDrive users' old local Documents is searched too: {all:?}");
        let (roots, _) = tidy_roots(all, Vec::new(), |_| 3);
        assert_eq!(roots.iter().filter(|r| r.ends_with("Downloads")).count(), 1, "no duplicates: {roots:?}");
    }

    #[test]
    fn profile_folder_junction_is_not_listed_twice() {
        let t = Tree::new("pjunction");
        t.file(r"OneDrive\Documents\a.txt");
        std::fs::create_dir_all(t.0.join("me")).unwrap();
        let link = t.0.join(r"me\Documents");
        let made = std::process::Command::new("cmd").arg("/c").arg("mklink").arg("/J").arg(&link).arg(t.0.join(r"OneDrive\Documents")).output().unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stdout));
        let all = with_profile_folders(vec![t.0.join(r"OneDrive\Documents")], &t.0.join("me"));
        assert!(!all.contains(&link), "the junction is the same folder: {all:?}");
        assert!(all.contains(&t.0.join(r"me\Downloads")), "{all:?}");
        let _ = std::fs::remove_dir(&link);
    }

    #[test]
    fn strip_profile_keeps_what_the_row_shows() {
        let me = r"C:\Users\me";
        assert_eq!(strip_profile(r"C:\Users\me\Downloads\a.pdf", me), r"Downloads\a.pdf");
        assert_eq!(strip_profile(r"c:\users\ME\Documents\b.md", me), r"Documents\b.md");
        assert_eq!(strip_profile(r"C:\Users\meadow\c.txt", me), r"C:\Users\meadow\c.txt");
        assert_eq!(strip_profile(r"D:\Projects\x", me), r"D:\Projects\x");
        assert_eq!(strip_profile(r"D:\Photo\日本\x.jpg", me), r"D:\Photo\日本\x.jpg");
    }

    #[test]
    fn space_after_a_slash_still_separates() {
        let t = Tree::new("slashspace");
        t.file(r"Personal\Resume\cv.pdf");
        let (list, _) = all(&[t.0.clone()], &[], CAP);
        let hits: Vec<&str> = search(&list, "personal/ resume", 10).into_iter().map(|i| list.name(i)).collect();
        assert!(hits.contains(&"Resume"), "{hits:?}");
    }

    #[test]
    fn contains_only_listed_paths() {
        let t = Tree::new("contains");
        let f = t.file("a.txt");
        let (list, _) = all(&[t.0.clone()], &[], CAP);
        assert!(list.contains(f.to_str().unwrap()));
        assert!(!list.contains(r"C:\Windows\System32\cmd.exe"));
    }

    #[test]
    fn tidy_roots_refuses_network_relative_and_nested() {
        let drive = |root: &str| if root.starts_with('Z') { 4 } else if root.starts_with('E') { 5 } else { 3 };
        let candidates = [r"C:\Users\me\Documents", r"C:\Users\me\Documents\Work", r"\\srv\share", "//srv/share", r"Z:\net", r"E:\", "relative", r"D:\Projects", r"d:\projects"];
        let (roots, warnings) = tidy_roots(Vec::new(), candidates.iter().map(PathBuf::from).collect(), drive);
        assert_eq!(roots, [PathBuf::from(r"C:\Users\me\Documents"), PathBuf::from(r"D:\Projects")]);
        assert_eq!(warnings.len(), 5, "{warnings:?}"); // two UNC, network Z:, CD E:, relative
        assert!(warnings.iter().any(|w| w.contains(r"\\srv\share")), "{warnings:?}");
    }

    fn searcher(idle_ms: u64, build_delay_ms: u64) -> Arc<FileSearch> {
        Arc::new(FileSearch::new(Duration::from_millis(idle_ms), Duration::from_millis(build_delay_ms)))
    }

    fn wait_until(what: &str, ms: u64, f: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_millis(ms);
        while !f() {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn first_query_answers_live_then_builds_the_list() {
        let t = Tree::new("lifecycle");
        t.file(r"Finance\Budget 2026.xlsx");
        let fs = searcher(60_000, 0);
        let first = fs.query("budget", &[t.0.clone()], &[], 8, || {});
        assert_eq!(first.hits.iter().map(|h| h.name.as_str()).collect::<Vec<_>>(), ["Budget 2026.xlsx"]);
        wait_until("the build", 2000, || fs.has_list());
        let second = fs.query("budget", &[t.0.clone()], &[], 8, || {});
        assert_eq!(second.hits.len(), 1);
        assert!(!second.loading);
    }

    #[test]
    fn drop_after_idle() {
        let t = Tree::new("drop");
        t.file("a.txt");
        let fs = searcher(50, 0);
        fs.query("a", &[t.0.clone()], &[], 8, || {});
        wait_until("the drop", 2000, || !fs.has_list() && !fs.building.load(SeqCst) && !fs.dropper.load(SeqCst));
        assert!(fs.live.lock().unwrap().is_empty());
    }

    #[test]
    fn slow_build_still_dropped() {
        let t = Tree::new("slowbuild");
        t.file("a.txt");
        let fs = searcher(50, 300); // the build finishes long after the idle time
        fs.query("a", &[t.0.clone()], &[], 8, || {});
        std::thread::sleep(Duration::from_millis(100)); // the first dropper has come and gone
        wait_until("the build", 3000, || !fs.building.load(SeqCst));
        wait_until("the drop after the build", 3000, || !fs.has_list() && !fs.dropper.load(SeqCst));
    }

    #[test]
    fn newer_search_postpones_drop() {
        let t = Tree::new("postpone");
        t.file("a.txt");
        let fs = searcher(400, 0);
        fs.query("a", &[t.0.clone()], &[], 8, || {});
        wait_until("the build", 2000, || fs.has_list());
        std::thread::sleep(Duration::from_millis(250));
        let second = Instant::now();
        fs.query("a", &[t.0.clone()], &[], 8, || {});
        std::thread::sleep(Duration::from_millis(250));
        assert!(fs.has_list(), "kept: the newest search was only 250 ms ago");
        wait_until("the drop", 3000, || !fs.has_list());
        let after = second.elapsed();
        assert!(after >= Duration::from_millis(400) && after < Duration::from_millis(900), "dropped {after:?} after the newest search");
    }

    #[test]
    fn config_change_rebuilds() {
        let a = Tree::new("cfg-a");
        a.file("alpha.txt");
        let b = Tree::new("cfg-b");
        b.file("beta.txt");
        let fs = searcher(60_000, 0);
        fs.query("alpha", &[a.0.clone()], &[], 8, || {});
        wait_until("the build", 2000, || fs.has_list());
        let now = fs.query("beta", &[b.0.clone()], &[], 8, || {});
        assert_eq!(now.hits.len(), 1, "a list built from other folders never answers");
    }

    #[test]
    fn open_file_refuses_unlisted_path() {
        let t = Tree::new("allowed");
        let f = t.file("a.txt");
        let fs = searcher(60_000, 0);
        fs.query("a", &[t.0.clone()], &[], 8, || {});
        assert!(fs.allowed(f.to_str().unwrap()), "found by the live walk");
        wait_until("the build", 2000, || fs.has_list());
        assert!(fs.allowed(f.to_str().unwrap()), "in the list");
        assert!(!fs.allowed(r"C:\Windows\System32\cmd.exe"));
    }

    #[test]
    fn parent_label_relative_to_profile() {
        let me = r"C:\Users\me";
        assert_eq!(parent_label(r"C:\Users\me\Documents\Finance\a.xlsx", me), r"Documents\Finance");
        assert_eq!(parent_label(r"C:\Users\me\a.txt", me), r"C:\Users\me");
        assert_eq!(parent_label(r"D:\Projects\home\b.md", me), r"D:\Projects\home");
        assert_eq!(parent_label(r"C:\Users\meadow\c.txt", me), r"C:\Users\meadow");
        // a multi-byte character where the profile's length ends must not panic
        assert_eq!(parent_label(r"D:\Photo\日本\x.jpg", me), r"D:\Photo\日本");
        assert_eq!(parent_label(r"C:\Users\Zoë\Documents\a.txt", r"C:\Users\Zoë"), "Documents");
    }

    #[test]
    fn built_is_stamped_when_the_walk_ends() {
        let t = Tree::new("stamp");
        t.file("a.txt");
        let start = Instant::now();
        let (list, _) = walk(&[t.0.clone()], &[], CAP, false, || false, |_, _, _| {
            std::thread::sleep(Duration::from_millis(60));
            true
        });
        assert!(list.built >= start + Duration::from_millis(60), "a slow build must not count as stale on arrival");
    }

    #[test]
    fn stop_is_checked_between_folders_too() {
        let t = Tree::new("emptydirs");
        for i in 0..30 {
            std::fs::create_dir_all(t.0.join(format!("d{i}"))).unwrap();
        }
        let calls = std::sync::atomic::AtomicUsize::new(0);
        // true from the 31st check: after the root's 30 entries, at the first empty folder.
        let (_, finished) = walk(&[t.0.clone()], &[], CAP, false, || calls.fetch_add(1, SeqCst) >= 30, |_, _, _| true);
        assert!(!finished, "a run of empty folders must still be interruptible");
    }

    #[test]
    fn built_in_folders_never_warn_and_unplugged_drives_are_silent() {
        let drive = |root: &str| match &root[..1] { "Z" => 4, "F" => 1, _ => 3 };
        let builtin = [r"C:\Users\me\Desktop", r"Z:\Videos", r"\\srv\music", r"F:\Pictures"].map(PathBuf::from).to_vec();
        let extra = [r"F:\", r"G:\Work"].map(PathBuf::from).to_vec();
        let (roots, warnings) = tidy_roots(builtin, extra, drive);
        assert_eq!(roots, [PathBuf::from(r"C:\Users\me\Desktop"), PathBuf::from(r"G:\Work")]);
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn single_quoted_folders_parse() {
        let l = crate::config::parse("[files]\nfolders = ['D:\\Projects']\n");
        assert!(l.errors.is_empty(), "{:?}", l.errors);
        assert_eq!(l.config.files.folders, [r"D:\Projects"]);
    }

    // Reads the owner's real folders; run with `cargo test measure_default_roots -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn measure_default_roots() {
        let (roots, warnings) = known_roots(&[]);
        let t = std::time::Instant::now();
        let (list, finished) = walk(&roots, &crate::config::parse(crate::config::DEFAULT_TOML).config.files.skip, CAP, false, || false, |_, _, _| true);
        eprintln!("roots {roots:?} warnings {warnings:?}");
        eprintln!("{} entries, capped {}, finished {finished}, {:?}, {} KB", list.len(), list.capped, t.elapsed(), list.bytes() / 1024);
        let t = std::time::Instant::now();
        let q = std::env::var("STRIDE_Q").unwrap_or_else(|_| "notes".into());
        let hits = search(&list, &q, 8);
        eprintln!("search {q:?}: {} hits in {:?}", hits.len(), t.elapsed());
        for &i in hits.iter().take(3) {
            eprintln!("  {}", list.path(i));
        }
    }

    fn memory_kb() -> (u64, u64) {
        let ps = format!("$p = Get-Process -Id {}; \"$($p.WorkingSet64/1KB) $($p.PrivateMemorySize64/1KB)\"", std::process::id());
        let out = std::process::Command::new("powershell").args(["-NoProfile", "-Command", &ps]).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let mut it = text.split_whitespace().map(|n| n.parse::<f64>().unwrap_or(0.0) as u64);
        (it.next().unwrap_or(0), it.next().unwrap_or(0))
    }

    // The owner's real folders: `cargo test measure_lifecycle -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn measure_lifecycle() {
        let (roots, _) = known_roots(&[]);
        let skip = crate::config::parse(crate::config::DEFAULT_TOML).config.files.skip;
        let fs = searcher(1500, 0);
        let before = memory_kb();
        let t = Instant::now();
        let first = fs.query("notes", &roots, &skip, 8, || {});
        eprintln!("first (live) query: {} hits in {:?}", first.hits.len(), t.elapsed());
        wait_until("the build", 30_000, || !fs.building.load(SeqCst) && fs.has_list());
        let built = memory_kb();
        let t = Instant::now();
        let warm = fs.query("notes", &roots, &skip, 8, || {});
        eprintln!("warm query: {} hits in {:?}", warm.hits.len(), t.elapsed());
        wait_until("the drop", 30_000, || !fs.has_list() && !fs.dropper.load(SeqCst));
        std::thread::sleep(Duration::from_millis(300));
        let after = memory_kb();
        eprintln!("working set / private KB: before {before:?}, built {built:?}, dropped {after:?}");
    }

    #[test]
    fn config_files_defaults() {
        let l = crate::config::parse(crate::config::DEFAULT_TOML);
        assert!(l.config.files.folders.is_empty());
        assert!(l.config.files.skip.iter().any(|s| s == "node_modules"));
        let _ = Path::new("");
    }
}
