use crate::core::cad_parser::CadPreviewParser;
use crate::core::docx_parser::DocxFastParser;
use crate::core::file_types::{
    FileTypeClassifier, FolderInspector, PreviewKind, SiblingNavigator, WindowSizePlanner,
};
use crate::core::hotkey::HotkeySpec;
use crate::core::icon_cache::IconCacheStore;
use crate::core::models::AppState;
use crate::core::paths::AppPaths;
use crate::core::text_reader::TextEncodingReader;
use crate::host::resources::Lite2allsResources;
use crate::host::webview::{
    set_resource_response_from_resp, CoreWebView2Color, WebMessageInfo, WebViewHost,
};
use crate::native::backdrop::ScreenRect;
use crate::native::explorer::{
    get_selection_context, get_view_ordered_paths, select_path_in_explorer_if_current,
    step_in_explorer_view_with_status,
};
use crate::native::icons::{has_per_file_icon, ShellIconExtractor};
use crate::native::office::OfficePreviewHost;
use crate::native::range_stream::RANGE_LIMIT;
use crate::native::startup::{get_status as get_startup_status, set_enabled as set_startup_enabled, StartupStatus};
use crate::native::win32::{
    bring_to_front, dwm_flush, get_cursor_pos, get_foreground_window, get_module_handle,
    get_scale_factor, get_scale_factor_for_point, get_window_rect, monitor_bounds_for_window,
    monitor_work_area_for_point, monitor_work_area_for_window, neutral_bg_rgb, open_with_default,
    owns_window, paint_solid_background, reveal_in_explorer, set_clipboard_text,
    set_rounded_region, set_topmost, to_wide_null,
};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{ClientToScreen, HDC};
use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GetClientRect, PostMessageW, RegisterClassW, SendMessageW, SetWindowPos,
    ShowWindow, CS_DROPSHADOW, MINMAXINFO, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE,
    SW_SHOW, SW_SHOWNOACTIVATE, WM_ACTIVATE, WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_ENTERSIZEMOVE,
    WM_ERASEBKGND, WM_EXITSIZEMOVE, WM_GETMINMAXINFO, WM_SIZE, WM_SYSCOMMAND, WNDCLASSW,
    WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

pub const WM_PEEK_NAV_DONE: u32 = 0x8000 + 221;
pub const WM_PEEK_CHECK_BLUR: u32 = 0x8000 + 222;
const PEEK_CLASS: &str = "Lite2allsRust.Peek";
const OFFICE_CLASS: &str = "Lite2allsRust.OfficeOverlay";

pub trait PeekCallbacks: Send + Sync {
    fn get_state(&self) -> AppState;
    fn commit_state(&self, next: AppState);
    fn open_main_settings(&self, section: &str);
    fn set_peek_showing(&self, showing: bool);
    fn set_peek_suppressed(&self, suppressed: bool);
    fn set_peek_arrows(&self, allow: bool, input_focused: bool);
    fn set_hotkey_recording(&self, active: bool);
    fn report(&self, msg: &str);
    fn quit(&self);
    fn is_preview_mode(&self) -> bool;
}

pub struct PeekHost {
    pub hwnd: HWND,
    pub office_hwnd: HWND,
    pub paths: AppPaths,
    pub resources: Arc<Lite2allsResources>,
    pub webview: Option<WebViewHost>,
    pub office: OfficePreviewHost,
    pub visible: bool,
    pub loaded: bool,
    pub wv_creating: bool,
    wv_gen: u64,
    preview_gen: u64,
    last_hidden_at: Option<Instant>,
    sync_seq: Arc<AtomicU64>,
    pub pinned: bool,
    pub suppressed: bool,
    pub resizing: bool,
    pub maximized: bool,
    user_resized_this_session: bool,
    restore_bounds: Option<RECT>,
    office_loaded_path: Option<String>,
    office_stage_logical: Option<(f64, f64, f64, f64)>,
    pub last_path: Option<String>,
    pub(crate) source_hwnd: Option<(HWND, bool)>,
    navigator: SiblingNavigator,
    current_payload: Option<Value>,
    ext_icon_cache: Mutex<HashMap<String, String>>,
    drag_active: bool,
    drag_start: (i32, i32, i32, i32),
    callbacks: Arc<dyn PeekCallbacks>,
}

