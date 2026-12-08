//! Installed applications and their icons, from the shell's "Applications" folder: the same list as the
//! Start menu, Store applications included, plus the shortcuts on the desktop that the Start menu lacks
//! (game installers often put one there and nowhere else). The few COM interfaces needed are declared by hand.

use std::ffi::c_void;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::SIZE;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize};
use windows_sys::Win32::UI::Shell::{SHCreateItemFromParsingName, SHGetKnownFolderPath};
use windows_sys::core::{GUID, HRESULT, PWSTR};

use crate::win::wide;

#[derive(Clone)]
pub struct App {
    pub name: String,
    /// AppUserModelID: "shell:AppsFolder\<id>" starts it; or, for a desktop shortcut, its full path.
    pub id: String,
}

const IID_SHELL_ITEM: GUID = GUID::from_u128(0x43826d1e_e718_42ee_bc55_a1e261c37bfe);
const IID_ENUM_SHELL_ITEMS: GUID = GUID::from_u128(0x70629033_e363_4a28_a567_0db78006e6d7);
const IID_IMAGE_FACTORY: GUID = GUID::from_u128(0xbcc18b79_ba16_442f_80c4_8a59c30c463b);
const BHID_ENUM_ITEMS: GUID = GUID::from_u128(0x94f60519_2850_4924_aa5a_d15e84868039);

type Release = unsafe extern "system" fn(*mut c_void) -> u32;

#[repr(C)]
struct ShellItemVtbl {
    query_interface: usize,
    add_ref: usize,
    release: Release,
    bind_to_handler:
        unsafe extern "system" fn(*mut c_void, *mut c_void, *const GUID, *const GUID, *mut *mut c_void) -> HRESULT,
    get_parent: usize,
    get_display_name: unsafe extern "system" fn(*mut c_void, u32, *mut PWSTR) -> HRESULT,
}

#[repr(C)]
struct EnumVtbl {
    query_interface: usize,
    add_ref: usize,
    release: Release,
    next: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void, *mut u32) -> HRESULT,
}

#[repr(C)]
struct ImageFactoryVtbl {
    query_interface: usize,
    add_ref: usize,
    release: Release,
    get_image: unsafe extern "system" fn(*mut c_void, SIZE, u32, *mut HBITMAP) -> HRESULT,
}

/// An interface pointer, released when dropped.
struct Com(*mut c_void);

impl Com {
    /// SAFETY: `V` must be the vtable of the interface this pointer holds.
    unsafe fn vtbl<V>(&self) -> &V {
        // SAFETY: a COM object starts with a pointer to its vtable.
        unsafe { &**(self.0 as *const *const V) }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: every interface begins with the IUnknown methods.
        unsafe { (self.vtbl::<EnumVtbl>().release)(self.0) };
    }
}

fn item_from_name(name: &str, iid: &GUID) -> Option<Com> {
    let mut pointer = null_mut();
    // SAFETY: a NUL-terminated name and a valid out pointer.
    let result = unsafe { SHCreateItemFromParsingName(wide(name).as_ptr(), null_mut(), iid, &mut pointer) };
    (result >= 0 && !pointer.is_null()).then(|| Com(pointer))
}

fn display_name(item: &Com, form: u32) -> Option<String> {
    let mut text: PWSTR = null_mut();
    // SAFETY: the returned string is NUL-terminated and freed with CoTaskMemFree.
    unsafe {
        if (item.vtbl::<ShellItemVtbl>().get_display_name)(item.0, form, &mut text) < 0 || text.is_null() {
            return None;
        }
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        let result = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        CoTaskMemFree(text.cast());
        Some(result)
    }
}

/// Every installed application. Slow enough to be called off the main thread.
pub fn installed_apps() -> Vec<App> {
    // SAFETY: paired with CoUninitialize below; all interfaces are released before it.
    let com = unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) };
    let mut apps = enumerate();
    remember_link_icons(&apps);
    add_desktop_shortcuts(&mut apps);
    if com >= 0 {
        // SAFETY: as above.
        unsafe { CoUninitialize() };
    }
    apps
}

fn enumerate() -> Vec<App> {
    const NORMAL_DISPLAY: u32 = 0;
    const PARENT_RELATIVE_PARSING: u32 = 0x8001_8001;
    let mut apps = Vec::new();
    let Some(folder) = item_from_name("shell:AppsFolder", &IID_SHELL_ITEM) else { return apps };
    let mut pointer = null_mut();
    // SAFETY: asking the folder for its item enumerator.
    let result = unsafe {
        (folder.vtbl::<ShellItemVtbl>().bind_to_handler)(
            folder.0,
            null_mut(),
            &BHID_ENUM_ITEMS,
            &IID_ENUM_SHELL_ITEMS,
            &mut pointer,
        )
    };
    if result < 0 || pointer.is_null() {
        return apps;
    }
    let items = Com(pointer);
    loop {
        let (mut next, mut fetched) = (null_mut(), 0);
        // SAFETY: room for exactly one item.
        let result = unsafe { (items.vtbl::<EnumVtbl>().next)(items.0, 1, &mut next, &mut fetched) };
        if result != 0 || fetched != 1 {
            break;
        }
        let item = Com(next);
        if let (Some(name), Some(id)) =
            (display_name(&item, NORMAL_DISPLAY), display_name(&item, PARENT_RELATIVE_PARSING))
        {
            apps.push(App { name, id });
        }
    }
    apps
}

