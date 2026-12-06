//! Global hotkey through a low-level keyboard hook (spec §5.2). `RegisterHotKey` can't
//! take Win+Space from the shell, so the hook swallows the key itself.

use std::cell::RefCell;
use std::sync::atomic::{AtomicU16, AtomicU32, AtomicU64, Ordering::SeqCst};

use windows::Win32::Foundation::{LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
    VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetClassNameW, GetForegroundWindow, GetMessageW, GetWindowRect, HC_ACTION,
    IsZoomed, KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG,
    PostThreadMessageW, SetWindowsHookExW, TranslateMessage, WH_KEYBOARD_LL, WM_APP, WM_KEYDOWN,
    WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hotkey {
    pub win: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub vk: u16,
}

/// Parse "win+space", "alt+f2", "ctrl+shift+k"... At least one modifier and exactly one key.
pub fn parse(s: &str) -> Result<Hotkey, String> {
    let mut h = Hotkey { win: false, ctrl: false, alt: false, shift: false, vk: 0 };
    for part in s.split('+').map(|p| p.trim().to_lowercase()) {
        match part.as_str() {
            "win" => h.win = true,
            "ctrl" => h.ctrl = true,
            "alt" => h.alt = true,
            "shift" => h.shift = true,
            key => {
                if h.vk != 0 {
                    return Err(format!("hotkey \"{s}\" has more than one key"));
                }
                h.vk = key_code(key).ok_or_else(|| format!("hotkey \"{s}\": unknown key \"{key}\""))?;
            }
        }
    }
    if h.vk == 0 {
        return Err(format!("hotkey \"{s}\" has no key"));
    }
    if !(h.win || h.ctrl || h.alt || h.shift) {
        return Err(format!("hotkey \"{s}\" needs a modifier (win, ctrl, alt or shift)"));
    }
    if !(h.win || h.ctrl || h.alt) && !(0x70..=0x7B).contains(&h.vk) {
        return Err(format!("hotkey \"{s}\" would take over typing; add win, ctrl or alt"));
    }
    Ok(h)
}

fn key_code(key: &str) -> Option<u16> {
    let c: Vec<char> = key.chars().collect();
    match key {
        "space" => Some(0x20),
        "enter" => Some(0x0D),
        "tab" => Some(0x09),
        _ if c.len() == 1 && (c[0].is_ascii_lowercase() || c[0].is_ascii_digit()) => Some(c[0].to_ascii_uppercase() as u16),
        _ => match key.strip_prefix('f')?.parse::<u16>().ok()? {
            n @ 1..=12 => Some(0x6F + n),
            _ => None,
        },
    }
}

fn pack(h: Hotkey) -> u64 {
    h.vk as u64 | (h.win as u64) << 16 | (h.ctrl as u64) << 17 | (h.alt as u64) << 18 | (h.shift as u64) << 19
}

fn unpack(v: u64) -> Hotkey {
    Hotkey { vk: v as u16, win: v >> 16 & 1 == 1, ctrl: v >> 17 & 1 == 1, alt: v >> 18 & 1 == 1, shift: v >> 19 & 1 == 1 }
}

static ACTIVE: AtomicU64 = AtomicU64::new(0);
/// The hotkey's key while it is held down, and when it last went down (`Held`).
static HELD_VK: AtomicU16 = AtomicU16::new(0);
static HELD_AT: AtomicU32 = AtomicU32::new(0);
static THREAD: AtomicU32 = AtomicU32::new(0);
const WM_FIRE: u32 = WM_APP + 1;
/// Unassigned virtual key, sent so releasing Win doesn't open Start (AutoHotkey's trick).
const MASK_VK: u16 = 0xE8;

thread_local! {
    static ON_FIRE: RefCell<Option<Box<dyn Fn()>>> = RefCell::new(None);
}

/// Replace the active hotkey; the next keypress uses it.
pub fn set(h: Hotkey) {
    ACTIVE.store(pack(h), SeqCst);
}

fn held(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(vk.0 as i32) as u16 & 0x8000 != 0 }
}

fn mods_match(h: Hotkey) -> bool {
    (held(VK_LWIN) || held(VK_RWIN)) == h.win && held(VK_CONTROL) == h.ctrl && held(VK_MENU) == h.alt && held(VK_SHIFT) == h.shift
}

#[derive(Debug, PartialEq)]
enum Decision {
    Pass,
    Swallow,
    Fire,
}

