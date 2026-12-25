use crate::core::dtw::DtwRecognizer;
use crate::core::hotkey::{HotkeySpec, ShortcutParser};
use crate::core::icon_cache::IconCacheStore;
use crate::core::migrators::{GeekDeskNrbfReader, LegacySuiteMigrator, RightInkMigrator};
use crate::core::models::{
    AppEntry, AppState, CategoryItem, GestureActionType, GestureRule, GestureTemplate,
};
use crate::core::paths::AppPaths;
use crate::core::update_logic::UpdateLogic;
use crate::host::resources::Lite2allsResources;
use crate::host::webview::{set_resource_response, WebMessageInfo, WebViewHost};
use crate::native::backdrop::ScreenRect;
use crate::native::icons::{expand_env_vars, read_shortcut, ShellIconExtractor};
use crate::native::ipc::detect_conflicting_processes;
use crate::native::launcher::launch;
use crate::native::startup::{get_status as get_startup_status, migrate_legacy_startup, set_enabled as set_startup_enabled, StartupStatus};
use crate::native::win32::{
    get_cursor_pos, get_module_handle, get_scale_factor, get_window_rect,
    monitor_work_area_for_point, open_with_default, pick_file_dialog, pick_folder_dialog,
    reveal_in_explorer, set_foreground, set_rounded_region, to_wide_null,
};
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GetClientRect, IsZoomed, PostMessageW, RegisterClassW, SendMessageW,
    SetWindowPos, ShowWindow, HICON, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTLEFT, HTRIGHT,
    HTTOP, HTTOPLEFT, HTTOPRIGHT, LoadIconW, SWP_NOZORDER, SW_HIDE, SW_MAXIMIZE, SW_RESTORE,
    SW_SHOW, WM_ACTIVATE, WM_CLOSE, WM_DESTROY, WM_NCLBUTTONDOWN, WM_SIZE, WNDCLASSW,
    WS_EX_TOOLWINDOW, WS_POPUP, WS_THICKFRAME,
};

pub const WM_HOST_RPC_READY: u32 = 0x8000 + 201;
const GEEK_DATA_DIR: &str = r"D:\geekdesk\Data";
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
    last_backdrop: Option<Instant>,
}

