use crate::native::win32::{
    from_wide_slice, get_class_name, get_foreground_window, is_window, is_window_visible,
    root_window, set_foreground, to_wide_null,
};
use std::borrow::Cow;
use std::ffi::c_void;
use std::mem::size_of;
use std::path::Path;
use std::ptr::null_mut;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Mutex,
};
use windows::core::{IUnknown, Interface, GUID, PCWSTR, PWSTR, VARIANT};
use windows::Win32::Foundation::{HWND, S_FALSE};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IServiceProvider,
    CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    IEnumIDList, IFolderView, ILCombine, ILFindLastID, IPersistFolder2, IShellBrowser, IShellFolder,
    IShellItem, IShellItemArray, IShellView, IShellWindows, SHCreateItemWithParent,
    SHGetKnownFolderPath, SHGetNameFromIDList, SHGetPathFromIDListW, ShellWindows,
    FOLDERID_Desktop, FOLDERID_PublicDesktop, KF_FLAG_DEFAULT, SID_STopLevelBrowser,
    SIGDN_FILESYSPATH, SVGIO_ALLVIEW, SVGIO_FLAG_VIEWORDER, SVGIO_SELECTION,
    SVSI_DESELECTOTHERS, SVSI_ENSUREVISIBLE, SVSI_FOCUSED, SVSI_NOTAKEFOCUS, SVSI_SELECT,
    SWC_DESKTOP, SWFO_NEEDDISPATCH, _SVGIO,
};

const MAX_ORDERED_ITEMS: i32 = 50_000;
const ENUM_BATCH_SIZE: usize = 256;
const SELECT_FLAGS: u32 = (SVSI_SELECT.0
    | SVSI_DESELECTOTHERS.0
    | SVSI_ENSUREVISIBLE.0
    | SVSI_FOCUSED.0
    | SVSI_NOTAKEFOCUS.0) as u32;

struct PidlGuard(*mut ITEMIDLIST);

impl PidlGuard {
    fn from_raw(raw: *mut ITEMIDLIST) -> Option<Self> {
        if raw.is_null() {
            return None;
        }
        Some(Self(raw))
    }

    fn as_ptr(&self) -> *const ITEMIDLIST {
        self.0
    }
}

impl Drop for PidlGuard {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.as_ptr().cast())) };
    }
}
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

pub fn is_desktop_hwnd(hwnd: HWND) -> bool {
    matches!(get_class_name(hwnd).as_str(), "Progman" | "WorkerW")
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

fn find_active_tab_hwnd(explorer_hwnd: HWND) -> (HWND, bool) {
    let cls = to_wide_null("ShellTabWindowClass");
    let mut active = HWND::default();
    let mut has_tabs = false;
    let mut child = HWND::default();
    unsafe {
        loop {
            child = FindWindowExW(explorer_hwnd, child, PCWSTR(cls.as_ptr()), PCWSTR::null())
                .unwrap_or_default();
            if child.0.is_null() {
                break;
            }
            has_tabs = true;
            if is_window_visible(child) {
                if !active.0.is_null() {
                    return (HWND::default(), true);
                }
                active = child;
            }
        }
    }
    (active, has_tabs)
}

fn shell_view_from_item(item: &IUnknown) -> Option<(IShellView, IFolderView)> {
    let browser = query_shell_browser(item)?;
    let shell_view = unsafe { browser.QueryActiveShellView().ok()? };
    let folder_view = shell_view.cast().ok()?;
    Some((shell_view, folder_view))
}

fn folder_view_from_item(item: &IUnknown) -> Option<IFolderView> {
    Some(shell_view_from_item(item)?.1)
}

fn folder_pidl_from_view(fv: &IFolderView) -> Option<PidlGuard> {
    unsafe {
        let persist: IPersistFolder2 = fv.GetFolder().ok()?;
        PidlGuard::from_raw(persist.GetCurFolder().ok()?)
    }
}

fn shell_string(raw: PWSTR) -> Option<String> {
    if raw.is_null() {
        return None;
    }
    unsafe {
        let value = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0.cast()));
        value
    }
}

fn absolute_path(path: String) -> Option<String> {
    Path::new(&path).is_absolute().then_some(path)
}

fn path_from_pidl(pidl: &PidlGuard) -> Option<String> {
    unsafe {
        let mut buf = [0u16; 260];
        if SHGetPathFromIDListW(pidl.as_ptr(), &mut buf).as_bool() {
            if let Some(path) = absolute_path(from_wide_slice(&buf)) {
                return Some(path);
            }
        }
        let raw = SHGetNameFromIDList(pidl.as_ptr(), SIGDN_FILESYSPATH).ok()?;
        absolute_path(shell_string(raw)?)
    }
}

