//! Installed apps from the shell's Apps folder: the list the Start menu's "All apps" shows,
//! desktop programs and Store apps together (spec §5.5).

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::SystemTime;

use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDIBits,
    GetObjectW, HBITMAP, HGDIOBJ,
};
use windows::Win32::Storage::EnhancedStorage::{PKEY_Comment, PKEY_Link_TargetParsingPath};
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, IShellItem2, IShellItemImageFactory,
    KF_FLAG_DEFAULT, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHCreateItemFromParsingName, SHELLEXECUTEINFOW, SHGetKnownFolderItem, SIGDN,
    SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING, SIIGBF, SIIGBF_ICONONLY, SIIGBF_RESIZETOFIT, ShellExecuteExW,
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

/// Letters and digits only, lowercased: "Git-Bash" and "git bash" compare equal.
fn squash(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Detail line, first that applies: the shortcut's comment, the program's description, its
/// company (each skipped when it just repeats the name); "Store app" for packaged apps; nothing.
fn choose_detail(name: &str, comment: &str, description: &str, company: &str, is_store: bool) -> String {
    let name = squash(name);
    [comment, description, company]
        .into_iter()
        .map(str::trim)
        .find(|t| !t.is_empty() && squash(t) != name)
        .map(String::from)
        .unwrap_or_else(|| if is_store { "Store app".into() } else { String::new() })
}

const FILE_ATTRIBUTE_OFFLINE: u32 = 0x1000;
const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x40_0000; // cloud placeholder: reading it downloads it
const DRIVE_FIXED: u32 = 3;

/// Targets never read: network paths, offline or cloud-only files, and Squirrel's `Update.exe`
/// (Discord, Slack…), whose description is the updater's, not the app's.
pub fn skip_target(path: &str, attrs: u32) -> bool {
    path.starts_with(r"\\")
        || Path::new(path).file_name().is_some_and(|n| n.eq_ignore_ascii_case("update.exe"))
        || attrs & (FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS) != 0
}

/// FileDescription and CompanyName from a program's version info. None: no readable version info.
fn version_strings(path: &Path) -> Option<(String, String)> {
    let file = HSTRING::from(path.as_os_str());
    let size = unsafe { GetFileVersionInfoSizeW(&file, None) };
    if size == 0 || size > 1 << 20 {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    unsafe { GetFileVersionInfoW(&file, None, size, buf.as_mut_ptr().cast()) }.ok()?;
    let end = buf.as_ptr_range().end as usize;
    // (pointer, length) into `buf`. `len` is in bytes for Translation and in UTF-16 units for
    // strings; each caller clamps it to the buffer, since a malformed resource can overstate it.
    let query = |sub: &str| -> Option<(usize, usize)> {
        let (mut ptr, mut len) = (std::ptr::null_mut(), 0u32);
        let ok = unsafe { VerQueryValueW(buf.as_ptr().cast(), &HSTRING::from(sub), &mut ptr, &mut len) }.as_bool();
        (ok && !ptr.is_null() && len > 0).then_some((ptr as usize, len as usize))
    };
    let text = |code: &str, key: &str| -> String {
        let Some((ptr, len)) = query(&format!(r"\StringFileInfo\{code}\{key}")) else { return String::new() };
        let units = unsafe { std::slice::from_raw_parts(ptr as *const u16, clamp_units(len, ptr, end)) };
        String::from_utf16_lossy(units).split('\0').next().unwrap_or("").trim().to_string()
    };
    let mut codes: Vec<String> = query(r"\VarFileInfo\Translation")
        .map(|(ptr, len)| unsafe { std::slice::from_raw_parts(ptr as *const u8, len.min(end.saturating_sub(ptr))) })
        .map(|t| t.chunks_exact(4).map(|c| format!("{:04x}{:04x}", u16::from_le_bytes([c[0], c[1]]), u16::from_le_bytes([c[2], c[3]]))).collect())
        .unwrap_or_default();
    codes.extend(["040904b0".into(), "040904e4".into()]);
    for code in codes {
        let (desc, company) = (text(&code, "FileDescription"), text(&code, "CompanyName"));
        if !desc.is_empty() || !company.is_empty() {
            return Some((desc, company));
        }
    }
    Some((String::new(), String::new()))
}

/// Version strings read this session, by (path, modified time): each program is read once.
static VERSION_CACHE: LazyLock<Mutex<HashMap<(PathBuf, Option<SystemTime>), (String, String)>>> =
    LazyLock::new(Default::default);

/// Description and company of a shortcut's target, guarded so a scan never touches a slow,
/// remote or cloud-only file.
fn target_strings(target: &str) -> (String, String) {
    let fixed = target.get(1..3) == Some(r":\")
        && unsafe { GetDriveTypeW(&HSTRING::from(&target[..3])) } == DRIVE_FIXED;
    if target.is_empty() || skip_target(target, 0) || !fixed {
        return Default::default();
    }
    let Ok(meta) = std::fs::metadata(target) else { return Default::default() };
    if skip_target(target, meta.file_attributes()) {
        return Default::default();
    }
    let key = (PathBuf::from(target), meta.modified().ok());
    if let Some(hit) = VERSION_CACHE.lock().unwrap().get(&key) {
        return hit.clone();
    }
    let strings = version_strings(&key.0).unwrap_or_default();
    VERSION_CACHE.lock().unwrap().insert(key, strings.clone());
    strings
}

/// UTF-16 units that fit between `ptr` and the end of the buffer, at most `units`.
fn clamp_units(units: usize, ptr: usize, buf_end: usize) -> usize {
    units.min(buf_end.saturating_sub(ptr) / 2)
}

/// A comment that's empty or just repeats the name doesn't count: look at the program itself.
fn needs_version_info(name: &str, comment: &str) -> bool {
    comment.trim().is_empty() || squash(comment) == squash(name)
}

fn detail(item: &IShellItem, id: &str, name: &str) -> String {
    let i2 = item.cast::<IShellItem2>().ok();
    let get = |key| i2.as_ref().and_then(|i| unsafe { i.GetString(key) }.ok()).map(take_string).unwrap_or_default();
    let comment = get(&PKEY_Comment);
    let is_store = id.contains('!'); // packaged app ids are "Family!App"
    let (desc, company) =
        if needs_version_info(name, &comment) && !is_store { target_strings(&get(&PKEY_Link_TargetParsingPath)) } else { Default::default() };
    choose_detail(name, &comment, &desc, &company, is_store)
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

/// Written to a temporary name and renamed into place, so a half-written PNG is never
/// mistaken for a cached icon.
fn write_png(path: &Path, w: u32, h: u32, rgba: &[u8]) -> Option<()> {
    let tmp = path.with_extension("png.tmp");
    {
        let file = std::io::BufWriter::new(std::fs::File::create(&tmp).ok()?);
        let mut enc = png::Encoder::new(file, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().ok()?.write_image_data(rgba).ok()?;
    }
    std::fs::rename(&tmp, path).ok()
}

/// Start a program the way Win+R does: the program's default action (null verb), no error
/// dialogs, started in the user's profile folder. Never elevated: no "runas"; a program that
/// needs admin gets Windows' own UAC prompt.
pub fn run_command(program: &str, args: &str) -> Result<(), String> {
    let file = HSTRING::from(program);
    let params = HSTRING::from(args);
    let dir = HSTRING::from(std::env::var("USERPROFILE").unwrap_or_default());
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: if args.is_empty() { PCWSTR::null() } else { PCWSTR(params.as_ptr()) },
        lpDirectory: PCWSTR(dir.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        ShellExecuteExW(&mut info).map_err(|_| format!("Couldn't run {program}"))
    }
}

/// Where the cached icon for an id (an app id or an exe path) lives.
pub fn icon_path(id: &str, icon_dir: &Path) -> PathBuf {
    let mut hasher = DefaultHasher::new();
    id.hash(&mut hasher);
    icon_dir.join(format!("{:016x}.png", hasher.finish()))
}

/// The icon of any program file, cached like app icons. Blocking: call off the UI thread.
/// `icon_only`: never a thumbnail of the contents (file search: a `.lnk` or `.ico` must not
/// pull in its target or picture, nor download a cloud file).
pub fn icon_for_path(exe: &str, icon_dir: &Path, icon_only: bool) -> Option<PathBuf> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(exe), None).ok()?;
        icon(&item, exe, icon_dir, if icon_only { SIIGBF_ICONONLY } else { SIIGBF_RESIZETOFIT })
    }
}

/// The icon Windows shows for a kind of file (`pdf`) or, with `<folder>`, for folders. Asked by
/// name only (SHGFI_USEFILEATTRIBUTES), so no real file is ever touched. Blocking.
pub fn extension_icon(ext: &str, icon_dir: &Path) -> Option<PathBuf> {
    use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL};
    use windows::Win32::UI::Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_USEFILEATTRIBUTES, SHGetFileInfoW};
    use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, ICONINFO};
    let path = icon_path(&format!("ext:{ext}"), icon_dir);
    cached_icon(&path, || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let (name, attrs) = if ext == "<folder>" { ("folder".to_string(), FILE_ATTRIBUTE_DIRECTORY) } else { (format!("x.{ext}"), FILE_ATTRIBUTE_NORMAL) };
        let mut info = SHFILEINFOW::default();
        let flags = SHGFI_USEFILEATTRIBUTES | SHGFI_ICON | SHGFI_LARGEICON;
        if SHGetFileInfoW(&HSTRING::from(name), attrs, Some(&mut info), size_of::<SHFILEINFOW>() as u32, flags) == 0 || info.hIcon.is_invalid() {
            return None;
        }
        let mut parts = ICONINFO::default();
        let got = GetIconInfo(info.hIcon, &mut parts).is_ok();
        let _ = DestroyIcon(info.hIcon);
        if !got {
            return None;
        }
        let pixels = bitmap_rgba(parts.hbmColor);
        let _ = DeleteObject(HGDIOBJ(parts.hbmColor.0));
        let _ = DeleteObject(HGDIOBJ(parts.hbmMask.0));
        let (w, h, rgba) = pixels?;
        write_png(&path, w, h, &rgba)
    })
}