/// The hotkey's key while held: its auto-repeats and key-up are swallowed too.
#[derive(Debug, Default, Clone, Copy)]
struct Held {
    vk: u16,
    /// Hook timestamp (ms) of its latest key-down.
    at: u32,
}

/// Longest gap between auto-repeats (Windows' slowest repeat delay is 1 s; rate gaps are
/// far shorter). A longer gap means the key-up was lost and this is a fresh press.
const REPEAT_GAP_MS: u32 = 1100;

/// What to do with one key event at hook time `t`. A key-up can be lost (released while an
/// elevated window or the secure desktop had input), so stale state must never eat a press.
fn decide(down: bool, vk: u16, h: Hotkey, mods_held: bool, fullscreen: bool, t: u32, held: &mut Held) -> Decision {
    if !down {
        if vk == held.vk {
            held.vk = 0;
            return Decision::Swallow;
        }
        return Decision::Pass;
    }
    if vk == h.vk && mods_held {
        if held.vk == vk && t.wrapping_sub(held.at) <= REPEAT_GAP_MS {
            held.at = t;
            return Decision::Swallow; // auto-repeat while held: don't toggle again
        }
        if fullscreen {
            held.vk = 0;
            return Decision::Pass;
        }
        *held = Held { vk, at: t };
        return Decision::Fire;
    }
    if held.vk == vk {
        held.vk = 0;
    }
    Decision::Pass
}

// Must stay fast: Windows silently removes a hook that takes too long.
unsafe extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let msg = wparam.0 as u32;
        let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        if kb.flags.0 & LLKHF_INJECTED.0 == 0 && (down || msg == WM_KEYUP || msg == WM_SYSKEYUP) {
            let vk = kb.vkCode as u16;
            let h = unpack(ACTIVE.load(SeqCst));
            let mut held = Held { vk: HELD_VK.load(SeqCst), at: HELD_AT.load(SeqCst) };
            let mods_held = vk == h.vk && mods_match(h);
            // Only checked on a hotkey match: cheap user32 calls, but no need on every key.
            let fullscreen = down && mods_held && foreground_is_fullscreen();
            let decision = decide(down, vk, h, mods_held, fullscreen, kb.time, &mut held);
            HELD_VK.store(held.vk, SeqCst);
            HELD_AT.store(held.at, SeqCst);
            match decision {
                Decision::Pass => {}
                Decision::Swallow => return LRESULT(1),
                Decision::Fire => {
                    let _ = unsafe { PostThreadMessageW(THREAD.load(SeqCst), WM_FIRE, WPARAM(0), LPARAM(0)) };
                    return LRESULT(1);
                }
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

fn send_mask_key() {
    let key = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(MASK_VK), wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    };
    let inputs = [key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)];
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
}

/// Does a window (left, top, right, bottom) fill its monitor the way a full-screen app does?
/// Maximized windows can fill it too when the taskbar auto-hides, but they aren't full screen.
fn covers_monitor(win: (i32, i32, i32, i32), mon: (i32, i32, i32, i32), maximized: bool, desktop: bool) -> bool {
    !maximized && !desktop && win.0 <= mon.0 && win.1 <= mon.1 && win.2 >= mon.2 && win.3 >= mon.3
}

/// Is the window the user is in full screen? Asked per window, not system-wide, so a game
/// full screen on one monitor doesn't block the hotkey on another (spec §5.2).
fn foreground_is_fullscreen() -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        let mut win = RECT::default();
        if fg.is_invalid() || GetWindowRect(fg, &mut win).is_err() {
            return false;
        }
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST), &mut info).as_bool() {
            return false;
        }
        let mut buf = [0u16; 16];
        let len = GetClassNameW(fg, &mut buf) as usize;
        let class = String::from_utf16_lossy(&buf[..len]);
        let desktop = class == "Progman" || class == "WorkerW";
        let m = info.rcMonitor;
        covers_monitor((win.left, win.top, win.right, win.bottom), (m.left, m.top, m.right, m.bottom), IsZoomed(fg).as_bool(), desktop)
    }
}

