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
use crate::host::webview::{set_resource_response, WebMessageInfo, WebViewHost};
use crate::native::backdrop::ScreenRect;
use crate::native::explorer::{get_selection_context, select_path_in_explorer};
use crate::native::icons::{has_per_file_icon, ShellIconExtractor};
use crate::native::office::OfficePreviewHost;
use crate::native::range_stream::RANGE_LIMIT;
use crate::native::startup::{get_status as get_startup_status, set_enabled as set_startup_enabled, StartupStatus};
use crate::native::win32::{
    get_cursor_pos, get_module_handle, get_scale_factor, get_window_rect,
    monitor_work_area_for_point, open_with_default, reveal_in_explorer, set_clipboard_text,
    set_foreground, set_rounded_region, set_topmost, to_wide_null,
};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GetClientRect, IsZoomed, RegisterClassW, SendMessageW,
    SetWindowPos, ShowWindow, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTLEFT, HTRIGHT, HTTOP,
    HTTOPLEFT, HTTOPRIGHT, SWP_NOACTIVATE, SWP_NOZORDER, SW_HIDE, SW_MAXIMIZE, SW_RESTORE,
    SW_SHOW, WM_ACTIVATE, WM_CLOSE, WM_DESTROY, WM_NCLBUTTONDOWN, WM_SIZE, WNDCLASSW, WS_CHILD,
    WS_EX_TOOLWINDOW, WS_POPUP, WS_THICKFRAME,
};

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
    pub pinned: bool,
    pub suppressed: bool,
    pub last_path: Option<String>,
    source_hwnd: Option<(HWND, bool)>,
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
        let w = st.glass.peek_width.clamp(480, 1600);
        let h = st.glass.peek_height.clamp(360, 1100);
        let wa = monitor_work_area_for_point(get_cursor_pos());
        let x = wa.left + ((wa.right - wa.left - w) / 2).max(0);
        let y = wa.top + ((wa.bottom - wa.top - h) / 2).max(0);
        let title = to_wide_null("Lite2allsRust Quick Peek");
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                PCWSTR(cls_w.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP | WS_THICKFRAME,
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
        let office_hwnd = unsafe {
            CreateWindowExW(
                Default::default(),
                PCWSTR(off_w.as_ptr()),
                PCWSTR::null(),
                WS_CHILD,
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
            pinned: st.peek.pin_by_default,
            suppressed: false,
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

    pub fn ensure_webview<M>(&mut self, on_msg: M)
    where
        M: Fn(WebMessageInfo) + 'static,
    {
        if self.webview.is_some() {
            return;
        }
        let resources = self.resources.clone();
        let wv_dir = self.paths.webview2_dir.clone();
        let hwnd = self.hwnd;
        let self_ptr = self as *mut PeekHost;
        let _ = WebViewHost::create(
            hwnd,
            &wv_dir,
            "https://lite2alls.local/peek.html",
            true,
            move |env, args| unsafe {
                if let Some(req) = crate::host::webview::read_resource_request(args) {
                    let resp = resources.load(&req.uri, &req.method, req.range.as_deref());
                    set_resource_response(env, args, resp.status, resp.reason, &resp.headers, &resp.body);
                }
            },
            on_msg,
            move |_| {},
            move |res| match res {
                Ok(wv) => unsafe {
                    (*self_ptr).webview = Some(wv);
                    (*self_ptr).sync_webview_bounds();
                },
                Err(err) => unsafe {
                    (*self_ptr).callbacks.report(&format!("快览 WebView2 初始化失败: {err}"));
                },
            },
        );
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
        self.office.unload();
        unsafe {
            let _ = ShowWindow(self.office_hwnd, SW_HIDE);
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

    pub fn state_payload(&self) -> Value {
        let st = if self.callbacks.is_preview_mode() {
            StartupStatus::default()
        } else {
            get_startup_status()
        };
        json!({
            "settings": self.settings_payload(),
            "current": self.current_payload,
            "backdrop": self.refresh_backdrop(),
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
        match self.resources.capture.capture_region(rect) {
            Ok(s) => json!({
                "seq": s.seq,
                "url": format!("/__backdrop?seq={}", s.seq),
                "luminance": s.luminance,
                "width": s.width,
                "height": s.height
            }),
            Err(_) => json!(null),
        }
    }

    pub fn open_from_explorer(&mut self, explorer_hwnd: HWND, is_desktop: bool) {
        self.source_hwnd = Some((explorer_hwnd, is_desktop));
        if let Some(ctx) = get_selection_context(explorer_hwnd, is_desktop) {
            let _ = self.open_file(&ctx.selected_path, None, ctx.ordered_paths.as_deref(), false);
        }
    }

    pub fn open_file(
        &mut self,
        path: &str,
        word_mode: Option<&str>,
        ordered_siblings: Option<&[String]>,
        keep_order: bool,
    ) -> Result<Value, String> {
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
        self.current_payload = Some(payload.clone());
        self.last_path = Some(path.to_string());

        if st.peek.auto_size_by_content {
            let wa = monitor_work_area_for_point(get_cursor_pos());
            let scale = get_scale_factor(self.hwnd);
            let (media_w, media_h) = if meta.kind == PreviewKind::IMAGE {
                WindowSizePlanner::try_read_image_dimensions(p).unwrap_or((0, 0))
            } else {
                (0, 0)
            };
            let (lw, lh) = WindowSizePlanner::compute_size(
                &meta.kind,
                media_w,
                media_h,
                (wa.right - wa.left, wa.bottom - wa.top),
                scale,
                Some(&st.glass),
                st.peek.auto_size_by_content,
            );
            let pw = (lw as f64 * scale).round() as i32;
            let ph = (lh as f64 * scale).round() as i32;
            let x = wa.left + ((wa.right - wa.left - pw) / 2).max(0);
            let y = wa.top + ((wa.bottom - wa.top - ph) / 2).max(0);
            unsafe {
                let _ = SetWindowPos(self.hwnd, HWND::default(), x, y, pw, ph, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            set_rounded_region(self.hwnd, pw, ph, (st.glass.corner_radius as f64 * scale).round() as i32);
        }

        if !self.visible {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOW);
            }
            set_topmost(self.hwnd, self.pinned);
            set_foreground(self.hwnd);
            self.visible = true;
            self.callbacks.set_peek_showing(true);
        }
        self.sync_webview_bounds();
        self.post(&json!({ "type": "previewChanged", "data": payload }));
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
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        self.visible = false;
        self.callbacks.set_peek_showing(false);
        if let Some(ref wv) = self.webview {
            wv.set_visible(false);
        }
    }

    pub fn step_sibling(&mut self, delta: i32) -> Result<Value, String> {
        let Some(next) = self.navigator.step(delta) else {
            return Ok(json!(false));
        };
        let next_str = next.to_string_lossy().to_string();
        let res = self.open_file(&next_str, None, None, true)?;
        // v1.2.5: reverse-sync Explorer selection
        if let Some((exp_hwnd, is_desk)) = self.source_hwnd {
            let p_clone = next_str.clone();
            let raw = exp_hwnd.0 as isize;
            let _ = std::thread::Builder::new()
                .name("Lite2alls.PeekSync".into())
                .spawn(move || {
                    let _ = select_path_in_explorer(HWND(raw as *mut _), is_desk, &p_clone);
                });
        }
        Ok(res)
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
                self.open_file(&path, wm, None, false)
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
                let x = num("x")?;
                let y = num("y")?;
                let w = num("width")?;
                let h = num("height")?;
                let vis = flag("visible");
                if !vis || w <= 2.0 || h <= 2.0 {
                    self.reset_office();
                    return Ok(json!({ "ok": true }));
                }
                let scale = get_scale_factor(self.hwnd);
                let px = (x * scale).round() as i32;
                let py = (y * scale).round() as i32;
                let pw = (w * scale).round() as i32;
                let ph = (h * scale).round() as i32;
                unsafe {
                    let _ = SetWindowPos(self.office_hwnd, HWND::default(), px, py, pw, ph, SWP_NOACTIVATE | SWP_NOZORDER);
                    let _ = ShowWindow(self.office_hwnd, SW_SHOW);
                }
                if let Some(ref path) = self.last_path {
                    let res = self.office.preview(Path::new(path), self.office_hwnd, pw, ph);
                    return Ok(json!({ "ok": res.ok, "errorCode": res.error_code, "errorMessage": res.error_message }));
                }
                Ok(json!({ "ok": true }))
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
                    let pt = get_cursor_pos();
                    let nx = self.drag_start.2 + (pt.x - self.drag_start.0);
                    let ny = self.drag_start.3 + (pt.y - self.drag_start.1);
                    unsafe {
                        let _ = SetWindowPos(self.hwnd, HWND::default(), nx, ny, 0, 0, SWP_NOZORDER | windows::Win32::UI::WindowsAndMessaging::SWP_NOSIZE);
                    }
                    if let Some(ref wv) = self.webview {
                        wv.notify_parent_position_changed();
                    }
                }
                Ok(json!(true))
            }
            "endDrag" => {
                self.drag_active = false;
                let bp = self.refresh_backdrop();
                self.post(&json!({ "type": "backdrop", "data": bp }));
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
                let hit = match edge.as_str() {
                    "n" | "top" => HTTOP,
                    "s" | "bottom" => HTBOTTOM,
                    "w" | "left" => HTLEFT,
                    "e" | "right" => HTRIGHT,
                    "nw" | "top-left" => HTTOPLEFT,
                    "ne" | "top-right" => HTTOPRIGHT,
                    "sw" | "bottom-left" => HTBOTTOMLEFT,
                    "se" | "bottom-right" => HTBOTTOMRIGHT,
                    _ => return Ok(json!(true)),
                };
                unsafe {
                    let _ = ReleaseCapture();
                    let _ = SendMessageW(self.hwnd, WM_NCLBUTTONDOWN, WPARAM(hit as usize), LPARAM(0));
                }
                Ok(json!(true))
            }
            "toggleMaximize" => unsafe {
                let zoomed = if IsZoomed(self.hwnd).as_bool() {
                    let _ = ShowWindow(self.hwnd, SW_RESTORE);
                    false
                } else {
                    let _ = ShowWindow(self.hwnd, SW_MAXIMIZE);
                    true
                };
                Ok(json!(zoomed))
            },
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

    pub fn handle_window_msg(&mut self, msg: u32, wparam: WPARAM, _lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_SIZE => {
                self.sync_webview_bounds();
                Some(LRESULT(0))
            }
            WM_ACTIVATE => {
                if (wparam.0 & 0xFFFF) == 0 && self.visible && !self.pinned {
                    if self.callbacks.get_state().peek.close_on_blur {
                        self.hide();
                    }
                }
                Some(LRESULT(0))
            }
            WM_CLOSE => {
                self.hide();
                Some(LRESULT(0))
            }
            WM_DESTROY => {
                self.reset_office();
                self.webview = None;
                Some(LRESULT(0))
            }
            _ => None,
        }
    }
}
