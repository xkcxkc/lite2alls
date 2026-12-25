use std::ffi::c_void;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, COLORREF, GlobalFree, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DwmFlush, DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::{
    CreateRoundRectRgn, CreateSolidBrush, DeleteObject, FillRect, GetMonitorInfoW,
    MonitorFromPoint, MonitorFromWindow, SetWindowRgn, HDC, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::System::Threading::OpenProcessToken;
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST,
    OPENFILENAMEW,
};
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForWindow, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems,
    ShellExecuteW, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::Input::KeyboardAndMouse::SetActiveWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, GetAncestor, GetClassNameW, GetClientRect,
    GetCursorPos, GetDesktopWindow, GetForegroundWindow, GetShellWindow, GetSystemMetrics,
    GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, IsWindow, IsWindowVisible,
    SetForegroundWindow, SetWindowPos, WindowFromPoint, ASFW_ANY, GA_ROOT, GA_ROOTOWNER,
    GWL_EXSTYLE, GWL_STYLE, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_SHOWNORMAL,
};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};

pub const CF_UNICODETEXT: u32 = 13;

pub fn to_wide_null(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

pub fn from_wide_slice(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

pub fn enable_per_monitor_dpi() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

pub fn get_dpi_for_window(hwnd: HWND) -> u32 {
    unsafe {
        if !hwnd.is_invalid() && hwnd.0 != std::ptr::null_mut() {
            let d = GetDpiForWindow(hwnd);
            if d > 0 {
                return d;
            }
        }
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut dx = 96u32;
        let mut dy = 96u32;
        if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_ok() && dx > 0 {
            dx
        } else {
            96
        }
    }
}

pub fn get_dpi_for_point(pt: POINT) -> u32 {
    unsafe {
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut dx = 96u32;
        let mut dy = 96u32;
        if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_ok() && dx > 0 {
            dx
        } else {
            96
        }
    }
}

pub fn get_scale_factor_for_point(pt: POINT) -> f64 {
    get_dpi_for_point(pt) as f64 / 96.0
}

pub fn get_scale_factor(hwnd: HWND) -> f64 {
    get_dpi_for_window(hwnd) as f64 / 96.0
}

pub fn owns_window(owner: HWND, candidate: HWND) -> bool {
    if owner.0.is_null() || candidate.0.is_null() {
        return false;
    }
    unsafe { candidate == owner || GetAncestor(candidate, GA_ROOTOWNER) == owner }
}

pub fn dwm_flush() {
    unsafe {
        let _ = DwmFlush();
    }
}

pub fn neutral_bg_rgb(appearance: &str) -> (u8, u8, u8) {
    if appearance == "dark" {
        (24, 31, 44)
    } else {
        (236, 241, 248)
    }
}

pub fn neutral_search_bg_rgb(appearance: &str) -> (u8, u8, u8) {
    if appearance == "dark" {
        (28, 35, 48)
    } else {
        (237, 242, 249)
    }
}

pub fn paint_solid_background(hwnd: HWND, hdc: HDC, rgb: (u8, u8, u8)) {
    unsafe {
        let mut rc = RECT::default();
        if GetClientRect(hwnd, &mut rc).is_ok() {
            let colorref = COLORREF((rgb.0 as u32) | ((rgb.1 as u32) << 8) | ((rgb.2 as u32) << 16));
            let brush = CreateSolidBrush(colorref);
            if !brush.is_invalid() {
                let _ = FillRect(hdc, &rc, brush);
                let _ = DeleteObject(brush);
            }
        }
    }
}

pub fn bring_to_front(hwnd: HWND, keep_topmost: bool) -> bool {
    if hwnd.0.is_null() {
        return false;
    }
    unsafe {
        allow_set_foreground();
        let fg = GetForegroundWindow();
        let fg_thread = if !fg.0.is_null() {
            let mut fg_pid = 0u32;
            GetWindowThreadProcessId(fg, Some(&mut fg_pid))
        } else {
            0
        };
        let my_thread = GetCurrentThreadId();
        let attached = fg_thread != 0 && fg_thread != my_thread && AttachThreadInput(fg_thread, my_thread, true).as_bool();
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW;
        let _ = SetWindowPos(hwnd, HWND(-1isize as *mut c_void), 0, 0, 0, 0, flags);
        if !keep_topmost {
            let _ = SetWindowPos(hwnd, HWND(-2isize as *mut c_void), 0, 0, 0, 0, flags);
        }
        let _ = BringWindowToTop(hwnd);
        let ok = SetForegroundWindow(hwnd).as_bool();
        let _ = SetActiveWindow(hwnd);
        if attached {
            let _ = AttachThreadInput(fg_thread, my_thread, false);
        }
        ok
    }
}

pub fn virtual_screen_rect() -> RECT {
    unsafe {
        let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        RECT {
            left: x,
            top: y,
            right: x + w.max(1),
            bottom: y + h.max(1),
        }
    }
}

pub fn primary_screen_rect() -> RECT {
    unsafe {
        let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(mon, &mut info).as_bool() {
            info.rcMonitor
        } else {
            RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            }
        }
    }
}

pub fn monitor_work_area_for_point(pt: POINT) -> RECT {
    unsafe {
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(mon, &mut info).as_bool() {
            info.rcWork
        } else {
            primary_screen_rect()
        }
    }
}

pub fn monitor_bounds_for_window(hwnd: HWND) -> Option<RECT> {
    unsafe {
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(mon, &mut info).as_bool() {
            Some(info.rcMonitor)
        } else {
            None
        }
    }
}

pub fn monitor_work_area_for_window(hwnd: HWND) -> RECT {
    unsafe {
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(mon, &mut info).as_bool() {
            info.rcWork
        } else {
            primary_screen_rect()
        }
    }
}

pub fn get_window_bounds(hwnd: HWND) -> Option<RECT> {
    unsafe {
        let mut rc = RECT::default();
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rc as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        )
        .is_ok()
        {
            return Some(rc);
        }
        if GetWindowRect(hwnd, &mut rc).is_ok() {
            Some(rc)
        } else {
            None
        }
    }
}