/// Start the hook thread. `on_fire` runs on that thread, so it must only hand work off.
pub fn start(initial: Hotkey, on_fire: impl Fn() + Send + 'static) {
    set(initial);
    std::thread::Builder::new()
        .name("hotkey".into())
        .spawn(move || unsafe {
            THREAD.store(GetCurrentThreadId(), SeqCst);
            ON_FIRE.with(|f| *f.borrow_mut() = Some(Box::new(on_fire)));
            let module = GetModuleHandleW(None).ok();
            if let Err(e) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), module.map(Into::into), 0) {
                eprintln!("hotkey: SetWindowsHookExW failed: {e}");
                return;
            }
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                match msg.message {
                    WM_FIRE => {
                        let h = unpack(ACTIVE.load(SeqCst));
                        if h.win || h.alt {
                            // The modifier is still held, so its release now counts as "used".
                            // Sent from another thread so the hook never waits on itself.
                            std::thread::spawn(send_mask_key);
                        }
                        ON_FIRE.with(|f| f.borrow().as_ref().map(|f| f()));
                    }
                    _ => {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            }
        })
        .expect("spawn hotkey thread");
}

/// The helper exits before Tauri sets DPI awareness, so set it here: otherwise window and
/// monitor rects come back scaled and rounded, and the full-screen check can miss by a pixel.
fn make_dpi_aware() {
    use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// Windows stops calling a keyboard hook while a WebView2 window of the *same process* has
/// focus (tauri-apps/wry#1761), so the hook lives in a helper copy of this exe and reports
/// over a pipe. Run as `<exe> --hotkey-helper <hotkey>`; each stdin line replaces the hotkey;
/// stdin closing (the app quit or crashed) ends the helper.
pub fn run_helper(initial: &str) -> ! {
    use std::io::Write;
    make_dpi_aware();
    let h = parse(initial).or_else(|_| parse("win+space")).expect("valid fallback");
    start(h, || {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "fire").and_then(|_| out.flush());
    });
    for line in std::io::stdin().lines().map_while(Result::ok) {
        if let Ok(h) = parse(line.trim()) {
            set(h);
        }
    }
    std::process::exit(0)
}

