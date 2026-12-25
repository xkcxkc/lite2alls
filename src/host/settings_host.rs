//! 独立的按需 WebView2 设置与手势管理窗口（复用 web/index.html，闲置 60 秒销毁归零）。
use crate::core::dtw::DtwRecognizer;
use crate::core::hotkey::{HotkeySpec, ShortcutParser};
use crate::core::icon_cache::IconCacheStore;
use crate::core::migrators::{GeekDeskNrbfReader, LegacySuiteMigrator, RightInkMigrator};
use crate::core::models::{
    AppEntry, AppState, CategoryItem, GestureActionType, GestureRule, GestureTemplate,
};
use crate::core::paths::AppPaths;
use crate::core::update_logic::UpdateLogic;
use crate::host::launcher_host::{compute_launcher_rect, compute_maximized_rect, monitor_probe_point};
use crate::host::resources::Lite2allsResources;
use crate::host::webview::{
    set_resource_response_from_resp, CoreWebView2Color, WebMessageInfo, WebViewHost,
};
use crate::native::backdrop::ScreenRect;
use crate::native::icons::{expand_env_vars, read_shortcut, ShellIconExtractor};
use crate::native::ipc::detect_conflicting_processes;
use crate::native::startup::{
    get_status as get_startup_status, migrate_legacy_startup, set_enabled as set_startup_enabled,
    StartupStatus,
};
use crate::native::win32::{
    bring_to_front, dwm_flush, get_cursor_pos, get_foreground_window, get_module_handle,
    get_scale_factor, get_scale_factor_for_point, get_window_rect, is_process_elevated,
    monitor_bounds_for_window, monitor_work_area_for_point, monitor_work_area_for_window,
    neutral_bg_rgb, open_with_default, owns_window, paint_solid_background, pick_file_dialog,
    pick_folder_dialog, reveal_in_explorer, set_rounded_region, to_wide_null,
};
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::HDC;
use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GetClientRect, KillTimer, LoadCursorW, LoadIconW, PostMessageW, RegisterClassW, SendMessageW,
    SetTimer, SetWindowPos, ShowWindow, CS_DROPSHADOW, HICON, IDC_ARROW, MINMAXINFO, SWP_NOACTIVATE, SWP_NOSIZE,
    SWP_NOZORDER, SW_HIDE, SW_SHOW, WM_ACTIVATE, WM_CLOSE, WM_DESTROY, WM_DPICHANGED,
    WM_ENTERSIZEMOVE, WM_ERASEBKGND, WM_EXITSIZEMOVE, WM_GETMINMAXINFO, WM_SIZE, WM_SYSCOMMAND, WM_TIMER,
    WNDCLASSW, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_TOOLWINDOW, WS_POPUP,
};

pub const WM_SETTINGS_RPC_READY: u32 = 0x8000 + 231;
pub const WM_SETTINGS_CHECK_BLUR: u32 = 0x8000 + 232;
const GEEK_DATA_DIR: &str = r"D:\geekdesk\Data";
const SETTINGS_CLASS: &str = "Lite2allsRust.Settings";
const TIMER_READY_FALLBACK: usize = 301;

pub trait SettingsCallbacks: Send + Sync {
    fn get_state(&self) -> AppState;
    fn commit_state(&self, next: AppState);
    fn search_index_status(&self) -> Value;
    fn update_status(&self) -> Value;
    fn check_update(&self) -> Value;
    fn apply_update(&self) -> Result<(), String>;
    fn open_launcher(&self);
    fn on_settings_ready_handoff(&self) {}
    fn on_settings_handoff_failed(&self) {}
    fn handoff_to_launcher(&self, _rect: RECT, _maximized: bool, _restore_bounds: Option<RECT>) {
        self.open_launcher();
    }
    fn open_quick_search(&self);
    fn rebuild_search_index(&self);
    fn open_quick_peek_recent(&self);
    fn set_hotkey_recording(&self, active: bool);
    fn relaunch_as_admin(&self);
    fn report(&self, msg: &str);
    fn quit(&self);
    fn is_preview_mode(&self) -> bool;
}

#[derive(Default)]
struct DragState {
    active: bool,
    start_cursor_x: i32,
    start_cursor_y: i32,
    start_win_x: i32,
    start_win_y: i32,
}

pub struct SettingsHost {
    pub hwnd: HWND,
    pub paths: AppPaths,
    pub resources: Arc<Lite2allsResources>,
    pub webview: Option<WebViewHost>,
    pub visible: bool,
    pub loaded: bool,
    pub wv_creating: bool,
    wv_gen: u64,
    pub blur_held: bool,
    pub resizing: bool,
    pub maximized: bool,
    restore_bounds: Option<RECT>,
    pub current_view: String,
    pub current_anchor: Option<String>,
    pub pending_route: Option<(String, Option<String>)>,
    pending_show_after_ready: bool,
    handoff_from_launcher: bool,
    ready_timeout_elapsed: bool,
    pub last_hidden_at: Option<Instant>,
    drag: DragState,
    picked_files: Arc<Mutex<HashSet<String>>>,
    callbacks: Arc<dyn SettingsCallbacks>,
}