pub fn get_window_rect(hwnd: HWND) -> Option<RECT> {
    unsafe {
        let mut rc = RECT::default();
        if GetWindowRect(hwnd, &mut rc).is_ok() {
            Some(rc)
        } else {
            None
        }
    }
}

pub fn set_rounded_region(hwnd: HWND, width: i32, height: i32, radius_px: i32) {
    unsafe {
        if width <= 0 || height <= 0 {
            return;
        }
        if radius_px <= 0 {
            let _ = SetWindowRgn(hwnd, None, true);
            return;
        }
        let inset = if radius_px >= 4 { (radius_px / 2).min(3) } else { 0 };
        let r = (radius_px - inset).max(0);
        if r <= 0 {
            let _ = SetWindowRgn(hwnd, None, true);
            return;
        }
        let d = (r * 2).min(width).min(height);
        let rgn = CreateRoundRectRgn(0, 0, width + 1, height + 1, d, d);
        if !rgn.is_invalid() && SetWindowRgn(hwnd, rgn, true) == 0 {
            let _ = DeleteObject(rgn);
        }
    }
}

pub fn get_class_name(hwnd: HWND) -> String {
    unsafe {
        if hwnd.0.is_null() {
            return String::new();
        }
        let mut buf = [0u16; 128];
        let len = GetClassNameW(hwnd, &mut buf);
        if len <= 0 {
            String::new()
        } else {
            String::from_utf16_lossy(&buf[..len as usize])
        }
    }
}

pub fn get_foreground_window() -> HWND {
    unsafe { GetForegroundWindow() }
}

pub fn get_desktop_window() -> HWND {
    unsafe { GetDesktopWindow() }
}

pub fn get_shell_window() -> HWND {
    unsafe { GetShellWindow() }
}

pub fn window_from_point(pt: POINT) -> HWND {
    unsafe { WindowFromPoint(pt) }
}

pub fn root_window(hwnd: HWND) -> HWND {
    unsafe {
        if hwnd.0.is_null() {
            return HWND::default();
        }
        GetAncestor(hwnd, GA_ROOT)
    }
}

pub fn window_style(hwnd: HWND) -> u32 {
    unsafe { GetWindowLongW(hwnd, GWL_STYLE) as u32 }
}

pub fn window_ex_style(hwnd: HWND) -> u32 {
    unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 }
}

pub fn window_pid(hwnd: HWND) -> u32 {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        pid
    }
}

pub fn current_pid() -> u32 {
    unsafe { GetCurrentProcessId() }
}

pub fn is_window(hwnd: HWND) -> bool {
    unsafe { !hwnd.0.is_null() && IsWindow(hwnd).as_bool() }
}

