use crate::native::win32::{
    from_wide_slice, get_class_name, get_foreground_window, is_window, is_window_visible,
    root_window, set_foreground, to_wide_null,
};
use std::ffi::c_void;
use std::mem::size_of;
use std::path::Path;
use windows::core::{GUID, Interface, IUnknown, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IServiceProvider,
    CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::core::VARIANT;
use windows::Win32::UI::Shell::{
    IFolderView, IShellBrowser, IShellItem, IShellItemArray, IShellWindows, ShellWindows,
    SID_STopLevelBrowser, SIGDN_FILESYSPATH, SVGIO_ALLVIEW, SVGIO_FLAG_VIEWORDER,
    SVSI_DESELECTOTHERS, SVSI_ENSUREVISIBLE, SVSI_FOCUSED, SVSI_SELECT, SWC_DESKTOP,
    SWFO_NEEDDISPATCH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetGUIThreadInfo, GetParent, GetWindowThreadProcessId, PostMessageW,
    GUITHREADINFO, WM_KEYDOWN, WM_KEYUP,
};

#[derive(Debug, Clone)]
pub struct ExplorerSelectionContext {
    pub selected_path: String,
    pub ordered_paths: Option<Vec<String>>,
}

#[derive(Debug, Clone)]
pub struct ExplorerFolder {
    pub hwnd: isize,
    pub name: String,
    pub path: String,
}

pub fn is_explorer_or_desktop_foreground() -> Option<(HWND, bool)> {
    let hwnd = get_foreground_window();
    if hwnd.0.is_null() {
        return None;
    }
    let name = get_class_name(hwnd);
    if name == "Progman" || name == "WorkerW" {
        Some((hwnd, true))
    } else if name == "CabinetWClass" || name == "ExploreWClass" {
        Some((hwnd, false))
    } else {
        None
    }
}

fn is_input_class(name: &str) -> bool {
    name == "Edit"
        || name.len() >= 8 && name[..8].eq_ignore_ascii_case("RichEdit")
        || name.len() >= 8 && name[..8].eq_ignore_ascii_case("ComboBox")
        || name == "SearchEditBoxWrapperClass"
        || name == "SysTreeView32"
        || name == "Address Band Root"
        || name == "UniversalSearchBand"
        || name == "TravelBand"
}

fn file_list_hwnd(fg: HWND) -> HWND {
    unsafe {
        let mut pid = 0u32;
        let thread = GetWindowThreadProcessId(fg, Some(&mut pid));
        if thread == 0 {
            return HWND::default();
        }
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if GetGUIThreadInfo(thread, &mut info).is_err()
            || !info.hwndCaret.0.is_null()
            || !info.hwndMenuOwner.0.is_null()
            || !info.hwndMoveSize.0.is_null()
        {
            return HWND::default();
        }
        let focus = info.hwndFocus;
        let name = get_class_name(focus);
        if name != "DirectUIHWND" && name != "SysListView32" {
            return HWND::default();
        }
        let mut saw_view = false;
        let mut p = focus;
        for _ in 0..24 {
            if p.0.is_null() {
                break;
            }
            if p == fg {
                return if saw_view { focus } else { HWND::default() };
            }
            let cls = get_class_name(p);
            if is_input_class(&cls) {
                break;
            }
            if cls == "SHELLDLL_DefView" {
                saw_view = true;
            }
            p = GetParent(p).unwrap_or_default();
        }
        HWND::default()
    }
}

pub fn is_in_file_list_safe_to_trigger(fg: HWND) -> bool {
    !file_list_hwnd(fg).0.is_null()
}

fn with_sta<T, F: FnOnce() -> T>(f: F) -> T {
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let uninit = init.is_ok();
        let res = f();
        if uninit {
            CoUninitialize();
        }
        res
    }
}

fn query_shell_browser(item: &IUnknown) -> Option<IShellBrowser> {
    unsafe {
        let sp: IServiceProvider = item.cast().ok()?;
        let browser: IShellBrowser = sp.QueryService(&SID_STopLevelBrowser).ok()?;
        Some(browser)
    }
}

fn browser_tab_hwnd(item: &IUnknown) -> HWND {
    query_shell_browser(item)
        .and_then(|b| unsafe { b.GetWindow().ok() })
        .unwrap_or_default()
}

fn find_active_tab_hwnd(explorer_hwnd: HWND) -> HWND {
    let cls = to_wide_null("ShellTabWindowClass");
    let mut first = HWND::default();
    let mut child = HWND::default();
    unsafe {
        loop {
            child = FindWindowExW(explorer_hwnd, child, PCWSTR(cls.as_ptr()), PCWSTR::null())
                .unwrap_or_default();
            if child.0.is_null() {
                break;
            }
            if is_window_visible(child) {
                return child;
            }
            if first.0.is_null() {
                first = child;
            }
        }
    }
    first
}

