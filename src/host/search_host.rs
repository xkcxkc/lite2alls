//! 100% 原生 Direct2D + DirectWrite 磨砂毛玻璃快速搜索框（零 WebView2、零闪烁秒开）。
use crate::core::models::AppState;
use crate::core::paths::AppPaths;
use crate::core::search_engine::{SearchHit, SearchQueryEngine};
use crate::host::resources::Lite2allsResources;
use crate::native::backdrop::ScreenRect;
use crate::native::d2d::{
    draw_circle, draw_highlighted_text, draw_line, draw_text, draw_vec_icon,
    fill_rounded_rect, measure_text_width, pt_in_rect, rect_f, stroke_rounded_rect, Color,
    ThemePalette, VecIcon, WindowRenderer,
};
use crate::native::dragdrop::start_file_drag;
use crate::native::explorer::{
    get_all_open_explorer_folders, get_explorer_folder_path, is_desktop_hwnd,
    is_explorer_or_desktop_foreground, navigate_explorer, same_directory,
    select_path_in_explorer_if_current,
};
use crate::native::file_dialog::{is_dialog_alive, navigate_dialog};
use crate::native::icons::{extract_extension_icon_data_url, has_per_file_icon};
use crate::native::launcher::launch;
use crate::native::scanner::{
    list_direct_entries, LocalDirEntry, SearchIconJob, SearchIconLoader, SharedFileIndex,
};
use crate::native::ui_input::NativeTextInput;
use crate::native::win32::{
    bring_to_front, dwm_flush, get_cursor_pos, get_foreground_window, get_module_handle,
    get_scale_factor, get_scale_factor_for_point, get_window_rect, monitor_bounds_for_window,
    monitor_work_area_for_point, open_with_default, owns_window, reveal_in_explorer,
    set_clipboard_text, set_rounded_region, set_topmost, to_wide_null,
};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, ScreenToClient, UpdateWindow, PAINTSTRUCT};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GetClientRect, KillTimer, LoadCursorW, PostMessageW, RegisterClassW, SetTimer,
    SetCursor, SetWindowPos, ShowWindow, CS_DROPSHADOW, HTCLIENT, IDC_ARROW, IDC_IBEAM, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE,
    SW_SHOW, SW_SHOWNOACTIVATE, WM_ACTIVATE, WM_CHAR, WM_CLOSE, WM_DESTROY, WM_DPICHANGED,
    WM_ERASEBKGND, WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_PAINT, WM_SETCURSOR, WM_SIZE, WM_SYSKEYDOWN, WM_TIMER, WNDCLASSW, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

pub const WM_SEARCH_NAV_DONE: u32 = 0x8000 + 211;
pub const WM_SEARCH_CHECK_BLUR: u32 = 0x8000 + 212;
pub const WM_SEARCH_ICONS: u32 = 0x8000 + 213;

const TIMER_DEBOUNCE: usize = 101;
const TIMER_HIGHLIGHT: usize = 102;
const TIMER_CARET: usize = 103;
const TIMER_TOAST: usize = 104;
const DIALOG_ACTION_FAILED: &str = "无法操作该对话框（可能为管理员权限窗口）";

const MA_NOACTIVATE: isize = 3;
const SEARCH_CLASS: &str = "Lite2allsRust.SearchNative";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchLayoutMode {
    Global,
    Explorer,
    DialogCompact,
    DialogExpanded,
}

pub fn search_corner_radius(configured_radius: i32, is_explorer: bool, is_dialog: bool) -> i32 {
    if is_explorer || is_dialog {
        configured_radius.min(10)
    } else {
        configured_radius.min(14)
    }
}

pub fn compute_search_rect(
    mode: SearchLayoutMode,
    area: RECT,
    target: RECT,
    scale: f64,
    logical_height: i32,
) -> RECT {
    let area_w = (area.right - area.left).max(240);
    let area_h = (area.bottom - area.top).max(120);
    let (w, h, x, y) = match mode {
        SearchLayoutMode::Explorer => {
            let pad_r = (18.0 * scale).round() as i32;
            let pad_b = (34.0 * scale).round() as i32;
            let max_w = (340.0 * scale).round() as i32;
            let min_w = (240.0 * scale).round() as i32;
            let target_w = target.right - target.left;
            let w = (target_w - pad_r * 2)
                .clamp(min_w, max_w)
                .min((area_w - pad_r * 2).max(min_w));
            let h = ((logical_height as f64 * scale).round() as i32)
                .min((area_h - pad_b).max(56));
            (w, h, target.right - w - pad_r, target.bottom - h - pad_b)
        }
        SearchLayoutMode::DialogCompact | SearchLayoutMode::DialogExpanded => {
            let compact_h = (42.0 * scale).round() as i32;
            let gap = (4.0 * scale).round() as i32;
            let pad_b = (8.0 * scale).round() as i32;
            let target_w = (target.right - target.left).max(240);
            let w = ((640.0 * scale).round() as i32).min(area_w).min(target_w);
            let x = target.left + (target_w - w) / 2;
            let anchor_bottom = if target.bottom + gap + compact_h <= area.bottom {
                target.bottom + gap + compact_h
            } else if target.top - gap - compact_h >= area.top {
                target.top - gap
            } else {
                (target.bottom - pad_b).min(area.bottom)
            };
            let desired_h = if mode == SearchLayoutMode::DialogCompact {
                compact_h
            } else {
                ((logical_height as f64 * scale).round() as i32).max(compact_h)
            };
            let avail_h = (anchor_bottom - area.top).max(compact_h).min(area_h);
            let h = desired_h.min(avail_h);
            let y = (anchor_bottom - h).max(area.top);
            (w, h, x, y)
        }
        SearchLayoutMode::Global => {
            let w = ((640.0 * scale).round() as i32).min(area_w);
            let h = ((logical_height as f64 * scale).round() as i32).min(area_h);
            let x = area.left + (area_w - w) / 2;
            let y = area.top + (area_h as f64 * 0.18).round() as i32;
            (w, h, x, y)
        }
    };
    let cx = x.clamp(area.left, (area.right - w).max(area.left));
    let cy = y.clamp(area.top, (area.bottom - h).max(area.top));
    RECT { left: cx, top: cy, right: cx + w, bottom: cy + h }
}

pub trait SearchCallbacks: Send + Sync {
    fn get_state(&self) -> AppState;
    fn search_index_status(&self) -> Value;
    fn search_snapshot(&self) -> SharedFileIndex;
    fn rebuild_search_index(&self);
    fn record_opened(&self, path: &str);
    fn open_preview(&self, path: &str);
    fn open_preview_with_source(&self, path: &str, _explorer_source: Option<(HWND, bool)>) {
        self.open_preview(path);
    }
    fn set_search_active(&self, _active: bool) {}
    fn set_search_composing(&self, _composing: bool) {}
    fn open_settings(&self, section: &str);
    fn report(&self, msg: &str);
    fn is_preview_mode(&self) -> bool;
    fn is_launcher_visible(&self) -> bool { false }
    fn launcher_window_handle(&self) -> HWND { HWND::default() }
    fn check_launcher_blur(&self) {}
}

