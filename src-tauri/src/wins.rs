//! Open windows for the switcher (plan 0.2 §1.4): which to list, in what order, and how to
//! switch to one. Never sends messages to other apps' windows, so a hung app can't freeze
//! Stride (GetWindowTextW doesn't send messages across processes).

use std::sync::atomic::{AtomicIsize, Ordering::SeqCst};

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GA_ROOTOWNER, GWL_EXSTYLE, GetAncestor, GetClassNameW, GetForegroundWindow, GetLastActivePopup,
    GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsHungAppWindow, IsIconic,
    IsWindow, IsWindowVisible, SW_RESTORE, SetForegroundWindow, ShowWindowAsync, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, PWSTR};

/// The window the user was in when the panel opened; window mode lists it first.
pub static PREVIOUS: AtomicIsize = AtomicIsize::new(0);

/// Plain facts about a top-level window, read by `list` and judged by `is_switchable`.
#[derive(Debug, Clone)]
pub struct Attrs {
    pub visible: bool,
    pub cloaked: bool,
    pub title: String,
    pub tool: bool,
    pub app_window: bool,
    pub no_activate: bool,
    pub class: String,
    pub own_process: bool,
    /// The window Alt+Tab would show for its owner chain (`alt_tab_representative`).
    pub representative: bool,
}

/// Windows' own Alt+Tab rules, as plain logic so they can be tested.
pub fn is_switchable(a: &Attrs) -> bool {
    a.visible
        && !a.cloaked
        && !a.title.trim().is_empty()
        && (!a.tool || a.app_window)
        && !a.no_activate
        && a.class != "Progman"
        && a.class != "WorkerW"
        && !a.own_process
        && a.representative
}

/// Whether a window on the owner walk could itself be listed: visible, not cloaked, and not a
/// floating tool palette or no-activate overlay. Only these can represent their app.
pub fn walk_eligible(visible: bool, cloaked: bool, ex_style: u32) -> bool {
    let tool = ex_style & WS_EX_TOOLWINDOW.0 != 0 && ex_style & WS_EX_APPWINDOW.0 == 0;
    visible && !cloaked && !tool && ex_style & WS_EX_NOACTIVATE.0 == 0
}

fn cloaked(hwnd: HWND) -> bool {
    let mut c = 0u32;
    let _ = unsafe { DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut c as *mut _ as *mut _, size_of::<u32>() as u32) };
    c != 0
}

/// Raymond Chen's Alt+Tab owner walk: from the root owner, follow last-active popups. The
/// last *visible* window on the walk represents the app, so a hidden owner (Delphi/WinForms)
/// doesn't hide the app, and a dialog that was hidden rather than destroyed doesn't either.
pub fn alt_tab_representative(
    hwnd: isize,
    root_owner: impl Fn(isize) -> isize,
    last_active_popup: impl Fn(isize) -> isize,
    visible: impl Fn(isize) -> bool,
) -> bool {
    let mut cur = root_owner(hwnd);
    let mut best = visible(cur).then_some(cur);
    for _ in 0..16 {
        let next = last_active_popup(cur);
        if next == cur {
            break;
        }
        if visible(next) {
            best = Some(next);
        }
        cur = next;
    }
    best == Some(hwnd)
}

pub fn exe_stem(path: &str) -> String {
    let file = path.rsplit(['\\', '/']).next().unwrap_or("");
    file.strip_suffix(".exe").or_else(|| file.strip_suffix(".EXE")).unwrap_or(file).to_string()
}

/// The detail line: the program's name; Store apps all run in ApplicationFrameHost, so they
/// get their app's name from the index instead.
pub fn detail_for(exe_path: &str, store_app_name: Option<&str>) -> String {
    let stem = exe_stem(exe_path);
    if stem.eq_ignore_ascii_case("ApplicationFrameHost") {
        return store_app_name.unwrap_or("Store app").to_string();
    }
    stem
}

/// The saved window first, the rest in their most-recent-first order.
pub fn saved_first(mut order: Vec<isize>, saved: isize) -> Vec<isize> {
    if let Some(i) = order.iter().position(|&h| h == saved && saved != 0) {
        let h = order.remove(i);
        order.insert(0, h);
    }
    order
}

/// One switchable window as the search needs it.
pub struct Window {
    pub hwnd: isize,
    pub pid: u32,
    pub title: String,
    pub exe: String,
    /// The window's app ID, if set: matches Store apps and pinned apps in the index.
    pub app_id: Option<String>,
}

fn h(hwnd: isize) -> HWND {
    HWND(hwnd as *mut _)
}