fn folder_view_from_item(item: &IUnknown) -> Option<IFolderView> {
    let browser = query_shell_browser(item)?;
    unsafe {
        let sv = browser.QueryActiveShellView().ok()?;
        sv.cast::<IFolderView>().ok()
    }
}

fn folder_path_from_view(fv: &IFolderView) -> Option<String> {
    unsafe {
        let persist: windows::Win32::UI::Shell::IPersistFolder2 = fv.GetFolder().ok()?;
        let pidl = persist.GetCurFolder().ok()?;
        if pidl.is_null() {
            return None;
        }
        let mut buf = [0u16; 260];
        let ok = windows::Win32::UI::Shell::SHGetPathFromIDListW(pidl, &mut buf).as_bool();
        CoTaskMemFree(Some(pidl as *const c_void));
        if ok {
            let s = from_wide_slice(&buf);
            if !s.is_empty() {
                return Some(s);
            }
        }
        None
    }
}

fn selected_path_from_view(fv: &IFolderView) -> Option<String> {
    unsafe {
        let items: IShellItemArray = fv.Items(windows::Win32::UI::Shell::SVGIO_SELECTION).ok()?;
        let count = items.GetCount().ok()?;
        if count == 0 {
            return None;
        }
        let item: IShellItem = items.GetItemAt(0).ok()?;
        let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0 as *const c_void));
        s.filter(|p| Path::new(p).exists())
    }
}

fn ordered_paths_from_view(fv: &IFolderView, max_items: usize) -> Option<Vec<String>> {
    unsafe {
        let count = fv.ItemCount(SVGIO_ALLVIEW).ok()? as usize;
        if count == 0 || count > max_items {
            return None;
        }
        let items: IShellItemArray = fv
            .Items(windows::Win32::UI::Shell::_SVGIO(SVGIO_ALLVIEW.0 | SVGIO_FLAG_VIEWORDER.0))
            .ok()?;
        let arr_count = items.GetCount().ok()? as usize;
        if arr_count > max_items {
            return None;
        }
        let mut out = Vec::with_capacity(arr_count);
        for i in 0..arr_count {
            let item: IShellItem = items.GetItemAt(i as u32).ok()?;
            if let Ok(pwstr) = item.GetDisplayName(SIGDN_FILESYSPATH) {
                if let Ok(s) = pwstr.to_string() {
                    if !s.trim().is_empty() && Path::new(&s).is_absolute() {
                        out.push(s);
                    }
                }
                CoTaskMemFree(Some(pwstr.0 as *const c_void));
            }
        }
        Some(out)
    }
}

fn select_item_in_view(fv: &IFolderView, target_name: &str) -> bool {
    unsafe {
        let Ok(count) = fv.ItemCount(SVGIO_ALLVIEW) else {
            return false;
        };
        let Ok(items) = fv.Items::<IShellItemArray>(SVGIO_ALLVIEW) else {
            return false;
        };
        let Ok(arr_count) = items.GetCount() else {
            return false;
        };
        let limit = (count.max(0) as u32).min(arr_count).min(50_000);
        for i in 0..limit {
            let Ok(item) = items.GetItemAt(i) else {
                continue;
            };
            if let Ok(pwstr) = item.GetDisplayName(SIGDN_FILESYSPATH) {
                let s = pwstr.to_string().ok();
                CoTaskMemFree(Some(pwstr.0 as *const c_void));
                if let Some(full) = s {
                    let fname = Path::new(&full)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("");
                    if fname.eq_ignore_ascii_case(target_name) {
                        let flags = (SVSI_SELECT.0
                            | SVSI_DESELECTOTHERS.0
                            | SVSI_ENSUREVISIBLE.0
                            | SVSI_FOCUSED.0) as u32;
                        let _ = fv.SelectItem(i as i32, flags);
                        return true;
                    }
                }
            }
        }
        false
    }
}

fn visit_explorer_windows<F>(target: HWND, mut visit: F) -> bool
where
    F: FnMut(HWND, &IUnknown) -> bool,
{
    with_sta(|| unsafe {
        let Ok(sw): Result<IShellWindows, _> =
            CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)
        else {
            return false;
        };
        let Ok(count) = sw.Count() else {
            return false;
        };
        for i in 0..count {
            let idx_var = VARIANT::from(i);
            let Ok(disp) = sw.Item(&idx_var) else {
                continue;
            };
            let Ok(unk): Result<IUnknown, _> = disp.cast() else {
                continue;
            };
            let Ok(wb): Result<windows::Win32::UI::Shell::IWebBrowser2, _> = unk.cast() else {
                continue;
            };
            let Ok(hwnd_val) = wb.HWND() else {
                continue;
            };
            let h = HWND(hwnd_val.0 as *mut c_void);
            if !target.0.is_null() && h != target {
                continue;
            }
            let cls = get_class_name(h);
            if (cls == "CabinetWClass" || cls == "ExploreWClass") && visit(h, &unk) {
                return true;
            }
        }
        false
    })
}