fn folder_path_from_view(fv: &IFolderView) -> Option<String> {
    path_from_pidl(&folder_pidl_from_view(fv)?)
}

fn selected_path_from_view(fv: &IFolderView) -> Option<String> {
    unsafe {
        let items: IShellItemArray = fv.Items(SVGIO_SELECTION).ok()?;
        let item = items.GetItemAt(0).ok()?;
        shell_string(item.GetDisplayName(SIGDN_FILESYSPATH).ok()?)
            .filter(|path| Path::new(path).exists())
    }
}

struct ChildPaths {
    folder: IShellFolder,
    parent_pidl: Option<PidlGuard>,
    real_parent: Option<String>,
}

impl ChildPaths {
    fn new(fv: &IFolderView, is_desktop: bool) -> Option<Self> {
        let folder = unsafe { fv.GetFolder::<IShellFolder>().ok()? };
        let parent_pidl = folder_pidl_from_view(fv);
        let real_parent = if is_desktop {
            None
        } else {
            parent_pidl
                .as_ref()
                .and_then(path_from_pidl)
                .filter(|parent| Path::new(parent).is_dir())
        };
        Some(Self {
            folder,
            parent_pidl,
            real_parent,
        })
    }

    fn accepts_parent(&self, expected: Option<&str>) -> bool {
        match (self.real_parent.as_deref(), expected) {
            (Some(parent), Some(expected)) => same_directory(parent, expected),
            _ => true,
        }
    }

    fn child_path(&self, child: &PidlGuard) -> Option<String> {
        unsafe {
            let parent = self.parent_pidl.as_ref().map(PidlGuard::as_ptr);
            if let (Some(parent), Some(_)) = (parent, &self.real_parent) {
                // 文件系统目录在当前进程拼接 PIDL，减少逐项路径查询的跨进程开销。
                if let Some(path) =
                    PidlGuard::from_raw(ILCombine(Some(parent), Some(child.as_ptr())))
                    .as_ref()
                    .and_then(path_from_pidl)
                {
                    return Some(path);
                }
            }
            let item: IShellItem = SHCreateItemWithParent(None, &self.folder, child.as_ptr()).ok()?;
            absolute_path(shell_string(item.GetDisplayName(SIGDN_FILESYSPATH).ok()?)?)
        }
    }

    fn indexed_path(&self, fv: &IFolderView, index: i32) -> Option<Option<String>> {
        Some(self.child_path(&item_pidl(fv, index)?))
    }
}

fn item_pidl(fv: &IFolderView, index: i32) -> Option<PidlGuard> {
    PidlGuard::from_raw(unsafe { fv.Item(index).ok()? })
}

fn enumerated_paths(fv: &IFolderView, paths: &ChildPaths, count: i32) -> Option<Vec<String>> {
    let flags = _SVGIO(SVGIO_ALLVIEW.0 | SVGIO_FLAG_VIEWORDER.0);
    let enumerator: IEnumIDList = unsafe { fv.Items(flags).ok()? };

    let mut output = Vec::with_capacity(count as usize);
    let mut index = 0;
    loop {
        let mut raw = [null_mut(); ENUM_BATCH_SIZE];
        let mut fetched = 0;
        let result = unsafe { enumerator.Next(&mut raw, Some(&mut fetched)) };
        let batch = raw.map(PidlGuard::from_raw);
        if result.is_err()
            || fetched > ENUM_BATCH_SIZE as u32
            || (fetched < ENUM_BATCH_SIZE as u32 && result != S_FALSE)
            || index + fetched as i32 > count
        {
            return None;
        }

        for child in batch.iter().take(fetched as usize) {
            if let Some(path) = child.as_ref().and_then(|child| paths.child_path(child)) {
                output.push(path);
            }
            index += 1;
        }
        if result == S_FALSE {
            break;
        }
    }
    if output.len() != count as usize {
        return None;
    }
    for index in sample_indices(count) {
        let indexed = paths.indexed_path(fv, index)??;
        if !paths_equal_ci(&output[index as usize], &indexed) {
            return None;
        }
    }
    Some(output)
}