fn text(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; len as usize + 1];
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn pid_of(hwnd: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

fn exe_path(pid: u32) -> String {
    unsafe {
        let Ok(proc) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(proc, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(proc);
        if ok { String::from_utf16_lossy(&buf[..len as usize]) } else { String::new() }
    }
}

fn app_id(hwnd: HWND) -> Option<String> {
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd).ok()?;
        let mut value = store.GetValue(&PKEY_AppUserModel_ID).ok()?;
        let p = PropVariantToStringAlloc(&value);
        let _ = PropVariantClear(&mut value); // the PROPVARIANT owns its string; free it
        let p = p.ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.filter(|s| !s.is_empty())
    }
}

fn attrs(hwnd: HWND, own_pid: u32) -> Attrs {
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let mut class = [0u16; 64];
        let n = GetClassNameW(hwnd, &mut class);
        let me = hwnd.0 as isize;
        Attrs {
            visible: IsWindowVisible(hwnd).as_bool(),
            cloaked: cloaked(hwnd),
            title: text(hwnd),
            tool: ex & WS_EX_TOOLWINDOW.0 != 0,
            app_window: ex & WS_EX_APPWINDOW.0 != 0,
            no_activate: ex & WS_EX_NOACTIVATE.0 != 0,
            class: String::from_utf16_lossy(&class[..n.max(0) as usize]),
            own_process: pid_of(hwnd) == own_pid,
            representative: alt_tab_representative(
                me,
                |x| GetAncestor(h(x), GA_ROOTOWNER).0 as isize,
                |x| GetLastActivePopup(h(x)).0 as isize,
                |x| {
                    let ex = GetWindowLongPtrW(h(x), GWL_EXSTYLE) as u32;
                    walk_eligible(IsWindowVisible(h(x)).as_bool(), cloaked(h(x)), ex)
                },
            ),
        }
    }
}

unsafe extern "system" fn collect(hwnd: HWND, out: LPARAM) -> BOOL {
    let list = unsafe { &mut *(out.0 as *mut Vec<isize>) };
    list.push(hwnd.0 as isize);
    BOOL(1)
}

/// The switchable windows, most recent first, with the window the user came from first.
pub fn list() -> Vec<Window> {
    let mut all: Vec<isize> = Vec::new();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED); // the app-ID property store is COM
        let _ = EnumWindows(Some(collect), LPARAM(&mut all as *mut _ as isize));
    }
    let own = std::process::id();
    // Cheap checks first: most top-level windows are hidden, and Stride's own are never listed
    // (reading their titles would wait on Stride's own UI thread).
    let keep: Vec<isize> = all
        .into_iter()
        .filter(|&w| unsafe { IsWindowVisible(h(w)) }.as_bool() && pid_of(h(w)) != own)
        .filter(|&w| is_switchable(&attrs(h(w), own)))
        .collect();
    saved_first(keep, PREVIOUS.load(SeqCst))
        .into_iter()
        .map(|w| {
            let pid = pid_of(h(w));
            Window { hwnd: w, pid, title: text(h(w)), exe: exe_path(pid), app_id: app_id(h(w)) }
        })
        .collect()
}

/// Remember the window the user is in, unless it's Stride's own (tray Open while open).
pub fn remember_foreground() {
    let fg = unsafe { GetForegroundWindow() };
    if !fg.is_invalid() && pid_of(fg) != std::process::id() {
        PREVIOUS.store(fg.0 as isize, SeqCst);
    }
}