#[derive(Clone)]
struct HitRegions {
    status_rect: Option<D2D_RECT_F>,
    gear_rect: Option<D2D_RECT_F>,
    compact_expand_rect: Option<D2D_RECT_F>,
    chips: Vec<(D2D_RECT_F, String)>,
    filters: Vec<(D2D_RECT_F, &'static str)>,
    rows: Vec<(D2D_RECT_F, Option<D2D_RECT_F>, usize)>, // (row_rect, eye_rect, hit_idx)
    list_clip: Option<D2D_RECT_F>,
    input_box: Option<D2D_RECT_F>,
    max_scroll: f32,
    max_chip_scroll: f32,
}

impl Default for HitRegions {
    fn default() -> Self {
        Self {
            status_rect: None,
            gear_rect: None,
            compact_expand_rect: None,
            chips: Vec::new(),
            filters: Vec::new(),
            rows: Vec::new(),
            list_clip: None,
            input_box: None,
            max_scroll: 0.0,
            max_chip_scroll: 0.0,
        }
    }
}

pub struct SearchHost {
    pub hwnd: HWND,
    pub paths: AppPaths,
    pub resources: Arc<Lite2allsResources>,
    pub visible: bool,
    pub loaded: bool,
    pub requested: bool,
    pub compact: bool,
    pub is_explorer_mode: bool,
    pub dialog_hwnd: HWND,
    pub explorer_hwnd: HWND,
    prev_fg_explorer: Option<(HWND, bool)>,
    pub context_dir: String,
    pub local_entries: Vec<LocalDirEntry>,
    pub hits: Vec<SearchHit>,
    pub revision: u64,
    pub logical_height: i32,
    pub filter: String,
    pub selected: isize,
    pub scroll_y: f32,
    pub chip_scroll_x: f32,
    pub input: NativeTextInput,
    renderer: Option<WindowRenderer>,
    regions: HitRegions,
    chips: Vec<(String, String)>, // (display_name, full_path)
    switched_toast: Option<(String, Instant)>,
    toast: Option<(String, Instant)>,
    hover_row: Option<usize>,
    hover_eye: Option<usize>,
    hover_chip: Option<usize>,
    drag_active: bool,
    drag_start: (i32, i32, i32, i32),
    file_drag_pending: Option<(usize, f32, f32)>,
    suppress_click_until: Option<Instant>,
    pending_highlight: Option<(u64, usize)>,
    highlight_seq: Arc<AtomicU64>,
    icon_loader: SearchIconLoader,
    row_icon_urls: HashMap<usize, String>,
    ext_icons: Arc<Mutex<HashMap<String, String>>>,
    pending_icons: Arc<Mutex<Vec<(u64, Vec<(usize, String)>)>>>,
    dialog_bounds: RECT,
    user_moved: bool,
    callbacks: Arc<dyn SearchCallbacks>,
}

impl SearchHost {
    pub fn create(
        paths: AppPaths,
        resources: Arc<Lite2allsResources>,
        callbacks: Arc<dyn SearchCallbacks>,
        wnd_proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
    ) -> Self {
        let cls_w = to_wide_null(SEARCH_CLASS);
        let hinst = get_module_handle();
        unsafe {
            let _ = RegisterClassW(&WNDCLASSW {
                style: CS_DROPSHADOW,
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: PCWSTR(cls_w.as_ptr()),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                ..Default::default()
            });
        }
        let cursor = get_cursor_pos();
        let wa = monitor_work_area_for_point(cursor);
        let scale = get_scale_factor_for_point(cursor);
        let rect = compute_search_rect(SearchLayoutMode::Global, wa, wa, scale, 58);
        let title = to_wide_null("Lite2alls 快速搜索");
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                PCWSTR(cls_w.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                HWND::default(),
                None,
                hinst,
                None,
            )
            .unwrap_or_default()
        };
        let host = Self {
            hwnd,
            paths,
            resources,
            visible: false,
            loaded: true,
            requested: false,
            compact: false,
            is_explorer_mode: false,
            dialog_hwnd: HWND::default(),
            explorer_hwnd: HWND::default(),
            prev_fg_explorer: None,
            context_dir: String::new(),
            local_entries: Vec::new(),
            hits: Vec::new(),
            revision: 0,
            logical_height: 58,
            filter: "all".into(),
            selected: -1,
            scroll_y: 0.0,
            chip_scroll_x: 0.0,
            input: NativeTextInput::new(15.5),
            renderer: WindowRenderer::new().ok(),
            regions: HitRegions::default(),
            chips: Vec::new(),
            switched_toast: None,
            toast: None,
            hover_row: None,
            hover_eye: None,
            hover_chip: None,
            drag_active: false,
            drag_start: (0, 0, 0, 0),
            file_drag_pending: None,
            suppress_click_until: None,
            pending_highlight: None,
            highlight_seq: Arc::new(AtomicU64::new(0)),
            icon_loader: SearchIconLoader::new(512),
            row_icon_urls: HashMap::new(),
            ext_icons: Arc::new(Mutex::new(HashMap::new())),
            pending_icons: Arc::new(Mutex::new(Vec::new())),
            dialog_bounds: RECT::default(),
            user_moved: false,
            callbacks,
        };
        host.apply_window_region();
        host
    }