fn visit_desktop<F>(mut visit: F) -> bool
where
    F: FnMut(&IUnknown) -> bool,
{
    with_sta(|| unsafe {
        let Ok(sw): Result<IShellWindows, _> =
            CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)
        else {
            return false;
        };
        let loc = VARIANT::from(0i32);
        let root = VARIANT::default();
        let mut hwnd_out = 0i32;
        if let Ok(disp) = sw.FindWindowSW(&loc, &root, SWC_DESKTOP, &mut hwnd_out, SWFO_NEEDDISPATCH) {
            if let Ok(unk) = disp.cast::<IUnknown>() {
                return visit(&unk);
            }
        }
        false
    })
}

pub fn same_directory(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        let t = s.trim().replace('/', "\\");
        if t.len() > 3 {
            t.trim_end_matches('\\').to_string()
        } else {
            t
        }
    };
    let na = norm(a);
    let nb = norm(b);
    !na.is_empty() && !nb.is_empty() && na.eq_ignore_ascii_case(&nb)
}

pub fn get_desktop_directory() -> String {
    std::env::var_os("USERPROFILE")
        .map(|u| Path::new(&u).join("Desktop").to_string_lossy().to_string())
        .unwrap_or_default()
}

pub fn is_desktop_path(full_path: &str) -> bool {
    let trimmed = full_path.trim().trim_end_matches(['\\', '/']);
    let Some(parent) = Path::new(trimmed).parent().and_then(|p| p.to_str()) else {
        return false;
    };
    let user_desk = get_desktop_directory();
    let pub_desk = std::env::var_os("PUBLIC")
        .map(|p| Path::new(&p).join("Desktop").to_string_lossy().to_string())
        .unwrap_or_default();
    same_directory(parent, &user_desk) || same_directory(parent, &pub_desk)
}

pub fn get_explorer_folder_path(explorer_hwnd: HWND) -> Option<String> {
    if explorer_hwnd.0.is_null() {
        return None;
    }
    let cls = get_class_name(explorer_hwnd);
    if cls == "Progman" || cls == "WorkerW" {
        let d = get_desktop_directory();
        return (!d.is_empty()).then_some(d);
    }
    let active = find_active_tab_hwnd(explorer_hwnd);
    let mut result: Option<String> = None;
    visit_explorer_windows(explorer_hwnd, |_, unk| {
        if !active.0.is_null() && browser_tab_hwnd(unk) != active {
            return false;
        }
        if let Some(fv) = folder_view_from_item(unk) {
            result = folder_path_from_view(&fv);
        }
        result.is_some()
    });
    if result.is_none() {
        visit_explorer_windows(explorer_hwnd, |_, unk| {
            if let Some(fv) = folder_view_from_item(unk) {
                result = folder_path_from_view(&fv);
            }
            result.is_some()
        });
    }
    result
}

pub fn get_all_open_explorer_folders() -> Vec<ExplorerFolder> {
    let mut result = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    visit_explorer_windows(HWND::default(), |h, unk| {
        if let Some(fv) = folder_view_from_item(unk) {
            if let Some(path) = folder_path_from_view(&fv) {
                let norm = path.trim_end_matches('\\').to_ascii_lowercase();
                if !seen.contains(&norm) {
                    seen.push(norm);
                    let name = Path::new(path.trim_end_matches('\\'))
                        .file_name()
                        .and_then(|s| s.to_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&path)
                        .to_string();
                    result.push(ExplorerFolder {
                        hwnd: h.0 as isize,
                        name,
                        path,
                    });
                }
            }
        }
        false
    });
    result
}

pub fn navigate_explorer(explorer_hwnd: HWND, folder_path: &str) -> bool {
    if explorer_hwnd.0.is_null() || !Path::new(folder_path).is_dir() {
        return false;
    }
    visit_explorer_windows(explorer_hwnd, |h, unk| {
        if let Ok(wb) = unk.cast::<windows::Win32::UI::Shell::IWebBrowser2>() {
            let var_url = VARIANT::from(folder_path);
            if unsafe { wb.Navigate2(&var_url, None, None, None, None) }.is_ok() {
                set_foreground(h);
                return true;
            }
        }
        false
    })
}

