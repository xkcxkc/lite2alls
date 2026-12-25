use crate::core::hotkey::{QuickSwitchTracker, QuickSwitchWindow};
use crate::native::explorer::get_explorer_folder_path;
use crate::native::win32::{
    from_wide_slice, get_class_name, get_foreground_window, get_window_rect, is_window,
    is_window_visible, root_window, to_wide_null,
};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GetDlgCtrlID, GetDlgItem, GetParent, GetWindowThreadProcessId, IsIconic,
    SendMessageTimeoutW, SMTO_ABORTIFHUNG, SMTO_BLOCK, SMTO_ERRORONEXIT,
    WM_COMMAND, WM_GETTEXT, WM_GETTEXTLENGTH, WM_SETTEXT,
};

const MSG_FLAGS: windows::Win32::UI::WindowsAndMessaging::SEND_MESSAGE_TIMEOUT_FLAGS =
    windows::Win32::UI::WindowsAndMessaging::SEND_MESSAGE_TIMEOUT_FLAGS(
        SMTO_BLOCK.0 | SMTO_ABORTIFHUNG.0 | SMTO_ERRORONEXIT.0,
    );

static NAV_BUSY: AtomicBool = AtomicBool::new(false);

fn is_name_edit(dlg: HWND, edit: HWND) -> bool {
    unsafe {
        if GetDlgCtrlID(edit) == 1152 && GetDlgItem(dlg, 1152).ok() == Some(edit) {
            return true;
        }
        let combo = GetParent(edit).unwrap_or_default();
        if get_class_name(combo) != "ComboBox" {
            return false;
        }
        if GetDlgCtrlID(combo) == 1148 {
            return true;
        }
        let outer = GetParent(combo).unwrap_or_default();
        GetDlgCtrlID(outer) == 1148 && get_class_name(outer) == "ComboBoxEx32"
    }
}

struct FindEditState {
    dlg: HWND,
    saw_view: bool,
    ambiguous: bool,
    edit: HWND,
}

unsafe extern "system" fn find_edit_cb(child: HWND, lparam: LPARAM) -> BOOL {
    let st = &mut *(lparam.0 as *mut FindEditState);
    let name = get_class_name(child);
    if (name == "SHELLDLL_DefView" || name == "DUIViewWndClassName") && is_window_visible(child) {
        st.saw_view = true;
    }
    if name == "Edit"
        && is_window_visible(child)
        && IsWindowEnabled(child).as_bool()
        && is_name_edit(st.dlg, child)
    {
        if !st.edit.0.is_null() {
            st.ambiguous = true;
            return BOOL(0);
        }
        st.edit = child;
    }
    BOOL(1)
}

pub fn file_name_edit(dlg: HWND) -> HWND {
    unsafe {
        if dlg.0.is_null()
            || !is_window(dlg)
            || !is_window_visible(dlg)
            || IsIconic(dlg).as_bool()
            || !IsWindowEnabled(dlg).as_bool()
            || root_window(dlg) != dlg
            || get_class_name(dlg) != "#32770"
        {
            return HWND::default();
        }
        let mut st = FindEditState {
            dlg,
            saw_view: false,
            ambiguous: false,
            edit: HWND::default(),
        };
        let _ = EnumChildWindows(dlg, Some(find_edit_cb), LPARAM(&mut st as *mut _ as isize));
        if st.saw_view && !st.ambiguous {
            st.edit
        } else {
            HWND::default()
        }
    }
}

pub fn is_file_dialog(dlg: HWND) -> bool {
    !file_name_edit(dlg).0.is_null()
}

pub fn is_dialog_alive(dlg: HWND) -> bool {
    is_window(dlg) && is_window_visible(dlg)
}

fn read_text(hwnd: HWND) -> Option<String> {
    unsafe {
        let mut len = 0usize;
        if SendMessageTimeoutW(hwnd, WM_GETTEXTLENGTH, WPARAM(0), LPARAM(0), MSG_FLAGS, 120, Some(&mut len)).0 == 0 {
            return None;
        }
        if len > 32767 {
            return None;
        }
        let mut buf = vec![0u16; len + 2];
        let mut count = 0usize;
        if SendMessageTimeoutW(
            hwnd,
            WM_GETTEXT,
            WPARAM(buf.len()),
            LPARAM(buf.as_mut_ptr() as isize),
            MSG_FLAGS,
            120,
            Some(&mut count),
        )
        .0 == 0
        {
            return None;
        }
        if count != len {
            return None;
        }
        Some(from_wide_slice(&buf[..count]))
    }
}