/// Open the folder a file is in, with the file selected (Explorer's "open file location").
pub fn reveal(target: &str) -> Result<(), String> {
    use windows::Win32::UI::Shell::{SHOpenFolderAndSelectItems, SHParseDisplayName};
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let mut pidl = std::ptr::null_mut();
        SHParseDisplayName(&HSTRING::from(target), None, &mut pidl, 0, None).map_err(|_| format!("Couldn't find {target}"))?;
        let shown = SHOpenFolderAndSelectItems(pidl, None, 0);
        CoTaskMemFree(Some(pidl as *const _));
        shown.map_err(|_| "Couldn't open its folder".to_string())
    }
}

const ICON_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 3600);

/// Icons are re-extracted after a week, so an app's new icon shows up. A future time is fresh.
pub fn icon_is_stale(modified: SystemTime, now: SystemTime) -> bool {
    now.duration_since(modified).is_ok_and(|age| age > ICON_MAX_AGE)
}

/// The cached icon at `path`, (re-)extracted when missing or stale. If extracting fails, a stale
/// icon is kept and marked fresh, so it's retried in a week instead of on every scan.
fn cached_icon(path: &Path, extract: impl FnOnce() -> Option<()>) -> Option<PathBuf> {
    let now = SystemTime::now();
    let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    if modified.is_some_and(|m| !icon_is_stale(m, now)) {
        return Some(path.to_path_buf());
    }
    if extract().is_some() {
        return Some(path.to_path_buf());
    }
    let _ = std::fs::remove_file(path.with_extension("png.tmp"));
    modified?;
    // ponytail: if even this fails (read-only file), the icon is retried every scan; accepted.
    let _ = std::fs::File::options().write(true).open(path).and_then(|f| f.set_modified(now));
    Some(path.to_path_buf())
}