/// Bring a listed window to the front, and confirm it really happened: SetForegroundWindow
/// can report success and only flash the taskbar button.
pub fn switch_to(hwnd: isize, pid: u32) -> Result<(), String> {
    let w = h(hwnd);
    unsafe {
        if !IsWindow(Some(w)).as_bool() || pid_of(w) != pid {
            return Err("That window is gone".into());
        }
        let title = text(w);
        if IsHungAppWindow(w).as_bool() {
            return Err(format!("{title} isn't responding"));
        }
        if IsIconic(w).as_bool() {
            let _ = ShowWindowAsync(w, SW_RESTORE); // async: never waits on the other app
        }
        let _ = SetForegroundWindow(w);
        for _ in 0..15 {
            let fg = GetForegroundWindow();
            // The app may hand activation to another of its own windows: that's a success too.
            if fg == w || pid_of(fg) == pid {
                return Ok(());
            }
            // Focus went to something else: report it rather than fight for it.
            if !fg.is_invalid() && pid_of(fg) != std::process::id() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
            let _ = SetForegroundWindow(w);
        }
        Err(format!("Couldn't switch to {title}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn normal() -> Attrs {
        Attrs { visible: true, cloaked: false, title: "Doc".into(), tool: false, app_window: false, no_activate: false, class: "Chrome".into(), own_process: false, representative: true }
    }

    #[test]
    fn is_switchable_cases() {
        assert!(is_switchable(&normal()));
        assert!(is_switchable(&Attrs { tool: true, app_window: true, ..normal() }));
        for a in [
            Attrs { visible: false, ..normal() },
            Attrs { cloaked: true, ..normal() },
            Attrs { title: "  ".into(), ..normal() },
            Attrs { tool: true, ..normal() },
            Attrs { no_activate: true, ..normal() },
            Attrs { class: "Progman".into(), ..normal() },
            Attrs { class: "WorkerW".into(), ..normal() },
            Attrs { own_process: true, ..normal() },
            Attrs { representative: false, ..normal() },
        ] {
            assert!(!is_switchable(&a), "{a:?}");
        }
    }

    /// A fake window tree: owner links, last-active popups, visibility.
    struct Tree {
        root: Vec<(isize, isize)>,
        popup: Vec<(isize, isize)>,
        hidden: Vec<isize>,
    }

    impl Tree {
        fn rep(&self, hwnd: isize) -> bool {
            let look = |m: &Vec<(isize, isize)>, h: isize| m.iter().find(|(k, _)| *k == h).map_or(h, |(_, v)| *v);
            alt_tab_representative(hwnd, |h| look(&self.root, h), |h| look(&self.popup, h), |h| !self.hidden.contains(&h))
        }
    }

    #[test]
    fn owner_walk() {
        // a) a plain window represents itself
        assert!(Tree { root: vec![], popup: vec![], hidden: vec![] }.rep(1));
        // b) main window 1 with a visible dialog 2: the dialog represents the app
        let b = Tree { root: vec![(2, 1)], popup: vec![(1, 2)], hidden: vec![] };
        assert!(!b.rep(1));
        assert!(b.rep(2));
        // c) a hidden owner 9 (Delphi/WinForms style) with main form 1: the form is listed
        let c = Tree { root: vec![(1, 9)], popup: vec![(9, 1)], hidden: vec![9] };
        assert!(c.rep(1));
        // d) main window 1 whose last popup 3 was hidden, not destroyed: the app stays listed
        let d = Tree { root: vec![(3, 1)], popup: vec![(1, 3)], hidden: vec![3] };
        assert!(d.rep(1));
        // e) main window 1 whose last active popup 4 is a floating tool palette (not listable):
        //    the main window still represents the app
        let e = Tree { root: vec![(4, 1)], popup: vec![(1, 4)], hidden: vec![4] };
        assert!(e.rep(1));
    }

    // Only windows Alt+Tab could show count on the owner walk; a floating tool palette that
    // was clicked last must not stand in for (and so hide) its app.
    #[test]
    fn walk_counts_only_listable_windows() {
        assert!(walk_eligible(true, false, 0));
        assert!(!walk_eligible(false, false, 0));
        assert!(!walk_eligible(true, true, 0));
        assert!(!walk_eligible(true, false, WS_EX_TOOLWINDOW.0));
        assert!(walk_eligible(true, false, WS_EX_TOOLWINDOW.0 | WS_EX_APPWINDOW.0));
        assert!(!walk_eligible(true, false, WS_EX_NOACTIVATE.0));
    }

    #[test]
    fn store_app_detail_from_index_or_fallback() {
        assert_eq!(detail_for(r"C:\Windows\System32\ApplicationFrameHost.exe", Some("Calculator")), "Calculator");
        assert_eq!(detail_for(r"C:\Windows\System32\ApplicationFrameHost.exe", None), "Store app");
        assert_eq!(detail_for(r"C:\Program Files\Vivaldi\vivaldi.exe", None), "vivaldi");
        assert_eq!(detail_for("", None), "");
    }

    #[test]
    fn exe_stem_of_paths() {
        assert_eq!(exe_stem(r"C:\Users\me\AppData\Local\Programs\Microsoft VS Code\Code.exe"), "Code");
        assert_eq!(exe_stem("notepad.exe"), "notepad");
        assert_eq!(exe_stem(""), "");
    }

    // Reads this machine's real windows; run with `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn lists_real_windows_without_desktop_or_self() {
        let ws = list();
        assert!(!ws.is_empty(), "no windows listed");
        for w in &ws {
            assert!(!w.title.trim().is_empty());
            assert_ne!(w.pid, std::process::id());
            assert_ne!(w.title, "Program Manager");
        }
    }

    #[test]
    fn previous_window_order() {
        // the saved window moves to the front; the rest keep their order
        assert_eq!(saved_first(vec![5, 7, 9], 9), vec![9, 5, 7]);
        assert_eq!(saved_first(vec![5, 7, 9], 0), vec![5, 7, 9]);
        assert_eq!(saved_first(vec![5, 7, 9], 4), vec![5, 7, 9]);
    }
}
