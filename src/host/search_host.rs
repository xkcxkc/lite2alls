use crate::core::models::AppState;
use crate::core::paths::AppPaths;
use crate::core::search_engine::{SearchHit, SearchQueryEngine};
use crate::core::search_index::CompactFileIndex;
use crate::host::resources::Lite2allsResources;
use crate::host::webview::{set_resource_response, WebMessageInfo, WebViewHost};
use crate::native::dragdrop::start_file_drag;
use crate::native::explorer::{get_all_open_explorer_folders, get_explorer_folder_path, navigate_explorer, select_path_in_explorer};
use crate::native::file_dialog::navigate_dialog;
use crate::native::icons::has_per_file_icon;
use crate::native::launcher::launch;
use crate::native::scanner::{list_direct_entries, SearchIconJob, SearchIconLoader};
use crate::native::win32::{
    get_cursor_pos, get_foreground_window, get_module_handle, get_scale_factor, get_window_rect,
    monitor_work_area_for_point, open_with_default, reveal_in_explorer, set_clipboard_text,
    set_foreground, set_rounded_region, set_topmost, to_wide_null,
};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GetClientRect, RegisterClassW, SetWindowPos, ShowWindow, SWP_NOACTIVATE,
    SWP_NOZORDER, SW_HIDE, SW_SHOW, WM_ACTIVATE, WM_CLOSE, WM_DESTROY, WM_SIZE, WNDCLASSW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const SEARCH_CLASS: &str = "Lite2allsRust.Search";

pub trait SearchCallbacks: Send + Sync {
    fn get_state(&self) -> AppState;
    fn search_snapshot(&self) -> Arc<CompactFileIndex>;
    fn rebuild_search_index(&self);
    fn record_opened(&self, path: &str);
    fn open_preview(&self, path: &str);
    fn open_settings(&self, section: &str);
    fn report(&self, msg: &str);
    fn is_preview_mode(&self) -> bool;
}