/// Cached icon path for an app. Any failure just means no icon (or the old one).
fn icon(item: &IShellItem, id: &str, icon_dir: &Path, flags: SIIGBF) -> Option<PathBuf> {
    let path = icon_path(id, icon_dir);
    cached_icon(&path, || {
        let factory = item.cast::<IShellItemImageFactory>().ok()?;
        let hbm = unsafe { factory.GetImage(SIZE { cx: ICON_PX, cy: ICON_PX }, flags) }.ok()?;
        let pixels = bitmap_rgba(hbm);
        unsafe {
            let _ = DeleteObject(HGDIOBJ(hbm.0));
        }
        let (w, h, rgba) = pixels?;
        write_png(&path, w, h, &rgba)
    })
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
            let detail = detail(&item, &id, &name);
            let icon = icon(&item, &id, icon_dir, SIIGBF_RESIZETOFIT);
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
        let t = std::time::Instant::now();
        let again = enumerate(&dir); // second pass reuses cached icons
        let with_detail = again.iter().filter(|a| !a.detail.is_empty() && a.detail != "Store app").count();
        eprintln!("{} apps, {with_detail} desktop detail lines, warm scan {:?}", again.len(), t.elapsed());
        assert_eq!(again.len(), apps.len());
        for a in again.iter().filter(|a| !a.detail.is_empty() && squash(&a.detail) == squash(&a.name)) {
            eprintln!("  REPEAT {} — {}", a.name, a.detail);
        }
        assert!(again.iter().all(|a| a.detail.is_empty() || squash(&a.detail) != squash(&a.name)));
        for a in again.iter().filter(|a| ["firefox", "code", "vivaldi", "discord"].iter().any(|n| a.name.to_lowercase().contains(n))) {
            eprintln!("  {} — {}", a.name, a.detail);
        }
    }

    #[test]
    fn choose_detail_order() {
        assert_eq!(choose_detail("Firefox", "Browse the web", "Firefox", "Mozilla", false), "Browse the web");
        assert_eq!(choose_detail("Code", "", "Visual Studio Code", "Microsoft", false), "Visual Studio Code");
        assert_eq!(choose_detail("Vivaldi", " ", "", "Vivaldi Technologies AS", false), "Vivaldi Technologies AS");
        assert_eq!(choose_detail("Calculator", "", "", "", true), "Store app");
        assert_eq!(choose_detail("Tool", "", "", "", false), "");
    }

    #[test]
    fn choose_detail_skips_text_that_repeats_the_name() {
        assert_eq!(choose_detail("Firefox", "", "firefox", "Mozilla Corporation", false), "Mozilla Corporation");
        assert_eq!(choose_detail("Notepad++", "", "Notepad++ : a free (GNU) source code editor", "", false),
            "Notepad++ : a free (GNU) source code editor");
        assert_eq!(choose_detail("Git Bash", "", "Git-Bash", "", false), "");
        assert_eq!(choose_detail("Postman", "Postman", "", "Postman Inc.", false), "Postman Inc.");
        assert_eq!(choose_detail("Proton VPN", "", "", "ProtonVPN", false), "");
    }

    #[test]
    fn version_strings_missing_or_broken_file_are_none() {
        assert!(version_strings(Path::new(r"C:\definitely\not\here.exe")).is_none());
        let junk = std::env::temp_dir().join(format!("stride-junk-{}.exe", std::process::id()));
        std::fs::write(&junk, b"MZ not really a program").unwrap();
        assert!(version_strings(&junk).is_none());
        std::fs::remove_file(&junk).unwrap();
        let (desc, _) = version_strings(Path::new(r"C:\Windows\System32\notepad.exe")).expect("notepad has version info");
        assert!(!desc.is_empty());
    }

    #[test]
    fn skips_remote_offline_and_squirrel_targets() {
        assert!(skip_target(r"C:\Users\me\AppData\Local\Discord\Update.exe", 0));
        assert!(skip_target(r"\\server\share\tool.exe", 0));
        assert!(skip_target(r"C:\Users\me\OneDrive\tool.exe", 0x400000));
        assert!(skip_target(r"D:\tools\tool.exe", 0x1000));
        assert!(!skip_target(r"C:\Program Files\Mozilla Firefox\firefox.exe", 0x20));
    }

    #[test]
    fn comment_equal_to_name_still_reads_version_info() {
        assert!(needs_version_info("Postman", "Postman"));
        assert!(needs_version_info("Postman", " "));
        assert!(!needs_version_info("Postman", "API platform"));
    }

    #[test]
    fn version_string_clamped_to_buffer() {
        assert_eq!(clamp_units(100, 0, 50), 25);
        assert_eq!(clamp_units(10, 0, 50), 10);
        assert_eq!(clamp_units(10, 60, 50), 0);
    }

    const DAY: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

    #[test]
    fn icon_is_stale_after_a_week() {
        let now = SystemTime::now();
        assert!(!icon_is_stale(now - 6 * DAY, now));
        assert!(icon_is_stale(now - 8 * DAY, now));
        assert!(!icon_is_stale(now + DAY, now)); // a clock in the future counts as fresh
    }

    #[test]
    fn stale_icon_kept_when_refresh_fails() {
        let dir = std::env::temp_dir().join(format!("stride-icon-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let icon = dir.join("a.png");
        std::fs::write(&icon, b"old icon").unwrap();
        std::fs::write(dir.join("a.png.tmp"), b"half-written").unwrap();
        let week_ago = SystemTime::now() - 8 * DAY;
        std::fs::File::options().write(true).open(&icon).unwrap().set_modified(week_ago).unwrap();

        assert_eq!(cached_icon(&icon, || None), Some(icon.clone()));
        assert_eq!(std::fs::read(&icon).unwrap(), b"old icon");
        assert!(!dir.join("a.png.tmp").exists());
        let modified = std::fs::metadata(&icon).unwrap().modified().unwrap();
        assert!(!icon_is_stale(modified, SystemTime::now()), "retried in a week, not every scan");

        let mut called = false;
        assert_eq!(cached_icon(&icon, || { called = true; None }), Some(icon.clone()));
        assert!(!called, "a fresh icon is never re-extracted");

        std::fs::remove_file(&icon).unwrap();
        assert_eq!(cached_icon(&icon, || None), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // An app uninstalled after indexing: fails quietly (no dialog) so the panel can say so.
    #[test]
    fn shell_open_unknown_app_fails() {
        assert!(shell_open(r"shell:AppsFolder\Nonexistent.Launcher.Test_0000000000000!App").is_err());
    }

    // No-UI: a missing program returns an error instead of a Windows "cannot find" dialog.
    #[test]
    fn run_command_missing_program_errs() {
        assert!(run_command("nosuchprogram123xyz", "").is_err());
    }

    #[test]
    fn shell_open_reports_failure() {
        let missing = std::env::temp_dir().join("wah-definitely-missing-file.xyz");
        assert!(shell_open(&missing.to_string_lossy()).is_err());
    }
}