impl SettingsHost {
    pub fn create(
        paths: AppPaths,
        resources: Arc<Lite2allsResources>,
        callbacks: Arc<dyn SettingsCallbacks>,
        wnd_proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
    ) -> Self {
        let cls_w = to_wide_null(SETTINGS_CLASS);
        let hinst = get_module_handle();
        let icon: HICON = unsafe { LoadIconW(hinst, PCWSTR(1usize as *const u16)).unwrap_or_default() };
        unsafe {
            let _ = RegisterClassW(&WNDCLASSW {
                style: CS_DROPSHADOW,
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinst.into(),
                hIcon: icon,
                lpszClassName: PCWSTR(cls_w.as_ptr()),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                ..Default::default()
            });
        }
        let st = callbacks.get_state();
        let probe = get_cursor_pos();
        let wa = monitor_work_area_for_point(probe);
        let scale = get_scale_factor_for_point(probe);
        let rect = compute_launcher_rect(wa, scale, st.glass.window_width, st.glass.window_height, None);
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        let title = to_wide_null("Lite2alls 设置");
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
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
        set_rounded_region(hwnd, w, h, (st.glass.corner_radius as f64 * win_scale).round() as i32);

        Self {
            hwnd,
            paths,
            resources,
            webview: None,
            visible: false,
            loaded: false,
            wv_creating: false,
            wv_gen: 0,
            blur_held: false,
            resizing: false,
            maximized: false,
            restore_bounds: None,
            current_view: "settings".into(),
            current_anchor: None,
            pending_route: None,
            pending_show_after_ready: false,
            handoff_from_launcher: false,
            ready_timeout_elapsed: false,
            last_hidden_at: None,
            drag: DragState::default(),
            picked_files: Arc::new(Mutex::new(HashSet::new())),
            callbacks,
        }
    }

    fn neutral_bg(&self) -> (u8, u8, u8) {
        let st = self.callbacks.get_state();
        neutral_bg_rgb(&st.glass.appearance)
    }

    pub fn apply_window_region(&self) {
        if let Some(rc) = get_window_rect(self.hwnd) {
            let w = rc.right - rc.left;
            let h = rc.bottom - rc.top;
            let st = self.callbacks.get_state();
            let scale = get_scale_factor(self.hwnd);
            let mut r = ((st.glass.corner_radius as f64 * scale).round() as i32).min(w.min(h) / 2);
            if self.maximized {
                r = r.min((12.0 * scale).round() as i32);
            }
            set_rounded_region(self.hwnd, w, h, r.max(0));
        }
    }

    pub fn release_webview(&mut self) {
        self.callbacks.set_hotkey_recording(false);
        self.wv_gen = self.wv_gen.wrapping_add(1);
        self.wv_creating = false;
        self.loaded = false;
        if let Some(mut wv) = self.webview.take() {
            wv.close();
        }
    }

    pub fn maybe_release_idle(&mut self) {
        if self.visible {
            return;
        }
        if self.webview.is_none() && !self.wv_creating {
            return;
        }
        if let Some(at) = self.last_hidden_at {
            if at.elapsed() >= Duration::from_secs(60) {
                self.release_webview();
            }
        }
    }

    pub fn ensure_webview<M>(&mut self, on_msg: M)
    where
        M: Fn(WebMessageInfo) + 'static,
    {
        if self.webview.is_some() || self.wv_creating {
            return;
        }
        self.wv_gen = self.wv_gen.wrapping_add(1);
        let expected_gen = self.wv_gen;
        self.wv_creating = true;
        self.loaded = false;
        let resources = self.resources.clone();
        let wv_dir = self.paths.webview2_dir.clone();
        let hwnd = self.hwnd;
        let self_ptr = self as *mut SettingsHost;
        let rgb = self.neutral_bg();
        let bg = CoreWebView2Color { a: 255, r: rgb.0, g: rgb.1, b: rgb.2 };
        let res = WebViewHost::create(
            hwnd,
            &wv_dir,
            "https://lite2alls.local/index.html",
            bg,
            move |env, args| unsafe {
                if let Some(req) = crate::host::webview::read_resource_request(args) {
                    let resp = resources.load(&req.uri, &req.method, req.range.as_deref());
                    set_resource_response_from_resp(env, args, &resp);
                }
            },
            on_msg,
            move |ok| {
                if ok {
                    unsafe {
                        if (*self_ptr).wv_gen == expected_gen {
                            let _ = PostMessageW(hwnd, WM_SETTINGS_RPC_READY, WPARAM(expected_gen as usize), LPARAM(0));
                        }
                    }
                }
            },
            move |res| match res {
                Ok(mut wv) => unsafe {
                    if (*self_ptr).wv_gen != expected_gen {
                        wv.close();
                        return;
                    }
                    (*self_ptr).wv_creating = false;
                    (*self_ptr).webview = Some(wv);
                    (*self_ptr).sync_webview_bounds();
                    if (*self_ptr).pending_show_after_ready && (*self_ptr).ready_timeout_elapsed {
                        (*self_ptr).finish_ready_show();
                    } else if !(*self_ptr).visible && !(*self_ptr).pending_show_after_ready {
                        if let Some(ref w) = (*self_ptr).webview {
                            w.set_visible(false);
                        }
                    }
                },
                Err(err) => unsafe {
                    if (*self_ptr).wv_gen == expected_gen {
                        (*self_ptr).wv_creating = false;
                    }
                        (*self_ptr).cancel_pending_show();
                    (*self_ptr).callbacks.report(&format!("设置窗口 WebView2 初始化失败: {err}"));
                },
            },
        );
        if let Err(err) = res {
            self.wv_creating = false;
            self.cancel_pending_show();
            self.callbacks.report(&format!("设置窗口 WebView2 初始化失败: {err}"));
        }
    }