/// Desktop: {B4BFCC3A-DB2C-424C-B029-7FE99A87C641}; Public Desktop: {C4AA340D-F20F-4863-AFEF-F87EF2E6BA25}.
const DESKTOPS: [GUID; 2] = [
    GUID::from_u128(0xb4bfcc3a_db2c_424c_b029_7fe99a87c641),
    GUID::from_u128(0xc4aa340d_f20f_4863_afef_f87ef2e6ba25),
];

/// Shortcuts (.lnk, .url) on the user's and the public desktop whose names the list does not have yet.
fn add_desktop_shortcuts(apps: &mut Vec<App>) {
    let mut known: std::collections::HashSet<String> = apps.iter().map(|a| a.name.to_lowercase()).collect();
    for folder in DESKTOPS.iter().filter_map(known_folder) {
        let Ok(files) = std::fs::read_dir(&folder) else { continue };
        for file in files.flatten() {
            let path = file.path();
            let is_shortcut = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("lnk") || e.eq_ignore_ascii_case("url"));
            let Some(name) = path.file_stem().and_then(|n| n.to_str()) else { continue };
            if is_shortcut && path.is_file() && known.insert(name.to_lowercase()) {
                apps.push(App { name: name.to_owned(), id: path.to_string_lossy().into_owned() });
            }
        }
    }
}

/// Whether the ID is a shortcut file of the desktop rather than an entry of the Start menu. Start menu
/// IDs can look like paths too (WinRAR's help files), but those open only through the Applications folder.
pub fn is_shortcut_file(id: &str) -> bool {
    let path = std::path::Path::new(id);
    path.is_absolute()
        && path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("lnk") || e.eq_ignore_ascii_case("url"))
}

/// Start menu: {A77F5D77-2E2B-44C3-A6A2-ABA601054A51}; common Start menu: {0139D44E-6AFE-49F2-8690-3DAFCAE6FFB8}.
const START_MENUS: [GUID; 2] = [
    GUID::from_u128(0xa77f5d77_2e2b_44c3_a6a2_aba601054a51),
    GUID::from_u128(0x0139d44e_6afe_49f2_8690_3dafcae6ffb8),
];

/// Start menu shortcut whose icon to show, by application ID. The Applications folder shows a shortcut
/// to a script or document with that file's icon, not the one the shortcut sets.
static LINK_ICONS: std::sync::Mutex<Option<std::collections::HashMap<String, String>>> = std::sync::Mutex::new(None);

fn remember_link_icons(apps: &[App]) {
    let needs = |id: &str| {
        let path = std::path::Path::new(id);
        path.is_absolute() && !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"))
    };
    let wanted: std::collections::HashMap<String, &str> =
        apps.iter().filter(|a| needs(&a.id)).map(|a| (a.name.to_lowercase(), a.id.as_str())).collect();
    let mut found = std::collections::HashMap::new();
    if !wanted.is_empty() {
        let mut folders: Vec<std::path::PathBuf> =
            START_MENUS.iter().filter_map(known_folder).map(|f| std::path::Path::new(&f).join("Programs")).collect();
        while let Some(folder) = folders.pop() {
            let Ok(files) = std::fs::read_dir(&folder) else { continue };
            for file in files.flatten() {
                let path = file.path();
                if file.file_type().is_ok_and(|t| t.is_dir()) {
                    folders.push(path);
                } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
                    && let Some(id) = path.file_stem().and_then(|n| n.to_str()).and_then(|n| wanted.get(&n.to_lowercase()))
                {
                    found.insert((*id).to_owned(), path.to_string_lossy().into_owned());
                }
            }
        }
    }
    if let Ok(mut icons) = LINK_ICONS.lock() {
        *icons = Some(found);
    }
}

/// What the shell parses to reach an application of the list.
fn parsing_name(id: &str) -> String {
    if is_shortcut_file(id) { id.to_owned() } else { format!(r"shell:AppsFolder\{id}") }
}

#[repr(C)]
struct ShellItem2Vtbl {
    unknown_and_item: [usize; 8],
    property_store_and_more: [usize; 9],
    get_string: unsafe extern "system" fn(*mut c_void, *const PropertyKey, *mut PWSTR) -> HRESULT,
}