impl PeekHost {
    pub fn create(
        paths: AppPaths,
        resources: Arc<Lite2allsResources>,
        callbacks: Arc<dyn PeekCallbacks>,
        wnd_proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
        office_proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
    ) -> Self {
        let cls_w = to_wide_null(PEEK_CLASS);
        let off_w = to_wide_null(OFFICE_CLASS);
        let hinst = get_module_handle();
        unsafe {
            let _ = RegisterClassW(&WNDCLASSW {
                style: CS_DROPSHADOW,
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: PCWSTR(cls_w.as_ptr()),
                ..Default::default()
            });
            let _ = RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(office_proc),
                hInstance: hinst.into(),
                lpszClassName: PCWSTR(off_w.as_ptr()),
                ..Default::default()
            });
        }
        let st = callbacks.get_state();
        let cursor = get_cursor_pos();
        let wa = monitor_work_area_for_point(cursor);
        let scale = get_scale_factor_for_point(cursor);
        let w = ((st.glass.peek_width as f64 * scale).round() as i32)
            .clamp((WindowSizePlanner::MIN_LOGICAL_WIDTH as f64 * scale).round() as i32, (wa.right - wa.left).max(480));
        let h = ((st.glass.peek_height as f64 * scale).round() as i32)
            .clamp((WindowSizePlanner::MIN_LOGICAL_HEIGHT as f64 * scale).round() as i32, (wa.bottom - wa.top).max(360));
        let x = wa.left + ((wa.right - wa.left - w) / 2).max(0);
        let y = wa.top + ((wa.bottom - wa.top - h) / 2).max(0);
        let title = to_wide_null("Lite2alls 快览");
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                PCWSTR(cls_w.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
                x,
                y,
                w,
                h,
                HWND::default(),
                None,
                hinst,
                None,
            )
            .unwrap_or_default()
        };
        // Owned top-level WS_POPUP overlay matching C# OfficeOverlayForm (avoids z-order clash with WebView2 child HWND).
        let office_hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                PCWSTR(off_w.as_ptr()),
                PCWSTR::null(),
                WS_POPUP | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
                0,
                0,
                1,
                1,
                hwnd,
                None,
                hinst,
                None,
            )
            .unwrap_or_default()
        };
        Self {
            hwnd,
            office_hwnd,
            paths,
            resources,
            webview: None,
            office: OfficePreviewHost::new(),
            visible: false,
            loaded: false,
            wv_creating: false,
            wv_gen: 0,
            preview_gen: 0,
            last_hidden_at: None,
            sync_seq: Arc::new(AtomicU64::new(0)),
            pinned: st.peek.pin_by_default,
            suppressed: false,
            resizing: false,
            maximized: false,
            user_resized_this_session: false,
            restore_bounds: None,
            office_loaded_path: None,
            office_stage_logical: None,
            last_path: None,
            source_hwnd: None,
            navigator: SiblingNavigator::new(None),
            current_payload: None,
            ext_icon_cache: Mutex::new(HashMap::new()),
            drag_active: false,
            drag_start: (0, 0, 0, 0),
            callbacks,
        }
    }

    fn neutral_bg(&self) -> (u8, u8, u8) {
        let st = self.callbacks.get_state();
        neutral_bg_rgb(&st.glass.appearance)
    }

    pub fn apply_window_region(&self) {
        if let Some(rc) = get_window_rect(self.hwnd) {
            let st = self.callbacks.get_state();
            let scale = get_scale_factor(self.hwnd);
            let w = rc.right - rc.left;
            let h = rc.bottom - rc.top;
            let mut r = ((st.glass.corner_radius as f64 * scale).round() as i32).min(w.min(h) / 2);
            if self.maximized {
                r = r.min((12.0 * scale).round() as i32);
            }
            set_rounded_region(self.hwnd, w, h, r.max(0));
        }
    }

    pub fn release_webview(&mut self) {
        self.reset_office();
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
        let self_ptr = self as *mut PeekHost;
        let rgb = self.neutral_bg();
        let bg = CoreWebView2Color { a: 255, r: rgb.0, g: rgb.1, b: rgb.2 };
        let res = WebViewHost::create(
            hwnd,
            &wv_dir,
            "https://lite2alls.local/peek.html",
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
                            let _ = PostMessageW(hwnd, WM_PEEK_NAV_DONE, WPARAM(expected_gen as usize), LPARAM(0));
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
                    if !(*self_ptr).visible {
                        if let Some(ref w) = (*self_ptr).webview {
                            w.set_visible(false);
                        }
                    }
                },
                Err(err) => unsafe {
                    if (*self_ptr).wv_gen == expected_gen {
                        (*self_ptr).wv_creating = false;
                    }
                    (*self_ptr).callbacks.report(&format!("快览 WebView2 初始化失败: {err}"));
                },
            },
        );
        if let Err(err) = res {
            self.wv_creating = false;
            self.callbacks.report(&format!("快览 WebView2 初始化失败: {err}"));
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

    pub fn reset_office(&mut self) {
        self.office_loaded_path = None;
        self.office_stage_logical = None;
        self.office.unload();
        unsafe {
            let _ = ShowWindow(self.office_hwnd, SW_HIDE);
        }
    }

    fn sync_office_overlay(&mut self) -> Value {
        let Some((x, y, w, h)) = self.office_stage_logical else {
            self.reset_office();
            return json!({ "Ok": true, "ErrorCode": "", "ErrorMessage": "" });
        };
        if !self.visible || self.suppressed || w <= 2.0 || h <= 2.0 {
            self.office.unload();
            self.office_loaded_path = None;
            unsafe {
                let _ = ShowWindow(self.office_hwnd, SW_HIDE);
            }
            return json!({ "Ok": true, "ErrorCode": "", "ErrorMessage": "" });
        }
        let Some(path) = self.last_path.clone() else {
            return json!({ "Ok": true, "ErrorCode": "", "ErrorMessage": "" });
        };
        let scale = get_scale_factor(self.hwnd);
        let mut pt = POINT {
            x: (x * scale).round() as i32,
            y: (y * scale).round() as i32,
        };
        let pw = ((w * scale).round() as i32).max(1);
        let ph = ((h * scale).round() as i32).max(1);
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut pt);
            let _ = SetWindowPos(self.office_hwnd, HWND::default(), pt.x, pt.y, pw, ph, SWP_NOACTIVATE | SWP_NOZORDER);
            let _ = ShowWindow(self.office_hwnd, SW_SHOWNOACTIVATE);
        }
        let res = if self.office_loaded_path.as_deref() == Some(path.as_str()) {
            self.office.resize(pw, ph)
        } else {
            let r = self.office.preview(Path::new(&path), self.office_hwnd, pw, ph);
            if r.ok {
                self.office_loaded_path = Some(path);
            } else {
                unsafe {
                    let _ = ShowWindow(self.office_hwnd, SW_HIDE);
                }
                self.office_loaded_path = None;
                self.office_stage_logical = None;
                let err_json = json!({ "Ok": false, "ErrorCode": r.error_code, "ErrorMessage": r.error_message });
                if self.loaded {
                    self.post(&json!({ "type": "officeError", "data": err_json }));
                }
            }
            r
        };
        json!({ "Ok": res.ok, "ErrorCode": res.error_code, "ErrorMessage": res.error_message })
    }

    pub fn sync_settings(&mut self) {
        let rgb = self.neutral_bg();
        if let Some(ref wv) = self.webview {
            wv.set_background_color(CoreWebView2Color { a: 255, r: rgb.0, g: rgb.1, b: rgb.2 });
        }
        let st = self.callbacks.get_state();
        if !self.visible {
            self.pinned = st.peek.pin_by_default;
        }
        self.apply_window_region();
        if self.loaded {
            self.post(&json!({ "type": "settingsChanged", "data": self.settings_payload() }));
        }
    }

    pub fn settings_payload(&self) -> Value {
        let st = self.callbacks.get_state();
        json!({
            "Enabled": st.peek.enabled,
            "TriggerHotkey": st.peek.trigger_hotkey,
            "WordPreviewMode": st.peek.word_preview_mode,
            "CloseOnBlur": st.peek.close_on_blur,
            "PinByDefault": st.peek.pin_by_default,
            "EnableArrowNavigation": st.peek.enable_arrow_navigation,
            "AutoSizeByContent": st.peek.auto_size_by_content,
            "HtmlDefaultRendered": st.peek.html_default_rendered,
            "MaxTextPreviewBytes": st.peek.max_text_preview_bytes,
            "Glass": st.glass
        })
    }

    fn backdrop_info(&self) -> Value {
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
            if self.loaded {
                self.post(&json!({ "type": "backdropChanged", "data": self.backdrop_info() }));
            }
        }
    }

    pub fn state_payload(&self) -> Value {
        let st = if self.callbacks.is_preview_mode() {
            StartupStatus::default()
        } else {
            get_startup_status()
        };
        json!({
            "settings": self.settings_payload(),
            "current": self.current_payload,
            "backdrop": self.backdrop_info(),
            "startup": { "registered": st.registered, "disabled": st.disabled_by_windows, "enabled": st.enabled, "command": "" },
            "preview": self.callbacks.is_preview_mode(),
            "settingsOpen": self.suppressed,
            "captureExcluded": false,
            "hookActive": true,
            "pinned": self.pinned,
            "scale": get_scale_factor(self.hwnd)
        })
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

    pub fn open_from_explorer(&mut self, explorer_hwnd: HWND, is_desktop: bool) {
        if let Some(ctx) = get_selection_context(explorer_hwnd, is_desktop) {
            self.source_hwnd = Some((explorer_hwnd, is_desktop));
            let _ = self.open_file(&ctx.selected_path, None, ctx.ordered_paths.as_deref(), false);
        }
    }

    pub fn open_from_search(
        &mut self,
        path: &str,
        explorer_source: Option<(HWND, bool)>,
    ) -> Result<Value, String> {
        self.sync_seq.fetch_add(1, Ordering::AcqRel);
        let ordered = explorer_source.and_then(|(hwnd, is_desktop)| {
            let parent = Path::new(path).parent().and_then(Path::to_str);
            get_view_ordered_paths(hwnd, is_desktop, parent)
        });
        let previous_source = std::mem::replace(&mut self.source_hwnd, explorer_source);
        let result = self.open_file(path, None, ordered.as_deref(), false);
        if result.is_ok() {
            self.sync_explorer_selection(path.to_owned());
        } else {
            self.source_hwnd = previous_source;
        }
        result
    }

    pub fn open_file(
        &mut self,
        path: &str,
        word_mode: Option<&str>,
        ordered_siblings: Option<&[String]>,
        keep_order: bool,
    ) -> Result<Value, String> {
        if !keep_order || self.last_path.as_deref() != Some(path) {
            self.sync_seq.fetch_add(1, Ordering::AcqRel);
        }
        let p = Path::new(path);
        if !p.exists() {
            return Err(format!("文件或目录不存在: {path}"));
        }
        let st = self.callbacks.get_state();
        let mode = word_mode.unwrap_or(&st.peek.word_preview_mode);
        let limit = (st.peek.max_text_preview_bytes as usize).min(RANGE_LIMIT as usize);
        let mut meta = FileTypeClassifier::classify(path);
        let is_folder = meta.kind == PreviewKind::FOLDER;
        if let Ok(fs_meta) = fs::metadata(p) {
            if !is_folder {
                meta.size = fs_meta.len();
            }
            if let Ok(mt) = fs_meta.modified() {
                meta.modified_utc = Some(chrono::DateTime::<chrono::Utc>::from(mt));
            }
        }
        let use_office = meta.kind == PreviewKind::OFFICE_NATIVE
            || (meta.kind == PreviewKind::WORD_DOCX && mode == "office");

        let mut text_val = Value::Null;
        let mut folder_val = Value::Null;
        let mut docx_val = Value::Null;
        let mut cad_val = Value::Null;

        match meta.kind.as_ref() {
            PreviewKind::TEXT_CODE | PreviewKind::MARKDOWN => {
                if let Ok(res) = TextEncodingReader::read_chunk(p, 0, limit) {
                    text_val = serde_json::to_value(res).unwrap_or(Value::Null);
                }
            }
            PreviewKind::HTML => {
                if let Ok(res) = TextEncodingReader::read_chunk(p, 0, limit.max(2_097_152)) {
                    text_val = serde_json::to_value(res).unwrap_or(Value::Null);
                }
            }
            PreviewKind::WORD_DOCX => {
                if !use_office {
                    if let Ok(res) = DocxFastParser::parse(p) {
                        docx_val = serde_json::to_value(res).unwrap_or(Value::Null);
                    }
                }
            }
            PreviewKind::FOLDER => {
                let res = FolderInspector::inspect_direct(p, "name", false, FolderInspector::DEFAULT_MAX_ITEMS);
                folder_val = serde_json::to_value(res).unwrap_or(Value::Null);
            }
            PreviewKind::CAD => {
                let res = CadPreviewParser::parse(p);
                cad_val = serde_json::to_value(res).unwrap_or(Value::Null);
                if meta.extension.eq_ignore_ascii_case(".dxf") {
                    if let Ok(t) = TextEncodingReader::read_chunk(p, 0, limit.min(524_288)) {
                        text_val = serde_json::to_value(t).unwrap_or(Value::Null);
                    }
                }
            }
            _ => {}
        }

        let icon = self.resolve_icon_url(path, &meta.extension, is_folder);
        let (token, url) = if !is_folder {
            let tok = self.resources.files.issue(p).map_err(|e| e.to_string())?;
            let prefix = if meta.kind == PreviewKind::HTML { "/__html?token=" } else { "/__file?token=" };
            (Some(tok.clone()), Some(format!("{prefix}{tok}")))
        } else {
            self.resources.files.revoke();
            (None, None)
        };

        let nav = if let Some(list) = ordered_siblings.filter(|l| !l.is_empty()) {
            let refs: Vec<&Path> = list.iter().map(|s| Path::new(s.as_str())).collect();
            self.navigator.sync_with_ordered_paths(p, is_folder, &refs)
        } else if keep_order {
            self.navigator.try_select_existing(p, is_folder).or_else(|| {
                if is_folder {
                    self.navigator.sync_to_directory(p)
                } else {
                    self.navigator.sync_to_file(p)
                }
            })
        } else if is_folder {
            self.navigator.sync_to_directory(p)
        } else {
            self.navigator.sync_to_file(p)
        };
        self.callbacks
            .set_peek_arrows(nav.as_ref().is_some_and(|n| n.total > 1), false);

        let parent_path = p.parent().map(|d| d.to_string_lossy().to_string());
        let payload = json!({
            "metadata": meta,
            "token": token,
            "url": url,
            "icon": icon,
            "wordMode": mode,
            "parentPath": parent_path,
            "text": text_val,
            "folder": folder_val,
            "docx": docx_val,
            "cad": cad_val,
            "nav": nav,
            "useOffice": use_office
        });

        self.reset_office();
        self.preview_gen = self.preview_gen.wrapping_add(1);
        self.current_payload = Some(payload.clone());
        self.last_path = Some(path.to_string());
        self.last_hidden_at = None;

        let target_pt = if self.visible {
            get_window_rect(self.hwnd)
                .map(|r| POINT { x: r.left + (r.right - r.left) / 2, y: r.top + (r.bottom - r.top) / 2 })
                .unwrap_or_else(get_cursor_pos)
        } else {
            get_cursor_pos()
        };
        let wa = monitor_work_area_for_point(target_pt);
        let scale = get_scale_factor_for_point(target_pt);
        let wa_w = (wa.right - wa.left).max(480);
        let wa_h = (wa.bottom - wa.top).max(360);

        if !self.user_resized_this_session && !self.maximized {
            let (lw, lh) = if st.peek.auto_size_by_content {
                let (media_w, media_h) = if meta.kind == PreviewKind::IMAGE {
                    WindowSizePlanner::try_read_image_dimensions(p).unwrap_or((0, 0))
                } else {
                    (0, 0)
                };
                WindowSizePlanner::compute_size(
                    &meta.kind,
                    media_w,
                    media_h,
                    (wa_w, wa_h),
                    scale,
                    Some(&st.glass),
                    true,
                )
            } else {
                (
                    st.glass.peek_width.max(WindowSizePlanner::MIN_LOGICAL_WIDTH),
                    st.glass.peek_height.max(WindowSizePlanner::MIN_LOGICAL_HEIGHT),
                )
            };
            let pw = ((lw as f64 * scale).round() as i32).min(wa_w);
            let ph = ((lh as f64 * scale).round() as i32).min(wa_h);
            let (cx, cy) = if self.visible {
                (target_pt.x, target_pt.y)
            } else {
                (wa.left + wa_w / 2, wa.top + wa_h / 2)
            };
            let x = (cx - pw / 2).clamp(wa.left, (wa.right - pw).max(wa.left));
            let y = (cy - ph / 2).clamp(wa.top, (wa.bottom - ph).max(wa.top));
            unsafe {
                let _ = SetWindowPos(self.hwnd, HWND::default(), x, y, pw, ph, SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
        self.apply_window_region();

        if !self.visible {
            self.capture_monitor_backdrop();
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOW);
            }
            self.visible = true;
            self.callbacks.set_peek_showing(true);
        } else {
            self.slice_backdrop();
        }
        if !self.callbacks.is_preview_mode() {
            bring_to_front(self.hwnd, self.pinned);
        }
        self.sync_webview_bounds();
        // Critical fix: always restore WebView2 visibility and focus after hide().
        if let Some(ref wv) = self.webview {
            wv.set_visible(true);
            wv.move_focus();
        }
        if self.loaded {
            self.post(&json!({ "type": "previewChanged", "data": payload }));
            self.post(&json!({ "type": "viewChanged", "data": { "settingsOpen": self.suppressed } }));
            self.post(&json!({ "type": "backdropChanged", "data": self.backdrop_info() }));
        }
        Ok(payload)
    }

    fn resolve_icon_url(&self, path: &str, ext: &str, is_folder: bool) -> Option<String> {
        let cache_by_ext = !is_folder && !ext.is_empty() && !has_per_file_icon(ext);
        if cache_by_ext {
            if let Ok(g) = self.ext_icon_cache.lock() {
                if let Some(id) = g.get(&ext.to_ascii_lowercase()) {
                    if self.paths.icons_dir.join(format!("{id}.png")).is_file() {
                        return Some(format!("/icons/{id}.png"));
                    }
                }
            }
        }
        let extractor = ShellIconExtractor::new(IconCacheStore::new(&self.paths));
        if let Some((hash, _)) = extractor.extract_best_icon_png(path) {
            if cache_by_ext {
                if let Ok(mut g) = self.ext_icon_cache.lock() {
                    g.insert(ext.to_ascii_lowercase(), hash.clone());
                }
            }
            return Some(format!("/icons/{hash}.png"));
        }
        None
    }

    pub fn hide(&mut self) {
        self.reset_office();
        self.resources.files.revoke();
        self.preview_gen = self.preview_gen.wrapping_add(1);
        self.sync_seq.fetch_add(1, Ordering::AcqRel);
        self.current_payload = None;
        self.drag_active = false;
        self.resizing = false;
        self.maximized = false;
        self.user_resized_this_session = false;
        self.suppressed = false;
        self.callbacks.set_peek_suppressed(false);
        self.callbacks.set_peek_arrows(false, false);
        if self.loaded {
            self.post(&json!({ "type": "hidden", "data": Value::Null }));
        }
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        self.visible = false;
        self.last_hidden_at = Some(Instant::now());
        self.callbacks.set_peek_showing(false);
        self.resources.capture.clear_screen_snapshot();
        if let Some(ref wv) = self.webview {
            wv.set_visible(false);
        }
    }

    pub fn step_sibling(&mut self, delta: i32) -> Result<Value, String> {
        if !self.visible || delta == 0 {
            return Ok(json!(false));
        }
        let mut explorer_step = None;
        if !self.navigator.is_custom_order() {
            if let (Some((hwnd, is_desktop)), Some(current)) = (self.source_hwnd, &self.last_path) {
                let directory = Path::new(current).is_dir();
                explorer_step =
                    step_in_explorer_view_with_status(hwnd, is_desktop, current, directory, delta);
            }
        }
        let Some(next) = explorer_step.unwrap_or_else(|| {
            self.navigator
                .step(delta)
                .map(|p| p.to_string_lossy().into_owned())
        }) else {
            return Ok(json!(false));
        };
        let result = self.open_file(&next, None, None, true)?;
        self.sync_explorer_selection(next);
        Ok(result)
    }

    fn sync_explorer_selection(&self, path: String) {
        let Some((hwnd, is_desktop)) = self.source_hwnd else {
            return;
        };
        let seq = self.sync_seq.load(Ordering::Acquire);
        let sync_seq = self.sync_seq.clone();
        let raw = hwnd.0 as isize;
        let _ = std::thread::Builder::new()
            .name("Lite2alls.PeekSync".into())
            .spawn(move || {
                select_path_in_explorer_if_current(
                    HWND(raw as *mut _), is_desktop, &path, &sync_seq, seq,
                );
            });
    }

    pub fn post(&self, v: &Value) {
        if let Some(ref wv) = self.webview {
            wv.post_json(&v.to_string());
        }
    }

    pub fn handle_rpc(&mut self, msg: WebMessageInfo) {
        if !Lite2allsResources::trusted_page(&msg.source, "/peek.html") {
            return;
        }
        let Ok(req) = serde_json::from_str::<Value>(&msg.json) else {
            return;
        };
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let method = req.get("method").and_then(Value::as_str).unwrap_or("");
        let params = req.get("params").and_then(Value::as_object).cloned().unwrap_or_default();

        // NOTE: Peek frontend expects { id, ok, result } (different from launcher's `data`!)
        let resp = match self.dispatch_rpc(method, &params) {
            Ok(result) => json!({ "id": id, "ok": true, "result": result }),
            Err(err) => {
                self.callbacks.report(&format!("Peek RPC {method}: {err}"));
                json!({ "id": id, "ok": false, "error": err })
            }
        };
        self.post(&resp);
    }

    fn dispatch_rpc(&mut self, method: &str, p: &Map<String, Value>) -> Result<Value, String> {
        let req_str = |k: &str| {
            p.get(k)
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| format!("缺少字段 {k}"))
        };
        let flag = |k: &str| p.get(k).and_then(Value::as_bool).unwrap_or(false);
        let num = |k: &str| p.get(k).and_then(Value::as_f64).ok_or_else(|| format!("缺少数值 {k}"));

        match method {
            "getState" => Ok(self.state_payload()),
            "previewPath" => {
                let path = req_str("path")?;
                let wm = p.get("wordMode").and_then(Value::as_str);
                let ordered = p.get("orderedPaths").and_then(Value::as_array).map(|paths| {
                    paths
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                });
                let ordered = ordered.as_deref().filter(|paths| !paths.is_empty());
                let result = self.open_file(&path, wm, ordered, false)?;
                self.source_hwnd = None;
                Ok(result)
            }
            "setWordPreviewMode" => {
                let mode = req_str("mode")?;
                let cur = self.last_path.clone().ok_or("没有预览目标")?;
                self.open_file(&cur, Some(&mode), None, true)
            }
            "loadMoreText" => {
                let token = req_str("token")?;
                let resolved = self.resources.files.resolve(&token).ok_or("无效文本令牌")?;
                let offset = p.get("offset").and_then(Value::as_u64).ok_or("缺少 offset")?;
                let st = self.callbacks.get_state();
                let size = (st.peek.max_text_preview_bytes as usize).min(RANGE_LIMIT as usize);
                let text = TextEncodingReader::read_chunk(&resolved, offset, size).map_err(|e| e.to_string())?;
                Ok(serde_json::to_value(text).unwrap_or(Value::Null))
            }
            "listFolder" => {
                let folder = req_str("path")?;
                let sort = req_str("sortBy")?;
                let desc = flag("desc");
                let listing = FolderInspector::inspect_direct(
                    folder,
                    &sort,
                    desc,
                    FolderInspector::DEFAULT_MAX_ITEMS,
                );
                Ok(serde_json::to_value(listing).unwrap_or(Value::Null))
            }
            "computeFolderStats" => {
                let path = req_str("path")?;
                let req_id = req_str("requestId")?;
                let hwnd_raw = self.hwnd.0 as isize;
                let _ = hwnd_raw;
                if let Ok(stats) = FolderInspector::compute_stats(&path, || false, FolderInspector::DEFAULT_MAX_ENTRIES) {
                    self.post(&json!({ "type": "folderStats", "data": { "requestId": req_id, "path": path, "stats": stats } }));
                }
                Ok(json!(true))
            }
            "updateOfficeRect" => {
                if !self.visible || self.suppressed {
                    return Ok(json!({ "Ok": true, "ErrorCode": "", "ErrorMessage": "" }));
                }
                let x = num("x")?;
                let y = num("y")?;
                let w = num("width")?;
                let h = num("height")?;
                let vis = flag("visible");
                self.office_stage_logical = if vis && w > 2.0 && h > 2.0 {
                    Some((x, y, w, h))
                } else {
                    None
                };
                Ok(self.sync_office_overlay())
            }
            "setOverlaySuppressed" => {
                let s = flag("suppressed");
                self.suppressed = s;
                self.callbacks.set_peek_suppressed(s);
                if s {
                    self.reset_office();
                }
                Ok(json!(true))
            }
            "setArrowCapture" => {
                self.callbacks.set_peek_arrows(flag("allow"), flag("inputFocused"));
                Ok(json!(true))
            }
            "setRecordingHotkey" => {
                self.callbacks.set_hotkey_recording(flag("active"));
                Ok(json!(true))
            }
            "saveSettings" => {
                let mut st = self.callbacks.get_state();
                if let Some(g) = p.get("Glass").and_then(Value::as_object) {
                    let mut gv = serde_json::to_value(&st.glass).map_err(|e| e.to_string())?;
                    if let Some(go) = gv.as_object_mut() {
                        for (k, v) in g {
                            if go.contains_key(k) {
                                go.insert(k.clone(), v.clone());
                            }
                        }
                    }
                    st.glass = serde_json::from_value(gv).map_err(|e| e.to_string())?;
                }
                let mut pv = serde_json::to_value(&st.peek).map_err(|e| e.to_string())?;
                if let Some(po) = pv.as_object_mut() {
                    for (k, v) in p {
                        if k != "Glass" && po.contains_key(k) {
                            po.insert(k.clone(), v.clone());
                        }
                    }
                }
                st.peek = serde_json::from_value(pv).map_err(|e| e.to_string())?;
                HotkeySpec::try_parse(&st.peek.trigger_hotkey)?;
                st.normalize();
                self.callbacks.commit_state(st);
                Ok(self.settings_payload())
            }
            "getStartupStatus" => {
                let st = if self.callbacks.is_preview_mode() {
                    StartupStatus::default()
                } else {
                    get_startup_status()
                };
                Ok(json!({ "registered": st.registered, "disabled": st.disabled_by_windows, "enabled": st.enabled, "command": "" }))
            }
            "setStartupEnabled" => {
                let en = flag("enabled");
                let st = set_startup_enabled(en)?;
                Ok(json!({ "registered": st.registered, "disabled": st.disabled_by_windows, "enabled": st.enabled, "command": "" }))
            }
            "openMainSettings" => {
                self.callbacks.open_main_settings("quickpeek");
                Ok(json!(true))
            }
            "copyText" => {
                set_clipboard_text(&req_str("text")?)?;
                Ok(json!(true))
            }
            "openLogFolder" => {
                let _ = fs::create_dir_all(&self.paths.logs_dir);
                open_with_default(&self.paths.logs_dir.to_string_lossy())?;
                Ok(json!(true))
            }
            "openWithDefault" => {
                let cur = self.last_path.clone().ok_or("没有预览目标")?;
                open_with_default(&cur)?;
                Ok(json!(true))
            }
            "revealInExplorer" => {
                let cur = self.last_path.clone().ok_or("没有预览目标")?;
                reveal_in_explorer(&cur)?;
                Ok(json!(true))
            }
            "logClientError" => {
                self.callbacks.report(&req_str("message").unwrap_or_default());
                Ok(json!(true))
            }
            "refreshBackdrop" => Ok(self.refresh_backdrop()),
            "setPinned" => {
                self.pinned = flag("pinned");
                set_topmost(self.hwnd, self.pinned);
                Ok(json!(self.pinned))
            }
            "beginDrag" => {
                let pt = get_cursor_pos();
                if let Some(rc) = get_window_rect(self.hwnd) {
                    self.drag_active = true;
                    self.drag_start = (pt.x, pt.y, rc.left, rc.top);
                }
                Ok(json!(true))
            }
            "dragMove" => {
                if self.drag_active {
                    self.maximized = false;
                    let pt = get_cursor_pos();
                    let nx = self.drag_start.2 + (pt.x - self.drag_start.0);
                    let ny = self.drag_start.3 + (pt.y - self.drag_start.1);
                    unsafe {
                        let _ = SetWindowPos(self.hwnd, HWND::default(), nx, ny, 0, 0, SWP_NOZORDER | SWP_NOSIZE);
                    }
                    if let Some(ref wv) = self.webview {
                        wv.notify_parent_position_changed();
                    }
                    if self.office_stage_logical.is_some() {
                        let _ = self.sync_office_overlay();
                    }
                }
                Ok(json!(true))
            }
            "endDrag" => {
                self.drag_active = false;
                Ok(json!(true))
            }
            "navigateSibling" => {
                let delta = p.get("delta").and_then(Value::as_i64).ok_or("缺少 delta")? as i32;
                if delta != -1 && delta != 1 {
                    return Err("delta 必须为 -1 或 1".into());
                }
                self.step_sibling(delta)
            }
            "beginResize" => {
                let edge = req_str("edge")?;
                let dir = match edge.as_str() {
                    "w" | "left" => 1usize,
                    "e" | "right" => 2,
                    "n" | "top" => 3,
                    "nw" | "top-left" => 4,
                    "ne" | "top-right" => 5,
                    "s" | "bottom" => 6,
                    "sw" | "bottom-left" => 7,
                    "se" | "bottom-right" => 8,
                    _ => return Ok(json!(true)),
                };
                self.maximized = false;
                self.resizing = true;
                unsafe {
                    let _ = ReleaseCapture();
                    let _ = SendMessageW(self.hwnd, WM_SYSCOMMAND, WPARAM(0xF000 + dir), LPARAM(0));
                }
                Ok(json!(true))
            }
            "toggleMaximize" => {
                let area = monitor_work_area_for_window(self.hwnd);
                if !self.maximized {
                    self.restore_bounds = get_window_rect(self.hwnd);
                    let aw = (area.right - area.left).max(480);
                    let ah = (area.bottom - area.top).max(360);
                    let pad_x = ((aw as f64 * 0.03).round() as i32).max(12);
                    let pad_y = ((ah as f64 * 0.03).round() as i32).max(12);
                    let w = (aw - pad_x * 2).max(480).min(aw);
                    let h = (ah - pad_y * 2).max(360).min(ah);
                    unsafe {
                        let _ = SetWindowPos(self.hwnd, HWND::default(), area.left + pad_x, area.top + pad_y, w, h, SWP_NOZORDER);
                    }
                    self.maximized = true;
                } else {
                    self.maximized = false;
                    if let Some(rc) = self.restore_bounds.take() {
                        if (rc.right - rc.left) >= 480 && (rc.bottom - rc.top) >= 360 {
                            unsafe {
                                let _ = SetWindowPos(self.hwnd, HWND::default(), rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, SWP_NOZORDER);
                            }
                        }
                    }
                }
                self.apply_window_region();
                self.sync_webview_bounds();
                self.slice_backdrop();
                if self.office_stage_logical.is_some() {
                    let _ = self.sync_office_overlay();
                }
                Ok(json!(self.maximized))
            }
            "hideWindow" => {
                self.hide();
                Ok(json!(true))
            }
            "quitApp" => {
                self.callbacks.quit();
                Ok(json!(true))
            }
            _ => Err(format!("未知方法 {method}")),
        }
    }

    pub fn check_blur(&mut self) {
        if !self.visible || self.pinned || self.suppressed || self.drag_active || self.resizing || self.callbacks.is_preview_mode() {
            return;
        }
        if !self.callbacks.get_state().peek.close_on_blur {
            return;
        }
        let fg = get_foreground_window();
        if owns_window(self.hwnd, fg) || owns_window(self.office_hwnd, fg) {
            return;
        }
        self.hide();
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
                    mmi.ptMinTrackSize.x = (WindowSizePlanner::MIN_LOGICAL_WIDTH as f64 * s).round() as i32;
                    mmi.ptMinTrackSize.y = (WindowSizePlanner::MIN_LOGICAL_HEIGHT as f64 * s).round() as i32;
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
                    self.user_resized_this_session = true;
                    self.apply_window_region();
                    if self.office_stage_logical.is_some() {
                        let _ = self.sync_office_overlay();
                    }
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
                if self.office_stage_logical.is_some() {
                    let _ = self.sync_office_overlay();
                }
                Some(LRESULT(0))
            }
            WM_SIZE => {
                self.sync_webview_bounds();
                self.apply_window_region();
                if self.office_stage_logical.is_some() {
                    let _ = self.sync_office_overlay();
                }
                Some(LRESULT(0))
            }
            WM_ACTIVATE => {
                if (wparam.0 & 0xFFFF) == 0 && !self.callbacks.is_preview_mode() {
                    unsafe {
                        let _ = PostMessageW(self.hwnd, WM_PEEK_CHECK_BLUR, WPARAM(0), LPARAM(0));
                    }
                }
                Some(LRESULT(0))
            }
            WM_PEEK_CHECK_BLUR => {
                self.check_blur();
                Some(LRESULT(0))
            }
            WM_PEEK_NAV_DONE => {
                if wparam.0 != 0 && (wparam.0 as u64) != self.wv_gen {
                    return Some(LRESULT(0));
                }
                self.loaded = true;
                let hwnd = self.hwnd;
                if let Some(ref wv) = self.webview {
                    wv.normalize_zoom(hwnd, || {});
                }
                if self.visible {
                    let payload = self.state_payload();
                    self.post(&json!({ "type": "ready", "data": payload }));
                    if let Some(ref wv) = self.webview {
                        wv.set_visible(true);
                        wv.move_focus();
                    }
                }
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