fn write_text(edit: HWND, value: &str) -> bool {
    let w = to_wide_null(value);
    unsafe {
        let mut res = 0usize;
        if SendMessageTimeoutW(
            edit,
            WM_SETTEXT,
            WPARAM(0),
            LPARAM(w.as_ptr() as isize),
            MSG_FLAGS,
            200,
            Some(&mut res),
        )
        .0 == 0
            || res == 0
        {
            return false;
        }
        read_text(edit).as_deref() == Some(value)
    }
}

fn is_absolute_path(value: &str) -> bool {
    let bytes = value.as_bytes();
    (bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\')
        || (value.starts_with(r"\\") && !value.starts_with(r"\\?\") && !value.starts_with(r"\\.\"))
}

struct FindFolderState {
    dlg: HWND,
    path: Option<String>,
}

unsafe extern "system" fn find_folder_cb(child: HWND, lparam: LPARAM) -> BOOL {
    let st = &mut *(lparam.0 as *mut FindFolderState);
    if !is_window_visible(child) {
        return BOOL(1);
    }
    let name = get_class_name(child);
    if name != "ToolbarWindow32" && name != "Edit" {
        return BOOL(1);
    }
    let mut parent = GetParent(child).unwrap_or_default();
    while !parent.0.is_null() && parent != st.dlg {
        let container = get_class_name(parent);
        if container == "Breadcrumb Parent" || container == "Address Band Root" {
            if let Some(mut text) = read_text(child) {
                if !text.is_empty() && !is_absolute_path(&text) {
                    if let Some(idx) = text.find([':', '：']) {
                        text = text[idx + text[idx..].chars().next().unwrap().len_utf8()..]
                            .trim()
                            .to_string();
                    }
                }
                if is_absolute_path(&text) {
                    st.path = Some(text);
                    return BOOL(0);
                }
            }
            break;
        }
        parent = GetParent(parent).unwrap_or_default();
    }
    BOOL(1)
}

pub fn current_folder(dlg: HWND) -> Option<String> {
    let mut st = FindFolderState { dlg, path: None };
    unsafe {
        let _ = EnumChildWindows(dlg, Some(find_folder_cb), LPARAM(&mut st as *mut _ as isize));
    }
    st.path
}

struct FindViewState {
    view: HWND,
}

unsafe extern "system" fn find_view_cb(child: HWND, lparam: LPARAM) -> BOOL {
    let st = &mut *(lparam.0 as *mut FindViewState);
    if get_class_name(child) == "SHELLDLL_DefView" && is_window_visible(child) {
        st.view = child;
        return BOOL(0);
    }
    BOOL(1)
}

pub fn shell_view(dlg: HWND) -> HWND {
    let mut st = FindViewState {
        view: HWND::default(),
    };
    unsafe {
        let _ = EnumChildWindows(dlg, Some(find_view_cb), LPARAM(&mut st as *mut _ as isize));
    }
    st.view
}

pub fn navigate_dialog(dlg: HWND, path: &str, is_folder: bool, cancel: Option<Arc<AtomicBool>>) -> bool {
    let edit = file_name_edit(dlg);
    let mut pid = 0u32;
    let thread = unsafe { GetWindowThreadProcessId(dlg, Some(&mut pid)) };
    if thread == 0 || edit.0.is_null() || get_foreground_window() != dlg {
        return false;
    }
    if NAV_BUSY
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return false;
    }
    let started = Instant::now();
    let same_control = || -> bool {
        let mut cur_pid = 0u32;
        let cur_thread = unsafe { GetWindowThreadProcessId(dlg, Some(&mut cur_pid)) };
        is_window(dlg)
            && is_window(edit)
            && cur_thread == thread
            && cur_pid == pid
            && root_window(edit) == dlg
            && get_class_name(dlg) == "#32770"
            && get_class_name(edit) == "Edit"
            && is_name_edit(dlg, edit)
    };
    let live = || -> bool {
        !cancel.as_ref().is_some_and(|c| c.load(Ordering::Acquire))
            && get_foreground_window() == dlg
            && same_control()
            && file_name_edit(dlg) == edit
    };

    let mut original: Option<String> = None;
    let mut target: Option<String> = None;
    let mut restore = false;
    let mut sent = false;
    let result = (|| -> Option<bool> {
        if !is_absolute_path(path) || !live() {
            return Some(false);
        }
        let orig = read_text(edit)?;
        original = Some(orig.clone());
        let p = Path::new(path);
        if !is_folder && !p.is_file() {
            return Some(false);
        }
        let folder = if is_folder {
            p.to_path_buf()
        } else {
            p.parent()?.to_path_buf()
        };
        if !folder.is_dir() || started.elapsed().as_millis() > 2000 || !live() {
            return Some(false);
        }
        let folder_str = folder.to_string_lossy().to_string();
        let tgt = format!("{}\\", folder_str.trim_end_matches('\\'));
        target = Some(tgt.clone());
        let final_text = if is_folder {
            orig.clone()
        } else {
            p.file_name()?.to_string_lossy().to_string()
        };
        if current_folder(dlg)
            .as_deref()
            .is_some_and(|cur| QuickSwitchTracker::same_folder(cur, &folder_str))
        {
            if is_folder {
                return Some(cancel.is_none() && live());
            }
            return Some(read_text(edit).as_deref() == Some(&orig) && live() && write_text(edit, &final_text));
        }
        let ok = unsafe { GetDlgItem(dlg, 1).unwrap_or_default() };
        let prev_view = shell_view(dlg);
        if ok.0.is_null()
            || get_class_name(ok) != "Button"
            || !unsafe { IsWindowEnabled(ok).as_bool() }
            || !is_window_visible(ok)
            || read_text(edit).as_deref() != Some(&orig)
            || !live()
        {
            return Some(false);
        }
        restore = true;
        if !write_text(edit, &tgt) {
            return Some(false);
        }
        if !live()
            || unsafe { GetDlgItem(dlg, 1).ok() } != Some(ok)
            || !unsafe { IsWindowEnabled(ok).as_bool() }
            || read_text(edit).as_deref() != Some(&tgt)
        {
            return Some(false);
        }
        let mut ignored = 0usize;
        if unsafe {
            SendMessageTimeoutW(
                dlg,
                WM_COMMAND,
                WPARAM(1),
                LPARAM(ok.0 as isize),
                MSG_FLAGS,
                500,
                Some(&mut ignored),
            )
        }
        .0 == 0
        {
            return Some(false);
        }
        sent = true;
        std::thread::sleep(std::time::Duration::from_millis(200));
        if !live() {
            return Some(false);
        }
        let cur = current_folder(dlg);
        let after = read_text(edit)?;
        if after != "" && after != tgt && after != orig || !live() {
            return Some(false);
        }
        let next_view = shell_view(dlg);
        let changed = match cur {
            Some(ref c) => QuickSwitchTracker::same_folder(c, &folder_str),
            None => after.is_empty() || (!next_view.0.is_null() && next_view != prev_view),
        };
        if !changed || read_text(edit).as_deref() != Some(&after) || !live() {
            return Some(false);
        }
        if after != final_text && !write_text(edit, &final_text) {
            return Some(false);
        }
        restore = false;
        Some(true)
    })()
    .unwrap_or(false);

    if restore && same_control() {
        if let (Some(orig), Some(tgt)) = (original.as_deref(), target.as_deref()) {
            if let Some(text) = read_text(edit) {
                if (text == tgt || (sent && text.is_empty())) && text != orig {
                    let _ = write_text(edit, orig);
                }
            }
        }
    }
    NAV_BUSY.store(false, Ordering::SeqCst);
    result
}

pub fn is_transition_class(name: &str) -> bool {
    matches!(
        name,
        "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "TaskSwitcherWnd"
            | "MultitaskingViewFrame"
            | "XamlExplorerHostIslandWindow"
            | "TaskListThumbnailWnd"
            | "NotifyIconOverflowWindow"
    )
}

#[derive(Debug, Clone)]
pub enum DialogWatchEvent {
    Dock { hwnd: isize, bounds: RECT, switched_folder: Option<String> },
    Undock,
}

pub struct FileDialogWatcher {
    tracker: QuickSwitchTracker,
    clock: Instant,
    tracked: HWND,
    attached: HWND,
    explorer: HWND,
    explorer_at_ms: i64,
    last_bounds: Option<RECT>,
    dock_enabled: bool,
    quick_enabled: bool,
}

impl Default for FileDialogWatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl FileDialogWatcher {
    pub fn new() -> Self {
        Self {
            tracker: QuickSwitchTracker::default(),
            clock: Instant::now(),
            tracked: HWND::default(),
            attached: HWND::default(),
            explorer: HWND::default(),
            explorer_at_ms: 0,
            last_bounds: None,
            dock_enabled: false,
            quick_enabled: false,
        }
    }

    pub fn configure(&mut self, dock: bool, quick: bool) -> Option<DialogWatchEvent> {
        if self.dock_enabled == dock && self.quick_enabled == quick {
            return None;
        }
        self.dock_enabled = dock;
        self.quick_enabled = quick;
        if !dock && !quick {
            return self.reset();
        }
        self.poll(HWND::default())
    }

    pub fn reset(&mut self) -> Option<DialogWatchEvent> {
        self.tracked = HWND::default();
        self.explorer = HWND::default();
        self.tracker.reset();
        if !self.attached.0.is_null() {
            self.attached = HWND::default();
            self.last_bounds = None;
            return Some(DialogWatchEvent::Undock);
        }
        None
    }

    pub fn poll(&mut self, search_hwnd: HWND) -> Option<DialogWatchEvent> {
        if !self.dock_enabled && !self.quick_enabled {
            return None;
        }
        let fg = get_foreground_window();
        if fg.0.is_null() {
            return None;
        }
        if !search_hwnd.0.is_null() && fg == search_hwnd {
            if !self.attached.0.is_null() {
                if !is_file_dialog(self.attached) {
                    return self.detach();
                }
            }
            return None;
        }
        let cls = get_class_name(fg);
        if is_transition_class(&cls) {
            return None;
        }
        if cls == "CabinetWClass" || cls == "ExploreWClass" {
            if self.quick_enabled && !self.tracked.0.is_null() {
                self.explorer = fg;
                self.explorer_at_ms = self.clock.elapsed().as_millis() as i64;
            }
            return self.detach();
        }
        if cls != "#32770" {
            self.tracked = HWND::default();
            self.explorer = HWND::default();
            self.tracker.reset();
            return self.detach();
        }
        if !is_file_dialog(fg) {
            return self.detach();
        }

        let mut switched_folder: Option<String> = None;
        if self.quick_enabled {
            let now_ms = self.clock.elapsed().as_millis() as i64;
            if !self.explorer.0.is_null() && self.tracked == fg && now_ms - self.explorer_at_ms <= 15_000 {
                let folder = get_explorer_folder_path(self.explorer);
                if let Some(ref f_path) = folder {
                    self.tracker.observe(
                        QuickSwitchWindow::Explorer,
                        self.explorer.0 as isize,
                        f_path,
                        self.explorer_at_ms,
                    );
                }
            }
            self.explorer = HWND::default();
            self.tracked = fg;
            if let Some(req) = self.tracker.observe(QuickSwitchWindow::FileDialog, fg.0 as isize, "", now_ms) {
                if navigate_dialog(HWND(req.dialog as *mut _), &req.path, true, None) {
                    switched_folder = Some(req.path);
                }
            }
        }

        if self.dock_enabled {
            if let Some(bounds) = get_window_rect(fg) {
                if bounds.right > bounds.left && bounds.bottom > bounds.top {
                    if self.attached == fg && self.last_bounds == Some(bounds) && switched_folder.is_none() {
                        return None;
                    }
                    self.attached = fg;
                    self.last_bounds = Some(bounds);
                    return Some(DialogWatchEvent::Dock {
                        hwnd: fg.0 as isize,
                        bounds,
                        switched_folder,
                    });
                }
            }
        }
        None
    }

    fn detach(&mut self) -> Option<DialogWatchEvent> {
        if !self.attached.0.is_null() {
            self.attached = HWND::default();
            self.last_bounds = None;
            return Some(DialogWatchEvent::Undock);
        }
        None
    }
}