fn sample_indices(count: i32) -> impl Iterator<Item = i32> {
    let indices = [0, count / 2, count - 1];
    indices.into_iter().enumerate().filter_map(move |(position, index)| {
        (count > 0 && (position == 0 || index != indices[position - 1])).then_some(index)
    })
}

fn indexed_paths(fv: &IFolderView, paths: &ChildPaths, count: i32) -> Vec<String> {
    let mut output = Vec::with_capacity(count as usize);
    for index in 0..count {
        if let Some(path) = paths.indexed_path(fv, index).flatten() {
            output.push(path);
        }
    }
    output
}

fn ordered_paths_from_view(fv: &IFolderView, paths: &ChildPaths) -> Option<Vec<String>> {
    let count = unsafe { fv.ItemCount(SVGIO_ALLVIEW).ok()? };
    if !(1..=MAX_ORDERED_ITEMS).contains(&count) {
        return None;
    }
    // 部分 Shell 视图忽略 VIEWORDER，抽样不一致时从索引重新读取。
    let output = enumerated_paths(fv, paths, count).unwrap_or_else(|| indexed_paths(fv, paths, count));
    (!output.is_empty() && unsafe { fv.ItemCount(SVGIO_ALLVIEW).ok()? } == count).then_some(output)
}

fn parse_child_pidl(folder: &IShellFolder, display_name: &str) -> Option<PidlGuard> {
    if display_name.contains('\0') {
        return None;
    }
    let display_name = to_wide_null(display_name);
    let mut raw = null_mut();
    let parsed = unsafe {
        folder.ParseDisplayName(
            HWND::default(),
            None,
            PCWSTR(display_name.as_ptr()),
            None,
            &mut raw,
            null_mut(),
        )
    };
    let child = PidlGuard::from_raw(raw)?;
    parsed.ok()?;
    // IShellView::SelectItem 接收视图的直接子项 PIDL。
    let direct_child = unsafe {
        (*child.as_ptr()).mkid.cb != 0 && ILFindLastID(child.as_ptr()) == child.0
    };
    direct_child.then_some(child)
}

fn select_item_in_shell_view(
    sv: &IShellView,
    fv: &IFolderView,
    full_path: &str,
    file_name: &str,
    is_desktop: bool,
) -> bool {
    let Some(paths) = ChildPaths::new(fv, is_desktop) else {
        return false;
    };
    let expected_parent = Path::new(full_path).parent().and_then(Path::to_str);
    if !paths.accepts_parent(expected_parent) {
        return false;
    }
    let view_hwnd = if is_desktop {
        None
    } else {
        unsafe { sv.GetWindow().ok() }.filter(|&hwnd| {
            let root = root_window(hwnd);
            root != hwnd
                && is_window(hwnd)
                && is_window_visible(hwnd)
                && matches!(get_class_name(root).as_str(), "CabinetWClass" | "ExploreWClass")
        })
    };
    let view_still_visible = || {
        view_hwnd.is_none_or(|hwnd| is_window(hwnd) && is_window_visible(hwnd))
    };

    let verified_parent = paths.real_parent.is_some();
    let parse_names = if verified_parent {
        [Some(file_name), None]
    } else {
        [Some(full_path), Some(file_name)]
    };
    for name in parse_names.into_iter().flatten() {
        let Some(child) = parse_child_pidl(&paths.folder, name) else {
            continue;
        };
        let matches = match paths.child_path(&child) {
            Some(path) => paths_equal_ci(&path, full_path),
            None => verified_parent,
        };
        if matches
            && view_still_visible()
            && unsafe { sv.SelectItem(child.as_ptr(), SELECT_FLAGS) }.is_ok()
        {
            return true;
        }
    }

    let Ok(count) = (unsafe { fv.ItemCount(SVGIO_ALLVIEW) }) else {
        return false;
    };
    let select_by_index = |index, child: &PidlGuard| unsafe {
        view_still_visible()
            && (sv.SelectItem(child.as_ptr(), SELECT_FLAGS).is_ok()
                || (view_still_visible() && fv.SelectItem(index, SELECT_FLAGS).is_ok()))
    };
    let mut name_match = None;
    let mut ambiguous_name = false;
    for index in 0..count.clamp(0, MAX_ORDERED_ITEMS) {
        let Some(child) = item_pidl(fv, index) else {
            continue;
        };
        let Some(path) = paths.child_path(&child) else {
            continue;
        };
        if paths_equal_ci(&path, full_path) {
            return select_by_index(index, &child);
        }
        if verified_parent
            && Path::new(&path)
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.eq_ignore_ascii_case(file_name))
        {
            ambiguous_name |= name_match.is_some();
            name_match = Some((index, child));
        }
    }
    !ambiguous_name && name_match.is_some_and(|(index, child)| select_by_index(index, &child))
}

