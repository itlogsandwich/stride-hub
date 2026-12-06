//! Installed apps from the shell's Apps folder: the list the Start menu's "All apps" shows,
//! desktop programs and Store apps together (spec §5.5).

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDIBits,
    GetObjectW, HBITMAP, HGDIOBJ,
};
use windows::Win32::Storage::EnhancedStorage::PKEY_Comment;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, IShellItem2, IShellItemImageFactory,
    KF_FLAG_DEFAULT, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHGetKnownFolderItem, SIGDN,
    SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING, SIIGBF_RESIZETOFIT, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR, w};

use crate::search::App;

const ICON_PX: i32 = 64;

fn take_string(p: PWSTR) -> String {
    let s = unsafe { p.to_string() }.unwrap_or_default();
    unsafe { CoTaskMemFree(Some(p.0 as *const _)) };
    s
}

fn display_name(item: &IShellItem, kind: SIGDN) -> Option<String> {
    unsafe { item.GetDisplayName(kind) }.ok().map(take_string).filter(|s| !s.is_empty())
}

/// Detail line: the shortcut's comment, else "Store app" for packaged apps, else nothing.
fn detail(item: &IShellItem, id: &str) -> String {
    let comment = item.cast::<IShellItem2>().ok().and_then(|i2| unsafe { i2.GetString(&PKEY_Comment) }.ok()).map(take_string);
    match comment {
        Some(c) if !c.trim().is_empty() => c.trim().to_string(),
        _ if id.contains('!') => "Store app".into(), // packaged app ids are "Family!App"
        _ => String::new(),
    }
}

/// HBITMAP from the shell → RGBA pixels (top-down).
fn bitmap_rgba(hbm: HBITMAP) -> Option<(u32, u32, Vec<u8>)> {
    unsafe {
        let mut bm = BITMAP::default();
        if GetObjectW(HGDIOBJ(hbm.0), size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut _)) == 0 {
            return None;
        }
        let (w, h) = (bm.bmWidth, bm.bmHeight);
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // negative: top-down rows
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut px = vec![0u8; (w * h * 4) as usize];
        let dc = CreateCompatibleDC(None);
        let rows = GetDIBits(dc, hbm, 0, h as u32, Some(px.as_mut_ptr() as *mut _), &mut info, DIB_RGB_COLORS);
        let _ = DeleteDC(dc);
        if rows == 0 {
            return None;
        }
        let no_alpha = px.chunks(4).all(|p| p[3] == 0); // old-style icons carry no alpha channel
        for p in px.chunks_mut(4) {
            p.swap(0, 2); // BGRA → RGBA
            if no_alpha {
                p[3] = 255;
            }
        }
        Some((w as u32, h as u32, px))
    }
}

fn write_png(path: &Path, w: u32, h: u32, rgba: &[u8]) -> Option<()> {
    let file = std::io::BufWriter::new(std::fs::File::create(path).ok()?);
    let mut enc = png::Encoder::new(file, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().ok()?.write_image_data(rgba).ok()
}

/// Cached icon path for an app, extracting it once. Any failure just means no icon.
fn icon(item: &IShellItem, id: &str, icon_dir: &Path) -> Option<PathBuf> {
    let mut hasher = DefaultHasher::new();
    id.hash(&mut hasher);
    let path = icon_dir.join(format!("{:016x}.png", hasher.finish()));
    if path.exists() {
        return Some(path);
    }
    let factory = item.cast::<IShellItemImageFactory>().ok()?;
    let hbm = unsafe { factory.GetImage(SIZE { cx: ICON_PX, cy: ICON_PX }, SIIGBF_RESIZETOFIT) }.ok()?;
    let pixels = bitmap_rgba(hbm);
    unsafe {
        let _ = DeleteObject(HGDIOBJ(hbm.0));
    }
    let (w, h, rgba) = pixels?;
    write_png(&path, w, h, &rgba)?;
    Some(path)
}

/// Every entry in the Apps folder. Blocking (a few hundred COM calls): run it off the UI thread.
pub fn enumerate(icon_dir: &Path) -> Vec<App> {
    let _ = std::fs::create_dir_all(icon_dir);
    let mut apps = Vec::new();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let Ok(folder) = SHGetKnownFolderItem::<IShellItem>(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None) else {
            return apps;
        };
        let Ok(items) = folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) else {
            return apps;
        };
        loop {
            let mut slot = [None];
            let mut fetched = 0u32;
            if items.Next(&mut slot, Some(&mut fetched)).is_err() || fetched == 0 {
                break;
            }
            let Some(item) = slot[0].take() else { break };
            let (Some(name), Some(id)) =
                (display_name(&item, SIGDN_NORMALDISPLAY), display_name(&item, SIGDN_PARENTRELATIVEPARSING))
            else {
                continue;
            };
            let detail = detail(&item, &id);
            let icon = icon(&item, &id, icon_dir);
            apps.push(App { id, name, detail, icon });
        }
    }
    apps
}

/// Open a file, folder or `shell:` target the way Explorer would. Never shows a shell error
/// dialog: one would take focus and hide the panel before the user sees why (spec §6.1).
pub fn shell_open(target: &str) -> Result<(), String> {
    let file = HSTRING::from(target);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
        lpVerb: w!("open"),
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        ShellExecuteExW(&mut info).map_err(|e| format!("couldn't open {target}: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Reads this machine's real Start-menu app list; run with `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn enumerates_real_apps() {
        let dir = std::env::temp_dir().join("wah-icons-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let apps = enumerate(&dir);
        assert!(apps.len() > 10, "only {} apps", apps.len());
        assert!(apps.iter().any(|a| a.id.contains('!')), "no Store apps");
        assert!(apps.iter().all(|a| !a.name.is_empty()));
        let with_icons = apps.iter().filter(|a| a.icon.as_ref().is_some_and(|p| p.exists())).count();
        assert!(with_icons > apps.len() / 2, "{with_icons}/{} icons", apps.len());
        assert!(apps.iter().any(|a| a.detail == "Store app"));
        let again = enumerate(&dir); // second pass reuses cached icons
        assert_eq!(again.len(), apps.len());
    }

    // An app uninstalled after indexing: fails quietly (no dialog) so the panel can say so.
    #[test]
    fn shell_open_unknown_app_fails() {
        assert!(shell_open(r"shell:AppsFolder\Nonexistent.Launcher.Test_0000000000000!App").is_err());
    }

    #[test]
    fn shell_open_reports_failure() {
        let missing = std::env::temp_dir().join("wah-definitely-missing-file.xyz");
        assert!(shell_open(&missing.to_string_lossy()).is_err());
    }
}

