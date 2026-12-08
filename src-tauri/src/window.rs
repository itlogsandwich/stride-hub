//! Show, hide and place the launcher window (spec §6.1), and its glass look (spec §7).

use tauri::utils::config::WindowEffectsConfig;
use tauri::window::{Effect, EffectsBuilder};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, WebviewWindow};
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND,
    DwmSetWindowAttribute,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, SetForegroundWindow,
};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::System::Threading::AttachThreadInput;

fn main_window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window("main")
}

/// Left edge that centers the panel on a monitor. Windows rescales the panel when it lands on a
/// monitor with different scaling, so center the width it will have there, not its width now.
fn centered_left(mon_x: i32, mon_width: u32, width: u32, window_scale: f64, monitor_scale: f64) -> i32 {
    let width = (width as f64 / window_scale * monitor_scale).round() as i32;
    mon_x + (mon_width as i32 - width) / 2
}

/// Center horizontally on the monitor under the mouse, top edge a quarter of the way down.
fn place(app: &AppHandle, w: &WebviewWindow) {
    let monitor = app
        .cursor_position()
        .ok()
        .and_then(|c| app.monitor_from_point(c.x, c.y).ok().flatten())
        .or_else(|| w.primary_monitor().ok().flatten());
    let (Some(m), Ok(size)) = (monitor, w.outer_size()) else { return };
    let (mp, ms) = (m.position(), m.size());
    let x = centered_left(mp.x, ms.width, size.width, w.scale_factor().unwrap_or(1.0), m.scale_factor());
    let y = mp.y + ms.height as i32 / 4;
    let _ = w.set_position(PhysicalPosition::new(x, y));
}

/// Windows only lets the foreground app hand out focus; borrow the foreground thread's
/// input state for a moment so typing always lands in the search box (spec §5.4).
fn force_foreground(w: &WebviewWindow) {
    let Ok(hwnd) = w.hwnd() else { return };
    unsafe {
        let fg = GetForegroundWindow();
        if fg == hwnd {
            return;
        }
        let fg_thread = GetWindowThreadProcessId(fg, None);
        let me = GetCurrentThreadId();
        let attached = fg_thread != 0 && fg_thread != me && AttachThreadInput(me, fg_thread, true).as_bool();
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
        if attached {
            let _ = AttachThreadInput(me, fg_thread, false);
        }
    }
}

pub fn show(app: &AppHandle) {
    let Some(w) = main_window(app) else { return };
    crate::wins::remember_foreground(); // before Stride takes focus: window mode lists it first
    place(app, &w);
    let _ = w.show();
    let _ = w.set_focus();
    force_foreground(&w);
    let _ = w.emit("shown", ());
}

pub fn hide(app: &AppHandle) {
    if let Some(w) = main_window(app) {
        let _ = w.hide();
    }
}

/// Hide on a real click-away only. While opening, the window hands focus to its own web
/// page and reports a lost-focus blip; hiding on that left Stride focused but invisible.
pub fn hide_if_focus_left(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(120));
        let a = app.clone();
        let _ = app.run_on_main_thread(move || {
            let Some(w) = main_window(&a) else { return };
            let ours = w.hwnd().is_ok_and(|h| unsafe { GetForegroundWindow() } == h);
            if !ours {
                let _ = w.hide();
            }
        });
    });
}

pub fn toggle(app: &AppHandle) {
    match main_window(app).map(|w| w.is_visible().unwrap_or(false)) {
        Some(true) => hide(app),
        Some(false) => show(app),
        None => {}
    }
}

/// Blur on: Acrylic with Windows' own ~8 px corners and shadow. Blur off: square, unshadowed
/// window so the page can draw its own radius and shadow (spec §7).
pub fn apply_effects(app: &AppHandle, blur: bool) {
    let Some(w) = main_window(app) else { return };
    let effects: Option<WindowEffectsConfig> = blur.then(|| EffectsBuilder::new().effect(Effect::Acrylic).build());
    let _ = w.set_effects(effects);
    let _ = w.set_shadow(blur);
    let corner: DWM_WINDOW_CORNER_PREFERENCE = if blur { DWMWCP_ROUND } else { DWMWCP_DONOTROUND };
    if let Ok(hwnd) = w.hwnd() {
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corner as *const _ as *const _,
                size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centered_at_100_percent() {
        assert_eq!(centered_left(0, 1920, 580, 1.0, 1.0), 670);
    }

    #[test]
    fn centered_on_a_150_percent_monitor() {
        // 580 px at 100% becomes 870 px once Windows rescales it on the 150% monitor.
        assert_eq!(centered_left(1920, 2560, 580, 1.0, 1.5), 1920 + (2560 - 870) / 2);
    }

    #[test]
    fn centered_on_a_monitor_left_of_the_main_one() {
        assert_eq!(centered_left(-1920, 1920, 870, 1.5, 1.0), -1920 + (1920 - 580) / 2);
    }
}