fn try_visit_explorer_windows<F>(target: HWND, mut visit: F) -> windows::core::Result<bool>
where
    F: FnMut(HWND, &IUnknown) -> bool,
{
    with_sta(|| unsafe {
        let sw: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
        for i in 0..sw.Count()? {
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
                return Ok(true);
            }
        }
        Ok(false)
    })
}

fn visit_explorer_windows<F>(target: HWND, visit: F) -> bool
where
    F: FnMut(HWND, &IUnknown) -> bool,
{
    try_visit_explorer_windows(target, visit).unwrap_or(false)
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

pub fn paths_equal_ci(a: &str, b: &str) -> bool {
    fn separators(path: &str) -> Cow<'_, str> {
        if path.contains('/') {
            Cow::Owned(path.replace('/', "\\"))
        } else {
            Cow::Borrowed(path)
        }
    }

    fn trim_trailing_separator(path: &str) -> &str {
        let stem = path.trim_end_matches('\\');
        if stem.len() != path.len() && (stem.is_empty() || stem.ends_with(':')) {
            &path[..stem.len() + 1]
        } else {
            stem
        }
    }

    let a = separators(a.trim());
    let b = separators(b.trim());
    let a = trim_trailing_separator(&a);
    let b = trim_trailing_separator(&b);
    !a.is_empty() && !b.is_empty() && a.eq_ignore_ascii_case(b)
}

pub fn same_directory(a: &str, b: &str) -> bool {
    let normalize = |path: &str| {
        let path = path.trim().replace('/', "\\");
        if path.len() > 3 {
            path.trim_end_matches('\\').to_owned()
        } else {
            path
        }
    };
    let a = normalize(a);
    let b = normalize(b);
    !a.is_empty() && !b.is_empty() && a.eq_ignore_ascii_case(&b)
}

fn known_directory(id: &GUID, profile_var: &str) -> String {
    unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok() }
        .and_then(shell_string)
        .or_else(|| {
            std::env::var_os(profile_var)
                .map(|p| Path::new(&p).join("Desktop").to_string_lossy().into_owned())
        })
        .unwrap_or_default()
}

pub fn get_desktop_directory() -> String {
    known_directory(&FOLDERID_Desktop, "USERPROFILE")
}

pub fn is_desktop_path(full_path: &str) -> bool {
    let trimmed = full_path.trim().trim_end_matches(['\\', '/']);
    let Some(parent) = Path::new(trimmed).parent().and_then(|p| p.to_str()) else {
        return false;
    };
    same_directory(parent, &get_desktop_directory())
        || same_directory(parent, &known_directory(&FOLDERID_PublicDesktop, "PUBLIC"))
}

