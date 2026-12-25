use crate::native::win32::{get_cursor_pos, get_module_handle, set_foreground, to_wide_null};
use std::mem::size_of;
use windows::core::PCWSTR;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::LibraryLoader::{FindResourceW, LoadResource, LockResource, SizeofResource};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconFromResourceEx, CreatePopupMenu, DestroyIcon, DestroyMenu, LoadIconW,
    LookupIconIdFromDirectoryEx, TrackPopupMenu, HICON, MF_CHECKED, MF_SEPARATOR, MF_STRING,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON,
};

pub const WM_TRAY_ICON: u32 = 0x8000 + 101;
pub const NIN_BALLOONUSERCLICK: u32 = 0x0405;

pub const CMD_SHOW_LAUNCHER: u32 = 1001;
pub const CMD_QUICK_SEARCH: u32 = 1002;
pub const CMD_RECENT_PEEK: u32 = 1003;
pub const CMD_GESTURES: u32 = 1004;
pub const CMD_TOGGLE_GESTURE_PAUSE: u32 = 1005;
pub const CMD_TOGGLE_PEEK_PAUSE: u32 = 1006;
pub const CMD_TOGGLE_SEARCH_PAUSE: u32 = 1007;
pub const CMD_CHECK_UPDATE: u32 = 1008;
pub const CMD_SETTINGS: u32 = 1009;
pub const CMD_EXIT: u32 = 1010;

fn copy_wide_fixed(dst: &mut [u16], text: &str) {
    dst.fill(0);
    let w: Vec<u16> = text.encode_utf16().collect();
    let n = w.len().min(dst.len().saturating_sub(1));
    dst[..n].copy_from_slice(&w[..n]);
}

pub fn load_embedded_tray_icon() -> HICON {
    unsafe {
        let hmod = get_module_handle();
        // RT_RCDATA = 10, ID = 101 (assets/lite2alls_tray.ico)
        let res = FindResourceW(hmod, PCWSTR(101usize as *const u16), PCWSTR(10usize as *const u16));
        if !res.is_invalid() {
            if let Ok(loaded) = LoadResource(hmod, res) {
                let size = SizeofResource(hmod, res) as usize;
                let ptr = LockResource(loaded) as *const u8;
                if !ptr.is_null() && size > 22 {
                    let data = std::slice::from_raw_parts(ptr, size);
                    let id = LookupIconIdFromDirectoryEx(data.as_ptr(), true, 32, 32, Default::default());
                    if id > 0 && (id as usize) < size {
                        let ico = CreateIconFromResourceEx(
                            &data[id as usize..],
                            true,
                            0x0003_0000,
                            32,
                            32,
                            Default::default(),
                        );
                        if let Ok(h) = ico {
                            if !h.is_invalid() {
                                return h;
                            }
                        }
                    }
                }
            }
        }
        LoadIconW(hmod, PCWSTR(1usize as *const u16)).unwrap_or_default()
    }
}

pub struct TrayIcon {
    hwnd: HWND,
    icon: HICON,
    added: bool,
}

impl TrayIcon {
    pub fn new(hwnd: HWND) -> Self {
        let icon = load_embedded_tray_icon();
        let mut s = Self {
            hwnd,
            icon,
            added: false,
        };
        s.add();
        s
    }

    fn base_data(&self) -> NOTIFYICONDATAW {
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: self.icon,
            ..Default::default()
        };
        copy_wide_fixed(&mut nid.szTip, "Lite2allsRust");
        nid
    }

    fn add(&mut self) {
        let nid = self.base_data();
        unsafe {
            self.added = Shell_NotifyIconW(NIM_ADD, &nid).as_bool();
        }
    }

    pub fn show_balloon(&self, title: &str, body: &str) {
        if !self.added {
            return;
        }
        let mut nid = self.base_data();
        nid.uFlags |= NIF_INFO;
        nid.dwInfoFlags = NIIF_INFO;
        copy_wide_fixed(&mut nid.szInfoTitle, title);
        copy_wide_fixed(&mut nid.szInfo, body);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn show_context_menu(
        &self,
        gesture_paused: bool,
        peek_paused: bool,
        search_paused: bool,
        update_label: &str,
    ) -> u32 {
        unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return 0;
            };
            let add = |id: u32, label: &str, checked: bool| {
                let w = to_wide_null(label);
                let flags = MF_STRING | if checked { MF_CHECKED } else { Default::default() };
                let _ = AppendMenuW(menu, flags, id as usize, PCWSTR(w.as_ptr()));
            };
            add(CMD_SHOW_LAUNCHER, "打开启动台", false);
            add(CMD_QUICK_SEARCH, "快速搜索 (双击 Ctrl)", false);
            add(CMD_RECENT_PEEK, "最近文件快览", false);
            add(CMD_GESTURES, "手势工坊", false);
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            add(CMD_TOGGLE_GESTURE_PAUSE, "暂停鼠标手势", gesture_paused);
            add(CMD_TOGGLE_PEEK_PAUSE, "暂停文件快览", peek_paused);
            add(CMD_TOGGLE_SEARCH_PAUSE, "暂停快速搜索", search_paused);
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            add(CMD_CHECK_UPDATE, update_label, false);
            add(CMD_SETTINGS, "偏好设置", false);
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            add(CMD_EXIT, "退出 Lite2allsRust", false);

            let pt = get_cursor_pos();
            set_foreground(self.hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(menu);
            cmd.0 as u32
        }
    }

    pub fn remove(&mut self) {
        if self.added {
            let nid = self.base_data();
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            self.added = false;
        }
        if !self.icon.is_invalid() {
            unsafe {
                let _ = DestroyIcon(self.icon);
            }
            self.icon = HICON::default();
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        self.remove();
    }
}