#[repr(C)]
struct PropertyKey {
    format: GUID,
    id: u32,
}

const IID_SHELL_ITEM2: GUID = GUID::from_u128(0x7e9fb0d3_919f_4307_ab2e_9b1860310c93);
/// System.Link.TargetParsingPath: where a Start menu shortcut points.
const LINK_TARGET: PropertyKey =
    PropertyKey { format: GUID::from_u128(0xb9b4b3fc_2b51_4a42_b5d8_324146afcf25), id: 2 };

/// The file an application of the list starts, when it is a program on disk (not a Store app).
pub fn app_path(id: &str) -> Option<String> {
    let exists = |path: &str| std::path::Path::new(path).exists().then(|| path.to_owned());
    // "{known folder}\rest": a program in a known folder such as Program Files.
    if let Some((folder, rest)) = id.strip_prefix('{').and_then(|s| s.split_once("}\\"))
        && let Ok(number) = u128::from_str_radix(&folder.replace('-', ""), 16)
        && let Some(base) = known_folder(&GUID::from_u128(number))
    {
        return exists(&format!(r"{base}\{rest}"));
    }
    let shortcut = is_shortcut_file(id);
    if std::path::Path::new(id).is_absolute() && !shortcut {
        return exists(id);
    }
    // A desktop shortcut whose target cannot be read still shows where it is.
    let fallback = || shortcut.then(|| exists(id)).flatten();
    let Some(item) = item_from_name(&parsing_name(id), &IID_SHELL_ITEM2) else { return fallback() };
    let mut text: PWSTR = null_mut();
    // SAFETY: the string returned is NUL-terminated and freed with CoTaskMemFree.
    let target = unsafe {
        if (item.vtbl::<ShellItem2Vtbl>().get_string)(item.0, &LINK_TARGET, &mut text) < 0 || text.is_null() {
            return fallback();
        }
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        let target = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        CoTaskMemFree(text.cast());
        target
    };
    exists(&target).or_else(fallback)
}

fn known_folder(id: &GUID) -> Option<String> {
    let mut path: PWSTR = null_mut();
    // SAFETY: the path returned is freed with CoTaskMemFree, also on failure.
    unsafe {
        let result = SHGetKnownFolderPath(id, 0, null_mut(), &mut path);
        let found = (result >= 0 && !path.is_null()).then(|| {
            let len = (0..).take_while(|&i| *path.add(i) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(path, len))
        });
        CoTaskMemFree(path.cast());
        found
    }
}

/// The application's icon as `size`×`size` premultiplied pixels, top row first.
pub fn icon(id: &str, size: i32) -> Option<Vec<u32>> {
    let link = LINK_ICONS.lock().ok().and_then(|icons| icons.as_ref()?.get(id).cloned());
    link.and_then(|link| icon_of(&link, size)).or_else(|| icon_of(&parsing_name(id), size))
}

/// The icon of a file or folder, as Explorer shows it; for a program, its own.
pub fn file_icon(path: &str, size: i32) -> Option<Vec<u32>> {
    icon_of(path, size)
}

fn icon_of(name: &str, size: i32) -> Option<Vec<u32>> {
    const BIGGER_SIZE_OK: u32 = 0x1;
    const ICON_ONLY: u32 = 0x4;
    let factory = item_from_name(name, &IID_IMAGE_FACTORY)?;
    // SAFETY: the bitmap returned is ours to delete; GetDIBits writes size×size pixels.
    unsafe {
        let mut bitmap: HBITMAP = null_mut();
        let get = factory.vtbl::<ImageFactoryVtbl>().get_image;
        // Twice as big, then shrunk by averaging: smooth edges at any size, where the shell's own
        // image at an odd size (or a smaller one stretched) looks blocky.
        let ask = SIZE { cx: size * 2, cy: size * 2 };
        if get(factory.0, ask, ICON_ONLY | BIGGER_SIZE_OK, &mut bitmap) < 0 || bitmap.is_null() {
            return None;
        }
        let pixels = scaled(bitmap, size);
        DeleteObject(bitmap);
        pixels
    }
}

/// The bitmap's pixels, shrunk to size×size by averaging if the shell gave a bigger one.
unsafe fn scaled(bitmap: HBITMAP, size: i32) -> Option<Vec<u32>> {
    // SAFETY: querying a valid bitmap; buffers match the dimensions asked for.
    unsafe {
        let mut shape: BITMAP = std::mem::zeroed();
        if GetObjectW(bitmap, size_of::<BITMAP>() as i32, (&raw mut shape).cast()) == 0 {
            return None;
        }
        let (width, height) = (shape.bmWidth, shape.bmHeight.abs());
        if width <= 0 || height <= 0 || width > 1024 || height > 1024 {
            return None;
        }
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = width;
        info.bmiHeader.biHeight = -height;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let mut source = vec![0u32; (width * height) as usize];
        let dc = CreateCompatibleDC(null_mut());
        let lines = GetDIBits(dc, bitmap, 0, height as u32, source.as_mut_ptr().cast(), &mut info, DIB_RGB_COLORS);
        DeleteDC(dc);
        if lines == 0 {
            return None;
        }
        Some(shrink(&source, width, height, size))
    }
}