fn visit_active_tab<F>(hwnd: HWND, parent_dir: Option<&str>, mut visit: F) -> bool
where
    F: FnMut(&IUnknown) -> bool,
{
    let active = find_active_tab_hwnd(hwnd);
    let mut known = false;
    let mut result = false;
    if !active.0.is_null() {
        visit_explorer_windows(hwnd, |h, unk| {
            let tab = browser_tab_hwnd(unk);
            if tab.0.is_null() {
                return false;
            }
            known = true;
            if tab != active {
                return false;
            }
            let dir_ok = match parent_dir {
                None => true,
                Some(pd) => folder_view_from_item(unk)
                    .and_then(|fv| folder_path_from_view(&fv))
                    .is_some_and(|cur| same_directory(&cur, pd)),
            };
            if dir_ok && find_active_tab_hwnd(h) == active {
                result = visit(unk);
            }
            true
        });
        if known {
            return result;
        }
    }
    visit_explorer_windows(hwnd, |_, unk| {
        if let Some(pd) = parent_dir {
            let dir_ok = folder_view_from_item(unk)
                .and_then(|fv| folder_path_from_view(&fv))
                .is_some_and(|cur| same_directory(&cur, pd));
            if !dir_ok {
                return false;
            }
        }
        result = visit(unk);
        true
    });
    result
}

pub fn get_selection_context(
    explorer_hwnd: HWND,
    is_desktop: bool,
) -> Option<ExplorerSelectionContext> {
    if explorer_hwnd.0.is_null() {
        return None;
    }
    let mut ctx: Option<ExplorerSelectionContext> = None;
    let mut read = |unk: &IUnknown| -> bool {
        let Some(fv) = folder_view_from_item(unk) else {
            return false;
        };
        let Some(selected) = selected_path_from_view(&fv) else {
            return false;
        };
        let ordered = ordered_paths_from_view(&fv, 4000);
        ctx = Some(ExplorerSelectionContext {
            selected_path: selected,
            ordered_paths: ordered,
        });
        true
    };
    if is_desktop {
        visit_desktop(|unk| read(unk));
    } else {
        visit_active_tab(explorer_hwnd, None, |unk| read(unk));
    }
    ctx
}

pub fn select_path_in_explorer(explorer_hwnd: HWND, is_desktop: bool, full_path: &str) -> bool {
    if explorer_hwnd.0.is_null() || full_path.trim().is_empty() {
        return false;
    }
    let trimmed = full_path.trim().trim_end_matches(['\\', '/']);
    let Some(file_name) = Path::new(trimmed).file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    let Some(parent_dir) = Path::new(trimmed).parent().and_then(|p| p.to_str()) else {
        return false;
    };
    if is_desktop {
        if !is_desktop_path(trimmed) {
            return false;
        }
        return visit_desktop(|unk| {
            folder_view_from_item(unk).is_some_and(|fv| select_item_in_view(&fv, file_name))
        });
    }
    if !is_window(explorer_hwnd) {
        return false;
    }
    visit_active_tab(explorer_hwnd, Some(parent_dir), |unk| {
        folder_view_from_item(unk).is_some_and(|fv| select_item_in_view(&fv, file_name))
    })
}

pub fn step_explorer_selection(explorer_hwnd: HWND, arrow_vk: u32) -> Option<String> {
    if !(37..=40).contains(&arrow_vk) {
        return None;
    }
    let list = file_list_hwnd(explorer_hwnd);
    if list.0.is_null() || root_window(list) != explorer_hwnd {
        return None;
    }
    let cls = get_class_name(explorer_hwnd);
    let is_desktop = cls == "Progman" || cls == "WorkerW";
    if !is_desktop && cls != "CabinetWClass" && cls != "ExploreWClass" {
        return None;
    }
    let before = get_selection_context(explorer_hwnd, is_desktop)?.selected_path;
    let scans = [0x4Bu32, 0x48, 0x4D, 0x50];
    let flags = 0x0100_0001u32 | (scans[(arrow_vk - 37) as usize] << 16);
    unsafe {
        let _ = PostMessageW(
            list,
            WM_KEYDOWN,
            windows::Win32::Foundation::WPARAM(arrow_vk as usize),
            windows::Win32::Foundation::LPARAM(flags as isize),
        );
        let _ = PostMessageW(
            list,
            WM_KEYUP,
            windows::Win32::Foundation::WPARAM(arrow_vk as usize),
            windows::Win32::Foundation::LPARAM((flags | 0xC000_0000) as isize),
        );
    }
    for _ in 0..6 {
        std::thread::sleep(std::time::Duration::from_millis(22));
        if let Some(next) = get_selection_context(explorer_hwnd, is_desktop).map(|c| c.selected_path) {
            if !next.eq_ignore_ascii_case(&before) {
                return Some(next);
            }
        }
    }
    None
}

#[allow(dead_code)]
fn _unused_guid(_g: GUID) {}
