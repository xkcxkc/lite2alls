//! 原生 Direct2D 启动台窗口，支持原生 OLE 拖放。
use crate::core::models::{AppEntry, AppState, CategoryItem};
use crate::core::paths::AppPaths;
use crate::core::pinyin::PinyinSearch;
use crate::host::resources::Lite2allsResources;
use crate::host::settings_host::build_entry_from_path;
use crate::native::backdrop::ScreenRect;
use crate::native::d2d::{
    draw_category_icon, draw_circle, draw_glass_pill, draw_line, draw_rounded_bitmap, draw_text,
    draw_text_wrapped, draw_vec_icon, fill_rect, fill_rounded_rect, name_badge_color, pt_in_rect,
    rect_f, resolve_category_icon, stroke_rounded_rect, Color, ThemePalette, VecIcon, WindowRenderer,
};
use crate::native::launcher::launch;
use crate::native::ui_dialog::{confirm_dialog, edit_app_dialog, prompt_text_dialog};
use crate::native::ui_input::NativeTextInput;
use crate::native::win32::{
    bring_to_front, dwm_flush, get_cursor_pos, get_foreground_window, get_module_handle,
    get_scale_factor, get_scale_factor_for_point, get_window_rect, monitor_bounds_for_window,
    monitor_work_area_for_point, monitor_work_area_for_window, owns_window, reveal_in_explorer,
    set_rounded_region, to_wide_null,
};
use serde_json::Value;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{implement, PCWSTR, Result as WinResult};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, POINTL, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, InvalidateRect, ScreenToClient, UpdateWindow, PAINTSTRUCT,
};
use windows::Win32::System::Com::{IDataObject, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
use windows::Win32::System::Ole::{
    IDropTarget, IDropTarget_Impl, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop, CF_HDROP,
    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_CONTROL,
};
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DestroyMenu, GetClientRect, KillTimer,
    LoadCursorW, LoadIconW, PostMessageW, RegisterClassW, SetCursor, SetTimer, SetWindowPos, ShowWindow, TrackPopupMenuEx,
    CS_DROPSHADOW, HICON, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCLIENT, HTLEFT, HTRIGHT, HTTOP,
    IDC_ARROW, IDC_IBEAM, HTTOPLEFT, HTTOPRIGHT, MF_POPUP, MF_SEPARATOR, MF_STRING, MINMAXINFO, SWP_NOACTIVATE,
    SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOW, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_ACTIVATE,
    WM_CHAR, WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_EXITSIZEMOVE,
    WM_GETMINMAXINFO, WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCHITTEST, WM_PAINT,
    WM_RBUTTONUP, WM_SETCURSOR, WM_SIZE, WM_SYSKEYDOWN, WM_TIMER, WNDCLASSW, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

pub const WM_HOST_RPC_READY: u32 = 0x8000 + 201;
pub const WM_HOST_CHECK_BLUR: u32 = 0x8000 + 202;
pub const WM_LAUNCHER_DROPPED: u32 = 0x8000 + 203;

const TIMER_CARET: usize = 201;
const TIMER_HOVER: usize = 202;
const TIMER_TOAST: usize = 203;

const SIDEBAR_W: f32 = 188.0;
const TOOLBAR_H: f32 = 60.0;
const RESIZE_BORDER_DIP: f32 = 6.0;
const LAUNCHER_CLASS: &str = "Lite2allsRust.Launcher";

pub trait LauncherCallbacks: Send + Sync {
    fn get_state(&self) -> AppState;
    fn commit_state(&self, next: AppState);
    fn search_index_status(&self) -> Value;
    fn update_status(&self) -> Value;
    fn check_update(&self) -> Value;
    fn apply_update(&self) -> Result<(), String>;
    fn open_quick_search(&self);
    fn rebuild_search_index(&self);
    fn open_quick_peek_recent(&self);
    fn open_settings_view(&self, _view: &str, _anchor: Option<&str>) {}
    fn set_hotkey_recording(&self, active: bool);
    fn relaunch_as_admin(&self);
    fn report(&self, msg: &str);
    fn quit(&self);
    fn is_preview_mode(&self) -> bool;
    fn search_window_handle(&self) -> HWND {
        HWND::default()
    }
    fn is_search_foreground_eligible(&self) -> bool {
        false
    }
    fn on_launcher_activated(&self) {}
    fn hide_associated_search(&self) {}
}

pub fn compute_launcher_rect(
    work_area: RECT,
    scale: f64,
    logical_w: i32,
    logical_h: i32,
    saved_pos: Option<(i32, i32)>,
) -> RECT {
    let wa_w = (work_area.right - work_area.left).max(480);
    let wa_h = (work_area.bottom - work_area.top).max(360);
    let raw_max_w = ((wa_w as f64 * 0.94).floor() as i32).min(wa_w).max(1);
    let min_w = ((720.0 * scale).round() as i32).min(raw_max_w);
    let w = ((logical_w as f64 * scale).round() as i32).clamp(min_w, raw_max_w);
    let raw_max_h = ((wa_h as f64 * 0.94).floor() as i32).min(wa_h).max(1);
    let min_h = ((500.0 * scale).round() as i32).min(raw_max_h);
    let h = ((logical_h as f64 * scale).round() as i32).clamp(min_h, raw_max_h);
    let (x, y) = if let Some((sx, sy)) = saved_pos {
        let max_x = (work_area.right - w).max(work_area.left);
        let max_y = (work_area.bottom - h).max(work_area.top);
        (sx.clamp(work_area.left, max_x), sy.clamp(work_area.top, max_y))
    } else {
        (
            work_area.left + ((wa_w - w) / 2).max(0),
            work_area.top + ((wa_h - h) / 2).max(0),
        )
    };
    RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

pub fn compute_maximized_rect(work_area: RECT) -> RECT {
    let w = work_area.right - work_area.left;
    let h = work_area.bottom - work_area.top;
    let pad_x = ((w as f64 * 0.03).round() as i32).max(12);
    let pad_y = ((h as f64 * 0.03).round() as i32).max(12);
    let left = work_area.left + pad_x;
    let top = work_area.top + pad_y;
    RECT {
        left, top,
        right: left + (w - 2 * pad_x).max(720),
        bottom: top + (h - 2 * pad_y).max(500),
    }
}

pub(crate) fn monitor_probe_point(saved_pos: Option<(i32, i32)>, preview_mode: bool) -> POINT {
    if preview_mode {
        POINT { x: 0, y: 0 }
    } else if let Some((sx, sy)) = saved_pos {
        POINT {
            x: sx.saturating_add(120),
            y: sy.saturating_add(80),
        }
    } else {
        get_cursor_pos()
    }
}

#[derive(Default)]
struct DropBridge {
    active: bool,
    target_cat_id: Option<String>,
    pending_files: Vec<String>,
}

fn extract_hdrop_paths(data_obj: &IDataObject) -> Vec<String> {
    let fmt = FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    let mut out = Vec::new();
    let Ok(mut medium) = (unsafe { data_obj.GetData(&fmt) }) else {
        return out;
    };
    if medium.tymed == TYMED_HGLOBAL.0 as u32 {
        let hglobal = unsafe { medium.u.hGlobal };
        let hdrop = HDROP(hglobal.0);
        let count = unsafe { DragQueryFileW(hdrop, u32::MAX, None) };
        for i in 0..count {
            let len = unsafe { DragQueryFileW(hdrop, i, None) };
            if len == 0 {
                continue;
            }
            let mut buf = vec![0u16; len as usize + 1];
            let got = unsafe { DragQueryFileW(hdrop, i, Some(&mut buf)) };
            if got > 0 {
                out.push(String::from_utf16_lossy(&buf[..got as usize]));
            }
        }
    }
    unsafe {
        ReleaseStgMedium(&mut medium);
    }
    out
}

fn has_hdrop_format(data_obj: &IDataObject) -> bool {
    let fmt = FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    unsafe { data_obj.QueryGetData(&fmt).is_ok() }
}

#[implement(IDropTarget)]
struct LauncherDropTarget {
    hwnd: isize,
    bridge: Arc<Mutex<DropBridge>>,
}

impl LauncherDropTarget {
    fn invalidate(&self) {
        let h = HWND(self.hwnd as *mut _);
        if !h.0.is_null() {
            unsafe {
                let _ = InvalidateRect(h, None, false);
            }
        }
    }
}

impl IDropTarget_Impl for LauncherDropTarget_Impl {
    fn DragEnter(
        &self,
        pdataobj: Option<&IDataObject>,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        let ok = pdataobj.is_some_and(has_hdrop_format);
        if let Ok(mut b) = self.bridge.lock() {
            b.active = ok;
            if !ok {
                b.target_cat_id = None;
            }
        }
        unsafe {
            if !pdweffect.is_null() {
                *pdweffect = if ok { DROPEFFECT_COPY } else { DROPEFFECT_NONE };
            }
        }
        self.invalidate();
        Ok(())
    }

    fn DragOver(
        &self,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        let active = self.bridge.lock().is_ok_and(|b| b.active);
        unsafe {
            if !pdweffect.is_null() {
                *pdweffect = if active { DROPEFFECT_COPY } else { DROPEFFECT_NONE };
            }
        }
        Ok(())
    }

    fn DragLeave(&self) -> WinResult<()> {
        if let Ok(mut b) = self.bridge.lock() {
            b.active = false;
            b.target_cat_id = None;
        }
        self.invalidate();
        Ok(())
    }

    fn Drop(
        &self,
        pdataobj: Option<&IDataObject>,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        let files = pdataobj.map(extract_hdrop_paths).unwrap_or_default();
        let has_files = !files.is_empty();
        if let Ok(mut b) = self.bridge.lock() {
            b.active = false;
            if has_files {
                b.pending_files.extend(files);
            }
        }
        unsafe {
            if !pdweffect.is_null() {
                *pdweffect = if has_files {
                    DROPEFFECT_COPY
                } else {
                    DROPEFFECT_NONE
                };
            }
        }
        if has_files {
            let h = HWND(self.hwnd as *mut _);
            if !h.0.is_null() {
                unsafe {
                    let _ = PostMessageW(h, WM_LAUNCHER_DROPPED, WPARAM(0), LPARAM(0));
                }
            }
        }
        self.invalidate();
        Ok(())
    }
}

#[derive(Clone)]
struct DisplayApp {
    cat_id: String,
    cat_name: String,
    entry: AppEntry,
}

#[derive(Clone, Default)]
struct HitRegions {
    cats: Vec<(D2D_RECT_F, String)>,
    new_cat_btn: Option<D2D_RECT_F>,
    tabs: Vec<(D2D_RECT_F, &'static str)>,
    sidebar_clip: Option<D2D_RECT_F>,
    max_cat_scroll: f32,
    input_box: Option<D2D_RECT_F>,
    clear_btn: Option<D2D_RECT_F>,
    sort_btns: Vec<(D2D_RECT_F, &'static str)>,
    add_btn: Option<D2D_RECT_F>,
    import_btn: Option<D2D_RECT_F>,
    update_btn: Option<D2D_RECT_F>,
    max_btn: Option<D2D_RECT_F>,
    close_btn: Option<D2D_RECT_F>,
    apps: Vec<(D2D_RECT_F, DisplayApp)>,
    grid_clip: Option<D2D_RECT_F>,
    max_grid_scroll: f32,
}

#[derive(Clone)]
enum InternalDrag {
    App {
        cat_id: String,
        app_id: String,
        start_x: f32,
        start_y: f32,
        cur_x: f32,
        cur_y: f32,
        moved: bool,
    },
    Category {
        cat_id: String,
        start_x: f32,
        start_y: f32,
        cur_y: f32,
        moved: bool,
    },
    WindowMove {
        start_cx: i32,
        start_cy: i32,
        start_wx: i32,
        start_wy: i32,
    },
}

pub struct LauncherHost {
    pub hwnd: HWND,
    pub paths: AppPaths,
    pub resources: Arc<Lite2allsResources>,
    pub visible: bool,
    pub loaded: bool,
    pub blur_held: bool,
    pub resizing: bool,
    pub maximized: bool,
    pub positioned: bool,
    pub restore_bounds: Option<RECT>,
    pub pending_switch_tab: Option<String>,
    pub last_hidden_at: Option<Instant>,
    pub input: NativeTextInput,
    renderer: Option<WindowRenderer>,
    regions: HitRegions,
    cat_scroll_y: f32,
    grid_scroll_y: f32,
    selected_idx: Option<usize>,
    hover_app_id: Option<String>,
    hover_app_at: Option<Instant>,
    tooltip_app: Option<DisplayApp>,
    hover_cat_id: Option<String>,
    hover_tab: Option<&'static str>,
    hover_btn: Option<&'static str>,
    internal_drag: Option<InternalDrag>,
    drop_bridge: Arc<Mutex<DropBridge>>,
    drop_registered: bool,
    toast: Option<(String, Instant)>,
    callbacks: Arc<dyn LauncherCallbacks>,
}

fn loword_i32(l: LPARAM) -> i32 {
    (l.0 & 0xFFFF) as i16 as i32
}

fn hiword_i32(l: LPARAM) -> i32 {
    ((l.0 >> 16) & 0xFFFF) as i16 as i32
}

const SORT_MODES: [(&str, &str); 3] = [("Manual", "手动"), ("MostUsed", "常用"), ("Name", "名称")];

fn clamp_pos_in_work_area(wa: RECT, w: i32, h: i32, x: i32, y: i32) -> (i32, i32) {
    let max_x = (wa.right - w).max(wa.left);
    let max_y = (wa.bottom - h).max(wa.top);
    (x.clamp(wa.left, max_x), y.clamp(wa.top, max_y))
}

impl LauncherHost {
    pub fn create(
        paths: AppPaths,
        resources: Arc<Lite2allsResources>,
        callbacks: Arc<dyn LauncherCallbacks>,
        wnd_proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
    ) -> Self {
        let cls_w = to_wide_null(LAUNCHER_CLASS);
        let hinst = get_module_handle();
        let icon: HICON =
            unsafe { LoadIconW(hinst, PCWSTR(1usize as *const u16)).unwrap_or_default() };
        unsafe {
            let _ = RegisterClassW(&WNDCLASSW {
                style: CS_DROPSHADOW,
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinst.into(),
                hIcon: icon,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: PCWSTR(cls_w.as_ptr()),
                ..Default::default()
            });
        }

        let state = callbacks.get_state();
        let preview_mode = callbacks.is_preview_mode();
        let saved_pos = if preview_mode {
            None
        } else {
            state.glass.saved_window_position()
        };
        let probe = monitor_probe_point(saved_pos, preview_mode);
        let wa = monitor_work_area_for_point(probe);
        let scale = get_scale_factor_for_point(probe);
        let rect = compute_launcher_rect(
            wa,
            scale,
            state.glass.window_width,
            state.glass.window_height,
            saved_pos,
        );
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        let title = to_wide_null("Lite2alls");
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                PCWSTR(cls_w.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
                rect.left,
                rect.top,
                w,
                h,
                HWND::default(),
                None,
                hinst,
                None,
            )
            .unwrap_or_default()
        };
        let win_scale = get_scale_factor(hwnd);
        set_rounded_region(
            hwnd,
            w,
            h,
            (state.glass.corner_radius as f64 * win_scale).round() as i32,
        );

        let drop_bridge = Arc::new(Mutex::new(DropBridge::default()));
        let drop_target: IDropTarget = LauncherDropTarget {
            hwnd: hwnd.0 as isize,
            bridge: drop_bridge.clone(),
        }
        .into();
        let drop_registered = if !hwnd.0.is_null() {
            unsafe { RegisterDragDrop(hwnd, &drop_target).is_ok() }
        } else {
            false
        };

        Self {
            hwnd,
            paths,
            resources,
            visible: false,
            loaded: true,
            blur_held: false,
            resizing: false,
            maximized: false,
            positioned: saved_pos.is_some(),
            restore_bounds: None,
            pending_switch_tab: None,
            last_hidden_at: None,
            input: NativeTextInput::new(13.0),
            renderer: WindowRenderer::new().ok(),
            regions: HitRegions::default(),
            cat_scroll_y: 0.0,
            grid_scroll_y: 0.0,
            selected_idx: None,
            hover_app_id: None,
            hover_app_at: None,
            tooltip_app: None,
            hover_cat_id: None,
            hover_tab: None,
            hover_btn: None,
            internal_drag: None,
            drop_bridge,
            drop_registered,
            toast: None,
            callbacks,
        }
    }

    pub fn revoke_drop(&mut self) {
        if self.drop_registered && !self.hwnd.0.is_null() {
            self.drop_registered = false;
            unsafe {
                let _ = RevokeDragDrop(self.hwnd);
            }
        }
    }

    pub fn invalidate(&self) {
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = InvalidateRect(self.hwnd, None, false);
            }
        }
    }

    fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now() + Duration::from_millis(2400)));
        unsafe {
            let _ = SetTimer(self.hwnd, TIMER_TOAST, 2500, None);
        }
        self.invalidate();
    }

    fn apply_bounds(&mut self) {
        if self.maximized && self.visible {
            return;
        }
        let state = self.callbacks.get_state();
        let preview_mode = self.callbacks.is_preview_mode();
        let saved_pos = if preview_mode {
            None
        } else {
            state.glass.saved_window_position()
        };
        let probe = monitor_probe_point(saved_pos, preview_mode);
        let wa = monitor_work_area_for_point(probe);
        let scale = get_scale_factor_for_point(probe);
        let target = compute_launcher_rect(
            wa,
            scale,
            state.glass.window_width,
            state.glass.window_height,
            saved_pos,
        );
        let tw = target.right - target.left;
        let th = target.bottom - target.top;
        let need_move = if let Some(rc) = get_window_rect(self.hwnd) {
            !self.positioned
                || rc.left != target.left
                || rc.top != target.top
                || (rc.right - rc.left) != tw
                || (rc.bottom - rc.top) != th
        } else {
            true
        };
        if need_move {
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    HWND::default(),
                    target.left,
                    target.top,
                    tw,
                    th,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
        self.positioned = true;
        self.apply_window_region();
    }

    pub fn apply_window_region(&self) {
        if let Some(rc) = get_window_rect(self.hwnd) {
            let w = rc.right - rc.left;
            let h = rc.bottom - rc.top;
            let state = self.callbacks.get_state();
            let scale = get_scale_factor(self.hwnd);
            let mut r = ((state.glass.corner_radius as f64 * scale).round() as i32).min(w.min(h) / 2);
            if self.maximized {
                r = r.min((12.0 * scale).round() as i32);
            }
            set_rounded_region(self.hwnd, w, h, r.max(0));
        }
    }

    fn capture_monitor_backdrop(&self) {
        let Some(rc) = get_window_rect(self.hwnd) else {
            return;
        };
        if !self.callbacks.is_preview_mode() {
            dwm_flush();
            let mon = monitor_bounds_for_window(self.hwnd)
                .unwrap_or_else(|| monitor_work_area_for_point(get_cursor_pos()));
            let _ = self.resources.capture.capture_screen_snapshot(ScreenRect {
                x: mon.left,
                y: mon.top,
                width: (mon.right - mon.left).max(1),
                height: (mon.bottom - mon.top).max(1),
            });
        }
        let _ = self.resources.capture.slice_region(ScreenRect {
            x: rc.left,
            y: rc.top,
            width: (rc.right - rc.left).max(1),
            height: (rc.bottom - rc.top).max(1),
        });
    }

    pub fn show(&mut self, view: Option<&str>, subtab: Option<&str>) {
        if let Some(v) = view {
            if v == "gestures" || v == "settings" {
                self.callbacks.open_settings_view(v, subtab);
                return;
            }
        }
        self.apply_bounds();
        if !self.visible {
            self.capture_monitor_backdrop();
        }
        self.present();
    }

    fn present(&mut self) {
        self.visible = true;
        self.last_hidden_at = None;
        self.input.focused = true;
        self.input.caret_visible = true;
        self.apply_window_region();
        self.paint();
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = UpdateWindow(self.hwnd);
            let _ = SetTimer(self.hwnd, TIMER_CARET, 530, None);
        }
        if !self.callbacks.is_preview_mode() {
            bring_to_front(self.hwnd, true);
        }
        self.invalidate();
    }

    pub fn show_from_handoff(&mut self, rect: RECT, maximized: bool, restore_bounds: Option<RECT>) {
        self.maximized = maximized;
        self.restore_bounds = restore_bounds;
        self.positioned = true;
        self.pending_switch_tab = None;
        self.blur_held = false;
        unsafe {
            let _ = SetWindowPos(
                self.hwnd, HWND::default(), rect.left, rect.top, rect.right - rect.left,
                rect.bottom - rect.top, SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        if self.resources.capture.latest().is_none() {
            if self.resources.capture.has_screen_snapshot() {
                let _ = self.resources.capture.slice_region(ScreenRect {
                    x: rect.left,
                    y: rect.top,
                    width: rect.right - rect.left,
                    height: rect.bottom - rect.top,
                });
            } else {
                self.capture_monitor_backdrop();
            }
        }
        self.present();
    }

    pub fn hide_for_handoff(&mut self) {
        self.visible = false;
        self.blur_held = false;
        self.resizing = false;
        self.pending_switch_tab = None;
        self.last_hidden_at = Some(Instant::now());
        self.internal_drag = None;
        self.tooltip_app = None;
        self.hover_app_id = None;
        self.hover_app_at = None;
        self.hover_cat_id = None;
        self.hover_tab = None;
        self.hover_btn = None;
        self.toast = None;
        self.callbacks.hide_associated_search();
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_CARET);
            let _ = KillTimer(self.hwnd, TIMER_HOVER);
            let _ = KillTimer(self.hwnd, TIMER_TOAST);
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    pub fn hide(&mut self) {
        self.maximized = false;
        self.restore_bounds = None;
        self.pending_switch_tab = None;
        if !self.visible {
            return;
        }
        self.hide_for_handoff();
        self.resources.capture.clear_screen_snapshot();
        if let Some(ref mut r) = self.renderer {
            r.backdrop.clear();
        }
    }

    fn open_settings_tab(&mut self, view: &str, anchor: Option<&str>) {
        self.blur_held = true;
        self.pending_switch_tab = Some(view.to_string());
        self.invalidate();
        self.callbacks.open_settings_view(view, anchor);
    }

    pub fn toggle(&mut self) {
        if self.visible {
            if let Some(at) = self.last_hidden_at {
                if at.elapsed() < Duration::from_millis(120) {
                    return;
                }
            }
            self.hide();
        } else {
            self.show(Some("launcher"), None);
        }
    }

    pub fn on_state_committed(&mut self, _old: &crate::core::models::GlassSettings, _next: &crate::core::models::GlassSettings) {
        self.apply_window_region();
        if self.visible {
            self.invalidate();
        }
    }

    pub fn check_blur(&mut self) {
        if !self.visible || self.blur_held || self.resizing || self.callbacks.is_preview_mode() {
            return;
        }
        let st = self.callbacks.get_state();
        if !st.launcher.close_on_blur {
            return;
        }
        let fg = get_foreground_window();
        if owns_window(self.hwnd, fg) {
            return;
        }
        let search_hwnd = self.callbacks.search_window_handle();
        if !search_hwnd.0.is_null()
            && self.callbacks.is_search_foreground_eligible()
            && owns_window(search_hwnd, fg)
        {
            return;
        }
        self.hide();
    }

    pub fn toggle_maximize(&mut self) {
        if self.maximized {
            self.maximized = false;
            if let Some(rc) = self.restore_bounds.take() {
                unsafe {
                    let _ = SetWindowPos(
                        self.hwnd,
                        HWND::default(),
                        rc.left,
                        rc.top,
                        rc.right - rc.left,
                        rc.bottom - rc.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
        } else {
            self.restore_bounds = get_window_rect(self.hwnd);
            let wa = compute_maximized_rect(monitor_work_area_for_window(self.hwnd));
            self.maximized = true;
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    HWND::default(),
                    wa.left,
                    wa.top,
                    wa.right - wa.left,
                    wa.bottom - wa.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
        self.apply_window_region();
        self.invalidate();
    }

    fn active_category_id(state: &AppState) -> String {
        if !state.launcher.last_category_id.is_empty()
            && state
                .launcher
                .categories
                .iter()
                .any(|c| c.id == state.launcher.last_category_id)
        {
            return state.launcher.last_category_id.clone();
        }
        state
            .launcher
            .categories
            .first()
            .map(|c| c.id.clone())
            .unwrap_or_default()
    }

    fn active_category_name(state: &AppState) -> String {
        let id = Self::active_category_id(state);
        state
            .launcher
            .categories
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "默认分类".into())
    }

    fn build_display_apps(&self, state: &AppState) -> Vec<DisplayApp> {
        let query = self.input.text.trim();
        let active_id = Self::active_category_id(state);
        if !query.is_empty() {
            let mut scored: Vec<(i32, DisplayApp)> = Vec::new();
            for cat in &state.launcher.categories {
                for item in &cat.items {
                    let s = PinyinSearch::score(query, &item.name, &item.target_path, &cat.name);
                    if s > 0 {
                        scored.push((
                            s,
                            DisplayApp {
                                cat_id: cat.id.clone(),
                                cat_name: cat.name.clone(),
                                entry: item.clone(),
                            },
                        ));
                    }
                }
            }
            scored.sort_by(|a, b| {
                b.0.cmp(&a.0)
                    .then_with(|| b.1.entry.launch_count.cmp(&a.1.entry.launch_count))
                    .then_with(|| a.1.entry.name.to_lowercase().cmp(&b.1.entry.name.to_lowercase()))
            });
            return scored.into_iter().map(|(_, d)| d).collect();
        }

        let Some(cat) = state.launcher.categories.iter().find(|c| c.id == active_id) else {
            return Vec::new();
        };
        let mut items: Vec<DisplayApp> = cat
            .items
            .iter()
            .map(|item| DisplayApp {
                cat_id: cat.id.clone(),
                cat_name: cat.name.clone(),
                entry: item.clone(),
            })
            .collect();
        match state.launcher.sort_mode.as_str() {
            "MostUsed" => items.sort_by(|a, b| {
                b.entry
                    .launch_count
                    .cmp(&a.entry.launch_count)
                    .then_with(|| a.entry.name.to_lowercase().cmp(&b.entry.name.to_lowercase()))
            }),
            "Name" => items.sort_by(|a, b| {
                a.entry
                    .name
                    .to_lowercase()
                    .cmp(&b.entry.name.to_lowercase())
            }),
            _ => {}
        }
        items
    }

    fn launch_app(&mut self, app: &DisplayApp) {
        let mut state = self.callbacks.get_state();
        let hide_after = state.launcher.hide_after_launch;
        let res = launch(&app.entry);
        if !res.ok {
            self.show_toast(
                res.error_message
                    .unwrap_or_else(|| format!("无法启动「{}」", app.entry.name)),
            );
            return;
        }
        if let Some(cat) = state
            .launcher
            .categories
            .iter_mut()
            .find(|c| c.id == app.cat_id)
        {
            if let Some(item) = cat.items.iter_mut().find(|i| i.id == app.entry.id) {
                item.launch_count = item.launch_count.saturating_add(1);
                item.last_launched_utc = Some(chrono::Utc::now());
            }
        }
        self.callbacks.commit_state(state);
        if hide_after {
            self.hide();
        }
    }

    fn add_category_dialog(&mut self) {
        self.blur_held = true;
        let name = prompt_text_dialog(self.hwnd, "新建分类", "请输入分类名称：", "");
        self.blur_held = false;
        let Some(name) = name else { return };
        let mut state = self.callbacks.get_state();
        let cat = CategoryItem {
            id: crate::core::models::new_id(),
            name,
            null_fields: 6,
            ..Default::default()
        };
        let id = cat.id.clone();
        state.launcher.categories.push(cat);
        state.launcher.last_category_id = id;
        state.launcher.null_fields = 0;
        self.grid_scroll_y = 0.0;
        self.callbacks.commit_state(state);
        self.invalidate();
    }

    fn rename_category_dialog(&mut self, cat_id: &str) {
        let state = self.callbacks.get_state();
        let Some(cur) = state.launcher.categories.iter().find(|c| c.id == cat_id) else {
            return;
        };
        let init_name = cur.name.clone();
        self.blur_held = true;
        let next_name = prompt_text_dialog(self.hwnd, "重命名分类", "新的分类名称：", &init_name);
        self.blur_held = false;
        let Some(next_name) = next_name else { return };
        let mut state = self.callbacks.get_state();
        if let Some(cat) = state.launcher.categories.iter_mut().find(|c| c.id == cat_id) {
            cat.name = next_name;
            cat.null_fields &= !1;
        }
        self.callbacks.commit_state(state);
        self.invalidate();
    }

    fn delete_category_dialog(&mut self, cat_id: &str) {
        let state = self.callbacks.get_state();
        let Some(cat) = state.launcher.categories.iter().find(|c| c.id == cat_id) else {
            return;
        };
        if state.launcher.categories.len() <= 1 {
            self.show_toast("至少保留一个分类");
            return;
        }
        let msg = if cat.items.is_empty() {
            format!("确定删除分类「{}」？", cat.name)
        } else {
            format!(
                "分类「{}」下有 {} 个应用，删除后将一并移除。确定删除？",
                cat.name,
                cat.items.len()
            )
        };
        self.blur_held = true;
        let ok = confirm_dialog(self.hwnd, "删除分类", &msg, true);
        self.blur_held = false;
        if !ok {
            return;
        }
        let mut state = self.callbacks.get_state();
        state.launcher.categories.retain(|c| c.id != cat_id);
        if state.launcher.last_category_id == cat_id {
            state.launcher.last_category_id = state
                .launcher
                .categories
                .first()
                .map(|c| c.id.clone())
                .unwrap_or_default();
        }
        self.grid_scroll_y = 0.0;
        self.callbacks.commit_state(state);
        self.invalidate();
    }

    fn add_app_dialog(&mut self) {
        self.blur_held = true;
        let out = edit_app_dialog(self.hwnd, &self.paths, None);
        self.blur_held = false;
        let Some(out) = out else { return };
        let mut entry = build_entry_from_path(&self.paths, &out.target_path).unwrap_or_else(|_| {
            AppEntry {
                id: crate::core::models::new_id(),
                name: Path::new(&out.target_path)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&out.target_path)
                    .to_string(),
                target_path: out.target_path.clone(),
                created_utc: Some(chrono::Utc::now()),
                ..Default::default()
            }
        });
        if !out.name.is_empty() {
            entry.name = out.name;
        }
        entry.arguments = out.arguments;
        entry.working_directory = out.working_directory.unwrap_or_default();
        if !out.icon_hash.is_empty() {
            entry.icon_hash = out.icon_hash;
        }
        entry.run_as_admin = out.run_as_admin;
        entry.null_fields = 0;

        let mut state = self.callbacks.get_state();
        let cat_id = Self::active_category_id(&state);
        if state.launcher.categories.is_empty() {
            state.launcher.categories.push(CategoryItem {
                id: crate::core::models::new_id(),
                name: "常用".into(),
                null_fields: 6,
                ..Default::default()
            });
        }
        let target_id = if cat_id.is_empty() {
            state.launcher.categories[0].id.clone()
        } else {
            cat_id
        };
        if let Some(cat) = state
            .launcher
            .categories
            .iter_mut()
            .find(|c| c.id == target_id)
        {
            cat.items.push(entry);
        }
        self.callbacks.commit_state(state);
        self.invalidate();
    }

    fn edit_existing_app(&mut self, cat_id: &str, app_id: &str) {
        let state = self.callbacks.get_state();
        let Some(cur) = state
            .launcher
            .categories
            .iter()
            .find(|c| c.id == cat_id)
            .and_then(|c| c.items.iter().find(|i| i.id == app_id))
            .cloned()
        else {
            return;
        };
        self.blur_held = true;
        let out = edit_app_dialog(self.hwnd, &self.paths, Some(&cur));
        self.blur_held = false;
        let Some(out) = out else { return };
        let mut state = self.callbacks.get_state();
        if let Some(item) = state
            .launcher
            .categories
            .iter_mut()
            .find(|c| c.id == cat_id)
            .and_then(|c| c.items.iter_mut().find(|i| i.id == app_id))
        {
            if !out.name.is_empty() {
                item.name = out.name;
            }
            item.target_path = out.target_path;
            item.arguments = out.arguments;
            item.working_directory = out.working_directory.unwrap_or_default();
            if !out.icon_hash.is_empty() {
                item.icon_hash = out.icon_hash;
            }
            item.run_as_admin = out.run_as_admin;
            item.null_fields = 0;
        }
        self.callbacks.commit_state(state);
        self.invalidate();
    }

    fn move_app_to_category(&mut self, from_cat: &str, app_id: &str, to_cat: &str) {
        if from_cat == to_cat {
            return;
        }
        let mut state = self.callbacks.get_state();
        let Some(f_idx) = state.launcher.categories.iter().position(|c| c.id == from_cat) else {
            return;
        };
        let Some(t_idx) = state.launcher.categories.iter().position(|c| c.id == to_cat) else {
            return;
        };
        let Some(a_idx) = state.launcher.categories[f_idx]
            .items
            .iter()
            .position(|i| i.id == app_id)
        else {
            return;
        };
        let entry = state.launcher.categories[f_idx].items.remove(a_idx);
        let to_name = state.launcher.categories[t_idx].name.clone();
        state.launcher.categories[t_idx].items.push(entry);
        self.callbacks.commit_state(state);
        self.show_toast(format!("已移动到「{to_name}」"));
    }

    fn reorder_app_in_category(&mut self, cat_id: &str, src_id: &str, dst_id: &str) {
        if src_id == dst_id {
            return;
        }
        let mut state = self.callbacks.get_state();
        if state.launcher.sort_mode != "Manual" {
            self.show_toast("请先切换为「手动」排序再拖动调整顺序");
            return;
        }
        let Some(cat) = state.launcher.categories.iter_mut().find(|c| c.id == cat_id) else {
            return;
        };
        let Some(si) = cat.items.iter().position(|i| i.id == src_id) else {
            return;
        };
        let Some(di) = cat.items.iter().position(|i| i.id == dst_id) else {
            return;
        };
        let entry = cat.items.remove(si);
        cat.items.insert(di, entry);
        self.callbacks.commit_state(state);
        self.invalidate();
    }

    fn reorder_category(&mut self, src_id: &str, dst_id: &str) {
        if src_id == dst_id {
            return;
        }
        let mut state = self.callbacks.get_state();
        let Some(si) = state.launcher.categories.iter().position(|c| c.id == src_id) else {
            return;
        };
        let Some(di) = state.launcher.categories.iter().position(|c| c.id == dst_id) else {
            return;
        };
        let cat = state.launcher.categories.remove(si);
        state.launcher.categories.insert(di, cat);
        self.callbacks.commit_state(state);
        self.invalidate();
    }

    fn show_category_menu(&mut self, cat_id: &str) {
        let pt = get_cursor_pos();
        self.blur_held = true;
        let cmd = unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                self.blur_held = false;
                return;
            };
            let w_ren = to_wide_null("重命名");
            let w_del = to_wide_null("删除分类");
            let _ = AppendMenuW(menu, MF_STRING, 1, PCWSTR(w_ren.as_ptr()));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, 2, PCWSTR(w_del.as_ptr()));
            let c = TrackPopupMenuEx(
                menu,
                (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
                pt.x,
                pt.y,
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(menu);
            c.0
        };
        self.blur_held = false;
        match cmd {
            1 => self.rename_category_dialog(cat_id),
            2 => self.delete_category_dialog(cat_id),
            _ => {}
        }
    }

    fn show_app_menu(&mut self, app: &DisplayApp) {
        let state = self.callbacks.get_state();
        let other_cats: Vec<(String, String)> = state
            .launcher
            .categories
            .iter()
            .filter(|c| c.id != app.cat_id)
            .map(|c| (c.id.clone(), c.name.clone()))
            .collect();
        let pt = get_cursor_pos();
        self.blur_held = true;
        let cmd = unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                self.blur_held = false;
                return;
            };
            let add = |id: usize, txt: &str| {
                let w = to_wide_null(txt);
                let _ = AppendMenuW(menu, MF_STRING, id, PCWSTR(w.as_ptr()));
            };
            add(1, "打开");
            add(2, "以管理员身份运行");
            add(3, "在资源管理器中显示");
            add(4, "编辑");
            if !other_cats.is_empty() {
                if let Ok(sub) = CreatePopupMenu() {
                    for (idx, (_, cname)) in other_cats.iter().enumerate() {
                        let w = to_wide_null(cname);
                        let _ = AppendMenuW(sub, MF_STRING, 100 + idx, PCWSTR(w.as_ptr()));
                    }
                    let w_move = to_wide_null("移动到分类");
                    let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, PCWSTR(w_move.as_ptr()));
                }
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            add(5, "删除");
            let c = TrackPopupMenuEx(
                menu,
                (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
                pt.x,
                pt.y,
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(menu);
            c.0
        };
        self.blur_held = false;
        match cmd {
            1 => self.launch_app(app),
            2 => {
                let msg = format!(
                    "确定以管理员身份运行「{}」吗？确认后将同时保存该应用的提权偏好。",
                    app.entry.name
                );
                self.blur_held = true;
                let ok = confirm_dialog(self.hwnd, "管理员运行", &msg, true);
                self.blur_held = false;
                if ok {
                    let mut st = self.callbacks.get_state();
                    if let Some(item) = st
                        .launcher
                        .categories
                        .iter_mut()
                        .find(|c| c.id == app.cat_id)
                        .and_then(|c| c.items.iter_mut().find(|i| i.id == app.entry.id))
                    {
                        item.run_as_admin = true;
                    }
                    let mut elevated = app.clone();
                    elevated.entry.run_as_admin = true;
                    self.callbacks.commit_state(st);
                    self.launch_app(&elevated);
                }
            }
            3 => {
                let target = if !app.entry.target_path.is_empty() {
                    &app.entry.target_path
                } else {
                    &app.entry.lnk_path
                };
                if !target.is_empty() {
                    let _ = reveal_in_explorer(target);
                }
            }
            4 => self.edit_existing_app(&app.cat_id, &app.entry.id),
            5 => {
                self.blur_held = true;
                let ok = confirm_dialog(
                    self.hwnd,
                    "删除应用",
                    &format!("确定从启动台移除「{}」？", app.entry.name),
                    true,
                );
                self.blur_held = false;
                if ok {
                    let mut st = self.callbacks.get_state();
                    if let Some(cat) = st
                        .launcher
                        .categories
                        .iter_mut()
                        .find(|c| c.id == app.cat_id)
                    {
                        cat.items.retain(|i| i.id != app.entry.id);
                    }
                    self.callbacks.commit_state(st);
                    self.invalidate();
                }
            }
            c if c >= 100 => {
                let idx = (c - 100) as usize;
                if let Some((to_id, _)) = other_cats.get(idx) {
                    self.move_app_to_category(&app.cat_id, &app.entry.id, to_id);
                }
            }
            _ => {}
        }
    }

    fn process_dropped_files(&mut self) {
        let files: Vec<String> = self
            .drop_bridge
            .lock()
            .map(|mut b| std::mem::take(&mut b.pending_files))
            .unwrap_or_default();
        if files.is_empty() {
            return;
        }
        let mut state = self.callbacks.get_state();
        if state.launcher.categories.is_empty() {
            state.launcher.categories.push(CategoryItem {
                id: crate::core::models::new_id(),
                name: "常用".into(),
                null_fields: 6,
                ..Default::default()
            });
        }
        let cat_id = Self::active_category_id(&state);
        let mut added = 0usize;
        let mut cat_name = String::new();
        if let Some(cat) = state
            .launcher
            .categories
            .iter_mut()
            .find(|c| c.id == cat_id)
        {
            cat_name = cat.name.clone();
            for f in files {
                if let Ok(entry) = build_entry_from_path(&self.paths, &f) {
                    cat.items.push(entry);
                    added += 1;
                }
            }
        }
        if added > 0 {
            self.callbacks.commit_state(state);
            self.show_toast(format!("已添加 {added} 项到「{cat_name}」"));
        }
        self.invalidate();
    }

    fn paint(&mut self) {
        let mut crc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut crc);
        }
        let w_px = (crc.right - crc.left).max(1) as u32;
        let h_px = (crc.bottom - crc.top).max(1) as u32;
        let scale = get_scale_factor(self.hwnd);
        let dpi = (scale * 96.0).round() as u32;
        let w_dip = w_px as f32 / scale as f32;
        let h_dip = h_px as f32 / scale as f32;

        let state = self.callbacks.get_state();
        let snap = self.resources.capture.latest();
        let lum = snap.as_ref().map(|s| s.luminance).unwrap_or(0.85);
        let palette = ThemePalette::resolve(&state.glass, lum);
        let upd_available = self
            .callbacks
            .update_status()
            .get("Phase")
            .and_then(|v| v.as_str())
            == Some("available");
        let active_cat_id = Self::active_category_id(&state);
        let active_cat_name = Self::active_category_name(&state);
        let apps = self.build_display_apps(&state);
        let drag_over = self.drop_bridge.lock().is_ok_and(|b| b.active);

        let Some(ref mut renderer) = self.renderer else {
            return;
        };
        let Ok(rt) = renderer.ensure_target(self.hwnd, w_px, h_px, dpi) else {
            return;
        };

        let mut regions = HitRegions::default();

        unsafe {
            rt.BeginDraw();
        }
        let rad = if self.maximized {
            (state.glass.corner_radius as f32).min(12.0)
        } else {
            state.glass.corner_radius as f32
        };
        renderer.draw_glass_background(&rt, w_px, h_px, scale as f32, rad, &state.glass, snap.as_ref(), &palette);

        let slot = if palette.is_dark {
            Color::rgba(214, 228, 255, 0.08)
        } else {
            Color::rgba(24, 45, 78, 0.067)
        };

        fill_rect(&rt, rect_f(0.0, 0.0, SIDEBAR_W, h_dip), palette.sidebar_tint);
        draw_line(&rt, SIDEBAR_W, 0.0, SIDEBAR_W, h_dip, palette.divider, 1.0);

        let brand_icon = rect_f(14.0, 19.0, 22.0, 22.0);
        let brand_path = self.resources.web_root.join("assets").join("app-icon.png");
        if let Some(bitmap) = renderer.icons.get_file(&rt, "brand", &brand_path) {
            draw_rounded_bitmap(&rt, &bitmap, brand_icon, 6.0);
        } else {
            fill_rounded_rect(&rt, brand_icon, 6.0, palette.solid);
        }
        draw_text(&rt, "Lite2alls", rect_f(42.0, 0.0, 60.0, TOOLBAR_H), palette.text_primary, 15.0, true, 0, false);
        draw_text(&rt, "桌面工具箱", rect_f(103.0, 1.0, 75.0, TOOLBAR_H), palette.text_muted, 11.0, false, 0, false);
        draw_text(&rt, "应用分类", rect_f(24.0, 68.0, 140.0, 16.0), palette.text_muted, 11.5, true, 0, false);

        let cat_top = 90.0;
        let row_h = 38.0;
        let row_pitch = row_h + 4.0;
        let total_cat_h = state.launcher.categories.len() as f32 * row_pitch;
        let cat_bottom = (h_dip - 120.0).max(cat_top).min(cat_top + total_cat_h);
        let cat_clip = rect_f(0.0, cat_top, SIDEBAR_W - 1.0, cat_bottom - cat_top);
        regions.sidebar_clip = Some(cat_clip);
        regions.max_cat_scroll = (total_cat_h - (cat_bottom - cat_top)).max(0.0);
        self.cat_scroll_y = self.cat_scroll_y.clamp(0.0, regions.max_cat_scroll);

        unsafe {
            rt.PushAxisAlignedClip(&cat_clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
        for (idx, cat) in state.launcher.categories.iter().enumerate() {
            let cy = cat_top + idx as f32 * row_pitch - self.cat_scroll_y;
            if cy + row_h <= cat_top || cy >= cat_bottom {
                continue;
            }
            let r = rect_f(12.0, cy, SIDEBAR_W - 24.0, row_h);
            let is_active = self.input.text.trim().is_empty() && cat.id == active_cat_id;
            let is_hover = self.hover_cat_id.as_deref() == Some(&cat.id);
            let drop_target_hover = matches!(
                self.internal_drag,
                Some(InternalDrag::App { moved: true, cur_x, cur_y, .. }) if pt_in_rect(r, cur_x, cur_y)
            );
            if drop_target_hover {
                fill_rounded_rect(&rt, r, 14.0, palette.lift);
                stroke_rounded_rect(&rt, r, 14.0, palette.accent, 1.0);
            } else if is_active {
                draw_glass_pill(&rt, r, 14.0, palette.pill, palette.shine, palette.hair);
            } else if is_hover {
                fill_rounded_rect(&rt, r, 14.0, palette.layer);
            }
            let icon_color = if is_active { palette.accent } else { palette.text_secondary };
            draw_category_icon(&rt, resolve_category_icon(&cat.icon_key, &cat.name), 30.0, cy + 19.0, 18.0, icon_color);
            draw_text(
                &rt,
                if cat.name.is_empty() { "未命名" } else { &cat.name },
                rect_f(49.0, cy, SIDEBAR_W - 92.0, row_h),
                icon_color,
                13.5,
                is_active,
                0,
                true,
            );
            let cnt = cat.items.len().to_string();
            draw_text(
                &rt,
                &cnt,
                rect_f(SIDEBAR_W - 51.0, cy, 28.0, row_h),
                if is_active { palette.accent } else { palette.text_muted },
                11.5,
                false,
                2,
                false,
            );
            regions.cats.push((r, cat.id.clone()));
        }
        unsafe {
            rt.PopAxisAlignedClip();
        }

        let new_cat_r = rect_f(14.0, cat_bottom + 6.0, SIDEBAR_W - 28.0, 36.0);
        if self.hover_btn == Some("new_cat") {
            fill_rounded_rect(&rt, new_cat_r, 14.0, palette.lift);
        }
        draw_vec_icon(&rt, VecIcon::Plus, 30.0, new_cat_r.top + 18.0, 13.0, palette.text_muted);
        draw_text(&rt, "新建分类", rect_f(49.0, new_cat_r.top, 114.0, 36.0), palette.text_muted, 12.5, false, 0, false);
        regions.new_cat_btn = Some(new_cat_r);

        let tab_slot = rect_f(12.0, h_dip - 69.0, SIDEBAR_W - 24.0, 56.0);
        fill_rounded_rect(&rt, tab_slot, 18.0, slot);
        stroke_rounded_rect(&rt, tab_slot, 18.0, palette.hair, 1.0);
        let active_tab = self.pending_switch_tab.as_deref().unwrap_or("launcher");
        let tab_width = (tab_slot.right - tab_slot.left - 8.0) / 3.0;
        let tabs = [
            ("launcher", "启动台", VecIcon::Grid),
            ("gestures", "手势", VecIcon::Gesture),
            ("settings", "设置", VecIcon::Gear),
        ];
        for (i, (key, label, icon)) in tabs.into_iter().enumerate() {
            let tr = rect_f(tab_slot.left + 4.0 + i as f32 * tab_width, tab_slot.top + 4.0, tab_width, 48.0);
            let active = key == active_tab;
            if active {
                draw_glass_pill(&rt, tr, 14.0, palette.pill, palette.shine, palette.hair);
            } else if self.hover_tab == Some(key) {
                fill_rounded_rect(&rt, tr, 14.0, palette.layer);
            }
            let color = if active { palette.accent } else { palette.text_secondary };
            draw_vec_icon(&rt, icon, tr.left + tab_width * 0.5, tr.top + 16.0, 16.0, color);
            draw_text(&rt, label, rect_f(tr.left, tr.top + 26.0, tab_width, 16.0), color, 11.5, active, 1, false);
            regions.tabs.push((tr, key));
        }

        let main_x = SIDEBAR_W;
        let main_w = (w_dip - SIDEBAR_W).max(200.0);
        draw_line(&rt, main_x, TOOLBAR_H, w_dip, TOOLBAR_H, palette.divider, 1.0);
        let center_y = TOOLBAR_H * 0.5;
        let mut right = w_dip - 14.0;
        let mut take_button = |width: f32, height: f32, gap: f32| {
            let r = rect_f(right - width, center_y - height * 0.5, width, height);
            right = r.left - gap;
            r
        };
        let close_r = take_button(32.0, 32.0, 5.0);
        let max_r = take_button(32.0, 32.0, 5.0);
        let upd_r = take_button(32.0, 32.0, 5.0);
        let imp_r = take_button(32.0, 32.0, 7.0);
        let add_r = take_button(67.0, 34.0, 8.0);
        let sort_r = take_button(138.0, 32.0, 10.0);

        let search_left = main_x + 17.0;
        let search_w = (right - search_left).max(0.0);
        let search_r = rect_f(search_left, center_y - 18.0, search_w, 36.0);
        draw_glass_pill(&rt, search_r, 18.0, if self.input.focused { palette.lift } else { palette.layer }, palette.shine, palette.hair);
        draw_vec_icon(&rt, VecIcon::Search, search_r.left + 19.0, center_y, 15.0, palette.text_muted);
        let empty = self.input.text.is_empty();
        let aside_width = if empty { 47.0 } else { 32.0 };
        let input_text_r = rect_f(search_r.left + 34.0, search_r.top, (search_w - 34.0 - aside_width).max(0.0), 36.0);
        self.input.draw(&rt, input_text_r, "搜索应用…", &palette);
        regions.input_box = Some(search_r);
        if empty {
            let key = rect_f(search_r.right - 45.0, center_y - 9.0, 36.0, 18.0);
            stroke_rounded_rect(&rt, key, 6.0, palette.hair, 1.0);
            draw_text(&rt, "Ctrl F", key, palette.text_muted, 11.0, false, 1, false);
        } else {
            let clear = rect_f(search_r.right - 28.0, center_y - 9.5, 19.0, 19.0);
            fill_rounded_rect(&rt, clear, 9.5, if self.hover_btn == Some("clear") { palette.lift } else { palette.hair });
            draw_vec_icon(&rt, VecIcon::Close, clear.left + 9.5, center_y, 12.0, palette.text_muted);
            regions.clear_btn = Some(clear);
        }

        fill_rounded_rect(&rt, sort_r, 12.0, slot);
        stroke_rounded_rect(&rt, sort_r, 12.0, palette.hair, 1.0);
        for (i, (mode, label)) in SORT_MODES.into_iter().enumerate() {
            let segment = rect_f(sort_r.left + 3.0 + i as f32 * 44.0, sort_r.top + 3.0, 44.0, 26.0);
            let active = state.launcher.sort_mode == mode;
            if active {
                draw_glass_pill(&rt, segment, 9.0, palette.pill, palette.shine, palette.hair);
            } else if self.hover_btn == Some(mode) {
                fill_rounded_rect(&rt, segment, 9.0, palette.layer);
            }
            draw_text(&rt, label, segment, palette.text_secondary, 12.0, active, 1, false);
            regions.sort_btns.push((segment, mode));
        }

        draw_glass_pill(&rt, add_r, 17.0, if self.hover_btn == Some("add") { palette.pill } else { palette.lift }, palette.shine, palette.hair);
        draw_vec_icon(&rt, VecIcon::Plus, add_r.left + 16.0, center_y, 13.0, palette.accent);
        draw_text(&rt, "添加", rect_f(add_r.left + 26.0, add_r.top, 34.0, 34.0), palette.accent, 12.5, true, 0, false);
        regions.add_btn = Some(add_r);

        for (name, r, icon) in [
            ("import", imp_r, VecIcon::Import),
            ("update", upd_r, VecIcon::Refresh),
            ("max", max_r, VecIcon::Maximize),
            ("close", close_r, VecIcon::Close),
        ] {
            let hover = self.hover_btn == Some(name);
            let danger = hover && name == "close";
            if hover || name == "import" {
                let fill = if danger { palette.danger.with_alpha(0.16) } else if hover { palette.lift } else { palette.layer };
                fill_rounded_rect(&rt, r, 16.0, fill);
            }
            let color = if danger { palette.danger } else { palette.text_secondary };
            draw_vec_icon(&rt, icon, r.left + 16.0, center_y, 16.0, color);
        }
        if upd_available {
            draw_circle(&rt, upd_r.right - 6.0, upd_r.top + 6.0, 3.3, palette.ok, true, 1.0);
        }
        regions.import_btn = Some(imp_r);
        regions.update_btn = Some(upd_r);
        regions.max_btn = Some(max_r);
        regions.close_btn = Some(close_r);

        // ===== Main App Grid =====
        let grid_top = TOOLBAR_H;
        let footer_h = 26.0;
        let grid_bottom = (h_dip - footer_h).max(grid_top + 60.0);
        let grid_clip = rect_f(main_x + 1.0, grid_top + 1.0, main_w - 2.0, grid_bottom - grid_top - 2.0);
        regions.grid_clip = Some(grid_clip);

        let pad_x = 22.0;
        let pad_y = 12.0;
        let gap_x = 10.0;
        let gap = 12.0;
        let cols = state.launcher.columns.clamp(4, 7) as usize;
        let icon_sz = state.launcher.icon_size.clamp(40, 64) as f32;
        let avail_w = (main_w - pad_x * 2.0).max(200.0);
        let cell_w = ((avail_w - gap_x * (cols as f32 - 1.0)) / cols as f32).max(1.0);
        let cell_h = icon_sz + 59.0;

        let rows_count = (apps.len() + cols - 1) / cols;
        let content_h = if rows_count == 0 {
            0.0
        } else {
            pad_y * 2.0 + rows_count as f32 * cell_h + (rows_count as f32 - 1.0) * gap
        };
        regions.max_grid_scroll = (content_h - (grid_bottom - grid_top)).max(0.0);
        self.grid_scroll_y = self.grid_scroll_y.clamp(0.0, regions.max_grid_scroll);

        unsafe {
            rt.PushAxisAlignedClip(&grid_clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
        if apps.is_empty() {
            let empty_msg = if self.input.text.trim().is_empty() {
                "拖入快捷方式 / 应用到此处，或点击右上角「+ 添加」"
            } else {
                "没有找到匹配的应用"
            };
            draw_text(&rt, empty_msg, grid_clip, palette.text_muted, 13.0, false, 1, true);
        } else {
            for (idx, item) in apps.iter().enumerate() {
                let row = idx / cols;
                let col = idx % cols;
                let x = main_x + pad_x + col as f32 * (cell_w + gap_x);
                let y = grid_top + pad_y + row as f32 * (cell_h + gap) - self.grid_scroll_y;
                if y + cell_h < grid_top || y > grid_bottom {
                    continue;
                }
                let cell_r = rect_f(x, y, cell_w, cell_h);
                let is_sel = self.selected_idx == Some(idx);
                let is_hov = self.hover_app_id.as_deref() == Some(&item.entry.id);
                if is_sel || is_hov {
                    draw_glass_pill(&rt, cell_r, 18.0, palette.layer, palette.shine, palette.hair);
                }

                let ix = x + (cell_w - icon_sz) * 0.5;
                let iy = y + 8.0;
                let mut drew_icon = false;
                if !item.entry.icon_hash.is_empty() {
                    let ip = self.paths.icons_dir.join(format!("{}.png", item.entry.icon_hash));
                    let key = format!("app:{}", item.entry.icon_hash);
                    if let Some(bmp) = renderer.icons.get_file(&rt, &key, &ip) {
                        unsafe {
                            rt.DrawBitmap(
                                &bmp,
                                Some(&rect_f(ix, iy, icon_sz, icon_sz)),
                                1.0,
                                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                                None,
                            );
                        }
                        drew_icon = true;
                    }
                }
                if !drew_icon {
                    let badge_c = name_badge_color(&item.entry.name);
                    fill_rounded_rect(&rt, rect_f(ix, iy, icon_sz, icon_sz), icon_sz * 0.24, badge_c);
                    let initial = item
                        .entry
                        .name
                        .chars()
                        .next()
                        .map(|c| c.to_uppercase().to_string())
                        .unwrap_or_else(|| "?".into());
                    draw_text(
                        &rt,
                        &initial,
                        rect_f(ix, iy, icon_sz, icon_sz),
                        Color::rgb(255, 255, 255),
                        icon_sz * 0.42,
                        true,
                        1,
                        false,
                    );
                }

                if item.entry.run_as_admin {
                    let bx = ix + icon_sz - 10.0;
                    let by = iy + icon_sz - 10.0;
                    draw_circle(&rt, bx, by, 7.5, palette.solid, true, 1.0);
                    draw_vec_icon(&rt, VecIcon::Shield, bx, by, 9.0, Color::rgb(255, 255, 255));
                }

                let lbl_r = rect_f(x + 4.0, iy + icon_sz + 5.0, cell_w - 8.0, 32.0);
                draw_text_wrapped(
                    &rt,
                    &item.entry.name,
                    lbl_r,
                    palette.text_primary,
                    12.5,
                    false,
                    1,
                    1,
                );
                regions.apps.push((cell_r, item.clone()));
            }
        }
        unsafe {
            rt.PopAxisAlignedClip();
        }

        if regions.max_grid_scroll > 0.5 {
            let track_h = grid_bottom - grid_top - 16.0;
            let thumb_h = (track_h * (track_h / (track_h + regions.max_grid_scroll))).max(28.0);
            let frac = self.grid_scroll_y / regions.max_grid_scroll;
            let ty = grid_top + 8.0 + (track_h - thumb_h) * frac;
            fill_rounded_rect(&rt, rect_f(w_dip - 6.0, ty, 3.5, thumb_h), 2.0, palette.text_muted.with_alpha(0.32));
        }

        let foot_r = rect_f(main_x + 16.0, h_dip - footer_h, main_w - 32.0, footer_h);
        let footer_text = if let Some(tab) = self.pending_switch_tab.as_deref() {
            if tab == "gestures" { "正在打开手势…" } else { "正在打开设置…" }.to_string()
        } else if let Some((ref msg, until)) = self.toast {
            if Instant::now() < until {
                msg.clone()
            } else {
                String::new()
            }
        } else if let Some(ref tip) = self.tooltip_app {
            if tip.entry.arguments.is_empty() {
                format!("{}  ·  启动 {} 次  ·  {}", tip.cat_name, tip.entry.launch_count, tip.entry.target_path)
            } else {
                format!("{}  ·  {} {}", tip.cat_name, tip.entry.target_path, tip.entry.arguments)
            }
        } else if !self.input.text.trim().is_empty() {
            format!("跨分类搜索 · 找到 {} 个应用", apps.len())
        } else {
            format!("{} · {} 个应用 · 拖入文件可快速添加", active_cat_name, apps.len())
        };
        if !footer_text.is_empty() {
            draw_text(&rt, &footer_text, foot_r, palette.text_muted, 11.0, false, 0, true);
        }

        if drag_over {
            let ov = rect_f(main_x + 8.0, grid_top + 8.0, main_w - 16.0, grid_bottom - grid_top - 16.0);
            fill_rounded_rect(&rt, ov, 14.0, palette.accent_soft.with_alpha(0.28));
            stroke_rounded_rect(&rt, ov, 14.0, palette.accent, 2.0);
            let banner_w = 240.0f32.min(main_w - 40.0);
            let br = rect_f(
                main_x + (main_w - banner_w) * 0.5,
                grid_top + (grid_bottom - grid_top - 42.0) * 0.5,
                banner_w,
                42.0,
            );
            fill_rounded_rect(&rt, br, 12.0, palette.accent);
            draw_text(
                &rt,
                &format!("松开以添加到「{active_cat_name}」"),
                br,
                Color::rgb(255, 255, 255),
                13.0,
                true,
                1,
                true,
            );
        }

        if let Some(InternalDrag::App { moved: true, cur_x, cur_y, .. }) = self.internal_drag {
            draw_circle(&rt, cur_x, cur_y, 8.0, palette.accent.with_alpha(0.55), true, 1.0);
        }

        self.regions = regions;
        renderer.end_draw(&rt);
    }

    fn hit_test_resize(&self, x_dip: f32, y_dip: f32, w_dip: f32, h_dip: f32) -> isize {
        if self.maximized {
            return HTCLIENT as isize;
        }
        let b = RESIZE_BORDER_DIP;
        let l = x_dip < b;
        let r = x_dip >= w_dip - b;
        let t = y_dip < b;
        let bt = y_dip >= h_dip - b;
        match (l, r, t, bt) {
            (true, _, true, _) => HTTOPLEFT as isize,
            (_, true, true, _) => HTTOPRIGHT as isize,
            (true, _, _, true) => HTBOTTOMLEFT as isize,
            (_, true, _, true) => HTBOTTOMRIGHT as isize,
            (true, _, _, _) => HTLEFT as isize,
            (_, true, _, _) => HTRIGHT as isize,
            (_, _, true, _) => HTTOP as isize,
            (_, _, _, true) => HTBOTTOM as isize,
            _ => HTCLIENT as isize,
        }
    }

    fn handle_pointer_down(&mut self, x: f32, y: f32) {
        if let Some(r) = self.regions.close_btn {
            if pt_in_rect(r, x, y) {
                self.hide();
                return;
            }
        }
        if let Some(r) = self.regions.max_btn {
            if pt_in_rect(r, x, y) {
                self.toggle_maximize();
                return;
            }
        }
        if let Some(r) = self.regions.update_btn {
            if pt_in_rect(r, x, y) {
                self.open_settings_tab("settings", Some("system"));
                return;
            }
        }
        if let Some(r) = self.regions.import_btn {
            if pt_in_rect(r, x, y) {
                self.open_settings_tab("settings", Some("migration"));
                return;
            }
        }
        if let Some(r) = self.regions.add_btn {
            if pt_in_rect(r, x, y) {
                self.add_app_dialog();
                return;
            }
        }
        if let Some((_, mode)) = self.regions.sort_btns.iter().find(|(r, _)| pt_in_rect(*r, x, y)) {
            let mut state = self.callbacks.get_state();
            if state.launcher.sort_mode != *mode {
                state.launcher.sort_mode = (*mode).to_string();
                self.callbacks.commit_state(state);
                self.invalidate();
            }
            return;
        }
        if let Some(r) = self.regions.clear_btn {
            if pt_in_rect(r, x, y) {
                self.input.clear();
                self.grid_scroll_y = 0.0;
                self.selected_idx = None;
                self.invalidate();
                return;
            }
        }
        if let Some(r) = self.regions.input_box {
            if pt_in_rect(r, x, y) {
                self.input.on_pointer_down(x);
                unsafe {
                    let _ = SetCapture(self.hwnd);
                }
                self.invalidate();
                return;
            }
        }
        if let Some(r) = self.regions.new_cat_btn {
            if pt_in_rect(r, x, y) {
                self.add_category_dialog();
                return;
            }
        }
        for (r, key) in &self.regions.tabs {
            if pt_in_rect(*r, x, y) {
                if *key != "launcher" {
                    self.open_settings_tab(key, None);
                }
                return;
            }
        }
        if self.regions.sidebar_clip.is_some_and(|c| pt_in_rect(c, x, y)) {
            for (r, cid) in &self.regions.cats {
                if pt_in_rect(*r, x, y) {
                    let cid = cid.clone();
                    self.internal_drag = Some(InternalDrag::Category {
                        cat_id: cid,
                        start_x: x,
                        start_y: y,
                        cur_y: y,
                        moved: false,
                    });
                    unsafe {
                        let _ = SetCapture(self.hwnd);
                    }
                    return;
                }
            }
        }
        if self.regions.grid_clip.is_some_and(|c| pt_in_rect(c, x, y)) {
            for (r, app) in &self.regions.apps {
                if pt_in_rect(*r, x, y) {
                    let app = app.clone();
                    self.internal_drag = Some(InternalDrag::App {
                        cat_id: app.cat_id,
                        app_id: app.entry.id,
                        start_x: x,
                        start_y: y,
                        cur_x: x,
                        cur_y: y,
                        moved: false,
                    });
                    unsafe {
                        let _ = SetCapture(self.hwnd);
                    }
                    return;
                }
            }
        }
        if !self.maximized && (y < TOOLBAR_H || x < SIDEBAR_W) {
            let cur = get_cursor_pos();
            if let Some(wrc) = get_window_rect(self.hwnd) {
                self.internal_drag = Some(InternalDrag::WindowMove {
                    start_cx: cur.x,
                    start_cy: cur.y,
                    start_wx: wrc.left,
                    start_wy: wrc.top,
                });
                unsafe {
                    let _ = SetCapture(self.hwnd);
                }
            }
        }
    }

    fn handle_pointer_move(&mut self, x: f32, y: f32) {
        if let Some(mut drag) = self.internal_drag.take() {
            match drag {
                InternalDrag::WindowMove { start_cx, start_cy, start_wx, start_wy } => {
                    let cur = get_cursor_pos();
                    let nx = start_wx + (cur.x - start_cx);
                    let ny = start_wy + (cur.y - start_cy);
                    unsafe {
                        let _ = SetWindowPos(
                            self.hwnd,
                            HWND::default(),
                            nx,
                            ny,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                    self.internal_drag = Some(drag);
                    return;
                }
                InternalDrag::App { start_x, start_y, ref mut cur_x, ref mut cur_y, ref mut moved, .. } => {
                    *cur_x = x;
                    *cur_y = y;
                    if !*moved && ((x - start_x).hypot(y - start_y) >= 6.0) {
                        *moved = true;
                    }
                    self.internal_drag = Some(drag);
                    self.invalidate();
                    return;
                }
                InternalDrag::Category { start_x, start_y, ref mut cur_y, ref mut moved, .. } => {
                    *cur_y = y;
                    if !*moved && ((x - start_x).hypot(y - start_y) >= 5.0) {
                        *moved = true;
                    }
                    self.internal_drag = Some(drag);
                    self.invalidate();
                    return;
                }
            }
        }

        self.input.on_pointer_move(x);

        let mut new_btn = self.regions.sort_btns.iter()
            .find(|(r, _)| pt_in_rect(*r, x, y))
            .map(|(_, mode)| *mode);
        for (r, name) in [
            (self.regions.clear_btn, "clear"),
            (self.regions.add_btn, "add"),
            (self.regions.import_btn, "import"),
            (self.regions.update_btn, "update"),
            (self.regions.max_btn, "max"),
            (self.regions.close_btn, "close"),
            (self.regions.new_cat_btn, "new_cat"),
        ] {
            if r.is_some_and(|rr| pt_in_rect(rr, x, y)) {
                new_btn = Some(name);
                break;
            }
        }
        let new_tab = self
            .regions
            .tabs
            .iter()
            .find(|(r, _)| pt_in_rect(*r, x, y))
            .map(|(_, k)| *k);
        let new_cat = if self.regions.sidebar_clip.is_some_and(|c| pt_in_rect(c, x, y)) {
            self.regions
                .cats
                .iter()
                .find(|(r, _)| pt_in_rect(*r, x, y))
                .map(|(_, id)| id.clone())
        } else {
            None
        };
        let new_app = if self.regions.grid_clip.is_some_and(|c| pt_in_rect(c, x, y)) {
            self.regions
                .apps
                .iter()
                .find(|(r, _)| pt_in_rect(*r, x, y))
                .map(|(_, a)| a.entry.id.clone())
        } else {
            None
        };

        let changed = new_btn != self.hover_btn
            || new_tab != self.hover_tab
            || new_cat != self.hover_cat_id
            || new_app != self.hover_app_id;
        if new_app != self.hover_app_id {
            self.tooltip_app = None;
            if new_app.is_some() {
                self.hover_app_at = Some(Instant::now());
                unsafe {
                    let _ = SetTimer(self.hwnd, TIMER_HOVER, 420, None);
                }
            } else {
                self.hover_app_at = None;
                unsafe {
                    let _ = KillTimer(self.hwnd, TIMER_HOVER);
                }
            }
        }
        self.hover_btn = new_btn;
        self.hover_tab = new_tab;
        self.hover_cat_id = new_cat;
        self.hover_app_id = new_app;
        if changed {
            self.invalidate();
        }
    }

    fn handle_pointer_up(&mut self, x: f32, y: f32) {
        self.input.on_pointer_up();
        unsafe {
            let _ = ReleaseCapture();
        }
        let Some(drag) = self.internal_drag.take() else {
            return;
        };
        match drag {
            InternalDrag::WindowMove { .. } => {
                if !self.callbacks.is_preview_mode() && !self.maximized {
                    if let Some(rc) = get_window_rect(self.hwnd) {
                        let wa = monitor_work_area_for_window(self.hwnd);
                        let (cx, cy) = clamp_pos_in_work_area(
                            wa,
                            rc.right - rc.left,
                            rc.bottom - rc.top,
                            rc.left,
                            rc.top,
                        );
                        let mut st = self.callbacks.get_state();
                        if st.glass.window_x != Some(cx) || st.glass.window_y != Some(cy) {
                            st.glass.window_x = Some(cx);
                            st.glass.window_y = Some(cy);
                            self.callbacks.commit_state(st);
                        }
                    }
                }
            }
            InternalDrag::Category { cat_id, moved, .. } => {
                if moved {
                    if let Some((_, dst_id)) = self
                        .regions
                        .cats
                        .iter()
                        .find(|(r, _)| pt_in_rect(*r, x, y))
                    {
                        let dst_id = dst_id.clone();
                        self.reorder_category(&cat_id, &dst_id);
                    }
                } else {
                    let mut st = self.callbacks.get_state();
                    st.launcher.last_category_id = cat_id;
                    st.launcher.null_fields = 0;
                    self.input.clear();
                    self.grid_scroll_y = 0.0;
                    self.selected_idx = None;
                    self.callbacks.commit_state(st);
                    self.invalidate();
                }
            }
            InternalDrag::App { cat_id, app_id, moved, .. } => {
                if moved {
                    if let Some((_, dst_cat)) = self
                        .regions
                        .cats
                        .iter()
                        .find(|(r, _)| pt_in_rect(*r, x, y))
                    {
                        let dst_cat = dst_cat.clone();
                        self.move_app_to_category(&cat_id, &app_id, &dst_cat);
                    } else if let Some((_, dst_app)) = self
                        .regions
                        .apps
                        .iter()
                        .find(|(r, _)| pt_in_rect(*r, x, y))
                    {
                        let dst_id = dst_app.entry.id.clone();
                        let dst_cat = dst_app.cat_id.clone();
                        if dst_cat == cat_id {
                            self.reorder_app_in_category(&cat_id, &app_id, &dst_id);
                        }
                    }
                } else if let Some((_, app)) = self
                    .regions
                    .apps
                    .iter()
                    .find(|(_, a)| a.entry.id == app_id && a.cat_id == cat_id)
                {
                    let app = app.clone();
                    self.launch_app(&app);
                }
            }
        }
    }

    fn handle_key_down(&mut self, vk: u32) -> bool {
        let ctrl = unsafe { (GetKeyState(VK_CONTROL.0 as i32) & -32768) != 0 };
        if ctrl && vk == 0x46 {
            self.input.focused = true;
            self.input.select_all();
            self.invalidate();
            return true;
        }
        match vk {
            0x1B => {
                if self.input.is_composing() {
                    return false;
                }
                if !self.input.text.is_empty() {
                    self.input.clear();
                    self.selected_idx = None;
                    self.grid_scroll_y = 0.0;
                    self.invalidate();
                } else {
                    self.hide();
                }
                true
            }
            0x0D => {
                if self.input.is_composing() {
                    return false;
                }
                let st = self.callbacks.get_state();
                let apps = self.build_display_apps(&st);
                let idx = self.selected_idx.unwrap_or(0);
                if let Some(app) = apps.get(idx) {
                    self.launch_app(app);
                }
                true
            }
            0x25 | 0x27 | 0x26 | 0x28 if !self.input.is_composing() => {
                if (vk == 0x25 || vk == 0x27) && !self.input.text.is_empty() && self.selected_idx.is_none() {
                    let (handled, changed) = self.input.handle_key_down(vk);
                    if changed {
                        self.grid_scroll_y = 0.0;
                    }
                    if handled {
                        self.invalidate();
                    }
                    return handled;
                }
                let st = self.callbacks.get_state();
                let apps = self.build_display_apps(&st);
                if apps.is_empty() {
                    return false;
                }
                let cols = st.launcher.columns.clamp(4, 7) as isize;
                let max = apps.len() as isize - 1;
                let cur = self.selected_idx.map(|i| i as isize).unwrap_or(-1);
                let next = match vk {
                    0x25 => (cur - 1).clamp(0, max),
                    0x27 => (cur + 1).clamp(0, max),
                    0x26 => (cur - cols).clamp(0, max),
                    _ => (if cur < 0 { 0 } else { cur + cols }).clamp(0, max),
                };
                self.selected_idx = Some(next as usize);
                self.invalidate();
                true
            }
            _ => {
                let (handled, changed) = self.input.handle_key_down(vk);
                if changed {
                    self.selected_idx = if self.input.text.trim().is_empty() { None } else { Some(0) };
                    self.grid_scroll_y = 0.0;
                }
                if handled || changed {
                    self.invalidate();
                }
                handled
            }
        }
    }

    pub fn handle_window_msg(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        let scale = get_scale_factor(self.hwnd) as f32;
        match msg {
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_SETCURSOR if (lparam.0 & 0xFFFF) as u32 == HTCLIENT => {
                let mut pt = get_cursor_pos();
                unsafe {
                    let _ = ScreenToClient(self.hwnd, &mut pt);
                    let x = pt.x as f32 / scale;
                    let y = pt.y as f32 / scale;
                    let text = self.regions.input_box.is_some_and(|r| pt_in_rect(r, x, y))
                        && !self.regions.clear_btn.is_some_and(|r| pt_in_rect(r, x, y));
                    if let Ok(cursor) = LoadCursorW(None, if text { IDC_IBEAM } else { IDC_ARROW }) {
                        SetCursor(cursor);
                    }
                }
                Some(LRESULT(1))
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                unsafe {
                    let _ = BeginPaint(self.hwnd, &mut ps);
                }
                self.paint();
                unsafe {
                    let _ = EndPaint(self.hwnd, &ps);
                }
                Some(LRESULT(0))
            }
            WM_NCHITTEST => {
                let sx = loword_i32(lparam);
                let sy = hiword_i32(lparam);
                let mut pt = POINT { x: sx, y: sy };
                unsafe {
                    let _ = ScreenToClient(self.hwnd, &mut pt);
                }
                let mut crc = RECT::default();
                unsafe {
                    let _ = GetClientRect(self.hwnd, &mut crc);
                }
                let ht = self.hit_test_resize(
                    pt.x as f32 / scale,
                    pt.y as f32 / scale,
                    (crc.right - crc.left) as f32 / scale,
                    (crc.bottom - crc.top) as f32 / scale,
                );
                Some(LRESULT(ht))
            }
            WM_GETMINMAXINFO => {
                if lparam.0 != 0 {
                    let mmi = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
                    mmi.ptMinTrackSize.x = (720.0 * scale).round() as i32;
                    mmi.ptMinTrackSize.y = (500.0 * scale).round() as i32;
                }
                Some(LRESULT(0))
            }
            WM_SIZE => {
                self.apply_window_region();
                self.invalidate();
                Some(LRESULT(0))
            }
            WM_EXITSIZEMOVE => {
                self.resizing = false;
                if !self.maximized && !self.callbacks.is_preview_mode() {
                    if let Some(rc) = get_window_rect(self.hwnd) {
                        let wa = monitor_work_area_for_window(self.hwnd);
                        let sc = get_scale_factor(self.hwnd);
                        let lw = ((rc.right - rc.left) as f64 / sc).round() as i32;
                        let lh = ((rc.bottom - rc.top) as f64 / sc).round() as i32;
                        let (cx, cy) = clamp_pos_in_work_area(
                            wa,
                            rc.right - rc.left,
                            rc.bottom - rc.top,
                            rc.left,
                            rc.top,
                        );
                        let mut st = self.callbacks.get_state();
                        st.glass.window_width = lw.clamp(720, 1800);
                        st.glass.window_height = lh.clamp(500, 1200);
                        st.glass.window_x = Some(cx);
                        st.glass.window_y = Some(cy);
                        self.callbacks.commit_state(st);
                    }
                }
                self.invalidate();
                Some(LRESULT(0))
            }
            WM_DPICHANGED => {
                if lparam.0 != 0 {
                    let rc = unsafe { &*(lparam.0 as *const RECT) };
                    unsafe {
                        let _ = SetWindowPos(
                            self.hwnd,
                            HWND::default(),
                            rc.left,
                            rc.top,
                            rc.right - rc.left,
                            rc.bottom - rc.top,
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                }
                self.apply_window_region();
                self.invalidate();
                Some(LRESULT(0))
            }
            WM_ACTIVATE => {
                let active = (wparam.0 & 0xFFFF) != 0;
                if active {
                    self.callbacks.on_launcher_activated();
                } else {
                    unsafe {
                        let _ = PostMessageW(self.hwnd, WM_HOST_CHECK_BLUR, WPARAM(0), LPARAM(0));
                    }
                }
                Some(LRESULT(0))
            }
            WM_HOST_CHECK_BLUR => {
                self.check_blur();
                Some(LRESULT(0))
            }
            WM_LAUNCHER_DROPPED => {
                self.process_dropped_files();
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                let x = loword_i32(lparam) as f32 / scale;
                let y = hiword_i32(lparam) as f32 / scale;
                self.handle_pointer_down(x, y);
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE => {
                let x = loword_i32(lparam) as f32 / scale;
                let y = hiword_i32(lparam) as f32 / scale;
                self.handle_pointer_move(x, y);
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                let x = loword_i32(lparam) as f32 / scale;
                let y = hiword_i32(lparam) as f32 / scale;
                self.handle_pointer_up(x, y);
                Some(LRESULT(0))
            }
            WM_RBUTTONUP => {
                let x = loword_i32(lparam) as f32 / scale;
                let y = hiword_i32(lparam) as f32 / scale;
                if self.regions.sidebar_clip.is_some_and(|c| pt_in_rect(c, x, y)) {
                    if let Some((_, cid)) = self
                        .regions
                        .cats
                        .iter()
                        .find(|(r, _)| pt_in_rect(*r, x, y))
                    {
                        let cid = cid.clone();
                        self.show_category_menu(&cid);
                        return Some(LRESULT(0));
                    }
                }
                if self.regions.grid_clip.is_some_and(|c| pt_in_rect(c, x, y)) {
                    if let Some((_, app)) = self
                        .regions
                        .apps
                        .iter()
                        .find(|(r, _)| pt_in_rect(*r, x, y))
                    {
                        let app = app.clone();
                        self.show_app_menu(&app);
                        return Some(LRESULT(0));
                    }
                }
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) as i16) as f32;
                let sx = loword_i32(lparam);
                let sy = hiword_i32(lparam);
                let mut pt = POINT { x: sx, y: sy };
                unsafe {
                    let _ = ScreenToClient(self.hwnd, &mut pt);
                }
                let lx = pt.x as f32 / scale;
                let ly = pt.y as f32 / scale;
                if self.regions.sidebar_clip.is_some_and(|c| pt_in_rect(c, lx, ly)) {
                    self.cat_scroll_y = (self.cat_scroll_y - delta * 0.45).clamp(0.0, self.regions.max_cat_scroll);
                } else {
                    self.grid_scroll_y = (self.grid_scroll_y - delta * 0.65).clamp(0.0, self.regions.max_grid_scroll);
                }
                self.invalidate();
                Some(LRESULT(0))
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                if self.handle_key_down(wparam.0 as u32) {
                    Some(LRESULT(0))
                } else {
                    None
                }
            }
            WM_CHAR => {
                if self.input.handle_char(wparam.0 as u16) {
                    self.selected_idx = if self.input.text.trim().is_empty() { None } else { Some(0) };
                    self.grid_scroll_y = 0.0;
                    self.invalidate();
                }
                Some(LRESULT(0))
            }
            WM_IME_STARTCOMPOSITION => {
                self.input.handle_ime_start(self.hwnd, scale as f64);
                Some(LRESULT(0))
            }
            WM_IME_COMPOSITION => {
                if self.input.handle_ime_composition(self.hwnd, lparam.0, scale as f64) {
                    self.selected_idx = if self.input.text.trim().is_empty() { None } else { Some(0) };
                    self.grid_scroll_y = 0.0;
                }
                self.invalidate();
                Some(LRESULT(0))
            }
            WM_IME_ENDCOMPOSITION => {
                self.input.handle_ime_end();
                self.invalidate();
                Some(LRESULT(0))
            }
            WM_TIMER => {
                match wparam.0 {
                    TIMER_CARET => {
                        if self.visible && self.input.focused {
                            self.input.caret_visible = !self.input.caret_visible;
                            self.invalidate();
                        }
                    }
                    TIMER_HOVER => {
                        unsafe {
                            let _ = KillTimer(self.hwnd, TIMER_HOVER);
                        }
                        if let Some(ref hid) = self.hover_app_id {
                            if let Some((_, app)) = self
                                .regions
                                .apps
                                .iter()
                                .find(|(_, a)| a.entry.id == *hid)
                            {
                                self.tooltip_app = Some(app.clone());
                                self.invalidate();
                            }
                        }
                    }
                    TIMER_TOAST => {
                        unsafe {
                            let _ = KillTimer(self.hwnd, TIMER_TOAST);
                        }
                        self.toast = None;
                        self.invalidate();
                    }
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_CLOSE => {
                self.hide();
                Some(LRESULT(0))
            }
            WM_DESTROY => {
                self.revoke_drop();
                self.renderer = None;
                Some(LRESULT(0))
            }
            _ => None,
        }
    }
}