pub fn get_explorer_folder_path(explorer_hwnd: HWND) -> Option<String> {
    if explorer_hwnd.0.is_null() {
        return None;
    }
    if is_desktop_hwnd(explorer_hwnd) {
        let directory = get_desktop_directory();
        return (!directory.is_empty()).then_some(directory);
    }
    let mut result = None;
    visit_active_tab(explorer_hwnd, None, |unk| {
        result = folder_view_from_item(unk).and_then(|fv| folder_path_from_view(&fv));
        result.is_some()
    });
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

fn containing_tab_hwnd(mut child: HWND, explorer_hwnd: HWND) -> HWND {
    for _ in 0..24 {
        if child.0.is_null() || child == explorer_hwnd {
            break;
        }
        if get_class_name(child) == "ShellTabWindowClass" && root_window(child) == explorer_hwnd {
            return child;
        }
        child = unsafe { GetParent(child).unwrap_or_default() };
    }
    HWND::default()
}

fn visit_active_tab<F>(hwnd: HWND, expected_parent: Option<&str>, mut visit: F) -> bool
where
    F: FnMut(&IUnknown) -> bool,
{
    let (active, has_tabs) = find_active_tab_hwnd(hwnd);
    if active.0.is_null() && has_tabs {
        return false;
    }
    with_sta(|| {
        let mut known = false;
        let mut result = false;
        let mut fallback: Option<(u8, IUnknown)> = None;
        let mut multiple = false;
        visit_explorer_windows(hwnd, |_, unk| {
            let tab = browser_tab_hwnd(unk);
            let is_active = !active.0.is_null() && tab == active;
            known |= is_active || get_class_name(tab) == "ShellTabWindowClass";
            if is_active {
                if find_active_tab_hwnd(hwnd) == (active, has_tabs) {
                    result = visit(unk);
                }
                return true;
            }
            if get_class_name(tab) == "ShellTabWindowClass" {
                return false;
            }
            let Some((sv, fv)) = shell_view_from_item(unk) else {
                return false;
            };
            if let Ok(view) = unsafe { sv.GetWindow() } {
                let parent_tab = containing_tab_hwnd(view, hwnd);
                if !parent_tab.0.is_null() {
                    known = true;
                    if parent_tab == active && find_active_tab_hwnd(hwnd) == (active, has_tabs) {
                        result = visit(unk);
                        return true;
                    }
                    return false;
                }
                if !is_window_visible(view) {
                    return false;
                }
            }
            let priority = if let Some(expected) = expected_parent {
                match folder_path_from_view(&fv).filter(|path| Path::new(path).is_dir()) {
                    Some(path) if same_directory(&path, expected) => 2,
                    Some(_) => return false,
                    None => 1,
                }
            } else {
                1
            };
            let previous = fallback.as_ref().map_or(0, |(priority, _)| *priority);
            if priority > previous {
                fallback = Some((priority, unk.clone()));
                multiple = false;
            } else if priority == previous {
                multiple = true;
            }
            false
        });
        if known {
            return result;
        }
        // 无法识别标签页时，仅使用优先级最高的唯一视图。
        !multiple
            && find_active_tab_hwnd(hwnd) == (active, has_tabs)
            && fallback.is_some_and(|(_, unk)| visit(&unk))
    })
}

fn visit_target_view<F>(
    hwnd: HWND,
    is_desktop: bool,
    expected_parent: Option<&str>,
    visit: F,
) -> bool
where
    F: FnMut(&IUnknown) -> bool,
{
    if hwnd.0.is_null() || !is_window(hwnd) {
        return false;
    }
    if is_desktop {
        is_desktop_hwnd(hwnd) && visit_desktop(visit)
    } else {
        visit_active_tab(hwnd, expected_parent, visit)
    }
}

pub fn get_selection_context(
    explorer_hwnd: HWND,
    is_desktop: bool,
) -> Option<ExplorerSelectionContext> {
    let mut context = None;
    visit_target_view(explorer_hwnd, is_desktop, None, |unk| {
        let Some(fv) = folder_view_from_item(unk) else {
            return false;
        };
        let Some(selected_path) = selected_path_from_view(&fv) else {
            return false;
        };
        let ordered_paths = ChildPaths::new(&fv, is_desktop)
            .and_then(|paths| ordered_paths_from_view(&fv, &paths));
        context = Some(ExplorerSelectionContext {
            selected_path,
            ordered_paths,
        });
        true
    });
    context
}

pub fn get_view_ordered_paths(
    explorer_hwnd: HWND,
    is_desktop: bool,
    expected_parent: Option<&str>,
) -> Option<Vec<String>> {
    let mut ordered = None;
    visit_target_view(explorer_hwnd, is_desktop, expected_parent, |unk| {
        ordered = (|| {
            let fv = folder_view_from_item(unk)?;
            let paths = ChildPaths::new(&fv, is_desktop)?;
            if !paths.accepts_parent(expected_parent) {
                return None;
            }
            ordered_paths_from_view(&fv, &paths)
        })();
        ordered.is_some()
    });
    ordered
}

pub fn step_in_explorer_view(
    explorer_hwnd: HWND,
    is_desktop: bool,
    current_path: &str,
    directory: bool,
    delta: i32,
) -> Option<String> {
    step_in_explorer_view_with_status(explorer_hwnd, is_desktop, current_path, directory, delta)
        .flatten()
}

pub(crate) fn step_in_explorer_view_with_status(
    explorer_hwnd: HWND,
    is_desktop: bool,
    current_path: &str,
    directory: bool,
    delta: i32,
) -> Option<Option<String>> {
    if delta == 0 || !Path::new(current_path).is_absolute() {
        return None;
    }
    let expected_parent = Path::new(current_path).parent().and_then(Path::to_str);
    let mut stepped = None;
    visit_target_view(explorer_hwnd, is_desktop, expected_parent, |unk| {
        stepped = (|| {
            let fv = folder_view_from_item(unk)?;
            let paths = ChildPaths::new(&fv, is_desktop)?;
            if !paths.accepts_parent(expected_parent) {
                return None;
            }
            let count = unsafe { fv.ItemCount(SVGIO_ALLVIEW).ok()? };
            let matches_current = |index| {
                paths
                    .indexed_path(&fv, index)
                    .flatten()
                    .is_some_and(|path| paths_equal_ci(&path, current_path))
            };
            let current = unsafe { fv.GetFocusedItem().ok() }
                .filter(|index| (0..count).contains(index) && matches_current(*index))
                .or_else(|| (0..count).find(|&index| matches_current(index)))?;
            let direction = delta.signum();
            let mut next = current + direction;
            while (0..count).contains(&next) {
                if let Some(path) = paths.indexed_path(&fv, next).flatten() {
                    let candidate = Path::new(&path);
                    if (directory && candidate.is_dir()) || (!directory && candidate.is_file()) {
                        return Some(Some(path));
                    }
                }
                next += direction;
            }
            Some(None)
        })();
        stepped.is_some()
    });
    stepped
}

pub fn select_path_in_explorer(explorer_hwnd: HWND, is_desktop: bool, full_path: &str) -> bool {
    let trimmed = full_path.trim().trim_end_matches(['\\', '/']);
    let path = Path::new(trimmed);
    if !path.is_absolute() || (is_desktop && !is_desktop_path(trimmed)) {
        return false;
    }
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let expected_parent = path.parent().and_then(Path::to_str);
    visit_target_view(explorer_hwnd, is_desktop, expected_parent, |unk| {
        shell_view_from_item(unk).is_some_and(|(sv, fv)| {
            select_item_in_shell_view(&sv, &fv, trimmed, file_name, is_desktop)
        })
    })
}

pub(crate) fn select_path_in_explorer_if_current(
    hwnd: HWND,
    is_desktop: bool,
    path: &str,
    sequence: &AtomicU64,
    expected: u64,
) -> bool {
    static SELECTION_LOCK: Mutex<()> = Mutex::new(());
    let _guard = SELECTION_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    sequence.load(Ordering::Acquire) == expected && select_path_in_explorer(hwnd, is_desktop, path)
}

pub(crate) fn check_open_explorer_view_order() -> Result<Option<usize>, String> {
    let mut windows = Vec::new();
    try_visit_explorer_windows(HWND::default(), |hwnd, _| {
        if !windows.contains(&hwnd) {
            windows.push(hwnd);
        }
        false
    })
    .map_err(|error| format!("无法枚举资源管理器窗口：{error}"))?;
    if windows.is_empty() {
        return Ok(None);
    }

    let mut error = "无法读取现有资源管理器窗口的活动视图".to_owned();
    for hwnd in windows {
        let mut check = None;
        visit_active_tab(hwnd, None, |unk| {
            check = (|| {
                let fv = folder_view_from_item(unk)?;
                let paths = ChildPaths::new(&fv, false)?;
                let count = unsafe { fv.ItemCount(SVGIO_ALLVIEW).ok()? };
                if !(0..=MAX_ORDERED_ITEMS).contains(&count) {
                    return Some(Err(format!("视图项数超出读取范围：{count}")));
                }
                let ordered = ordered_paths_from_view(&fv, &paths).unwrap_or_default();
                if ordered.len() == count as usize {
                    for index in sample_indices(count) {
                        if !paths.indexed_path(&fv, index).flatten().is_some_and(|path| {
                            paths_equal_ci(&path, &ordered[index as usize])
                        }) {
                            return Some(Err(format!("索引 {index} 的路径与视图顺序不一致")));
                        }
                    }
                } else {
                    // 虚拟项可能没有文件系统路径，按索引读取可解析项进行比较。
                    let indexed = indexed_paths(&fv, &paths, count);
                    if ordered.len() != indexed.len()
                        || !ordered.iter().zip(indexed).all(|(a, b)| paths_equal_ci(a, &b))
                    {
                        return Some(Err("视图顺序与索引读取结果不一致".to_owned()));
                    }
                }
                if unsafe { fv.ItemCount(SVGIO_ALLVIEW).ok()? } != count {
                    return Some(Err("验证期间视图项数发生变化".to_owned()));
                }
                Some(Ok(ordered.len()))
            })();
            check.is_some()
        });
        match check {
            Some(Ok(count)) => return Ok(Some(count)),
            Some(Err(message)) => error = message,
            None => {}
        }
    }
    Err(error)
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