/// App side: start the helper; `on_fire` runs on a reader thread for each hotkey press and
/// `on_exit` once if the helper dies. Write a hotkey line to the returned pipe to change it.
pub fn spawn_helper(
    hotkey: &str,
    on_fire: impl Fn() + Send + 'static,
    on_exit: impl FnOnce() + Send + 'static,
) -> std::io::Result<std::process::ChildStdin> {
    use std::io::BufRead;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut child = Command::new(std::env::current_exe()?)
        .args(["--hotkey-helper", hotkey])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()?;
    let out = child.stdout.take().expect("piped stdout");
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
            if line == "fire" {
                on_fire();
            }
        }
        on_exit();
    });
    Ok(child.stdin.take().expect("piped stdin"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hk(win: bool, ctrl: bool, alt: bool, shift: bool, vk: u16) -> Hotkey {
        Hotkey { win, ctrl, alt, shift, vk }
    }

    #[test]
    fn parses_default() {
        assert_eq!(parse("win+space").unwrap(), hk(true, false, false, false, 0x20));
    }

    #[test]
    fn case_and_spaces_ignored() {
        assert_eq!(parse(" Alt + Space ").unwrap(), hk(false, false, true, false, 0x20));
    }

    #[test]
    fn letters_digits_function_keys() {
        assert_eq!(parse("ctrl+shift+k").unwrap(), hk(false, true, false, true, 0x4B));
        assert_eq!(parse("win+1").unwrap().vk, 0x31);
        assert_eq!(parse("alt+f2").unwrap().vk, 0x71);
        assert_eq!(parse("alt+f12").unwrap().vk, 0x7B);
    }

    #[test]
    fn requires_a_modifier() {
        assert!(parse("space").is_err());
    }

    // shift+a would eat every capital A typed anywhere.
    #[test]
    fn rejects_shift_only_hotkeys() {
        assert!(parse("shift+a").is_err());
        assert!(parse("shift+space").is_err());
        assert!(parse("shift+enter").is_err());
        assert!(parse("ctrl+shift+a").is_ok());
        assert!(parse("shift+f2").is_ok());
    }

    #[test]
    fn rejects_unknown_and_double_keys() {
        assert!(parse("win+banana").is_err());
        assert!(parse("win+a+b").is_err());
        assert!(parse("win+").is_err());
        assert!(parse("").is_err());
        assert!(parse("win+f13").is_err());
    }

    const WIN_SPACE: Hotkey = Hotkey { win: true, ctrl: false, alt: false, shift: false, vk: 0x20 };

    fn d(down: bool, vk: u16, mods: bool, fs: bool, t: u32, held: &mut Held) -> Decision {
        decide(down, vk, WIN_SPACE, mods, fs, t, held)
    }

    #[test]
    fn fires_then_swallows_repeat_and_release() {
        let mut h = Held::default();
        assert_eq!(d(true, 0x20, true, false, 1000, &mut h), Decision::Fire);
        assert_eq!(d(true, 0x20, true, false, 1500, &mut h), Decision::Swallow); // repeat delay
        assert_eq!(d(true, 0x20, true, false, 1533, &mut h), Decision::Swallow);
        assert_eq!(d(false, 0x20, true, false, 1600, &mut h), Decision::Swallow);
        assert_eq!(h.vk, 0);
        assert_eq!(d(true, 0x20, true, false, 1700, &mut h), Decision::Fire);
    }

    #[test]
    fn plain_key_and_other_keys_pass() {
        let mut h = Held::default();
        assert_eq!(d(true, 0x20, false, false, 0, &mut h), Decision::Pass);
        assert_eq!(d(true, 0x41, true, false, 0, &mut h), Decision::Pass);
        assert_eq!(d(false, 0x20, false, false, 0, &mut h), Decision::Pass);
    }

    #[test]
    fn fullscreen_passes_through() {
        let mut h = Held::default();
        assert_eq!(d(true, 0x20, true, true, 0, &mut h), Decision::Pass);
        assert_eq!(h.vk, 0);
    }

    // A key-up can be lost (e.g. Space released while an elevated window had focus).
    // The next plain Space must still reach the app.
    #[test]
    fn lost_key_up_does_not_eat_next_plain_press() {
        let mut h = Held::default();
        assert_eq!(d(true, 0x20, true, false, 0, &mut h), Decision::Fire);
        assert_eq!(d(true, 0x20, false, false, 5000, &mut h), Decision::Pass);
        assert_eq!(d(false, 0x20, false, false, 5050, &mut h), Decision::Pass);
        assert_eq!(d(true, 0x20, true, false, 9000, &mut h), Decision::Fire);
    }

    // Same lost key-up, but the next press is Win+Space again: it must fire, not be taken
    // for auto-repeat (which would leave Win's release to open Start).
    #[test]
    fn lost_key_up_then_hotkey_after_a_pause_fires() {
        let mut h = Held::default();
        assert_eq!(d(true, 0x20, true, false, 1000, &mut h), Decision::Fire);
        assert_eq!(d(true, 0x20, true, false, 4000, &mut h), Decision::Fire);
    }

    #[test]
    fn repeat_timing_survives_tick_wraparound() {
        let mut h = Held::default();
        assert_eq!(d(true, 0x20, true, false, u32::MAX - 10, &mut h), Decision::Fire);
        assert_eq!(d(true, 0x20, true, false, 20, &mut h), Decision::Swallow);
    }

    // The helper must see real pixels, or scaled-and-rounded rects can make a full-screen game
    // look 1 px short of its monitor.
    #[test]
    fn helper_becomes_per_monitor_dpi_aware() {
        use windows::Win32::UI::HiDpi::{AreDpiAwarenessContextsEqual, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetThreadDpiAwarenessContext};
        make_dpi_aware();
        assert!(unsafe { AreDpiAwarenessContextsEqual(GetThreadDpiAwarenessContext(), DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }.as_bool());
    }

    // Rects are (left, top, right, bottom); MON is a 1920x1080 monitor.
    const MON: (i32, i32, i32, i32) = (0, 0, 1920, 1080);

    #[test]
    fn fullscreen_game_covers() {
        assert!(covers_monitor(MON, MON, false, false));
    }

    #[test]
    fn oversized_borderless_covers() {
        assert!(covers_monitor((-8, -8, 1928, 1088), MON, false, false));
    }

    // Maximized windows can fill the monitor when the taskbar auto-hides; they aren't full screen.
    #[test]
    fn maximized_window_does_not() {
        assert!(!covers_monitor(MON, MON, true, false));
    }

    // The owner's case: full screen on monitor A, working in a normal window on monitor B.
    #[test]
    fn normal_window_does_not() {
        assert!(!covers_monitor((100, 100, 1200, 900), MON, false, false));
        assert!(!covers_monitor((0, 0, 1920, 1040), MON, false, false)); // taskbar strip uncovered
    }

    #[test]
    fn desktop_does_not() {
        assert!(!covers_monitor(MON, MON, false, true));
    }

    #[test]
    fn window_spanning_both_monitors_covers() {
        assert!(covers_monitor((-1024, 0, 1920, 1080), MON, false, false));
    }
}