/// Resamples to size×size: each result pixel is the area-weighted average of the source pixels it
/// covers (fractions of pixels included), so shrinking by any factor stays smooth; a smaller source
/// is enlarged by blending neighbours instead of repeating pixels.
fn shrink(source: &[u32], width: i32, height: i32, size: i32) -> Vec<u32> {
    // For each result column (or row): the source pixels and how much of each it covers.
    let spans = |length: i32| -> Vec<Vec<(usize, f32)>> {
        let step = length as f32 / size as f32;
        (0..size)
            .map(|i| {
                if step >= 1.0 {
                    let (from, to) = (i as f32 * step, (i + 1) as f32 * step);
                    (from.floor() as i32..to.ceil() as i32)
                        .map(|s| (s as usize, (to.min(s as f32 + 1.0) - from.max(s as f32)).max(0.0)))
                        .filter(|&(_, w)| w > 0.0)
                        .collect()
                } else {
                    // Enlarging: the two nearest pixels, linearly.
                    let at = ((i as f32 + 0.5) * step - 0.5).clamp(0.0, (length - 1) as f32);
                    let low = at.floor();
                    let high = (low as i32 + 1).min(length - 1);
                    vec![(low as usize, 1.0 - (at - low)), (high as usize, at - low)]
                }
            })
            .collect()
    };
    let (columns, rows) = (spans(width), spans(height));
    let mut result = Vec::with_capacity((size * size) as usize);
    for row in &rows {
        for column in &columns {
            let mut sum = [0f32; 4];
            let mut total = 0.0;
            for &(sy, wy) in row {
                for &(sx, wx) in column {
                    let pixel = source[sy * width as usize + sx];
                    let weight = wy * wx;
                    for (channel, value) in sum.iter_mut().enumerate() {
                        *value += ((pixel >> (channel * 8)) & 0xFF) as f32 * weight;
                    }
                    total += weight;
                }
            }
            let pixel = sum.iter().enumerate().fold(0u32, |p, (channel, value)| {
                p | (((value / total.max(f32::EPSILON)).round() as u32).min(255) << (channel * 8))
            });
            result.push(pixel);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_applications_and_reads_an_icon() {
        let apps = installed_apps();
        assert!(apps.len() > 10, "only {} applications", apps.len());
        assert!(apps.iter().all(|a| !a.name.is_empty() && !a.id.is_empty()));
        // SAFETY: balanced below.
        unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) };
        let with_icon = apps.iter().take(5).filter_map(|a| icon(&a.id, 32)).next().expect("no icon");
        assert_eq!(with_icon.len(), 32 * 32);
        assert!(with_icon.iter().any(|p| p >> 24 != 0), "the icon is fully transparent");
    }

    #[test]
    #[ignore = "prints"]
    fn prints_desktop_shortcuts() {
        let apps = installed_apps();
        // SAFETY: balanced by the process ending.
        unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) };
        for app in apps.iter().filter(|a| is_shortcut_file(&a.id)) {
            let icon = icon(&app.id, 32).is_some();
            println!("{:30} icon: {icon:5} {:?}", app.name, app_path(&app.id));
        }
        assert!(super::super::search::score("The Long Drive", "the lo").is_some());
    }

    #[test]
    #[ignore = "prints"]
    fn prints_app_paths() {
        let apps = installed_apps();
        // SAFETY: balanced by the process ending.
        unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) };
        let found = apps.iter().filter(|a| app_path(&a.id).is_some()).count();
        for app in apps.iter().take(60) {
            println!("{:40} {:60} {:?}", app.name, app.id, app_path(&app.id));
        }
        println!("{found} of {} have a path", apps.len());
    }

    #[test]
    fn shrinking_averages() {
        let source = [0xFF000000, 0xFF000002, 0xFF000004, 0xFF000006];
        assert_eq!(shrink(&source, 2, 2, 1), [0xFF000003]);
        assert_eq!(shrink(&source, 2, 2, 2), source);
        // 3 → 2: the middle pixel is shared half and half.
        let row = [0xFF000000, 0xFF000064, 0xFF0000C8];
        let shrunk = shrink(&[row, row, row].concat(), 3, 3, 2);
        assert_eq!(shrunk[0] & 0xFF, 33);
        assert_eq!(shrunk[1] & 0xFF, 167);
    }
}