pub fn is_window_visible(hwnd: HWND) -> bool {
    unsafe { !hwnd.0.is_null() && IsWindowVisible(hwnd).as_bool() }
}

pub fn allow_set_foreground() {
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
}

pub fn set_foreground(hwnd: HWND) -> bool {
    unsafe {
        allow_set_foreground();
        SetForegroundWindow(hwnd).as_bool()
    }
}

pub fn set_topmost(hwnd: HWND, topmost: bool) {
    unsafe {
        let insert_after = if topmost {
            HWND(-1isize as *mut c_void)
        } else {
            HWND(-2isize as *mut c_void)
        };
        let _ = SetWindowPos(
            hwnd,
            insert_after,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

pub fn get_cursor_pos() -> POINT {
    unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        pt
    }
}

pub fn get_module_handle() -> windows::Win32::Foundation::HMODULE {
    unsafe { GetModuleHandleW(None).unwrap_or_default() }
}

pub fn is_process_elevated() -> bool {
    unsafe {
        let mut token = windows::Win32::Foundation::HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut ret_len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut c_void),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

pub fn lookup_process_name_by_snapshot(pid: u32) -> String {
    if pid == 0 {
        return String::new();
    }
    unsafe {
        let snap = match CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            Ok(h) => h,
            Err(_) => return String::new(),
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = String::new();
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                if entry.th32ProcessID == pid {
                    found = from_wide_slice(&entry.szExeFile);
                    break;
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        found
    }
}

pub fn resolve_process_name(pid: u32) -> String {
    if pid == 0 {
        return String::new();
    }
    unsafe {
        if let Ok(proc_handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            let mut buf = vec![0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(
                proc_handle,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
            .is_ok();
            let _ = CloseHandle(proc_handle);
            if ok && len > 0 {
                let full = String::from_utf16_lossy(&buf[..len as usize]);
                if let Some(pos) = full.rfind('\\') {
                    return full[pos + 1..].to_string();
                }
                return full;
            }
        }
    }
    lookup_process_name_by_snapshot(pid)
}

#[repr(C)]
struct AccentPolicy {
    state: u32,
    flags: u32,
    color: u32,
    animation_id: u32,
}

#[repr(C)]
struct WindowCompositionAttribData {
    attrib: u32,
    pv_data: *mut c_void,
    cb_data: usize,
}

pub fn apply_win10_acrylic(hwnd: HWND, enable: bool) -> bool {
    type SetWca = unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> i32;
    unsafe {
        let user32 = LoadLibraryW(PCWSTR(to_wide_null("user32.dll").as_ptr()));
        let Ok(module) = user32 else {
            return false;
        };
        let proc = GetProcAddress(module, windows::core::s!("SetWindowCompositionAttribute"));
        let Some(func) = proc else {
            return false;
        };
        let set_wca: SetWca = std::mem::transmute(func);
        let mut accent = AccentPolicy {
            state: if enable { 4 } else { 0 }, // ACCENT_ENABLE_ACRYLICBLURBEHIND = 4
            flags: 0,
            color: 0x99312821,
            animation_id: 0,
        };
        let mut data = WindowCompositionAttribData {
            attrib: 19, // WCA_ACCENT_POLICY
            pv_data: &mut accent as *mut _ as *mut c_void,
            cb_data: size_of::<AccentPolicy>(),
        };
        set_wca(hwnd, &mut data) != 0
    }
}

pub fn set_clipboard_text(text: &str) -> Result<(), String> {
    let wide = to_wide_null(text);
    let byte_len = wide.len() * size_of::<u16>();
    unsafe {
        let mem = GlobalAlloc(GMEM_MOVEABLE, byte_len)
            .map_err(|e| format!("GlobalAlloc 失败: {e}"))?;
        let ptr = GlobalLock(mem) as *mut u16;
        if ptr.is_null() {
            let _ = GlobalFree(mem);
            return Err("GlobalLock 失败".into());
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
        let _ = GlobalUnlock(mem);

        let mut opened = false;
        for _ in 0..5 {
            if OpenClipboard(HWND::default()).is_ok() {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        if !opened {
            let _ = GlobalFree(mem);
            return Err("无法打开剪贴板".into());
        }
        let _ = EmptyClipboard();
        let res = SetClipboardData(CF_UNICODETEXT, windows::Win32::Foundation::HANDLE(mem.0));
        let _ = CloseClipboard();
        if res.is_err() {
            let _ = GlobalFree(mem);
            return Err("写入剪贴板失败".into());
        }
        Ok(())
    }
}

pub fn get_clipboard_text() -> Option<String> {
    unsafe {
        if OpenClipboard(HWND::default()).is_err() {
            return None;
        }
        let out = (|| {
            let h = GetClipboardData(CF_UNICODETEXT).ok()?;
            let mem = windows::Win32::Foundation::HGLOBAL(h.0);
            let ptr = GlobalLock(mem) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut len = 0usize;
            while *ptr.add(len) != 0 && len < 4 * 1024 * 1024 {
                len += 1;
            }
            let text = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len));
            let _ = GlobalUnlock(mem);
            Some(text)
        })();
        let _ = CloseClipboard();
        out
    }
}

pub fn open_with_default(path: &str) -> Result<(), String> {
    let w_path = to_wide_null(path);
    unsafe {
        let r = ShellExecuteW(
            HWND::default(),
            PCWSTR::null(),
            PCWSTR(w_path.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
        if (r.0 as isize) <= 32 {
            Err(format!("无法打开目标: {path} (code {})", r.0 as isize))
        } else {
            Ok(())
        }
    }
}

pub fn reveal_in_explorer(path: &str) -> Result<(), String> {
    let p = Path::new(path);
    if !p.exists() {
        return Err(format!("目标不存在: {path}"));
    }
    let w_path = to_wide_null(path);
    unsafe {
        let pidl = ILCreateFromPathW(PCWSTR(w_path.as_ptr()));
        if !pidl.is_null() {
            let hr = SHOpenFolderAndSelectItems(pidl, None, 0);
            ILFree(Some(pidl));
            if hr.is_ok() {
                return Ok(());
            }
        }
    }
    // fallback: explorer /select,"<path>"
    let args = format!("/select,\"{}\"", path.replace('"', ""));
    let w_exe = to_wide_null("explorer.exe");
    let w_args = to_wide_null(&args);
    unsafe {
        let r = ShellExecuteW(
            HWND::default(),
            PCWSTR::null(),
            PCWSTR(w_exe.as_ptr()),
            PCWSTR(w_args.as_ptr()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
        if (r.0 as isize) <= 32 {
            Err("无法在资源管理器中定位文件".into())
        } else {
            Ok(())
        }
    }
}

pub fn pick_file_dialog(owner: HWND, title: &str, filter_pairs: &[(&str, &str)]) -> Option<PathBuf> {
    let mut filter_utf16: Vec<u16> = Vec::new();
    if filter_pairs.is_empty() {
        filter_utf16.extend(to_wide_null("所有文件 (*.*)"));
        filter_utf16.extend(to_wide_null("*.*"));
    } else {
        for (label, pat) in filter_pairs {
            filter_utf16.extend(to_wide_null(label));
            filter_utf16.extend(to_wide_null(pat));
        }
    }
    filter_utf16.push(0);

    let title_w = to_wide_null(title);
    let mut file_buf = vec![0u16; 32768];
    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter_utf16.as_ptr()),
        lpstrFile: PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrTitle: PCWSTR(title_w.as_ptr()),
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    unsafe {
        if GetOpenFileNameW(&mut ofn).as_bool() {
            let s = from_wide_slice(&file_buf);
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
    }
    None
}

pub fn pick_folder_dialog(owner: HWND, title: &str) -> Option<PathBuf> {
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let should_uninit = init.is_ok();
        let result = (|| -> Option<PathBuf> {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let opts = dialog.GetOptions().ok()?;
            dialog
                .SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)
                .ok()?;
            let title_w = to_wide_null(title);
            let _ = dialog.SetTitle(PCWSTR(title_w.as_ptr()));
            if dialog.Show(owner).is_err() {
                return None;
            }
            let item = dialog.GetResult().ok()?;
            let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let s = name.to_string().ok();
            CoTaskMemFree(Some(name.0 as *const c_void));
            s.filter(|v| !v.is_empty()).map(PathBuf::from)
        })();
        if should_uninit {
            CoUninitialize();
        }
        result
    }
}

pub fn is_valid_existing_path(path: &str) -> bool {
    !path.trim().is_empty() && Path::new(path).exists()
}

pub fn is_remote_or_unc_path(path: &str) -> bool {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with(r"\\?\unc\") {
        return true;
    }
    if trimmed.starts_with(r"\\") && !trimmed.starts_with(r"\\?\") {
        return true;
    }
    false
}

pub fn get_window_lparam_unused(_l: LPARAM) {}