    pub fn invalidate(&self) {
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = InvalidateRect(self.hwnd, None, false);
            }
        }
    }

    fn repaint_now(&mut self) {
        self.invalidate();
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = UpdateWindow(self.hwnd);
            }
        }
    }

    pub fn keep_above_launcher(&self) {
        if !self.visible || self.compact || !self.dialog_hwnd.0.is_null() {
            return;
        }
        set_topmost(self.hwnd, true);
    }

    fn show_toast(&mut self, msg: impl Into<String>) {
        self.switched_toast = None;
        self.toast = Some((msg.into(), Instant::now() + Duration::from_millis(2100)));
        unsafe {
            SetTimer(self.hwnd, TIMER_TOAST, 250, None);
        }
        self.invalidate();
    }

    fn show_switched_toast(&mut self, path: &str) {
        let name = Path::new(path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string());
        self.toast = None;
        self.switched_toast = Some((name, Instant::now() + Duration::from_secs(2)));
        unsafe {
            SetTimer(self.hwnd, TIMER_TOAST, 250, None);
        }
        self.invalidate();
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

    fn slice_backdrop(&self) {
        if !self.visible || !self.resources.capture.has_screen_snapshot() {
            return;
        }
        if let Some(rc) = get_window_rect(self.hwnd) {
            let _ = self.resources.capture.slice_region(ScreenRect {
                x: rc.left,
                y: rc.top,
                width: (rc.right - rc.left).max(1),
                height: (rc.bottom - rc.top).max(1),
            });
            self.invalidate();
        }
    }

    fn apply_window_region(&self) {
        if let Some(rc) = get_window_rect(self.hwnd) {
            let st = self.callbacks.get_state();
            let scale = get_scale_factor(self.hwnd);
            let corner = search_corner_radius(
                st.glass.corner_radius,
                self.is_explorer_mode,
                !self.dialog_hwnd.0.is_null(),
            );
            let w = rc.right - rc.left;
            let h = rc.bottom - rc.top;
            let r = ((corner as f64 * scale).round() as i32).min(w.min(h) / 2);
            set_rounded_region(self.hwnd, w, h, r.max(0));
        }
    }

    fn layout_mode(&self) -> SearchLayoutMode {
        if !self.dialog_hwnd.0.is_null() {
            if self.compact {
                SearchLayoutMode::DialogCompact
            } else {
                SearchLayoutMode::DialogExpanded
            }
        } else if self.is_explorer_mode {
            SearchLayoutMode::Explorer
        } else {
            SearchLayoutMode::Global
        }
    }

    fn allowed_filters(&self) -> Vec<(&'static str, &'static str)> {
        let st = self.callbacks.get_state();
        let mut out = vec![("all", "全部"), ("file", "文件")];
        if st.search.include_folders {
            out.push(("folder", "文件夹"));
        }
        if self.dialog_hwnd.0.is_null() && st.search.include_apps {
            out.push(("app", "应用"));
        }
        out
    }

    fn desired_logical_height(&self) -> i32 {
        if self.compact && !self.dialog_hwnd.0.is_null() {
            return 42;
        }
        let query_non_empty = !self.input.text.trim().is_empty();
        if self.is_explorer_mode {
            let row_area = if self.hits.is_empty() {
                38
            } else {
                let mut h = 0i32;
                let mut saw_other = false;
                for hit in &self.hits {
                    if !hit.in_current_folder && !saw_other {
                        saw_other = true;
                        h += 24;
                    }
                    h += if hit.in_current_folder { 34 } else { 42 };
                }
                h.min(256)
            };
            return (44 + 30 + row_area + 8).clamp(116, 340);
        }
        if !self.dialog_hwnd.0.is_null() {
            let list_h = if self.hits.is_empty() {
                if query_non_empty { 44 } else { 0 }
            } else {
                (self.hits.len() as i32 * 44).min(248)
            };
            return (list_h + 30 + 50 + 8).clamp(88, 340);
        }
        // Global
        if !query_non_empty && self.hits.is_empty() {
            58
        } else {
            let list_h = if self.hits.is_empty() {
                64
            } else {
                (self.hits.len() as i32 * 48).min(346)
            };
            (58 + 34 + list_h + 30 + 4).clamp(156, 480)
        }
    }

    fn position_search(&self) {
        let dock = !self.dialog_hwnd.0.is_null();
        let anchored = self.is_explorer_mode && !dock;
        let target = if dock {
            self.dialog_bounds
        } else if anchored {
            get_window_rect(self.explorer_hwnd).unwrap_or_else(|| monitor_work_area_for_point(get_cursor_pos()))
        } else {
            monitor_work_area_for_point(get_cursor_pos())
        };
        let target_pt = POINT {
            x: target.left + (target.right - target.left) / 2,
            y: target.top + (target.bottom - target.top) / 2,
        };
        let area = monitor_work_area_for_point(target_pt);
        let scale = get_scale_factor_for_point(target_pt);
        let mode = self.layout_mode();
        let rect = compute_search_rect(mode, area, target, scale, self.logical_height);
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                HWND::default(),
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    fn update_height(&mut self) {
        let next = self.desired_logical_height();
        if next == self.logical_height && self.visible {
            return;
        }
        self.logical_height = next;
        if !self.dialog_hwnd.0.is_null() || self.is_explorer_mode || !self.user_moved {
            self.position_search();
        } else if let Some(rc) = get_window_rect(self.hwnd) {
            let area = monitor_work_area_for_point(POINT {
                x: rc.left + (rc.right - rc.left) / 2,
                y: rc.top + (rc.bottom - rc.top) / 2,
            });
            let scale = get_scale_factor(self.hwnd);
            let h = ((self.logical_height as f64 * scale).round() as i32)
                .min((area.bottom - area.top).max(42));
            let top = rc.top.clamp(area.top, (area.bottom - h).max(area.top));
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    HWND::default(),
                    rc.left,
                    top,
                    rc.right - rc.left,
                    h,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
        self.apply_window_region();
        self.slice_backdrop();
    }

    fn set_compact(&mut self, compact: bool) {
        self.compact = compact;
        self.callbacks.set_search_active(self.visible && !self.compact);
    }

    fn clear_input(&mut self) {
        self.input.clear();
        self.callbacks.set_search_composing(false);
    }

    pub fn display(&mut self) {
        self.requested = true;
        self.logical_height = self.desired_logical_height();
        if !self.visible || !self.user_moved || self.compact || !self.dialog_hwnd.0.is_null() || self.is_explorer_mode {
            self.position_search();
        }
        self.apply_window_region();
        if !self.visible {
            self.capture_monitor_backdrop();
            unsafe {
                let _ = ShowWindow(self.hwnd, if self.compact { SW_SHOWNOACTIVATE } else { SW_SHOW });
            }
            self.visible = true;
        } else {
            self.slice_backdrop();
        }
        self.callbacks.set_search_active(self.visible && !self.compact);
        if self.compact {
            set_topmost(self.hwnd, true);
        } else {
            self.input.focused = true;
            self.input.caret_visible = true;
            bring_to_front(self.hwnd, true);
            unsafe {
                SetTimer(self.hwnd, TIMER_CARET, 530, None);
            }
        }
        self.repaint_now();
    }

    pub fn show_global(&mut self) {
        if !self.callbacks.get_state().search.enabled {
            return;
        }
        if self.compact && !self.dialog_hwnd.0.is_null() {
            self.set_compact(false);
            self.clear_input();
            self.scroll_y = 0.0;
            self.hits.clear();
            self.selected = -1;
            self.filter = "all".into();
            self.display();
            self.run_query();
            return;
        }
        let prev_fg_explorer = is_explorer_or_desktop_foreground();
        if self.is_explorer_mode || !self.dialog_hwnd.0.is_null() {
            self.hide();
        }
        self.prev_fg_explorer = prev_fg_explorer;
        self.dialog_hwnd = HWND::default();
        self.is_explorer_mode = false;
        self.set_compact(false);
        self.context_dir.clear();
        self.local_entries.clear();
        self.clear_input();
        self.hits.clear();
        self.selected = -1;
        self.scroll_y = 0.0;
        self.filter = "all".into();
        self.logical_height = 58;
        self.display();
    }

    pub fn show_explorer_type(&mut self, explorer: HWND, initial_char: char) {
        if !self.callbacks.get_state().search.enabled {
            return;
        }
        if self.requested && self.is_explorer_mode && self.explorer_hwnd == explorer {
            let mut buf = [0u8; 4];
            self.input.insert_str(initial_char.encode_utf8(&mut buf));
            self.schedule_query(false);
            self.invalidate();
            return;
        }
        self.hide();
        self.dialog_hwnd = HWND::default();
        self.explorer_hwnd = explorer;
        self.is_explorer_mode = true;
        self.set_compact(false);
        let st = self.callbacks.get_state();
        self.context_dir = get_explorer_folder_path(explorer).unwrap_or_default();
        self.local_entries = if !self.context_dir.is_empty() {
            list_direct_entries(&self.context_dir, st.search.show_hidden)
        } else {
            Vec::new()
        };
        let mut s = String::new();
        s.push(initial_char);
        self.input.set_text(s);
        self.filter = "all".into();
        self.scroll_y = 0.0;
        self.selected = 0;
        self.run_query();
        self.display();
        if self.selected == 0 && self.hits.first().is_some_and(|h| h.in_current_folder) {
            self.schedule_highlight(0);
        }
    }

    pub fn dock_dialog(&mut self, dlg: HWND, bounds: RECT, switched_folder: Option<&str>) {
        self.chips = get_all_open_explorer_folders()
            .into_iter()
            .map(|f| (f.name, f.path))
            .collect();
        if self.dialog_hwnd == dlg {
            let changed = self.dialog_bounds != bounds;
            self.dialog_bounds = bounds;
            if let Some(sw) = switched_folder {
                self.switched_toast = Some((sw.to_string(), Instant::now() + Duration::from_secs(3)));
                unsafe {
                    SetTimer(self.hwnd, TIMER_TOAST, 250, None);
                }
            }
            if changed && self.visible {
                self.position_search();
                self.apply_window_region();
                self.slice_backdrop();
            } else {
                self.invalidate();
            }
            return;
        }
        self.hide();
        self.dialog_hwnd = dlg;
        self.dialog_bounds = bounds;
        self.is_explorer_mode = false;
        self.set_compact(true);
        self.chip_scroll_x = 0.0;
        self.chips = get_all_open_explorer_folders()
            .into_iter()
            .map(|f| (f.name, f.path))
            .collect();
        if let Some(sw) = switched_folder {
            self.switched_toast = Some((sw.to_string(), Instant::now() + Duration::from_secs(3)));
            unsafe {
                SetTimer(self.hwnd, TIMER_TOAST, 250, None);
            }
        }
        self.display();
    }

    pub fn undock_dialog(&mut self) {
        if !self.dialog_hwnd.0.is_null() {
            self.dialog_hwnd = HWND::default();
            self.hide();
        }
    }

    pub fn toggle_global(&mut self) {
        if self.compact && !self.dialog_hwnd.0.is_null() {
            self.set_compact(false);
            self.clear_input();
            self.filter = "all".into();
            self.scroll_y = 0.0;
            self.run_query();
            self.display();
        } else if self.visible && self.dialog_hwnd.0.is_null() && owns_window(self.hwnd, get_foreground_window()) {
            self.hide();
        } else {
            self.show_global();
        }
    }

    pub fn push_index_status(&mut self, _status: Value) {
        if self.visible && !self.compact {
            if !self.input.text.trim().is_empty() && self.hits.is_empty() {
                self.run_query();
            }
            self.invalidate();
        }
    }

    pub fn sync_settings(&mut self) {
        let st = self.callbacks.get_state();
        if !st.search.enabled {
            self.hide();
            return;
        }
        if !st.search.file_dialog_dock {
            self.undock_dialog();
        }
        if !st.search.explorer_type_to_search && self.is_explorer_mode {
            self.hide();
        }
        let allowed = self.allowed_filters();
        if !allowed.iter().any(|(k, _)| *k == self.filter) {
            self.filter = "all".into();
        }
        if self.visible {
            self.apply_window_region();
            self.invalidate();
        }
    }

    pub fn hide(&mut self) {
        let was_visible = std::mem::replace(&mut self.visible, false);
        self.set_compact(false);
        self.input.handle_ime_end();
        self.callbacks.set_search_composing(false);
        self.highlight_seq.fetch_add(1, Ordering::AcqRel);
        self.icon_loader.cancel_pending();
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_DEBOUNCE);
            let _ = KillTimer(self.hwnd, TIMER_HIGHLIGHT);
            let _ = KillTimer(self.hwnd, TIMER_CARET);
        }
        self.requested = false;
        self.is_explorer_mode = false;
        self.dialog_hwnd = HWND::default();
        self.explorer_hwnd = HWND::default();
        self.prev_fg_explorer = None;
        self.context_dir.clear();
        self.local_entries.clear();
        self.hits.clear();
        self.row_icon_urls.clear();
        self.selected = -1;
        self.scroll_y = 0.0;
        self.hover_row = None;
        self.hover_eye = None;
        self.hover_chip = None;
        self.drag_active = false;
        self.file_drag_pending = None;
        self.pending_highlight = None;
        self.user_moved = false;
        self.input.focused = false;
        if was_visible {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.resources.capture.clear_screen_snapshot();
            if let Some(ref mut r) = self.renderer {
                r.backdrop.clear();
            }
        }
    }

    fn schedule_query(&mut self, immediate: bool) {
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_DEBOUNCE);
        }
        if immediate {
            self.run_query();
        } else {
            unsafe {
                SetTimer(self.hwnd, TIMER_DEBOUNCE, 35, None);
            }
        }
    }

    pub fn run_query(&mut self) {
        self.highlight_seq.fetch_add(1, Ordering::AcqRel);
        self.pending_highlight = None;
        self.icon_loader.cancel_pending();
        self.revision = self.revision.wrapping_add(1);
        let ver = self.revision;
        let text = self.input.text.clone();
        let is_global = self.dialog_hwnd.0.is_null() && !self.is_explorer_mode;
        if is_global && text.trim().is_empty() && !self.callbacks.is_preview_mode() {
            self.hits.clear();
            self.row_icon_urls.clear();
            self.selected = -1;
            self.scroll_y = 0.0;
            self.update_height();
            self.invalidate();
            return;
        }
        let st = self.callbacks.get_state();
        let launcher_opt = if self.dialog_hwnd.0.is_null() {
            Some(&st.launcher)
        } else {
            None
        };
        let local_converted: Vec<crate::core::search_index::LocalDirEntry> = if self.is_explorer_mode {
            self.local_entries
                .iter()
                .map(|e| crate::core::search_index::LocalDirEntry {
                    name: e.name.clone(),
                    full_path: e.full_path.clone(),
                    is_directory: e.is_directory,
                    modified_utc: e.modified_utc,
                })
                .collect()
        } else {
            Vec::new()
        };
        let hits = {
            let idx_arc = self.callbacks.search_snapshot();
            let idx = idx_arc.read().unwrap_or_else(|e| e.into_inner());
            SearchQueryEngine::search(
                &idx,
                launcher_opt,
                &st.search,
                &text,
                &self.filter,
                if self.context_dir.is_empty() { None } else { Some(&self.context_dir) },
                &local_converted,
            )
        };
        self.row_icon_urls.clear();
        let mut jobs = Vec::new();
        for (i, h) in hits.iter().enumerate() {
            if h.kind == "file" && has_per_file_icon(&h.extension) {
                if let Some(cached) = self.icon_loader.try_get_cached(&h.full_path) {
                    self.row_icon_urls.insert(i, cached);
                } else {
                    jobs.push(SearchIconJob { row: i, path: h.full_path.clone() });
                }
            } else if h.kind != "app" {
                let cache_key = if h.kind == "folder" { "<folder>" } else { &h.extension };
                let resolved = self
                    .ext_icons
                    .lock()
                    .ok()
                    .and_then(|g| g.get(cache_key).cloned())
                    .unwrap_or_else(|| {
                        let url = extract_extension_icon_data_url(cache_key);
                        if !url.is_empty() {
                            if let Ok(mut g) = self.ext_icons.lock() {
                                if g.len() < 512 {
                                    g.insert(cache_key.to_string(), url.clone());
                                }
                            }
                        }
                        url
                    });
                if !resolved.is_empty() {
                    self.row_icon_urls.insert(i, resolved);
                }
            }
        }
        self.hits = hits;
        self.selected = if self.hits.is_empty() { -1 } else { 0 };
        self.scroll_y = 0.0;
        if !jobs.is_empty() {
            let hwnd_raw = self.hwnd.0 as isize;
            let pending_q = self.pending_icons.clone();
            self.icon_loader.enqueue(ver, jobs, move |v, batch| {
                let items: Vec<(usize, String)> = batch.into_iter().map(|u| (u.row, u.src)).collect();
                if let Ok(mut q) = pending_q.lock() {
                    q.push((v, items));
                }
                unsafe {
                    let _ = PostMessageW(HWND(hwnd_raw as *mut _), WM_SEARCH_ICONS, WPARAM(0), LPARAM(0));
                }
            });
        }
        if self.is_explorer_mode && self.selected == 0 && self.hits.first().is_some_and(|h| h.in_current_folder) {
            self.schedule_highlight(0);
        }
        self.update_height();
        self.invalidate();
    }

    fn schedule_highlight(&mut self, row: usize) {
        if !self.is_explorer_mode || !self.visible || self.compact {
            return;
        }
        self.highlight_seq.fetch_add(1, Ordering::AcqRel);
        self.pending_highlight = None;
        if self.hits.get(row).is_some_and(|h| h.in_current_folder) {
            self.pending_highlight = Some((self.revision, row));
            unsafe {
                SetTimer(self.hwnd, TIMER_HIGHLIGHT, 40, None);
            }
        }
    }

    fn dispatch_highlight(&mut self) {
        let Some((revision, row)) = self.pending_highlight.take() else {
            return;
        };
        if revision != self.revision || self.selected != row as isize
            || !self.is_explorer_mode || !self.visible || self.compact
        {
            return;
        }
        let Some(hit) = self.hits.get(row).filter(|h| h.in_current_folder) else {
            return;
        };

        let raw = self.explorer_hwnd.0 as isize;
        let is_desktop = is_desktop_hwnd(self.explorer_hwnd);
        let path = hit.full_path.clone();
        let highlight_seq = self.highlight_seq.clone();
        let seq = highlight_seq.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        let _ = std::thread::Builder::new()
            .name("Lite2alls.SearchSync".into())
            .spawn(move || {
                select_path_in_explorer_if_current(
                    HWND(raw as *mut _), is_desktop, &path, &highlight_seq, seq,
                );
            });
    }

    fn ensure_row_visible(&mut self, idx: usize) {
        if let Some((_, _, _)) = self.regions.rows.get(idx) {
            if let (Some(clip), Some((rr, _, _))) = (self.regions.list_clip, self.regions.rows.get(idx)) {
                if rr.top < clip.top {
                    self.scroll_y = (self.scroll_y - (clip.top - rr.top)).max(0.0);
                } else if rr.bottom > clip.bottom {
                    self.scroll_y = (self.scroll_y + (rr.bottom - clip.bottom)).clamp(0.0, self.regions.max_scroll);
                }
            }
        }
    }

    pub fn trigger_preview_selected(&mut self) {
        if self.visible && !self.compact && !self.input.is_composing() && self.selected >= 0
            && owns_window(self.hwnd, get_foreground_window())
        {
            self.execute_action("preview", self.selected as usize);
        }
    }

    fn execute_action(&mut self, action: &str, row: usize) {
        let Some(hit) = self.hits.get(row).cloned() else {
            return;
        };
        let mut path = hit.full_path.clone();
        if hit.kind == "app" {
            let st = self.callbacks.get_state();
            let Some(app) = st
                .launcher
                .categories
                .iter()
                .flat_map(|c| c.items.iter())
                .find(|a| a.id == hit.app_id)
                .cloned()
            else {
                self.show_toast("应用已被移除");
                return;
            };
            if action == "open" {
                let r = launch(&app);
                if !r.ok {
                    self.show_toast(r.error_message.unwrap_or_else(|| "启动失败".into()));
                    return;
                }
                self.callbacks.record_opened(&hit.full_path);
                self.hide();
                return;
            }
            if !Path::new(&path).exists() && !app.lnk_path.is_empty() {
                path = app.lnk_path;
            }
        }
        match action {
            "copyPath" => {
                if set_clipboard_text(&path).is_ok() {
                    self.show_toast("已复制路径");
                }
            }
            "reveal" => {
                let _ = reveal_in_explorer(&path);
                self.hide();
            }
            "preview" => {
                if !Path::new(&path).exists() {
                    self.show_toast("无法预览该项目");
                    return;
                }
                let explorer_source = if self.is_explorer_mode {
                    (hit.in_current_folder && !self.explorer_hwnd.0.is_null())
                        .then(|| (self.explorer_hwnd, is_desktop_hwnd(self.explorer_hwnd)))
                } else if self.dialog_hwnd.0.is_null() {
                    self.prev_fg_explorer.filter(|(exp, _)| {
                        let parent = Path::new(&path).parent().and_then(Path::to_str);
                        get_explorer_folder_path(*exp)
                            .as_deref()
                            .zip(parent)
                            .is_some_and(|(dir, parent)| same_directory(dir, parent))
                    })
                } else {
                    None
                };
                self.hide();
                self.callbacks.open_preview_with_source(&path, explorer_source);
            }
            "open" => {
                if !self.dialog_hwnd.0.is_null() {
                    let dlg = self.dialog_hwnd;
                    let is_folder = hit.kind == "folder";
                    self.set_compact(true);
                    self.clear_input();
                    self.hits.clear();
                    self.selected = -1;
                    self.scroll_y = 0.0;
                    self.display();

                    bring_to_front(dlg, false);
                    let ok = navigate_dialog(dlg, &path, is_folder, None);
                    if !is_dialog_alive(dlg) {
                        self.callbacks.record_opened(&path);
                        self.undock_dialog();
                        return;
                    }
                    if ok {
                        self.callbacks.record_opened(&path);
                        if is_folder {
                            self.show_switched_toast(&path);
                        }
                    } else {
                        self.show_toast(DIALOG_ACTION_FAILED);
                    }
                    return;
                }
                if hit.kind == "folder" && !self.explorer_hwnd.0.is_null() && navigate_explorer(self.explorer_hwnd, &path) {
                    self.callbacks.record_opened(&path);
                    self.hide();
                    return;
                }
                if let Err(e) = open_with_default(&path) {
                    self.show_toast(e);
                    return;
                }
                self.callbacks.record_opened(&path);
                self.hide();
            }
            _ => {}
        }
    }

    fn cycle_filter(&mut self, forward: bool) {
        let allowed = self.allowed_filters();
        if allowed.is_empty() {
            return;
        }
        let pos = allowed.iter().position(|(k, _)| *k == self.filter).unwrap_or(0);
        let next = if forward {
            (pos + 1) % allowed.len()
        } else {
            (pos + allowed.len() - 1) % allowed.len()
        };
        self.filter = allowed[next].0.to_string();
        self.run_query();
    }

    pub fn check_blur(&mut self) {
        if !self.visible || self.compact || self.drag_active || self.callbacks.is_preview_mode() {
            return;
        }
        let fg = get_foreground_window();
        if owns_window(self.hwnd, fg) {
            return;
        }
        if !self.dialog_hwnd.0.is_null() {
            if fg == self.dialog_hwnd {
                self.set_compact(true);
                self.display();
            } else if self.callbacks.get_state().search.close_on_blur {
                self.hide();
            }
            return;
        }
        if self.callbacks.is_launcher_visible() && owns_window(self.callbacks.launcher_window_handle(), fg) {
            return;
        }
        if self.callbacks.get_state().search.close_on_blur {
            self.hide();
            if self.callbacks.is_launcher_visible() {
                self.callbacks.check_launcher_blur();
            }
        }
    }

    fn render(&mut self) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let w_px = (rc.right - rc.left).max(1) as u32;
        let h_px = (rc.bottom - rc.top).max(1) as u32;
        let scale = get_scale_factor(self.hwnd).max(1.0);
        let dpi = (scale * 96.0).round() as u32;
        let w_dip = w_px as f32 / scale as f32;
        let h_dip = h_px as f32 / scale as f32;
        let mode = self.layout_mode();
        let allowed = self.allowed_filters();

        if self.renderer.is_none() {
            self.renderer = WindowRenderer::new().ok();
        }
        let Some(ref mut renderer) = self.renderer else {
            return;
        };
        let Ok(rt) = renderer.ensure_target(self.hwnd, w_px, h_px, dpi) else {
            return;
        };
        let st = self.callbacks.get_state();
        let snap = self.resources.capture.latest();
        let lum = snap.as_ref().map(|s| s.luminance).unwrap_or(0.85);
        let palette = ThemePalette::resolve(&st.glass, lum);
        let corner = search_corner_radius(
            st.glass.corner_radius,
            self.is_explorer_mode,
            !self.dialog_hwnd.0.is_null(),
        ) as f32;

        let mut regions = HitRegions::default();
        let idx_status = self.callbacks.search_index_status();

        unsafe {
            rt.BeginDraw();
        }
        renderer.draw_glass_background(&rt, w_px, h_px, scale as f32, corner, &st.glass, snap.as_ref(), &palette);

        match mode {
            SearchLayoutMode::DialogCompact => {
                let left_btn = rect_f(8.0, 6.0, 108.0, h_dip - 12.0);
                regions.compact_expand_rect = Some(left_btn);
                fill_rounded_rect(&rt, left_btn, 7.0, palette.input_bg);
                draw_vec_icon(&rt, VecIcon::Search, 24.0, h_dip * 0.5, 14.0, palette.accent);
                draw_text(&rt, "搜索文件…", rect_f(36.0, 6.0, 76.0, h_dip - 12.0), palette.text_secondary, 12.5, false, 0, true);
                draw_line(&rt, 124.0, 10.0, 124.0, h_dip - 10.0, palette.divider, 1.0);

                // Folder chips (bound directly to paths)
                let chip_area = rect_f(132.0, 0.0, (w_dip - 140.0).max(20.0), h_dip);
                unsafe {
                    rt.PushAxisAlignedClip(&chip_area, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                }
                let mut cx = chip_area.left - self.chip_scroll_x;
                let mut total_w = 0.0f32;
                for (i, (name, path)) in self.chips.iter().enumerate() {
                    let tw = measure_text_width(name, 12.0, false).clamp(32.0, 130.0);
                    let cw = tw + 26.0;
                    let cr = rect_f(cx, 8.0, cw, h_dip - 16.0);
                    let bg = if self.hover_chip == Some(i) {
                        palette.accent_soft
                    } else {
                        palette.pill_bg
                    };
                    fill_rounded_rect(&rt, cr, 6.0, bg);
                    draw_vec_icon(&rt, VecIcon::Folder, cx + 12.0, h_dip * 0.5, 12.0, palette.accent);
                    draw_text(&rt, name, rect_f(cx + 22.0, 8.0, tw + 2.0, h_dip - 16.0), palette.text_primary, 12.0, false, 0, true);
                    regions.chips.push((cr, path.clone()));
                    cx += cw + 6.0;
                    total_w += cw + 6.0;
                }
                regions.max_chip_scroll = (total_w - (chip_area.right - chip_area.left)).max(0.0);
                unsafe {
                    rt.PopAxisAlignedClip();
                }
                if let Some((ref sw, exp)) = self.switched_toast {
                    if Instant::now() < exp {
                        let msg = format!("已切换至：{sw}");
                        let mw = (measure_text_width(&msg, 12.0, false) + 28.0).min(w_dip - 16.0);
                        let tr = rect_f((w_dip - mw) * 0.5, 7.0, mw, h_dip - 14.0);
                        fill_rounded_rect(&rt, tr, 7.0, palette.accent);
                        draw_text(&rt, &msg, tr, Color::rgb(255, 255, 255), 12.0, true, 1, true);
                    }
                }
            }
            SearchLayoutMode::Global => {
                // Top search bar (58 DIP)
                draw_vec_icon(&rt, VecIcon::Search, 28.0, 29.0, 18.0, palette.accent);
                let gear_r = rect_f(w_dip - 42.0, 14.0, 30.0, 30.0);
                regions.gear_rect = Some(gear_r);
                draw_vec_icon(&rt, VecIcon::Gear, gear_r.left + 15.0, 29.0, 15.0, palette.text_secondary);

                let scanning = idx_status.get("Scanning").and_then(Value::as_bool).unwrap_or(false);
                let has_err = idx_status.get("Error").is_some_and(|v| !v.is_null());
                let trunc = idx_status.get("Truncated").and_then(Value::as_bool).unwrap_or(false);
                let total = idx_status.get("FileCount").and_then(Value::as_u64).unwrap_or(0)
                    + idx_status.get("FolderCount").and_then(Value::as_u64).unwrap_or(0);
                let status_lbl = if has_err {
                    "索引异常".to_string()
                } else if trunc {
                    format!("已达上限 · {total}")
                } else if scanning {
                    format!("索引中 · {total}")
                } else {
                    format!("已索引 · {total}")
                };
                let sw = (measure_text_width(&status_lbl, 11.5, false) + 28.0).clamp(88.0, 156.0);
                let sr = rect_f(gear_r.left - sw - 8.0, 16.0, sw, 26.0);
                regions.status_rect = Some(sr);
                fill_rounded_rect(&rt, sr, 13.0, palette.pill_bg);
                let dot_c = if has_err { palette.danger } else if trunc || scanning { palette.warn } else { palette.ok };
                draw_circle(&rt, sr.left + 11.0, 29.0, 3.5, dot_c, true, 1.0);
                draw_text(&rt, &status_lbl, rect_f(sr.left + 20.0, sr.top, sw - 26.0, 26.0), palette.text_secondary, 11.5, false, 0, true);

                let input_r = rect_f(48.0, 12.0, (sr.left - 58.0).max(60.0), 34.0);
                regions.input_box = Some(input_r);
                self.input.draw(&rt, input_r, "搜索文件、文件夹或应用（支持拼音首字母）", &palette);

                if h_dip > 70.0 {
                    draw_line(&rt, 12.0, 58.0, w_dip - 12.0, 58.0, palette.divider, 1.0);
                    // Filter strip
                    let mut fx = 14.0;
                    for (key, lbl) in allowed {
                        let fw = measure_text_width(lbl, 12.0, self.filter == key) + 20.0;
                        let fr = rect_f(fx, 63.0, fw, 24.0);
                        if self.filter == key {
                            fill_rounded_rect(&rt, fr, 12.0, palette.pill_active_bg);
                            draw_text(&rt, lbl, fr, palette.accent, 12.0, true, 1, false);
                        } else {
                            draw_text(&rt, lbl, fr, palette.text_secondary, 12.0, false, 1, false);
                        }
                        regions.filters.push((fr, key));
                        fx += fw + 4.0;
                    }
                    let count_txt = format!("显示 {} 项", self.hits.len());
                    draw_text(&rt, &count_txt, rect_f(w_dip - 110.0, 63.0, 96.0, 24.0), palette.text_muted, 11.5, false, 2, false);

                    // Scrollable results
                    let list_top = 92.0;
                    let list_bottom = (h_dip - 30.0).max(list_top + 10.0);
                    let list_clip = rect_f(8.0, list_top, w_dip - 16.0, list_bottom - list_top);
                    regions.list_clip = Some(list_clip);
                    Self::render_hits_list(
                        &rt,
                        renderer,
                        &self.paths,
                        &self.hits,
                        &self.row_icon_urls,
                        list_clip,
                        48.0,
                        self.scroll_y,
                        self.selected,
                        self.hover_row,
                        self.hover_eye,
                        false,
                        &palette,
                        &mut regions,
                    );

                    // Bottom hints bar
                    draw_line(&rt, 12.0, list_bottom, w_dip - 12.0, list_bottom, palette.divider, 1.0);
                    draw_text(
                        &rt,
                        "↑↓ 选择    Enter 打开    Ctrl+Space 快览    Ctrl+Enter 定位    Tab 筛选    Esc 关闭",
                        rect_f(14.0, list_bottom, w_dip - 28.0, 30.0),
                        palette.text_muted,
                        11.0,
                        false,
                        0,
                        true,
                    );
                }
            }
            SearchLayoutMode::Explorer => {
                // Top compact input (44 DIP)
                draw_vec_icon(&rt, VecIcon::Search, 20.0, 22.0, 15.0, palette.accent);
                let input_r = rect_f(34.0, 8.0, (w_dip - 46.0).max(40.0), 28.0);
                regions.input_box = Some(input_r);
                self.input.font_size = 13.5;
                self.input.draw(&rt, input_r, "筛选当前目录或全局搜索", &palette);
                draw_line(&rt, 10.0, 44.0, w_dip - 10.0, 44.0, palette.divider, 1.0);

                // Compact filter strip (30 DIP)
                let mut fx = 10.0;
                for (key, lbl) in allowed {
                    let fw = measure_text_width(lbl, 11.5, self.filter == key) + 14.0;
                    let fr = rect_f(fx, 48.0, fw, 22.0);
                    if self.filter == key {
                        fill_rounded_rect(&rt, fr, 10.0, palette.pill_active_bg);
                        draw_text(&rt, lbl, fr, palette.accent, 11.5, true, 1, false);
                    } else {
                        draw_text(&rt, lbl, fr, palette.text_secondary, 11.5, false, 1, false);
                    }
                    regions.filters.push((fr, key));
                    fx += fw + 3.0;
                }
                let list_clip = rect_f(6.0, 74.0, w_dip - 12.0, (h_dip - 80.0).max(10.0));
                regions.list_clip = Some(list_clip);
                Self::render_hits_list(
                    &rt,
                    renderer,
                    &self.paths,
                    &self.hits,
                    &self.row_icon_urls,
                    list_clip,
                    40.0,
                    self.scroll_y,
                    self.selected,
                    self.hover_row,
                    self.hover_eye,
                    true,
                    &palette,
                    &mut regions,
                );
            }
            SearchLayoutMode::DialogExpanded => {
                // Results top, filter middle, input bottom
                let input_bar_top = (h_dip - 50.0).max(40.0);
                let filter_top = (input_bar_top - 30.0).max(10.0);
                let list_clip = rect_f(8.0, 6.0, w_dip - 16.0, (filter_top - 8.0).max(0.0));
                if list_clip.bottom > list_clip.top + 8.0 {
                    regions.list_clip = Some(list_clip);
                    Self::render_hits_list(
                        &rt,
                        renderer,
                        &self.paths,
                        &self.hits,
                        &self.row_icon_urls,
                        list_clip,
                        44.0,
                        self.scroll_y,
                        self.selected,
                        self.hover_row,
                        self.hover_eye,
                        false,
                        &palette,
                        &mut regions,
                    );
                }
                draw_line(&rt, 12.0, filter_top, w_dip - 12.0, filter_top, palette.divider, 1.0);
                let mut total_fw = 0.0f32;
                let widths: Vec<f32> = allowed
                    .iter()
                    .map(|(k, l)| measure_text_width(l, 12.0, self.filter == *k) + 20.0)
                    .collect();
                for w in &widths {
                    total_fw += w + 4.0;
                }
                let mut fx = (w_dip - total_fw) * 0.5;
                for ((key, lbl), fw) in allowed.into_iter().zip(widths) {
                    let fr = rect_f(fx, filter_top + 4.0, fw, 22.0);
                    if self.filter == key {
                        fill_rounded_rect(&rt, fr, 11.0, palette.pill_active_bg);
                        draw_text(&rt, lbl, fr, palette.accent, 12.0, true, 1, false);
                    } else {
                        draw_text(&rt, lbl, fr, palette.text_secondary, 12.0, false, 1, false);
                    }
                    regions.filters.push((fr, key));
                    fx += fw + 4.0;
                }
                draw_line(&rt, 12.0, input_bar_top, w_dip - 12.0, input_bar_top, palette.divider, 1.0);
                draw_vec_icon(&rt, VecIcon::Search, 26.0, input_bar_top + 25.0, 17.0, palette.accent);
                let input_r = rect_f(46.0, input_bar_top + 9.0, (w_dip - 62.0).max(40.0), 32.0);
                regions.input_box = Some(input_r);
                self.input.font_size = 15.0;
                self.input.draw(&rt, input_r, "搜索文件（回车直接打开）或文件夹（跳转目录）", &palette);
            }
        }

        // Toast notification
        if let Some((ref msg, exp)) = self.toast {
            if Instant::now() < exp {
                let tw = (measure_text_width(msg, 12.0, false) + 26.0).min(w_dip - 24.0);
                let tr = rect_f((w_dip - tw) * 0.5, (h_dip - 38.0).max(6.0), tw, 26.0);
                fill_rounded_rect(&rt, tr, 13.0, Color::rgba(15, 23, 42, 0.88));
                draw_text(&rt, msg, tr, Color::rgb(255, 255, 255), 12.0, false, 1, true);
            }
        }

        self.regions = regions;
        renderer.end_draw(&rt);
    }

    #[allow(clippy::too_many_arguments)]
    fn render_hits_list(
        rt: &windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget,
        renderer: &mut WindowRenderer,
        paths: &AppPaths,
        hits: &[SearchHit],
        row_icon_urls: &HashMap<usize, String>,
        clip: D2D_RECT_F,
        default_row_h: f32,
        scroll_y: f32,
        selected: isize,
        hover_row: Option<usize>,
        hover_eye: Option<usize>,
        explorer_mode: bool,
        palette: &ThemePalette,
        regions: &mut HitRegions,
    ) {
        unsafe {
            rt.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
        if hits.is_empty() {
            draw_text(rt, "未找到匹配项", clip, palette.text_muted, 13.0, false, 1, true);
            unsafe {
                rt.PopAxisAlignedClip();
            }
            return;
        }
        let mut y = clip.top - scroll_y;
        let mut total_h = 0.0f32;
        let mut saw_other = false;
        let other_count = hits.iter().filter(|h| !h.in_current_folder).count();
        for (i, h) in hits.iter().enumerate() {
            if explorer_mode && !h.in_current_folder && !saw_other {
                saw_other = true;
                let hdr = format!("其他位置 · {other_count}");
                if y + 24.0 >= clip.top && y <= clip.bottom {
                    draw_line(rt, clip.left + 8.0, y + 3.0, clip.right - 8.0, y + 3.0, palette.divider, 1.0);
                    draw_text(rt, &hdr, rect_f(clip.left + 10.0, y + 4.0, clip.right - clip.left - 20.0, 20.0), palette.text_muted, 11.0, true, 0, true);
                }
                y += 24.0;
                total_h += 24.0;
            }
            let row_h = if explorer_mode && h.in_current_folder {
                34.0
            } else if explorer_mode {
                42.0
            } else {
                default_row_h
            };
            let rr = rect_f(clip.left, y, clip.right - clip.left, row_h - 2.0);
            let eye_r = if !explorer_mode {
                Some(rect_f(rr.right - 34.0, rr.top + (rr.bottom - rr.top - 26.0) * 0.5, 26.0, 26.0))
            } else {
                None
            };
            if y + row_h >= clip.top && y <= clip.bottom {
                let is_sel = selected == i as isize;
                let is_hov = hover_row == Some(i);
                if is_sel {
                    fill_rounded_rect(rt, rr, 8.0, palette.accent_soft);
                    stroke_rounded_rect(rt, rr, 8.0, palette.accent.with_alpha(0.32), 1.0);
                } else if is_hov {
                    fill_rounded_rect(rt, rr, 8.0, palette.surface_hover);
                }
                // Icon
                let icon_sz = if explorer_mode && h.in_current_folder { 20.0 } else { 26.0 };
                let ix = rr.left + 10.0;
                let iy = (rr.top + rr.bottom - icon_sz) * 0.5;
                let bmp = if h.kind == "app" && h.icon_hash.len() == 16 {
                    let fp = paths.icons_dir.join(format!("{}.png", h.icon_hash));
                    renderer.icons.get_file(rt, &format!("hash:{}", h.icon_hash), &fp)
                } else if let Some(url) = row_icon_urls.get(&i) {
                    renderer.icons.get_data_url(rt, &format!("search:{}:{}", h.extension, h.full_path), url)
                } else {
                    None
                };
                if let Some(b) = bmp {
                    unsafe {
                        rt.DrawBitmap(
                            &b,
                            Some(&rect_f(ix, iy, icon_sz, icon_sz)),
                            1.0,
                            windows::Win32::Graphics::Direct2D::D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            None,
                        );
                    }
                } else {
                    let vk = if h.kind == "app" {
                        VecIcon::Grid
                    } else if h.kind == "folder" {
                        VecIcon::Folder
                    } else {
                        VecIcon::Search
                    };
                    draw_vec_icon(rt, vk, ix + icon_sz * 0.5, iy + icon_sz * 0.5, icon_sz * 0.72, palette.accent);
                }
                // Badge + Eye
                let right_edge = if let Some(er) = eye_r {
                    if hover_eye == Some(i) {
                        fill_rounded_rect(rt, er, 6.0, palette.surface_hover);
                    }
                    draw_vec_icon(
                        rt,
                        VecIcon::Eye,
                        (er.left + er.right) * 0.5,
                        (er.top + er.bottom) * 0.5,
                        15.0,
                        if hover_eye == Some(i) || is_sel { palette.accent } else { palette.text_muted },
                    );
                    er.left - 6.0
                } else {
                    rr.right - 8.0
                };
                let text_right = if !explorer_mode {
                    let badge_txt = if h.kind == "app" {
                        "应用".to_string()
                    } else if h.kind == "folder" {
                        "文件夹".to_string()
                    } else {
                        h.extension.trim_start_matches('.').to_uppercase()
                    };
                    if !badge_txt.is_empty() {
                        let bw = (measure_text_width(&badge_txt, 10.5, false) + 12.0).clamp(32.0, 62.0);
                        let br = rect_f(right_edge - bw, (rr.top + rr.bottom - 18.0) * 0.5, bw, 18.0);
                        fill_rounded_rect(rt, br, 5.0, palette.pill_bg);
                        draw_text(rt, &badge_txt, br, palette.text_secondary, 10.5, false, 1, true);
                        br.left - 8.0
                    } else {
                        right_edge
                    }
                } else {
                    right_edge
                };
                let tx = ix + icon_sz + 10.0;
                let tw = (text_right - tx).max(20.0);
                if explorer_mode && h.in_current_folder {
                    draw_highlighted_text(
                        rt,
                        &h.name,
                        rect_f(tx, rr.top, tw, rr.bottom - rr.top),
                        palette.text_primary,
                        palette.highlight_text,
                        &h.match_ranges,
                        12.5,
                        false,
                    );
                } else {
                    draw_highlighted_text(
                        rt,
                        &h.name,
                        rect_f(tx, rr.top + 4.0, tw, 20.0),
                        palette.text_primary,
                        palette.highlight_text,
                        &h.match_ranges,
                        13.0,
                        false,
                    );
                    let sub = if h.kind == "app" {
                        format!("启动台  /  {}", h.parent_path)
                    } else if h.parent_path.is_empty() {
                        h.full_path.clone()
                    } else {
                        h.parent_path.clone()
                    };
                    draw_text(rt, &sub, rect_f(tx, rr.top + 24.0, tw, 16.0), palette.text_muted, 11.0, false, 0, true);
                }
            }
            regions.rows.push((rr, eye_r, i));
            y += row_h;
            total_h += row_h;
        }
        regions.max_scroll = (total_h - (clip.bottom - clip.top)).max(0.0);
        unsafe {
            rt.PopAxisAlignedClip();
        }
    }

    pub fn handle_window_msg(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        let scale = get_scale_factor(self.hwnd) as f32;
        let pt_dip = |lp: LPARAM| -> (f32, f32) {
            let x = (lp.0 & 0xFFFF) as i16 as f32 / scale;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as f32 / scale;
            (x, y)
        };
        match msg {
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_SETCURSOR if (lparam.0 & 0xFFFF) as u32 == HTCLIENT => {
                let mut pt = get_cursor_pos();
                unsafe {
                    let _ = ScreenToClient(self.hwnd, &mut pt);
                    let in_input = self.regions.input_box.is_some_and(|r| pt_in_rect(r, pt.x as f32 / scale, pt.y as f32 / scale));
                    if let Ok(cursor) = LoadCursorW(None, if in_input { IDC_IBEAM } else { IDC_ARROW }) {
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
                self.render();
                unsafe {
                    let _ = EndPaint(self.hwnd, &ps);
                }
                Some(LRESULT(0))
            }
            WM_MOUSEACTIVATE => {
                if self.compact { Some(LRESULT(MA_NOACTIVATE)) } else { None }
            }
            WM_DPICHANGED => {
                if lparam.0 != 0 {
                    let suggested = unsafe { *(lparam.0 as *const RECT) };
                    unsafe {
                        let _ = SetWindowPos(
                            self.hwnd,
                            HWND::default(),
                            suggested.left,
                            suggested.top,
                            suggested.right - suggested.left,
                            suggested.bottom - suggested.top,
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                }
                self.apply_window_region();
                self.invalidate();
                Some(LRESULT(0))
            }
            WM_SIZE => {
                self.invalidate();
                Some(LRESULT(0))
            }
            WM_ACTIVATE => {
                if (wparam.0 & 0xFFFF) == 0 && !self.callbacks.is_preview_mode() {
                    unsafe {
                        let _ = PostMessageW(self.hwnd, WM_SEARCH_CHECK_BLUR, WPARAM(0), LPARAM(0));
                    }
                }
                Some(LRESULT(0))
            }
            WM_SEARCH_CHECK_BLUR => {
                self.check_blur();
                Some(LRESULT(0))
            }
            WM_TIMER => {
                match wparam.0 {
                    TIMER_DEBOUNCE => {
                        unsafe {
                            let _ = KillTimer(self.hwnd, TIMER_DEBOUNCE);
                        }
                        self.run_query();
                    }
                    TIMER_HIGHLIGHT => {
                        unsafe {
                            let _ = KillTimer(self.hwnd, TIMER_HIGHLIGHT);
                        }
                        self.dispatch_highlight();
                    }
                    TIMER_CARET => {
                        if self.visible && !self.compact {
                            self.input.caret_visible = !self.input.caret_visible;
                            self.invalidate();
                        }
                    }
                    TIMER_TOAST => {
                        let mut alive = false;
                        if let Some((_, exp)) = self.toast {
                            if Instant::now() >= exp {
                                self.toast = None;
                            } else {
                                alive = true;
                            }
                        }
                        if let Some((_, exp)) = self.switched_toast {
                            if Instant::now() >= exp {
                                self.switched_toast = None;
                            } else {
                                alive = true;
                            }
                        }
                        if !alive {
                            unsafe {
                                let _ = KillTimer(self.hwnd, TIMER_TOAST);
                            }
                        }
                        self.invalidate();
                    }
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_IME_STARTCOMPOSITION => {
                self.input.handle_ime_start(self.hwnd, scale as f64);
                self.callbacks.set_search_composing(true);
                self.invalidate();
                Some(LRESULT(0))
            }
            WM_IME_COMPOSITION => {
                let changed = self.input.handle_ime_composition(self.hwnd, lparam.0, scale as f64);
                self.callbacks.set_search_composing(self.input.is_composing());
                if changed {
                    self.schedule_query(true);
                } else {
                    self.invalidate();
                }
                Some(LRESULT(0))
            }
            WM_IME_ENDCOMPOSITION => {
                self.input.handle_ime_end();
                self.callbacks.set_search_composing(false);
                self.invalidate();
                Some(LRESULT(0))
            }
            WM_SYSKEYDOWN => {
                let vk = wparam.0 as u32;
                let alt = (lparam.0 & (1 << 29)) != 0;
                if alt && vk == 0x20 && self.selected >= 0 {
                    // Alt+Space -> Peek
                    self.execute_action("preview", self.selected as usize);
                    return Some(LRESULT(0));
                }
                None
            }
            WM_KEYDOWN => {
                if self.compact {
                    return Some(LRESULT(0));
                }
                let vk = wparam.0 as u32;
                let ctrl = unsafe { (GetKeyState(VK_CONTROL.0 as i32) & -32768) != 0 };
                let shift = unsafe { (GetKeyState(VK_SHIFT.0 as i32) & -32768) != 0 };
                if !self.input.is_composing() {
                    match vk {
                        0x1B => {
                            // Esc
                            self.hide();
                            return Some(LRESULT(0));
                        }
                        0x26 => {
                            // Up
                            if !self.hits.is_empty() {
                                let len = self.hits.len() as isize;
                                self.selected = if self.selected <= 0 { len - 1 } else { self.selected - 1 };
                                let s = self.selected as usize;
                                self.ensure_row_visible(s);
                                self.schedule_highlight(s);
                                self.invalidate();
                            }
                            return Some(LRESULT(0));
                        }
                        0x28 => {
                            // Down
                            if !self.hits.is_empty() {
                                let len = self.hits.len() as isize;
                                self.selected = (self.selected + 1) % len;
                                let s = self.selected as usize;
                                self.ensure_row_visible(s);
                                self.schedule_highlight(s);
                                self.invalidate();
                            }
                            return Some(LRESULT(0));
                        }
                        0x09 => {
                            // Tab
                            self.cycle_filter(!shift);
                            return Some(LRESULT(0));
                        }
                        0x0D => {
                            // Enter / Ctrl+Enter
                            if self.selected >= 0 {
                                self.execute_action(if ctrl { "reveal" } else { "open" }, self.selected as usize);
                            }
                            return Some(LRESULT(0));
                        }
                        0x50 if ctrl => {
                            // Ctrl+P -> Peek
                            if self.selected >= 0 {
                                self.execute_action("preview", self.selected as usize);
                            }
                            return Some(LRESULT(0));
                        }
                        0x20 if ctrl && !shift => {
                            let other_modifier = unsafe {
                                [VK_MENU, VK_LWIN, VK_RWIN].iter()
                                    .any(|vk| GetKeyState(vk.0 as i32) < 0)
                            };
                            if !other_modifier {
                                self.trigger_preview_selected();
                                return Some(LRESULT(0));
                            }
                        }
                        0x43 if ctrl && !self.input.has_selection() => {
                            if self.selected >= 0 {
                                self.execute_action("copyPath", self.selected as usize);
                            }
                            return Some(LRESULT(0));
                        }
                        _ => {}
                    }
                }
                let (handled, changed) = self.input.handle_key_down(vk);
                if changed {
                    self.schedule_query(false);
                }
                if handled {
                    self.invalidate();
                    return Some(LRESULT(0));
                }
                Some(LRESULT(0))
            }
            WM_CHAR => {
                if self.compact {
                    return Some(LRESULT(0));
                }
                if self.input.handle_char(wparam.0 as u16) {
                    self.schedule_query(false);
                    self.invalidate();
                }
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) as i16) as f32;
                if self.compact {
                    self.chip_scroll_x = (self.chip_scroll_x - delta * 0.6).clamp(0.0, self.regions.max_chip_scroll);
                } else {
                    self.scroll_y = (self.scroll_y - delta * 0.65).clamp(0.0, self.regions.max_scroll);
                }
                self.invalidate();
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE => {
                let (x, y) = pt_dip(lparam);
                if self.drag_active {
                    let pt = get_cursor_pos();
                    let nx = self.drag_start.2 + (pt.x - self.drag_start.0);
                    let ny = self.drag_start.3 + (pt.y - self.drag_start.1);
                    self.user_moved = true;
                    unsafe {
                        let _ = SetWindowPos(self.hwnd, HWND::default(), nx, ny, 0, 0, SWP_NOZORDER | SWP_NOSIZE);
                    }
                    return Some(LRESULT(0));
                }
                if let Some((row, sx, sy)) = self.file_drag_pending {
                    if (x - sx).hypot(y - sy) > 6.0 {
                        self.file_drag_pending = None;
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                        if let Some(h) = self.hits.get(row) {
                            let path = h.full_path.clone();
                            let _ = start_file_drag(&[path]);
                            self.suppress_click_until = Some(Instant::now() + Duration::from_millis(250));
                        }
                        return Some(LRESULT(0));
                    }
                }
                if !self.compact {
                    self.input.on_pointer_move(x);
                }
                let prev_chip = self.hover_chip;
                self.hover_chip = self.regions.chips.iter().position(|(r, _)| pt_in_rect(*r, x, y));
                let prev_row = self.hover_row;
                let prev_eye = self.hover_eye;
                self.hover_row = None;
                self.hover_eye = None;
                if self.regions.list_clip.is_some_and(|c| pt_in_rect(c, x, y)) {
                    for (rr, er, idx) in &self.regions.rows {
                        if pt_in_rect(*rr, x, y) {
                            self.hover_row = Some(*idx);
                            if er.is_some_and(|e| pt_in_rect(e, x, y)) {
                                self.hover_eye = Some(*idx);
                            }
                            if self.is_explorer_mode && self.selected != *idx as isize {
                                self.selected = *idx as isize;
                                self.schedule_highlight(*idx);
                            }
                            break;
                        }
                    }
                }
                if prev_chip != self.hover_chip || prev_row != self.hover_row || prev_eye != self.hover_eye {
                    self.invalidate();
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                let (x, y) = pt_dip(lparam);
                if self.compact {
                    if let Some((_, path)) = self.regions.chips.iter().find(|(r, _)| pt_in_rect(*r, x, y)).cloned() {
                        let dlg = self.dialog_hwnd;
                        bring_to_front(dlg, false);
                        let ok = navigate_dialog(dlg, &path, true, None);
                        if ok {
                            self.show_switched_toast(&path);
                        } else {
                            self.show_toast(DIALOG_ACTION_FAILED);
                        }
                        return Some(LRESULT(0));
                    }
                    if self.regions.compact_expand_rect.is_some_and(|r| pt_in_rect(r, x, y)) || true {
                        self.set_compact(false);
                        self.clear_input();
                        self.filter = "all".into();
                        self.run_query();
                        self.display();
                    }
                    return Some(LRESULT(0));
                }
                if self.regions.gear_rect.is_some_and(|r| pt_in_rect(r, x, y)) {
                    self.hide();
                    self.callbacks.open_settings("quicksearch");
                    return Some(LRESULT(0));
                }
                if self.regions.status_rect.is_some_and(|r| pt_in_rect(r, x, y)) {
                    self.callbacks.rebuild_search_index();
                    self.show_toast("正在重建文件索引…");
                    return Some(LRESULT(0));
                }
                if let Some((_, key)) = self.regions.filters.iter().find(|(r, _)| pt_in_rect(*r, x, y)).copied() {
                    self.filter = key.to_string();
                    self.run_query();
                    return Some(LRESULT(0));
                }
                if self.regions.list_clip.is_some_and(|c| pt_in_rect(c, x, y)) {
                    if let Some((_, er, idx)) = self.regions.rows.iter().find(|(r, _, _)| pt_in_rect(*r, x, y)).cloned() {
                        if er.is_some_and(|e| pt_in_rect(e, x, y)) {
                            self.execute_action("preview", idx);
                            return Some(LRESULT(0));
                        }
                        if self.selected != idx as isize {
                            self.selected = idx as isize;
                            self.schedule_highlight(idx);
                        }
                        self.file_drag_pending = Some((idx, x, y));
                        unsafe {
                            SetCapture(self.hwnd);
                        }
                        self.invalidate();
                        return Some(LRESULT(0));
                    }
                }
                if self.regions.input_box.is_some_and(|r| pt_in_rect(r, x, y)) {
                    self.input.on_pointer_down(x);
                    self.invalidate();
                    return Some(LRESULT(0));
                }
                // Background bar drag
                if self.dialog_hwnd.0.is_null() {
                    if let Some(rc) = get_window_rect(self.hwnd) {
                        let pt = get_cursor_pos();
                        self.drag_active = true;
                        self.drag_start = (pt.x, pt.y, rc.left, rc.top);
                        unsafe {
                            SetCapture(self.hwnd);
                        }
                    }
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                let (x, y) = pt_dip(lparam);
                self.input.on_pointer_up();
                if self.drag_active {
                    self.drag_active = false;
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    return Some(LRESULT(0));
                }
                if let Some((idx, _, _)) = self.file_drag_pending.take() {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    let suppressed = self.suppress_click_until.is_some_and(|t| Instant::now() < t);
                    if !suppressed
                        && self.regions.rows.iter().any(|(r, _, i)| *i == idx && pt_in_rect(*r, x, y))
                    {
                        self.execute_action("open", idx);
                    }
                    return Some(LRESULT(0));
                }
                Some(LRESULT(0))
            }
            WM_SEARCH_ICONS => {
                let batches: Vec<(u64, Vec<(usize, String)>)> = self
                    .pending_icons
                    .lock()
                    .ok()
                    .map(|mut q| std::mem::take(&mut *q))
                    .unwrap_or_default();
                if self.visible && !self.compact {
                    let mut dirty = false;
                    for (ver, items) in batches {
                        if ver == self.revision {
                            for (row, src) in items {
                                self.row_icon_urls.insert(row, src);
                                dirty = true;
                            }
                        }
                    }
                    if dirty {
                        self.invalidate();
                    }
                }
                Some(LRESULT(0))
            }
            WM_CLOSE => {
                self.hide();
                Some(LRESULT(0))
            }
            WM_DESTROY => {
                self.icon_loader.cancel_pending();
                if let Some(ref mut r) = self.renderer {
                    r.clear_device_resources();
                }
                Some(LRESULT(0))
            }
            _ => None,
        }
    }
}