pub struct SearchHost {
    pub hwnd: HWND,
    pub paths: AppPaths,
    pub resources: Arc<Lite2allsResources>,
    pub webview: Option<WebViewHost>,
    pub visible: bool,
    pub compact: bool,
    pub is_explorer_mode: bool,
    pub dialog_hwnd: HWND,
    explorer_hwnd: HWND,
    context_dir: String,
    local_entries: Vec<(String, String, bool, chrono::DateTime<chrono::Utc>)>,
    hits: Vec<SearchHit>,
    revision: u64,
    icon_loader: SearchIconLoader,
    drag_active: bool,
    drag_start: (i32, i32, i32, i32),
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
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: PCWSTR(cls_w.as_ptr()),
                ..Default::default()
            });
        }
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                PCWSTR(cls_w.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                680,
                420,
                HWND::default(),
                None,
                hinst,
                None,
            )
            .unwrap_or_default()
        };
        Self {
            hwnd,
            paths,
            resources,
            webview: None,
            visible: false,
            compact: false,
            is_explorer_mode: false,
            dialog_hwnd: HWND::default(),
            explorer_hwnd: HWND::default(),
            context_dir: String::new(),
            local_entries: Vec::new(),
            hits: Vec::new(),
            revision: 0,
            icon_loader: SearchIconLoader::new(512),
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
        let self_ptr = self as *mut SearchHost;
        let _ = WebViewHost::create(
            hwnd,
            &wv_dir,
            "https://lite2alls.local/search.html",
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
                    (*self_ptr).callbacks.report(&format!("搜索 WebView2 初始化失败: {err}"));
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

    pub fn state_payload(&self) -> Value {
        let st = self.callbacks.get_state();
        let chips: Vec<Value> = get_all_open_explorer_folders()
            .into_iter()
            .map(|f| json!({ "name": f.name, "path": f.path }))
            .collect();
        json!({
            "mode": if !self.dialog_hwnd.0.is_null() { "dialog" } else if self.is_explorer_mode { "explorer" } else { "global" },
            "compact": self.compact,
            "contextDir": self.context_dir,
            "chips": chips,
            "glass": st.glass,
            "scale": get_scale_factor(self.hwnd)
        })
    }

    pub fn show_global(&mut self) {
        self.dialog_hwnd = HWND::default();
        self.is_explorer_mode = false;
        self.compact = false;
        self.context_dir.clear();
        self.local_entries.clear();

        let scale = get_scale_factor(self.hwnd);
        let w = (680.0 * scale).round() as i32;
        let h = (440.0 * scale).round() as i32;
        let wa = monitor_work_area_for_point(get_cursor_pos());
        let x = wa.left + ((wa.right - wa.left - w) / 2).max(0);
        let y = wa.top + ((wa.bottom - wa.top) as f64 * 0.22) as i32;
        unsafe {
            let _ = SetWindowPos(self.hwnd, HWND::default(), x, y, w, h, SWP_NOZORDER);
            set_rounded_region(self.hwnd, w, h, (16.0 * scale).round() as i32);
            let _ = ShowWindow(self.hwnd, SW_SHOW);
        }
        set_topmost(self.hwnd, true);
        set_foreground(self.hwnd);
        self.visible = true;
        self.sync_webview_bounds();
        if let Some(ref wv) = self.webview {
            wv.set_visible(true);
            wv.move_focus();
        }
        self.post(&json!({ "type": "show", "data": self.state_payload() }));
    }

    pub fn show_explorer_type(&mut self, explorer: HWND, initial_char: char) {
        self.dialog_hwnd = HWND::default();
        self.explorer_hwnd = explorer;
        self.is_explorer_mode = true;
        self.compact = false;
        let st = self.callbacks.get_state();
        self.context_dir = get_explorer_folder_path(explorer).unwrap_or_default();
        self.local_entries = if !self.context_dir.is_empty() {
            list_direct_entries(&self.context_dir, st.search.show_hidden)
                .into_iter()
                .map(|e| (e.name, e.full_path, e.is_directory, e.modified_utc))
                .collect()
        } else {
            Vec::new()
        };

        let scale = get_scale_factor(self.hwnd);
        let w = (460.0 * scale).round() as i32;
        let h = (320.0 * scale).round() as i32;
        let (x, y) = if let Some(rc) = get_window_rect(explorer) {
            ((rc.right - w - 24).max(rc.left), (rc.bottom - h - 24).max(rc.top))
        } else {
            let wa = monitor_work_area_for_point(get_cursor_pos());
            (wa.right - w - 24, wa.bottom - h - 24)
        };
        unsafe {
            let _ = SetWindowPos(self.hwnd, HWND::default(), x, y, w, h, SWP_NOZORDER);
            set_rounded_region(self.hwnd, w, h, (12.0 * scale).round() as i32);
            let _ = ShowWindow(self.hwnd, SW_SHOW);
        }
        set_topmost(self.hwnd, true);
        set_foreground(self.hwnd);
        self.visible = true;
        self.sync_webview_bounds();
        if let Some(ref wv) = self.webview {
            wv.set_visible(true);
            wv.move_focus();
        }
        let mut payload = self.state_payload();
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("initialText".into(), json!(initial_char.to_string()));
        }
        self.post(&json!({ "type": "show", "data": payload }));
    }

    pub fn dock_dialog(&mut self, dlg: HWND, bounds: RECT, switched_folder: Option<&str>) {
        self.dialog_hwnd = dlg;
        self.is_explorer_mode = false;
        self.compact = true;
        let scale = get_scale_factor(self.hwnd);
        let w = (bounds.right - bounds.left).max(360);
        let h = (44.0 * scale).round() as i32;
        let x = bounds.left;
        let y = bounds.bottom + 4;
        unsafe {
            let _ = SetWindowPos(self.hwnd, HWND::default(), x, y, w, h, SWP_NOACTIVATE | SWP_NOZORDER);
            set_rounded_region(self.hwnd, w, h, (10.0 * scale).round() as i32);
            let _ = ShowWindow(self.hwnd, SW_SHOW);
        }
        set_topmost(self.hwnd, true);
        self.visible = true;
        self.sync_webview_bounds();
        let mut payload = self.state_payload();
        if let Some(sw) = switched_folder {
            if let Some(obj) = payload.as_object_mut() {
                obj.insert("switchedFolder".into(), json!(sw));
            }
        }
        self.post(&json!({ "type": "dock", "data": payload }));
    }

    pub fn undock_dialog(&mut self) {
        self.dialog_hwnd = HWND::default();
        self.hide();
    }

    pub fn toggle_global(&mut self) {
        if self.visible && self.dialog_hwnd.0.is_null() {
            self.hide();
        } else {
            self.show_global();
        }
    }

    pub fn hide(&mut self) {
        self.icon_loader.cancel_pending();
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        self.visible = false;
        if let Some(ref wv) = self.webview {
            wv.set_visible(false);
        }
    }

    pub fn post(&self, v: &Value) {
        if let Some(ref wv) = self.webview {
            wv.post_json(&v.to_string());
        }
    }

    pub fn handle_rpc(&mut self, msg: WebMessageInfo) {
        if !Lite2allsResources::trusted_page(&msg.source, "/search.html") {
            return;
        }
        let Ok(req) = serde_json::from_str::<Value>(&msg.json) else {
            return;
        };
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let method = req.get("method").and_then(Value::as_str).unwrap_or("");
        let params = req.get("params").and_then(Value::as_object).cloned().unwrap_or_default();

        let resp = match self.dispatch_rpc(method, &params) {
            Ok(data) => json!({ "id": id, "ok": true, "data": data, "error": null }),
            Err(err) => {
                self.callbacks.report(&format!("Search RPC {method}: {err}"));
                json!({ "id": id, "ok": false, "data": null, "error": err })
            }
        };
        self.post(&resp);
    }

    fn dispatch_rpc(&mut self, method: &str, p: &Map<String, Value>) -> Result<Value, String> {
        match method {
            "init" => Ok(self.state_payload()),
            "query" => {
                let text = p.get("text").and_then(Value::as_str).unwrap_or("");
                let filter = p.get("filter").and_then(Value::as_str).unwrap_or("all");
                if text.len() > 512 || !matches!(filter, "all" | "app" | "folder" | "file") {
                    return Err("无效的搜索条件".into());
                }
                self.icon_loader.cancel_pending();
                self.revision += 1;
                let ver = self.revision;
                let idx = self.callbacks.search_snapshot();
                let st = self.callbacks.get_state();
                let launcher_opt = if self.dialog_hwnd.0.is_null() {
                    Some(&st.launcher)
                } else {
                    None
                };
                let hits = SearchQueryEngine::search(
                    &idx,
                    launcher_opt,
                    &st.search,
                    text,
                    filter,
                    if self.context_dir.is_empty() { None } else { Some(&self.context_dir) },
                    &[],
                );
                let mut icons: HashMap<String, String> = HashMap::new();
                let mut rows: Vec<Value> = Vec::with_capacity(hits.len());
                let mut jobs: Vec<SearchIconJob> = Vec::new();
                for (i, h) in hits.iter().enumerate() {
                    let mut key = if h.kind == "app" {
                        format!("app:{}", h.app_id)
                    } else if h.kind == "folder" {
                        "folder".to_string()
                    } else {
                        format!("ext:{}", h.extension)
                    };
                    if h.kind == "app" && h.icon_hash.len() == 16 {
                        icons.entry(key.clone()).or_insert_with(|| format!("/icons/{}.png", h.icon_hash));
                    } else if h.kind == "file" && has_per_file_icon(&h.extension) {
                        if let Some(cached) = self.icon_loader.try_get_cached(&h.full_path) {
                            key = format!("file:{i}");
                            icons.insert(key.clone(), cached);
                        } else {
                            jobs.push(SearchIconJob {
                                row: i,
                                path: h.full_path.clone(),
                            });
                        }
                    }
                    rows.push(json!({
                        "Kind": h.kind,
                        "Name": h.name,
                        "ParentPath": h.parent_path,
                        "Extension": h.extension,
                        "FullPath": h.full_path,
                        "MatchRanges": h.match_ranges,
                        "AppId": h.app_id,
                        "IconHash": h.icon_hash,
                        "Score": h.score,
                        "InCurrentFolder": h.in_current_folder,
                        "icon": key
                    }));
                }
                self.hits = hits;
                if !jobs.is_empty() {
                    let hwnd_raw = self.hwnd.0 as isize;
                    let _ = hwnd_raw;
                    self.icon_loader.enqueue(ver, jobs, move |_v, _batch| {
                        // Async icons are cached for instant pickup on next refresh/query.
                    });
                }
                Ok(json!({ "version": ver, "rows": rows, "icons": icons }))
            }
            "setHeight" => {
                let h = p.get("height").and_then(Value::as_i64).unwrap_or(44).clamp(40, 900) as i32;
                if let Some(rc) = get_window_rect(self.hwnd) {
                    unsafe {
                        let _ = SetWindowPos(self.hwnd, HWND::default(), rc.left, rc.top, rc.right - rc.left, h, SWP_NOZORDER | SWP_NOACTIVATE);
                    }
                    self.sync_webview_bounds();
                }
                Ok(json!(true))
            }
            "hide" => {
                self.hide();
                Ok(json!(true))
            }
            "expand" => {
                self.compact = false;
                let scale = get_scale_factor(self.hwnd);
                if let Some(rc) = get_window_rect(self.hwnd) {
                    let h = (380.0 * scale).round() as i32;
                    unsafe {
                        let _ = SetWindowPos(self.hwnd, HWND::default(), rc.left, rc.top, rc.right - rc.left, h, SWP_NOZORDER | SWP_NOACTIVATE);
                    }
                    self.sync_webview_bounds();
                }
                Ok(json!(true))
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
                    unsafe {
                        let _ = SetWindowPos(
                            self.hwnd,
                            HWND::default(),
                            self.drag_start.2 + (pt.x - self.drag_start.0),
                            self.drag_start.3 + (pt.y - self.drag_start.1),
                            0,
                            0,
                            SWP_NOZORDER | windows::Win32::UI::WindowsAndMessaging::SWP_NOSIZE,
                        );
                    }
                }
                Ok(json!(true))
            }
            "endDrag" => {
                self.drag_active = false;
                Ok(json!(true))
            }
            "highlight" => {
                if self.is_explorer_mode {
                    let row = p.get("row").and_then(Value::as_u64).unwrap_or(usize::MAX as u64) as usize;
                    if let Some(h) = self.hits.get(row) {
                        if h.in_current_folder {
                            let _ = select_path_in_explorer(self.explorer_hwnd, false, &h.full_path);
                        }
                    }
                }
                Ok(json!(true))
            }
            "rebuildIndex" => {
                self.callbacks.rebuild_search_index();
                Ok(json!(true))
            }
            "jumpFolder" => {
                let idx = p.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                let folders = get_all_open_explorer_folders();
                if let Some(f) = folders.get(idx) {
                    if !self.dialog_hwnd.0.is_null() {
                        set_foreground(self.dialog_hwnd);
                        return Ok(json!(navigate_dialog(self.dialog_hwnd, &f.path, true, None)));
                    } else if !self.explorer_hwnd.0.is_null() {
                        return Ok(json!(navigate_explorer(self.explorer_hwnd, &f.path)));
                    }
                }
                Ok(json!(false))
            }
            "openSettings" => {
                self.hide();
                self.callbacks.open_settings("quicksearch");
                Ok(json!(true))
            }
            "open" | "preview" | "copyPath" | "reveal" | "startDrag" => {
                let row = p.get("row").and_then(Value::as_u64).ok_or("缺少 row")? as usize;
                let ver = p.get("version").and_then(Value::as_u64).unwrap_or(0);
                if ver != self.revision || row >= self.hits.len() {
                    return Err("搜索结果已更新，请重新选择".into());
                }
                let hit = self.hits[row].clone();
                let mut path = hit.full_path.clone();
                if hit.kind == "app" {
                    let st = self.callbacks.get_state();
                    let app = st
                        .launcher
                        .categories
                        .iter()
                        .flat_map(|c| c.items.iter())
                        .find(|a| a.id == hit.app_id)
                        .cloned()
                        .ok_or("应用已被移除")?;
                    if method == "open" {
                        let r = launch(&app);
                        if !r.ok {
                            return Err(r.error_message.unwrap_or_else(|| "启动失败".into()));
                        }
                        self.callbacks.record_opened(&hit.full_path);
                        self.hide();
                        return Ok(json!(true));
                    }
                    if !Path::new(&path).exists() && !app.lnk_path.is_empty() {
                        path = app.lnk_path;
                    }
                }
                match method {
                    "copyPath" => {
                        set_clipboard_text(&path)?;
                        Ok(json!(true))
                    }
                    "reveal" => {
                        reveal_in_explorer(&path)?;
                        self.hide();
                        Ok(json!(true))
                    }
                    "preview" => {
                        self.hide();
                        self.callbacks.open_preview(&path);
                        Ok(json!(true))
                    }
                    "startDrag" => {
                        let _ = start_file_drag(&[path]);
                        Ok(json!(true))
                    }
                    "open" => {
                        if !self.dialog_hwnd.0.is_null() {
                            set_foreground(self.dialog_hwnd);
                            let ok = navigate_dialog(self.dialog_hwnd, &path, hit.kind == "folder", None);
                            if ok {
                                self.callbacks.record_opened(&path);
                            }
                            return Ok(json!(ok));
                        }
                        if hit.kind == "folder" && !self.explorer_hwnd.0.is_null() {
                            let ok = navigate_explorer(self.explorer_hwnd, &path);
                            if ok {
                                self.callbacks.record_opened(&path);
                                self.hide();
                                return Ok(json!(true));
                            }
                        }
                        open_with_default(&path)?;
                        self.callbacks.record_opened(&path);
                        self.hide();
                        Ok(json!(true))
                    }
                    _ => Ok(json!(true)),
                }
            }
            _ => Err(format!("未知搜索操作: {method}")),
        }
    }

    pub fn handle_window_msg(&mut self, msg: u32, wparam: WPARAM, _lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_SIZE => {
                self.sync_webview_bounds();
                Some(LRESULT(0))
            }
            WM_ACTIVATE => {
                if (wparam.0 & 0xFFFF) == 0 && self.visible && self.dialog_hwnd.0.is_null() {
                    let fg = get_foreground_window();
                    if fg != self.hwnd && self.callbacks.get_state().search.close_on_blur {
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
                self.webview = None;
                Some(LRESULT(0))
            }
            _ => None,
        }
    }
}