pub struct LauncherHost {
    pub hwnd: HWND,
    pub paths: AppPaths,
    pub resources: Arc<Lite2allsResources>,
    pub webview: Option<WebViewHost>,
    pub visible: bool,
    pub blur_held: bool,
    pub last_hidden_at: Option<Instant>,
    pub pending_route: Option<(String, Option<String>)>,
    drag: DragState,
    picked_files: Arc<Mutex<HashSet<String>>>,
    callbacks: Arc<dyn LauncherCallbacks>,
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
        let icon: HICON = unsafe { LoadIconW(hinst, PCWSTR(1usize as *const u16)).unwrap_or_default() };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst.into(),
            hIcon: icon,
            lpszClassName: PCWSTR(cls_w.as_ptr()),
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassW(&wc);
        }

        let state = callbacks.get_state();
        let w = state.glass.window_width.clamp(480, 1600);
        let h = state.glass.window_height.clamp(360, 1100);
        let wa = monitor_work_area_for_point(get_cursor_pos());
        let x = wa.left + ((wa.right - wa.left - w) / 2).max(0);
        let y = wa.top + ((wa.bottom - wa.top - h) / 2).max(0);

        let title = to_wide_null("Lite2allsRust");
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
        let scale = get_scale_factor(hwnd);
        set_rounded_region(hwnd, w, h, (state.glass.corner_radius as f64 * scale).round() as i32);

        Self {
            hwnd,
            paths,
            resources,
            webview: None,
            visible: false,
            blur_held: false,
            last_hidden_at: None,
            pending_route: None,
            drag: DragState::default(),
            picked_files: Arc::new(Mutex::new(HashSet::new())),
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
        let host_ptr = self as *mut LauncherHost;

        let _ = WebViewHost::create(
            hwnd,
            &wv_dir,
            "https://lite2alls.local/index.html",
            true,
            move |env, args| {
                unsafe {
                    if let Some(req) = crate::host::webview::read_resource_request(args) {
                        let resp = resources.load(&req.uri, &req.method, req.range.as_deref());
                        set_resource_response(env, args, resp.status, resp.reason, &resp.headers, &resp.body);
                    }
                }
            },
            on_msg,
            move |_ok| unsafe {
                let _ = PostMessageW(hwnd, WM_HOST_RPC_READY, WPARAM(0), LPARAM(0));
            },
            move |res| match res {
                Ok(wv) => unsafe {
                    (*host_ptr).webview = Some(wv);
                    (*host_ptr).sync_webview_bounds();
                },
                Err(err) => unsafe {
                    (*host_ptr).callbacks.report(&format!("启动台 WebView2 初始化失败: {err}"));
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

    pub fn show(&mut self, view: Option<&str>, subtab: Option<&str>) {
        if let Some(v) = view {
            self.pending_route = Some((v.to_string(), subtab.map(str::to_string)));
        }
        let _ = self.refresh_backdrop();
        if let Some(rc) = get_window_rect(self.hwnd) {
            let state = self.callbacks.get_state();
            let scale = get_scale_factor(self.hwnd);
            set_rounded_region(
                self.hwnd,
                rc.right - rc.left,
                rc.bottom - rc.top,
                (state.glass.corner_radius as f64 * scale).round() as i32,
            );
        }
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
        }
        set_foreground(self.hwnd);
        self.visible = true;
        self.last_hidden_at = None;
        if let Some(ref wv) = self.webview {
            wv.set_visible(true);
            wv.move_focus();
            self.flush_pending_route();
        }
    }

    pub fn flush_pending_route(&mut self) {
        if let (Some((view, sub)), Some(ref wv)) = (self.pending_route.take(), &self.webview) {
            let payload = json!({
                "type": "navigate",
                "view": view,
                "section": sub
            });
            wv.post_json(&payload.to_string());
        }
    }

    pub fn hide(&mut self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        self.visible = false;
        self.last_hidden_at = Some(Instant::now());
        if let Some(ref wv) = self.webview {
            wv.set_visible(false);
        }
    }

    pub fn toggle(&mut self) {
        if self.visible {
            self.hide();
        } else {
            self.show(None, None);
        }
    }

    pub fn maybe_release_low_memory(&mut self) {
        if self.visible {
            return;
        }
        let state = self.callbacks.get_state();
        if !state.glass.low_memory_mode {
            return;
        }
        if let Some(at) = self.last_hidden_at {
            if at.elapsed() >= Duration::from_secs(180) && self.webview.is_some() {
                self.webview = None;
            }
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
        let snap = if self.resources.capture.has_screen_snapshot() {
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

    pub fn post(&self, value: &Value) {
        if let Some(ref wv) = self.webview {
            wv.post_json(&value.to_string());
        }
    }

    pub fn on_resize(&self) {
        self.sync_webview_bounds();
        if let Some(rc) = get_window_rect(self.hwnd) {
            let state = self.callbacks.get_state();
            let scale = get_scale_factor(self.hwnd);
            let r = if unsafe { IsZoomed(self.hwnd).as_bool() } {
                0
            } else {
                (state.glass.corner_radius as f64 * scale).round() as i32
            };
            set_rounded_region(self.hwnd, rc.right - rc.left, rc.bottom - rc.top, r);
        }
    }

    pub fn handle_drag(&mut self, phase: &str) {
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
                        last_backdrop: None,
                    };
                    let wa = monitor_work_area_for_point(pt);
                    let _ = self.resources.capture.capture_screen_snapshot(ScreenRect {
                        x: wa.left,
                        y: wa.top,
                        width: (wa.right - wa.left).max(1),
                        height: (wa.bottom - wa.top).max(1),
                    });
                }
            }
            "dragMove" => {
                if self.drag.active {
                    let nx = self.drag.start_win_x + (pt.x - self.drag.start_cursor_x);
                    let ny = self.drag.start_win_y + (pt.y - self.drag.start_cursor_y);
                    unsafe {
                        let _ = SetWindowPos(self.hwnd, HWND::default(), nx, ny, 0, 0, SWP_NOZORDER | windows::Win32::UI::WindowsAndMessaging::SWP_NOSIZE);
                    }
                    if let Some(ref wv) = self.webview {
                        wv.notify_parent_position_changed();
                    }
                    let allow_bp = self.drag.last_backdrop.is_none_or(|t| t.elapsed() >= Duration::from_millis(18));
                    if allow_bp && self.callbacks.get_state().glass.live_drag_refraction {
                        self.drag.last_backdrop = Some(Instant::now());
                        let bp = self.refresh_backdrop();
                        self.post(&json!({ "type": "backdrop", "data": bp }));
                    }
                }
            }
            "endDrag" => {
                self.drag.active = false;
                self.resources.capture.clear_screen_snapshot();
                let bp = self.refresh_backdrop();
                self.post(&json!({ "type": "backdrop", "data": bp }));
            }
            _ => {}
        }
    }

    pub fn begin_resize(&self, edge: &str) {
        let hit = match edge {
            "n" | "top" => HTTOP,
            "s" | "bottom" => HTBOTTOM,
            "w" | "left" => HTLEFT,
            "e" | "right" => HTRIGHT,
            "nw" | "top-left" => HTTOPLEFT,
            "ne" | "top-right" => HTTOPRIGHT,
            "sw" | "bottom-left" => HTBOTTOMLEFT,
            "se" | "bottom-right" => HTBOTTOMRIGHT,
            _ => return,
        };
        unsafe {
            let _ = ReleaseCapture();
            let _ = SendMessageW(self.hwnd, WM_NCLBUTTONDOWN, WPARAM(hit as usize), LPARAM(0));
        }
    }

    pub fn toggle_maximize(&self) -> bool {
        unsafe {
            if IsZoomed(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_RESTORE);
                false
            } else {
                let _ = ShowWindow(self.hwnd, SW_MAXIMIZE);
                true
            }
        }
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
            "backdrop": self.refresh_backdrop(),
            "startup": startup,
            "conflicts": detect_conflicting_processes(),
            "preview": self.callbacks.is_preview_mode(),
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
                self.callbacks.report(&format!("Launcher RPC {method}: {err}"));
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
            "launchApp" => {
                let app_id = req_str("appId")?;
                let mut state = self.callbacks.get_state();
                let mut found: Option<AppEntry> = None;
                for cat in &mut state.launcher.categories {
                    if let Some(a) = cat.items.iter_mut().find(|i| i.id == app_id) {
                        found = Some(a.clone());
                        a.launch_count += 1;
                        a.last_launched_utc = Some(chrono::Utc::now());
                        break;
                    }
                }
                let entry = found.ok_or("找不到指定应用")?;
                let res = launch(&entry);
                if res.ok {
                    self.callbacks.commit_state(state);
                    if self.callbacks.get_state().launcher.hide_after_launch {
                        self.hide();
                    }
                }
                Ok(json!({ "Ok": res.ok, "ErrorMessage": res.error_message }))
            }
            "openAppLocation" => {
                let app_id = req_str("appId")?;
                let state = self.callbacks.get_state();
                let entry = find_app(&state, &app_id)?;
                let target = expand_env_vars(&entry.target_path);
                let path = if Path::new(&target).exists() {
                    target
                } else {
                    entry.lnk_path.clone()
                };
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

    fn build_entry_from_path(&self, path: &str) -> Result<AppEntry, String> {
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
        let name = if strip_ext {
            p.file_stem()
        } else {
            p.file_name()
        }
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(path)
        .to_string();

        let mut entry = AppEntry {
            id: format!("{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()),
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
        let cache = IconCacheStore::new(&self.paths);
        let extractor = ShellIconExtractor::new(cache);
        if let Some((hash, _)) = extractor.extract_best_icon_png(path) {
            entry.icon_hash = hash;
        }
        Ok(entry)
    }

    fn mutate(&mut self, method: &str, p: &Map<String, Value>) -> Result<Value, String> {
        let mut next = self.callbacks.get_state();
        let cat_id = p
            .get("categoryId")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| next.launcher.last_category_id.clone());
        let mut result = json!(true);

        match method {
            "saveGlassSettings" => {
                next.glass = patch_json(&next.glass, p, &[])?;
            }
            "saveQuickSearchSettings" => {
                next.search = patch_json(&next.search, p, &["RecentOpened"])?;
                next.search.normalize();
                result = serde_json::to_value(&next.search).unwrap_or(Value::Null);
            }
            "saveUpdateSettings" => {
                next.update = patch_json(&next.update, p, &["LastCheckedUtc"])?;
                next.update.mirror_prefix = UpdateLogic::normalize_mirror_prefix(&next.update.mirror_prefix, false)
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
            "addCategory" => {
                let name = p.get("name").and_then(Value::as_str).unwrap_or("").trim();
                if name.is_empty() {
                    return Err("缺少 name".into());
                }
                let created = CategoryItem {
                    id: format!("{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()),
                    name: name.to_string(),
                    ..Default::default()
                };
                next.launcher.last_category_id = created.id.clone();
                result = serde_json::to_value(&created).unwrap_or(Value::Null);
                next.launcher.categories.push(created);
            }
            "renameCategory" => {
                let name = p.get("name").and_then(Value::as_str).unwrap_or("").trim();
                if name.is_empty() {
                    return Err("缺少 name".into());
                }
                let cat = next.launcher.categories.iter_mut().find(|c| c.id == cat_id).ok_or("找不到分类")?;
                cat.name = name.to_string();
            }
            "deleteCategory" => {
                next.launcher.categories.retain(|c| c.id != cat_id);
            }
            "reorderCategories" => {
                let ids: Vec<String> = serde_json::from_value(p.get("ids").cloned().unwrap_or(Value::Null)).map_err(|e| e.to_string())?;
                reorder_by_id(&mut next.launcher.categories, &ids, |c| &c.id)?;
            }
            "addAppFromPaths" => {
                let paths: Vec<String> = serde_json::from_value(p.get("paths").cloned().unwrap_or(Value::Null)).map_err(|e| e.to_string())?;
                let mut added = Vec::new();
                for fp in &paths {
                    added.push(self.build_entry_from_path(fp)?);
                }
                let cat = next.launcher.categories.iter_mut().find(|c| c.id == cat_id).ok_or("找不到分类")?;
                cat.items.extend(added.iter().cloned());
                result = serde_json::to_value(&added).unwrap_or(Value::Null);
            }
            "updateApp" => {
                let app_id = p.get("appId").and_then(Value::as_str).ok_or("缺少 appId")?;
                let changes = p.get("app").and_then(Value::as_object).ok_or("缺少 app")?;
                let mut updated_out = None;
                for cat in &mut next.launcher.categories {
                    if let Some(slot) = cat.items.iter_mut().find(|a| a.id == app_id) {
                        let old_target = slot.target_path.clone();
                        let old_args = slot.arguments.clone();
                        let mut u: AppEntry = patch_json(slot, changes, &["Id", "SourceKey", "CreatedUtc", "LastLaunchedUtc", "LaunchCount"])?;
                        if old_target != u.target_path || old_args != u.arguments {
                            u.lnk_path.clear();
                        }
                        *slot = u.clone();
                        updated_out = Some(u);
                        break;
                    }
                }
                result = serde_json::to_value(updated_out.ok_or("找不到应用")?).unwrap_or(Value::Null);
            }
            "deleteApp" | "moveApp" => {
                let app_id = p.get("appId").and_then(Value::as_str).ok_or("缺少 appId")?;
                let mut removed: Option<AppEntry> = None;
                for cat in &mut next.launcher.categories {
                    if let Some(pos) = cat.items.iter().position(|a| a.id == app_id) {
                        removed = Some(cat.items.remove(pos));
                        break;
                    }
                }
                let moved = removed.ok_or("找不到应用")?;
                if method == "moveApp" {
                    let dest = next.launcher.categories.iter_mut().find(|c| c.id == cat_id).ok_or("找不到目标分类")?;
                    let idx = p.get("index").and_then(Value::as_u64).map(|v| v as usize).unwrap_or(dest.items.len()).min(dest.items.len());
                    dest.items.insert(idx, moved);
                }
            }
            "reorderApps" => {
                let ids: Vec<String> = serde_json::from_value(p.get("ids").cloned().unwrap_or(Value::Null)).map_err(|e| e.to_string())?;
                let cat = next.launcher.categories.iter_mut().find(|c| c.id == cat_id).ok_or("找不到分类")?;
                reorder_by_id(&mut cat.items, &ids, |a| &a.id)?;
            }
            "commitGeekDeskImport" => {
                let file = self.resolve_import_path(p, true)?;
                let ow = p.get("overwrite").and_then(Value::as_bool).unwrap_or(false);
                let cache = IconCacheStore::new(&self.paths);
                let res = GeekDeskNrbfReader::import_into_state(&file, &mut next, &cache, ow).map_err(|e| e.to_string())?;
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
                    let r = LegacySuiteMigrator::import_right_desk(Path::new(""), &mut next, Some(&cache), ow).map_err(|e| e.to_string())?;
                    result = serde_json::to_value(r).unwrap_or(Value::Null);
                } else if src == "rightpeek" {
                    let r = LegacySuiteMigrator::import_right_peek(Path::new(""), &mut next, ow).map_err(|e| e.to_string())?;
                    result = serde_json::to_value(r).unwrap_or(Value::Null);
                } else {
                    return Err(format!("不支持的迁移来源: {src}"));
                }
            }
            "saveGestureRule" => {
                let mut rule: GestureRule = serde_json::from_value(p.get("rule").cloned().unwrap_or(Value::Null)).map_err(|e| e.to_string())?;
                if rule.id.trim().is_empty() {
                    rule.id = format!("{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
                }
                if rule.app.trim().is_empty() {
                    rule.app = "*".into();
                }
                if rule.action_type == GestureActionType::LAUNCH_APP {
                    let target_id = if rule.app_entry_id.trim().is_empty() { &rule.action_value } else { &rule.app_entry_id };
                    let a = find_app(&next, target_id)?;
                    rule.action_value = a.id.clone();
                    rule.app_entry_id = a.id.clone();
                }
                if rule.sign.trim().is_empty() || !ShortcutParser::validate_action(&rule.action_type, &rule.action_value, &rule.app) {
                    return Err("手势或动作无效".into());
                }
                if next.gesture.rules.iter().any(|r| r.id != rule.id && r.sign == rule.sign && r.app.eq_ignore_ascii_case(&rule.app)) {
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
                let pos = next.gesture.rules.iter().position(|r| r.id == rid).ok_or("找不到手势规则")?;
                next.gesture.rules.remove(pos);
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

    pub fn handle_window_msg(&mut self, msg: u32, wparam: WPARAM, _lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_SIZE => {
                self.on_resize();
                Some(LRESULT(0))
            }
            WM_ACTIVATE => {
                if (wparam.0 & 0xFFFF) == 0 && self.visible && !self.blur_held {
                    if self.callbacks.get_state().launcher.close_on_blur {
                        self.hide();
                    }
                }
                Some(LRESULT(0))
            }
            WM_HOST_RPC_READY => {
                self.flush_pending_route();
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

fn reorder_by_id<T, F>(list: &mut Vec<T>, ids: &[String], key: F) -> Result<(), String>
where
    F: Fn(&T) -> &str,
{
    if ids.len() != list.len() {
        return Err("排序列表不完整".into());
    }
    let set: HashSet<&str> = ids.iter().map(String::as_str).collect();
    if set.len() != ids.len() {
        return Err("排序列表存在重复项".into());
    }
    let mut old = std::mem::take(list);
    for id in ids {
        let pos = old.iter().position(|x| key(x) == id).ok_or("排序列表包含未知 ID")?;
        list.push(old.remove(pos));
    }
    Ok(())
}