    pub fn sync_webview_bounds(&self) {
        if let Some(ref wv) = self.webview {
            let mut rc = RECT::default();
            unsafe {
                let _ = GetClientRect(self.hwnd, &mut rc);
            }
            wv.set_bounds(rc);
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

    fn backdrop_info(&self) -> Value {
        if !self.visible && !self.pending_show_after_ready && !self.callbacks.is_preview_mode() {
            return Value::Null;
        }
        match self.resources.capture.latest() {
            Some(s) => json!({
                "seq": s.seq,
                "url": format!("/__backdrop?seq={}", s.seq),
                "luminance": s.luminance,
                "width": s.width,
                "height": s.height
            }),
            None => json!(null),
        }
    }

    pub fn refresh_backdrop(&self) -> Value {
        let Some(rc) = get_window_rect(self.hwnd) else {
            return json!(null);
        };
        let rect = ScreenRect {
            x: rc.left,
            y: rc.top,
            width: (rc.right - rc.left).max(1),
            height: (rc.bottom - rc.top).max(1),
        };
        let snap = if !self.visible {
            if self.callbacks.is_preview_mode() && self.resources.capture.has_screen_snapshot() {
                self.resources.capture.slice_region(rect)
            } else {
                return json!(null);
            }
        } else if self.resources.capture.has_screen_snapshot() {
            self.resources.capture.slice_region(rect)
        } else {
            self.resources.capture.capture_region(rect).ok()
        };
        match snap {
            Some(s) => json!({
                "seq": s.seq,
                "url": format!("/__backdrop?seq={}", s.seq),
                "luminance": s.luminance,
                "width": s.width,
                "height": s.height
            }),
            None => json!(null),
        }
    }

    pub fn show(&mut self, view: &str, anchor: Option<&str>) {
        self.show_with_handoff(view, anchor, None);
    }

    pub fn show_with_handoff(
        &mut self,
        view: &str,
        anchor: Option<&str>,
        handoff: Option<(RECT, bool, Option<RECT>)>,
    ) {
        let target_view = if view == "gestures" { "gestures" } else { "settings" };
        self.current_view = target_view.to_string();
        self.current_anchor = anchor.map(str::to_string);
        self.pending_route = Some((self.current_view.clone(), self.current_anchor.clone()));
        self.last_hidden_at = None;
        self.handoff_from_launcher = handoff.is_some();

        if let Some((rect, maximized, restore_bounds)) = handoff {
            self.maximized = maximized;
            self.restore_bounds = restore_bounds;
            self.set_bounds(rect);
        } else if !self.visible && !self.pending_show_after_ready {
            let st = self.callbacks.get_state();
            let preview = self.callbacks.is_preview_mode();
            let saved = if preview { None } else { st.glass.saved_window_position() };
            let probe = monitor_probe_point(saved, preview);
            let rect = compute_launcher_rect(
                monitor_work_area_for_point(probe),
                get_scale_factor_for_point(probe),
                st.glass.window_width,
                st.glass.window_height,
                saved,
            );
            self.maximized = false;
            self.restore_bounds = None;
            self.set_bounds(rect);
            self.capture_monitor_backdrop();
        }

        self.apply_window_region();
        self.sync_webview_bounds();
        self.pending_show_after_ready = true;
        if self.loaded && self.webview.is_some() {
            self.finish_ready_show();
        } else {
            self.ready_timeout_elapsed = false;
            unsafe { let _ = SetTimer(self.hwnd, TIMER_READY_FALLBACK, 1500, None); }
        }
    }

    fn set_bounds(&self, rc: RECT) {
        unsafe {
            let _ = SetWindowPos(
                self.hwnd, HWND::default(), rc.left, rc.top, rc.right - rc.left,
                rc.bottom - rc.top, SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    fn finish_ready_show(&mut self) {
        if !self.pending_show_after_ready || self.webview.is_none() {
            return;
        }
        self.loaded = true;
        unsafe { let _ = KillTimer(self.hwnd, TIMER_READY_FALLBACK); }
        self.post(&json!({ "type": "__backdrop", "data": self.backdrop_info() }));
        self.flush_pending_route();
        self.pending_show_after_ready = false;
        self.visible = true;
        self.webview.as_ref().unwrap().set_visible(true);
        unsafe { let _ = ShowWindow(self.hwnd, SW_SHOW); }
        if !self.callbacks.is_preview_mode() {
            bring_to_front(self.hwnd, false);
        }
        self.webview.as_ref().unwrap().move_focus();
        if std::mem::take(&mut self.handoff_from_launcher) {
            self.callbacks.on_settings_ready_handoff();
        }
    }

    fn cancel_pending_show(&mut self) {
        unsafe { let _ = KillTimer(self.hwnd, TIMER_READY_FALLBACK); }
        self.pending_show_after_ready = false;
        self.ready_timeout_elapsed = false;
        if std::mem::take(&mut self.handoff_from_launcher) {
            self.callbacks.on_settings_handoff_failed();
        }
    }

    pub fn flush_pending_route(&mut self) {
        if !self.loaded || self.webview.is_none() {
            return;
        }
        if let Some((view, sub)) = self.pending_route.take() {
            let payload = json!({
                "type": "view",
                "view": view,
                "anchor": sub
            });
            self.post(&payload);
            self.current_anchor = None;
        }
    }

    pub fn hide(&mut self) {
        let active = self.visible || self.pending_show_after_ready;
        let keep_backdrop = self.handoff_from_launcher;
        self.hide_for_handoff();
        self.maximized = false;
        self.restore_bounds = None;
        if active && !keep_backdrop {
            self.resources.capture.clear_screen_snapshot();
        }
    }

    pub fn hide_for_handoff(&mut self) {
        self.cancel_pending_show();
        self.callbacks.set_hotkey_recording(false);
        self.blur_held = false;
        self.drag.active = false;
        self.resizing = false;
        self.visible = false;
        self.last_hidden_at = Some(Instant::now());
        unsafe { let _ = ShowWindow(self.hwnd, SW_HIDE); }
        if let Some(ref wv) = self.webview {
            wv.set_visible(false);
        }
    }

    pub fn on_state_committed(&mut self, new_glass: &crate::core::models::GlassSettings) {
        let rgb = neutral_bg_rgb(&new_glass.appearance);
        if let Some(ref wv) = self.webview {
            wv.set_background_color(CoreWebView2Color { a: 255, r: rgb.0, g: rgb.1, b: rgb.2 });
        }
        self.apply_window_region();
        if self.loaded && self.visible {
            self.post(&json!({ "type": "stateChanged" }));
        }
    }

    pub fn post(&self, value: &Value) {
        if let Some(ref wv) = self.webview {
            wv.post_json(&value.to_string());
        }
    }

    fn handle_drag(&mut self, phase: &str) {
        let pt = get_cursor_pos();
        match phase {
            "beginDrag" => {
                if let Some(rc) = get_window_rect(self.hwnd) {
                    self.drag = DragState {
                        active: true,
                        start_cursor_x: pt.x,
                        start_cursor_y: pt.y,
                        start_win_x: rc.left,
                        start_win_y: rc.top,
                    };
                }
            }
            "dragMove" => {
                if self.drag.active {
                    self.restore_bounds = None;
                    self.maximized = false;
                    let nx = self.drag.start_win_x + (pt.x - self.drag.start_cursor_x);
                    let ny = self.drag.start_win_y + (pt.y - self.drag.start_cursor_y);
                    unsafe {
                        let _ = SetWindowPos(self.hwnd, HWND::default(), nx, ny, 0, 0, SWP_NOZORDER | SWP_NOSIZE);
                    }
                    if let Some(ref wv) = self.webview {
                        wv.notify_parent_position_changed();
                    }
                }
            }
            "endDrag" => {
                if std::mem::take(&mut self.drag.active) {
                    self.persist_bounds(false);
                }
            }
            _ => {}
        }
    }

    fn persist_bounds(&self, with_size: bool) {
        if self.callbacks.is_preview_mode() || self.maximized {
            return;
        }
        let Some(rc) = get_window_rect(self.hwnd) else { return };
        let mut state = self.callbacks.get_state();
        let previous = state.glass.clone();
        state.glass.window_x = Some(rc.left);
        state.glass.window_y = Some(rc.top);
        if with_size {
            let scale = get_scale_factor(self.hwnd);
            state.glass.window_width = (((rc.right - rc.left) as f64 / scale).round() as i32).clamp(720, 1800);
            state.glass.window_height = (((rc.bottom - rc.top) as f64 / scale).round() as i32).clamp(500, 1200);
        }
        if state.glass.window_x != previous.window_x || state.glass.window_y != previous.window_y
            || state.glass.window_width != previous.window_width || state.glass.window_height != previous.window_height
        {
            self.callbacks.commit_state(state);
        }
    }

    fn begin_resize(&mut self, edge: &str) {
        let dir = match edge {
            "w" | "left" => 1usize,
            "e" | "right" => 2,
            "n" | "top" => 3,
            "nw" | "top-left" => 4,
            "ne" | "top-right" => 5,
            "s" | "bottom" => 6,
            "sw" | "bottom-left" => 7,
            "se" | "bottom-right" => 8,
            _ => return,
        };
        self.maximized = false;
        self.resizing = true;
        unsafe {
            let _ = ReleaseCapture();
            let _ = SendMessageW(self.hwnd, WM_SYSCOMMAND, WPARAM(0xF000 + dir), LPARAM(0));
        }
    }

    fn toggle_maximize(&mut self) -> bool {
        let area = monitor_work_area_for_window(self.hwnd);
        if !self.maximized {
            self.restore_bounds = get_window_rect(self.hwnd);
            self.maximized = true;
            self.set_bounds(compute_maximized_rect(area));
        } else {
            self.maximized = false;
            if let Some(rc) = self.restore_bounds.take() {
                self.set_bounds(rc);
            }
        }
        self.apply_window_region();
        self.sync_webview_bounds();
        let bp = self.refresh_backdrop();
        self.post(&json!({ "type": "__backdrop", "data": bp }));
        self.maximized
    }

    pub fn client_state(&self) -> Value {
        let state = self.callbacks.get_state();
        let startup = if self.callbacks.is_preview_mode() {
            StartupStatus::default()
        } else {
            get_startup_status()
        };
        json!({
            "state": state,
            "view": self.current_view,
            "anchor": self.current_anchor,
            "settingsOnly": true,
            "backdrop": self.backdrop_info(),
            "startup": startup,
            "conflicts": detect_conflicting_processes(),
            "preview": self.callbacks.is_preview_mode(),
            "elevated": is_process_elevated(),
            "captureExcluded": false,
            "scale": get_scale_factor(self.hwnd),
            "version": crate::core::version::AppVersion::CURRENT,
            "searchIndex": self.callbacks.search_index_status(),
            "update": self.callbacks.update_status()
        })
    }

    pub fn handle_rpc(&mut self, msg: WebMessageInfo) {
        if !Lite2allsResources::trusted_page(&msg.source, "/index.html") {
            return;
        }
        let Ok(req) = serde_json::from_str::<Value>(&msg.json) else {
            return;
        };
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let method = req.get("method").and_then(Value::as_str).unwrap_or("");
        let mut params = req
            .get("params")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();

        if method == "addAppFromPaths" && !msg.file_paths.is_empty() {
            params.insert("paths".into(), json!(msg.file_paths));
        }

        let resp = match self.dispatch_rpc(method, &params) {
            Ok(data) => json!({ "id": id, "ok": true, "data": data, "error": null }),
            Err(err) => {
                self.callbacks.report(&format!("Settings RPC {method}: {err}"));
                json!({ "id": id, "ok": false, "data": null, "error": err })
            }
        };
        self.post(&resp);
    }

    fn dispatch_rpc(&mut self, method: &str, p: &Map<String, Value>) -> Result<Value, String> {
        let req_str = |k: &str| -> Result<String, String> {
            p.get(k)
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("缺少 {k}"))
        };
        let opt_str = |k: &str| p.get(k).and_then(Value::as_str).map(str::to_string);
        let flag = |k: &str| p.get(k).and_then(Value::as_bool).unwrap_or(false);

        match method {
            "getState" => return Ok(self.client_state()),
            "getSearchIndexStatus" => return Ok(self.callbacks.search_index_status()),
            "getUpdateStatus" => return Ok(self.callbacks.update_status()),
            "refreshBackdrop" => return Ok(self.refresh_backdrop()),
            "getStartupStatus" => {
                let st = if self.callbacks.is_preview_mode() {
                    StartupStatus::default()
                } else {
                    get_startup_status()
                };
                return Ok(serde_json::to_value(st).unwrap_or(Value::Null));
            }
            "testGestureStroke" => {
                let pts_v = p.get("points").and_then(Value::as_array).ok_or("缺少 points")?;
                let pts: Vec<f64> = pts_v.iter().filter_map(Value::as_f64).collect();
                if pts.len() < 4 || pts.len() % 2 != 0 {
                    return Err("轨迹坐标不完整".into());
                }
                let app = opt_str("app").unwrap_or_else(|| "*".into());
                let st = self.callbacks.get_state();
                let res = DtwRecognizer::match_detailed(&DtwRecognizer::points(&pts), &app, &st.gesture);
                return Ok(json!({
                    "matched": res.rule.is_some(),
                    "rule": res.rule.and_then(|r| serde_json::to_value(r).ok()),
                    "sign": res.sign,
                    "score": res.best_score,
                    "secondScore": res.second_score,
                    "threshold": res.threshold,
                }));
            }
            "logClientError" => {
                self.callbacks.report(&format!("页面 {}", opt_str("message").unwrap_or_default()));
                return Ok(json!(true));
            }
            "uiReady" => {
                self.loaded = true;
                self.finish_ready_show();
                return Ok(json!(true));
            }
            "openLauncher" => {
                let rc = get_window_rect(self.hwnd).ok_or("无法读取窗口位置")?;
                self.persist_bounds(false);
                self.callbacks.handoff_to_launcher(rc, self.maximized, self.restore_bounds);
                return Ok(json!(true));
            }
            "beginResize" => {
                self.begin_resize(&req_str("edge")?);
                return Ok(json!(true));
            }
            "toggleMaximize" => return Ok(json!(self.toggle_maximize())),
            "setRecordingHotkey" => {
                self.callbacks.set_hotkey_recording(flag("active"));
                return Ok(json!(true));
            }
            _ => {}
        }

        if self.callbacks.is_preview_mode() {
            return Err("截图模式只允许读取预览数据".into());
        }

        match method {
            "setStartupEnabled" => {
                let en = p.get("enabled").and_then(Value::as_bool).ok_or("需要 enabled")?;
                let st = set_startup_enabled(en)?;
                Ok(serde_json::to_value(st).unwrap_or(Value::Null))
            }
            "migrateOldStartup" => {
                let res = migrate_legacy_startup(&self.paths)?;
                Ok(json!(res.map(|p| p.to_string_lossy().to_string())))
            }
            "previewGeekDeskImport" => {
                let file = self.resolve_import_path(p, true)?;
                let preview = GeekDeskNrbfReader::preview(&file).map_err(|e| e.to_string())?;
                Ok(serde_json::to_value(preview).unwrap_or(Value::Null))
            }
            "pickFile" => {
                let kind = opt_str("kind").unwrap_or_default();
                let filters: &[(&str, &str)] = match kind.as_str() {
                    "bak" => &[("GeekDesk 备份 (*.bak)", "*.bak")],
                    "json" => &[("RightInk (*.json;*.zip)", "*.json;*.zip")],
                    "icon" => &[("图标 (*.png;*.ico;*.exe;*.lnk)", "*.png;*.ico;*.exe;*.lnk")],
                    _ => &[("应用 (*.exe;*.lnk;*.url)", "*.exe;*.lnk;*.url"), ("所有文件 (*.*)", "*.*")],
                };
                self.blur_held = true;
                let picked = pick_file_dialog(self.hwnd, "选择文件", filters);
                self.blur_held = false;
                if let Some(ref f) = picked {
                    let s = f.to_string_lossy().to_string();
                    if let Ok(mut g) = self.picked_files.lock() {
                        g.insert(s.to_ascii_lowercase());
                    }
                    return Ok(json!(s));
                }
                Ok(Value::Null)
            }
            "pickFolder" => {
                self.blur_held = true;
                let picked = pick_folder_dialog(self.hwnd, "选择快速搜索目录");
                self.blur_held = false;
                Ok(json!(picked.map(|f| f.to_string_lossy().to_string())))
            }
            "pickIcon" => {
                self.blur_held = true;
                let picked = pick_file_dialog(self.hwnd, "选择图标", &[("图标 (*.png;*.ico;*.exe;*.lnk)", "*.png;*.ico;*.exe;*.lnk")]);
                self.blur_held = false;
                if let Some(f) = picked {
                    let cache = IconCacheStore::new(&self.paths);
                    if f.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("png")) {
                        let data = fs::read(&f).map_err(|e| e.to_string())?;
                        let hash = cache.save_png(&data).map_err(|e| e.to_string())?;
                        return Ok(json!(hash));
                    } else {
                        let ext = ShellIconExtractor::new(cache);
                        return Ok(json!(ext.extract_best_icon_png(&f.to_string_lossy()).map(|(h, _)| h)));
                    }
                }
                Ok(Value::Null)
            }
            "openQuickSearch" => {
                self.callbacks.open_quick_search();
                Ok(json!(true))
            }
            "rebuildSearchIndex" => {
                self.callbacks.rebuild_search_index();
                Ok(json!(true))
            }
            "checkUpdate" => Ok(self.callbacks.check_update()),
            "applyUpdate" => {
                self.callbacks.apply_update()?;
                Ok(json!(true))
            }
            "openReleasePage" => {
                let _ = open_with_default(crate::core::version::AppVersion::RELEASES_PAGE_URL);
                Ok(json!(true))
            }
            "openQuickPeekRecent" => {
                self.callbacks.open_quick_peek_recent();
                Ok(json!(true))
            }
            "relaunchAsAdmin" => {
                self.callbacks.relaunch_as_admin();
                Ok(json!(true))
            }
            "openAppLocation" => {
                let app_id = req_str("appId")?;
                let state = self.callbacks.get_state();
                let entry = find_app(&state, &app_id)?;
                let target = expand_env_vars(&entry.target_path);
                let path = if Path::new(&target).exists() { target } else { entry.lnk_path };
                reveal_in_explorer(&path)?;
                Ok(json!(true))
            }
            "openDataFolder" => {
                let _ = fs::create_dir_all(&self.paths.root);
                open_with_default(&self.paths.root.to_string_lossy())?;
                Ok(json!(true))
            }
            "openLogFolder" => {
                let _ = fs::create_dir_all(&self.paths.logs_dir);
                open_with_default(&self.paths.logs_dir.to_string_lossy())?;
                Ok(json!(true))
            }
            "beginDrag" | "dragMove" | "endDrag" => {
                self.handle_drag(method);
                Ok(json!(true))
            }
            "holdBlur" => {
                self.blur_held = flag("hold");
                Ok(json!(true))
            }
            "hideWindow" => {
                self.hide();
                Ok(json!(true))
            }
            "quitApp" => {
                self.callbacks.quit();
                Ok(json!(true))
            }
            _ => self.mutate(method, p),
        }
    }

    fn resolve_import_path(&self, p: &Map<String, Value>, geek: bool) -> Result<String, String> {
        let file = p.get("path").and_then(Value::as_str).unwrap_or("").trim();
        if geek && (file.is_empty() || file.eq_ignore_ascii_case(GEEK_DATA_DIR)) {
            return Ok(GEEK_DATA_DIR.to_string());
        }
        let allowed = self
            .picked_files
            .lock()
            .ok()
            .is_some_and(|g| g.contains(&file.to_ascii_lowercase()));
        if !allowed || (geek && !file.to_ascii_lowercase().ends_with(".bak")) {
            return Err("请先通过 pickFile 选取导入文件".into());
        }
        Ok(file.to_string())
    }

    fn mutate(&mut self, method: &str, p: &Map<String, Value>) -> Result<Value, String> {
        let mut next = self.callbacks.get_state();
        let mut result = json!(true);
        match method {
            "saveGlassSettings" => {
                next.glass = patch_json(&next.glass, p, &["WindowX", "WindowY"])?;
            }
            "saveQuickSearchSettings" => {
                next.search = patch_json(&next.search, p, &["RecentOpened"])?;
                next.search.normalize();
                result = serde_json::to_value(&next.search).unwrap_or(Value::Null);
            }
            "saveUpdateSettings" => {
                next.update = patch_json(&next.update, p, &["LastCheckedUtc"])?;
                next.update.mirror_prefix =
                    UpdateLogic::normalize_mirror_prefix(&next.update.mirror_prefix, false)
                        .map_err(|e| e.to_string())?;
                next.update.normalize();
                result = serde_json::to_value(&next.update).unwrap_or(Value::Null);
            }
            "saveGestureSettings" => {
                next.gesture = patch_json(&next.gesture, p, &["Rules", "Templates"])?;
            }
            "saveLauncherSettings" => {
                next.launcher = patch_json(&next.launcher, p, &["Categories"])?;
            }
            "savePeekSettings" => {
                let updated: crate::core::models::PeekSettings = patch_json(&next.peek, p, &[])?;
                HotkeySpec::try_parse(&updated.trigger_hotkey)?;
                if updated.word_preview_mode != "fast" && updated.word_preview_mode != "office" {
                    return Err("Word 预览模式无效".into());
                }
                next.peek = updated.clone();
                result = serde_json::to_value(&updated).unwrap_or(Value::Null);
            }
            "commitGeekDeskImport" => {
                let file = self.resolve_import_path(p, true)?;
                let ow = p.get("overwrite").and_then(Value::as_bool).unwrap_or(false);
                let cache = IconCacheStore::new(&self.paths);
                let res = GeekDeskNrbfReader::import_into_state(&file, &mut next, &cache, ow)
                    .map_err(|e| e.to_string())?;
                result = serde_json::to_value(res).unwrap_or(Value::Null);
            }
            "importRightInkJson" => {
                let file = self.resolve_import_path(p, false)?;
                let ow = p.get("overwrite").and_then(Value::as_bool).unwrap_or(false);
                RightInkMigrator::import_into_state(&file, &mut next, ow).map_err(|e| e.to_string())?;
            }
            "importLegacySuite" => {
                let src = p.get("source").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
                let ow = p.get("overwrite").and_then(Value::as_bool).unwrap_or(false);
                let cache = IconCacheStore::new(&self.paths);
                if src == "rightdesk" {
                    let r = LegacySuiteMigrator::import_right_desk(Path::new(""), &mut next, Some(&cache), ow)
                        .map_err(|e| e.to_string())?;
                    result = serde_json::to_value(r).unwrap_or(Value::Null);
                } else if src == "rightpeek" {
                    let r = LegacySuiteMigrator::import_right_peek(Path::new(""), &mut next, ow)
                        .map_err(|e| e.to_string())?;
                    result = serde_json::to_value(r).unwrap_or(Value::Null);
                } else {
                    return Err(format!("不支持的迁移来源: {src}"));
                }
            }
            "saveGestureRule" => {
                let mut rule: GestureRule = serde_json::from_value(p.get("rule").cloned().unwrap_or(Value::Null))
                    .map_err(|e| e.to_string())?;
                if rule.id.trim().is_empty() {
                    rule.id = crate::core::models::new_id();
                }
                if rule.app.trim().is_empty() {
                    rule.app = "*".into();
                }
                if rule.action_type == GestureActionType::LAUNCH_APP {
                    let target_id = if rule.app_entry_id.trim().is_empty() {
                        &rule.action_value
                    } else {
                        &rule.app_entry_id
                    };
                    let a = find_app(&next, target_id)?;
                    rule.action_value = a.id.clone();
                    rule.app_entry_id = a.id.clone();
                }
                if rule.sign.trim().is_empty()
                    || !ShortcutParser::validate_action(&rule.action_type, &rule.action_value, &rule.app)
                {
                    return Err("手势或动作无效".into());
                }
                if next.gesture.rules.iter().any(|r| {
                    r.id != rule.id && r.sign == rule.sign && r.app.eq_ignore_ascii_case(&rule.app)
                }) {
                    return Err("同一程序已有该手势".into());
                }
                next.gesture.rules.retain(|r| r.id != rule.id);
                next.gesture.rules.push(rule.clone());
                if let Some(pts_v) = p.get("points") {
                    let data: Vec<f64> = serde_json::from_value(pts_v.clone()).map_err(|e| e.to_string())?;
                    let tpl = GestureTemplate { sign: rule.sign.clone(), data };
                    if !tpl.is_valid() {
                        return Err("轨迹数据无效".into());
                    }
                    next.gesture.templates.retain(|t| t.sign != rule.sign);
                    next.gesture.templates.push(tpl);
                }
                result = serde_json::to_value(&rule).unwrap_or(Value::Null);
            }
            "deleteGestureRule" => {
                let rid = p.get("ruleId").and_then(Value::as_str).ok_or("缺少 ruleId")?;
                let pos = next
                    .gesture
                    .rules
                    .iter()
                    .position(|r| r.id == rid)
                    .ok_or("找不到手势规则")?;
                next.gesture.rules.remove(pos);
            }
            "addAppFromPaths" => {
                let cat_id = p
                    .get("categoryId")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| next.launcher.last_category_id.clone());
                let paths: Vec<String> = serde_json::from_value(p.get("paths").cloned().unwrap_or(Value::Null))
                    .map_err(|e| e.to_string())?;
                let mut added = Vec::new();
                for fp in &paths {
                    added.push(build_entry_from_path(&self.paths, fp)?);
                }
                let cat = next
                    .launcher
                    .categories
                    .iter_mut()
                    .find(|c| c.id == cat_id)
                    .ok_or("找不到分类")?;
                cat.items.extend(added.iter().cloned());
                result = serde_json::to_value(&added).unwrap_or(Value::Null);
            }
            _ => return Err(format!("未知 RPC {method}")),
        }

        if next.launcher.categories.is_empty() {
            next.launcher.categories.push(CategoryItem {
                id: "default".into(),
                name: "常用".into(),
                ..Default::default()
            });
        }
        if !next.launcher.categories.iter().any(|c| c.id == next.launcher.last_category_id) {
            next.launcher.last_category_id = next.launcher.categories[0].id.clone();
        }
        next.normalize();
        self.callbacks.commit_state(next);
        Ok(result)
    }

    pub fn handle_window_msg(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_ERASEBKGND => {
                let rgb = self.neutral_bg();
                paint_solid_background(self.hwnd, HDC(wparam.0 as *mut _), rgb);
                Some(LRESULT(1))
            }
            WM_GETMINMAXINFO => {
                if lparam.0 != 0 {
                    let mmi = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
                    let s = get_scale_factor(self.hwnd);
                    let area = monitor_work_area_for_window(self.hwnd);
                    mmi.ptMinTrackSize.x = (720.0 * s).round() as i32;
                    mmi.ptMinTrackSize.y = (500.0 * s).round() as i32;
                    mmi.ptMaxTrackSize.x = ((area.right - area.left) as f64 * 0.96).floor() as i32;
                    mmi.ptMaxTrackSize.y = ((area.bottom - area.top) as f64 * 0.96).floor() as i32;
                }
                Some(LRESULT(0))
            }
            WM_ENTERSIZEMOVE => {
                self.resizing = true;
                Some(LRESULT(0))
            }
            WM_EXITSIZEMOVE => {
                let was_resizing = self.resizing;
                self.resizing = false;
                if was_resizing && self.visible {
                    self.apply_window_region();
                    self.sync_webview_bounds();
                    self.persist_bounds(true);
                }
                Some(LRESULT(0))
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
                self.sync_webview_bounds();
                if let Some(ref wv) = self.webview {
                    wv.normalize_zoom(self.hwnd, || {});
                }
                Some(LRESULT(0))
            }
            WM_SIZE => {
                self.sync_webview_bounds();
                self.apply_window_region();
                Some(LRESULT(0))
            }
            WM_ACTIVATE => {
                if (wparam.0 & 0xFFFF) == 0 && !self.callbacks.is_preview_mode() {
                    unsafe {
                        let _ = PostMessageW(self.hwnd, WM_SETTINGS_CHECK_BLUR, WPARAM(0), LPARAM(0));
                    }
                }
                Some(LRESULT(0))
            }
            WM_SETTINGS_CHECK_BLUR => {
                let fg = get_foreground_window();
                let _ = owns_window(self.hwnd, fg);
                Some(LRESULT(0))
            }
            WM_SETTINGS_RPC_READY => {
                if wparam.0 != 0 && (wparam.0 as u64) != self.wv_gen {
                    return Some(LRESULT(0));
                }
                if let Some(ref wv) = self.webview {
                    wv.normalize_zoom(self.hwnd, || {});
                }
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_READY_FALLBACK => {
                unsafe { let _ = KillTimer(self.hwnd, TIMER_READY_FALLBACK); }
                self.ready_timeout_elapsed = true;
                self.finish_ready_show();
                Some(LRESULT(0))
            }
            WM_CLOSE => {
                self.hide();
                Some(LRESULT(0))
            }
            WM_DESTROY => {
                self.release_webview();
                Some(LRESULT(0))
            }
            _ => None,
        }
    }
}

fn find_app(state: &AppState, id: &str) -> Result<AppEntry, String> {
    state
        .launcher
        .categories
        .iter()
        .flat_map(|c| c.items.iter())
        .find(|a| a.id == id)
        .cloned()
        .ok_or_else(|| "找不到应用".to_string())
}

pub fn build_entry_from_path(paths: &AppPaths, path: &str) -> Result<AppEntry, String> {
    let p = Path::new(path);
    if !p.exists() {
        return Err("目标文件或文件夹不存在".into());
    }
    let is_dir = p.is_dir();
    let ext = p
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| format!(".{}", s.to_ascii_lowercase()))
        .unwrap_or_default();
    let strip_ext = !is_dir && matches!(ext.as_str(), ".exe" | ".lnk" | ".url");
    let name = if strip_ext { p.file_stem() } else { p.file_name() }
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(path)
        .to_string();

    let mut entry = AppEntry {
        id: crate::core::models::new_id(),
        name,
        target_path: path.to_string(),
        created_utc: Some(chrono::Utc::now()),
        ..Default::default()
    };
    if !is_dir && ext == ".lnk" {
        entry.lnk_path = path.to_string();
        if let Ok(info) = read_shortcut(p) {
            if !info.target_path.is_empty() {
                entry.target_path = info.target_path;
            }
            entry.arguments = info.arguments;
            entry.working_directory = info.working_directory;
        }
    }
    let cache = IconCacheStore::new(paths);
    let extractor = ShellIconExtractor::new(cache);
    if let Some((hash, _)) = extractor.extract_best_icon_png(path) {
        entry.icon_hash = hash;
    }
    Ok(entry)
}

fn patch_json<T: serde::Serialize + serde::de::DeserializeOwned>(
    value: &T,
    fields: &Map<String, Value>,
    omit: &[&str],
) -> Result<T, String> {
    let mut base = serde_json::to_value(value).map_err(|e| e.to_string())?;
    let Some(obj) = base.as_object_mut() else {
        return Err("内部状态序列化错误".into());
    };
    for (k, v) in fields {
        if obj.contains_key(k) && !omit.contains(&k.as_str()) {
            obj.insert(k.clone(), v.clone());
        }
    }
    serde_json::from_value(base).map_err(|e| e.to_string())
}
