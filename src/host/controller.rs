use crate::core::logger::RollingLogger;
use crate::core::models::AppState;
use crate::core::paths::AppPaths;
use crate::core::store::AtomicConfigStore;
use crate::host::launcher_host::{LauncherCallbacks, LauncherHost};
use crate::host::peek_host::{PeekCallbacks, PeekHost};
use crate::host::resources::Lite2allsResources;
use crate::host::search_host::{SearchCallbacks, SearchHost};
use crate::host::settings_host::{SettingsCallbacks, SettingsHost};
use crate::host::tray::{
    TrayIcon, CMD_CHECK_UPDATE, CMD_EXIT, CMD_GESTURES, CMD_QUICK_SEARCH, CMD_RECENT_PEEK,
    CMD_SETTINGS, CMD_SHOW_LAUNCHER, CMD_TOGGLE_GESTURE_PAUSE, CMD_TOGGLE_PEEK_PAUSE,
    CMD_TOGGLE_SEARCH_PAUSE, NIN_BALLOONUSERCLICK, WM_TRAY_ICON,
};
use crate::native::backdrop::BackdropCapture;
use crate::native::file_dialog::{DialogWatchEvent, FileDialogWatcher};
use crate::native::ipc::SingleInstanceIpc;
use crate::native::keyboard_hook::{
    KeyboardHookService, WM_EXPLORER_TYPE, WM_PEEK_TRIGGER, WM_SEARCH_PEEK, WM_SEARCH_TRIGGER,
};
use crate::native::mouse_hook::{GestureCommand, MouseHookService};
use crate::native::scanner::{DirectoryIndexProvider, SharedFileIndex};
use crate::native::updater::ReleaseUpdater;
use crate::native::win32::{enable_per_monitor_dpi, get_window_rect, to_wide_null};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DispatchMessageW, GetMessageW, PostMessageW, PostQuitMessage, SetTimer,
    TranslateMessage, MSG, SW_SHOWNORMAL, WM_LBUTTONUP, WM_QUIT, WM_RBUTTONUP, WM_TIMER,
};

pub const WM_CTRL_IPC: u32 = 0x8000 + 301;
pub const WM_CTRL_GESTURE: u32 = 0x8000 + 302;
pub const WM_CTRL_INDEX_STATUS: u32 = 0x8000 + 303;
pub const WM_CTRL_OPEN_SEARCH: u32 = 0x8000 + 304;
pub const WM_CTRL_OPEN_PEEK_RECENT: u32 = 0x8000 + 305;
pub const WM_CTRL_OPEN_SETTINGS: u32 = 0x8000 + 306;
pub const WM_CTRL_QUIT: u32 = 0x8000 + 307;
pub const WM_CTRL_OPEN_PREVIEW: u32 = 0x8000 + 308;
pub const WM_CTRL_STATE_COMMITTED: u32 = 0x8000 + 309;
const WM_CTRL_HANDOFF_TO_LAUNCHER: u32 = 0x8000 + 310;

const TIMER_MAINTENANCE: usize = 1;
const TIMER_DIALOG_POLL: usize = 2;
const TIMER_AUTO_UPDATE: usize = 3;

thread_local! {
    static ACTIVE_CONTROLLER: RefCell<Option<*mut AppRuntime>> = const { RefCell::new(None) };
}

type PendingPreview = (String, Option<(isize, bool)>);

struct SharedState {
    state: RwLock<AppState>,
    store: Mutex<AtomicConfigStore>,
    logger: RollingLogger,
    index: Arc<DirectoryIndexProvider>,
    updater: Arc<ReleaseUpdater>,
    preview_mode: bool,
    main_hwnd: Mutex<isize>,
    pending_ipc: Mutex<Vec<Vec<String>>>,
    pending_gestures: Mutex<Vec<GestureCommand>>,
    pending_preview: Mutex<Option<PendingPreview>>,
    pending_settings_route: Mutex<Option<(String, Option<String>)>>,
    pending_launcher_handoff: Mutex<Option<(RECT, bool, Option<RECT>)>>,
    pending_state_commit: Mutex<Option<(AppState, AppState)>>,
    kb_hook_paused_peek: Mutex<bool>,
    kb_hook_paused_search: Mutex<bool>,
}

impl SharedState {
    fn main_hwnd(&self) -> HWND {
        let raw = *self.main_hwnd.lock().unwrap();
        HWND(raw as *mut _)
    }

    fn post_main(&self, msg: u32, wparam: usize, lparam: isize) {
        let h = self.main_hwnd();
        if !h.0.is_null() {
            unsafe {
                let _ = PostMessageW(h, msg, WPARAM(wparam), LPARAM(lparam));
            }
        }
    }
}

struct CallbacksImpl(Arc<SharedState>);

impl LauncherCallbacks for CallbacksImpl {
    fn get_state(&self) -> AppState {
        self.0.state.read().unwrap().clone()
    }
    fn commit_state(&self, mut next: AppState) {
        let prev = self.0.state.read().unwrap().clone();
        if let Ok(mut g) = self.0.state.write() {
            *g = next.clone();
        }
        if !self.0.preview_mode {
            let _ = self.0.store.lock().unwrap().save(&mut next);
        }
        if let Ok(mut pending) = self.0.pending_state_commit.lock() {
            *pending = Some((prev, next));
        }
        self.0.post_main(WM_CTRL_STATE_COMMITTED, 0, 0);
    }
    fn search_index_status(&self) -> Value {
        serde_json::to_value(self.0.index.status()).unwrap_or(Value::Null)
    }
    fn update_status(&self) -> Value {
        serde_json::to_value(self.0.updater.get_status()).unwrap_or(Value::Null)
    }
    fn check_update(&self) -> Value {
        let mirror = self.0.state.read().unwrap().update.mirror_prefix.clone();
        let dto = self.0.updater.check_for_update(&mirror, |_| {});
        serde_json::to_value(dto).unwrap_or(Value::Null)
    }
    fn apply_update(&self) -> Result<(), String> {
        let mirror = self.0.state.read().unwrap().update.mirror_prefix.clone();
        let res = self.0.updater.apply_update(&mirror, |_| {});
        if res.is_ok() {
            self.0.post_main(WM_CTRL_QUIT, 0, 0);
        }
        res
    }
    fn open_quick_search(&self) {
        self.0.post_main(WM_CTRL_OPEN_SEARCH, 0, 0);
    }
    fn rebuild_search_index(&self) {
        self.0.index.trigger_rebuild();
    }
    fn open_quick_peek_recent(&self) {
        self.0.post_main(WM_CTRL_OPEN_PEEK_RECENT, 0, 0);
    }
    fn open_settings_view(&self, view: &str, anchor: Option<&str>) {
        if let Ok(mut g) = self.0.pending_settings_route.lock() {
            *g = Some((view.to_string(), anchor.map(str::to_string)));
        }
        self.0.post_main(WM_CTRL_OPEN_SETTINGS, 0, 0);
    }
    fn set_hotkey_recording(&self, active: bool) {
        ACTIVE_CONTROLLER.with(|cell| {
            if let Some(ptr) = *cell.borrow() {
                unsafe {
                    if let Some(ref kb) = (*ptr).kb_hook {
                        kb.pause_for_recording(active);
                    }
                }
            }
        });
    }
    fn relaunch_as_admin(&self) {
        if let Ok(exe) = std::env::current_exe() {
            let w_verb = to_wide_null("runas");
            let w_exe = to_wide_null(&exe.to_string_lossy());
            let w_args = to_wide_null("--relaunch");
            unsafe {
                let r = ShellExecuteW(
                    HWND::default(),
                    PCWSTR(w_verb.as_ptr()),
                    PCWSTR(w_exe.as_ptr()),
                    PCWSTR(w_args.as_ptr()),
                    PCWSTR::null(),
                    SW_SHOWNORMAL,
                );
                if (r.0 as isize) > 32 {
                    self.0.post_main(WM_CTRL_QUIT, 0, 0);
                }
            }
        }
    }
    fn report(&self, msg: &str) {
        let _ = self.0.logger.write(msg);
    }
    fn quit(&self) {
        self.0.post_main(WM_CTRL_QUIT, 0, 0);
    }
    fn is_preview_mode(&self) -> bool {
        self.0.preview_mode
    }
    fn search_window_handle(&self) -> HWND {
        ACTIVE_CONTROLLER.with(|cell| {
            if let Some(ptr) = *cell.borrow() {
                unsafe { (*ptr).search.hwnd }
            } else {
                HWND::default()
            }
        })
    }
    fn is_search_foreground_eligible(&self) -> bool {
        ACTIVE_CONTROLLER.with(|cell| {
            if let Some(ptr) = *cell.borrow() {
                unsafe {
                    let s = &(*ptr).search;
                    s.visible && !s.compact && s.dialog_hwnd.0.is_null()
                }
            } else {
                false
            }
        })
    }
    fn on_launcher_activated(&self) {
        ACTIVE_CONTROLLER.with(|cell| {
            if let Some(ptr) = *cell.borrow() {
                unsafe {
                    (*ptr).search.keep_above_launcher();
                }
            }
        });
    }
    fn hide_associated_search(&self) {
        ACTIVE_CONTROLLER.with(|cell| {
            if let Some(ptr) = *cell.borrow() {
                unsafe {
                    let s = &mut (*ptr).search;
                    if s.visible && !s.compact && s.dialog_hwnd.0.is_null() {
                        s.hide();
                    }
                }
            }
        });
    }
}

impl SettingsCallbacks for CallbacksImpl {
    fn get_state(&self) -> AppState { LauncherCallbacks::get_state(self) }
    fn commit_state(&self, next: AppState) { LauncherCallbacks::commit_state(self, next) }
    fn search_index_status(&self) -> Value { LauncherCallbacks::search_index_status(self) }
    fn update_status(&self) -> Value { LauncherCallbacks::update_status(self) }
    fn check_update(&self) -> Value { LauncherCallbacks::check_update(self) }
    fn apply_update(&self) -> Result<(), String> { LauncherCallbacks::apply_update(self) }
    fn open_launcher(&self) {
        ACTIVE_CONTROLLER.with(|cell| {
            if let Some(ptr) = *cell.borrow() {
                unsafe { (*ptr).launcher.show(Some("launcher"), None); }
            }
        });
    }
    fn on_settings_ready_handoff(&self) {
        ACTIVE_CONTROLLER.with(|cell| {
            if let Some(ptr) = *cell.borrow() {
                unsafe { (*ptr).launcher.hide_for_handoff(); }
            }
        });
    }
    fn on_settings_handoff_failed(&self) {
        ACTIVE_CONTROLLER.with(|cell| {
            if let Some(ptr) = *cell.borrow() {
                unsafe {
                    let launcher = &mut (*ptr).launcher;
                    launcher.blur_held = false;
                    launcher.pending_switch_tab = None;
                    launcher.invalidate();
                }
            }
        });
    }
    fn handoff_to_launcher(&self, rect: RECT, maximized: bool, restore_bounds: Option<RECT>) {
        *self.0.pending_launcher_handoff.lock().unwrap() = Some((rect, maximized, restore_bounds));
        self.0.post_main(WM_CTRL_HANDOFF_TO_LAUNCHER, 0, 0);
    }
    fn open_quick_search(&self) { LauncherCallbacks::open_quick_search(self) }
    fn rebuild_search_index(&self) { LauncherCallbacks::rebuild_search_index(self) }
    fn open_quick_peek_recent(&self) { LauncherCallbacks::open_quick_peek_recent(self) }
    fn set_hotkey_recording(&self, active: bool) { LauncherCallbacks::set_hotkey_recording(self, active) }
    fn relaunch_as_admin(&self) { LauncherCallbacks::relaunch_as_admin(self) }
    fn report(&self, msg: &str) { LauncherCallbacks::report(self, msg) }
    fn quit(&self) { LauncherCallbacks::quit(self) }
    fn is_preview_mode(&self) -> bool { self.0.preview_mode }
}

impl PeekCallbacks for CallbacksImpl {
    fn get_state(&self) -> AppState {
        LauncherCallbacks::get_state(self)
    }
    fn commit_state(&self, next: AppState) {
        LauncherCallbacks::commit_state(self, next)
    }
    fn open_main_settings(&self, section: &str) {
        if let Ok(mut g) = self.0.pending_settings_route.lock() {
            *g = Some(("settings".to_string(), Some(section.to_string())));
        }
        self.0.post_main(WM_CTRL_OPEN_SETTINGS, 0, 0);
    }
    fn set_peek_showing(&self, showing: bool) {
        ACTIVE_CONTROLLER.with(|cell| {
            if let Some(ptr) = *cell.borrow() {
                unsafe {
                    if let Some(ref kb) = (*ptr).kb_hook {
                        kb.set_showing(showing);
                    }
                }
            }
        });
    }
    fn set_peek_suppressed(&self, suppressed: bool) {
        ACTIVE_CONTROLLER.with(|cell| {
            if let Some(ptr) = *cell.borrow() {
                unsafe {
                    if let Some(ref kb) = (*ptr).kb_hook {
                        kb.set_suppressed(suppressed);
                    }
                }
            }
        });
    }
    fn set_peek_arrows(&self, allow: bool, input_focused: bool) {
        ACTIVE_CONTROLLER.with(|cell| {
            if let Some(ptr) = *cell.borrow() {
                unsafe {
                    if let Some(ref kb) = (*ptr).kb_hook {
                        kb.set_arrow_capture(allow, allow);
                        kb.set_input_focused(input_focused);
                    }
                }
            }
        });
    }
    fn set_hotkey_recording(&self, active: bool) {
        LauncherCallbacks::set_hotkey_recording(self, active)
    }
    fn report(&self, msg: &str) {
        LauncherCallbacks::report(self, msg)
    }
    fn quit(&self) {
        LauncherCallbacks::quit(self)
    }
    fn is_preview_mode(&self) -> bool {
        self.0.preview_mode
    }
}

impl SearchCallbacks for CallbacksImpl {
    fn get_state(&self) -> AppState {
        LauncherCallbacks::get_state(self)
    }
    fn search_index_status(&self) -> Value {
        LauncherCallbacks::search_index_status(self)
    }
    fn search_snapshot(&self) -> SharedFileIndex {
        self.0.index.snapshot()
    }
    fn rebuild_search_index(&self) {
        self.0.index.trigger_rebuild();
    }
    fn record_opened(&self, path: &str) {
        if let Ok(mut g) = self.0.state.write() {
            g.search.recent_opened.retain(|p| !p.eq_ignore_ascii_case(path));
            g.search.recent_opened.insert(0, path.to_string());
            if g.search.recent_opened.len() > 64 {
                g.search.recent_opened.truncate(64);
            }
            if !self.0.preview_mode {
                let _ = self.0.store.lock().unwrap().save(&mut g);
            }
        }
    }
    fn open_preview(&self, path: &str) {
        self.open_preview_with_source(path, None);
    }
    fn open_preview_with_source(&self, path: &str, explorer_source: Option<(HWND, bool)>) {
        if let Ok(mut pending) = self.0.pending_preview.lock() {
            let source = explorer_source.map(|(hwnd, desktop)| (hwnd.0 as isize, desktop));
            *pending = Some((path.to_string(), source));
        }
        self.0.post_main(WM_CTRL_OPEN_PREVIEW, 0, 0);
    }
    fn set_search_active(&self, active: bool) {
        ACTIVE_CONTROLLER.with(|cell| {
            if let Some(ptr) = *cell.borrow() {
                if let Some(ref kb) = unsafe { &(*ptr).kb_hook } {
                    kb.set_search_active(active);
                }
            }
        });
    }
    fn set_search_composing(&self, composing: bool) {
        ACTIVE_CONTROLLER.with(|cell| {
            if let Some(ptr) = *cell.borrow() {
                if let Some(ref kb) = unsafe { &(*ptr).kb_hook } {
                    kb.set_search_composing(composing);
                }
            }
        });
    }
    fn open_settings(&self, section: &str) {
        PeekCallbacks::open_main_settings(self, section)
    }
    fn report(&self, msg: &str) {
        LauncherCallbacks::report(self, msg)
    }
    fn is_preview_mode(&self) -> bool {
        self.0.preview_mode
    }
    fn is_launcher_visible(&self) -> bool {
        ACTIVE_CONTROLLER.with(|cell| {
            if let Some(ptr) = *cell.borrow() {
                unsafe { (*ptr).launcher.visible }
            } else {
                false
            }
        })
    }
    fn launcher_window_handle(&self) -> HWND {
        self.0.main_hwnd()
    }
    fn check_launcher_blur(&self) {
        ACTIVE_CONTROLLER.with(|cell| {
            if let Some(ptr) = *cell.borrow() {
                unsafe { (*ptr).launcher.check_blur(); }
            }
        });
    }
}

struct AppRuntime {
    shared: Arc<SharedState>,
    launcher: LauncherHost,
    settings: SettingsHost,
    peek: PeekHost,
    search: SearchHost,
    tray: Option<TrayIcon>,
    kb_hook: Option<KeyboardHookService>,
    mouse_hook: Option<MouseHookService>,
    dialog_watcher: FileDialogWatcher,
    started_at: Instant,
    auto_update_fired: bool,
}

unsafe extern "system" fn launcher_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let mut handled = None;
    ACTIVE_CONTROLLER.with(|cell| {
        let opt = *cell.borrow();
        if let Some(ptr) = opt {
            let rt = &mut *ptr;
            if let Some(res) = rt.handle_global_msg(msg, wparam, lparam) {
                handled = Some(res);
            } else {
                handled = rt.launcher.handle_window_msg(msg, wparam, lparam);
            }
        }
    });
    handled.unwrap_or_else(|| DefWindowProcW(hwnd, msg, wparam, lparam))
}

unsafe extern "system" fn peek_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let mut handled = None;
    ACTIVE_CONTROLLER.with(|cell| {
        let opt = *cell.borrow();
        if let Some(ptr) = opt {
            let rt = &mut *ptr;
            if msg == WM_PEEK_TRIGGER {
                rt.handle_peek_trigger(wparam.0, HWND(lparam.0 as *mut _));
                handled = Some(LRESULT(0));
            } else {
                handled = rt.peek.handle_window_msg(msg, wparam, lparam);
            }
        }
    });
    handled.unwrap_or_else(|| DefWindowProcW(hwnd, msg, wparam, lparam))
}

unsafe extern "system" fn office_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let mut handled = None;
    ACTIVE_CONTROLLER.with(|cell| {
        let opt = *cell.borrow();
        if let Some(ptr) = opt {
            let rt = &mut *ptr;
            handled = rt.settings.handle_window_msg(msg, wparam, lparam);
        }
    });
    handled.unwrap_or_else(|| DefWindowProcW(hwnd, msg, wparam, lparam))
}

unsafe extern "system" fn search_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let mut handled = None;
    ACTIVE_CONTROLLER.with(|cell| {
        let opt = *cell.borrow();
        if let Some(ptr) = opt {
            let rt = &mut *ptr;
            if msg == WM_SEARCH_TRIGGER {
                if !*rt.shared.kb_hook_paused_search.lock().unwrap() {
                    rt.search.toggle_global();
                }
                handled = Some(LRESULT(0));
            } else if msg == WM_SEARCH_PEEK {
                rt.search.trigger_preview_selected();
                handled = Some(LRESULT(0));
            } else if msg == WM_EXPLORER_TYPE {
                if !*rt.shared.kb_hook_paused_search.lock().unwrap() {
                    let ch = char::from_u32(wparam.0 as u32).unwrap_or('a');
                    rt.search.show_explorer_type(HWND(lparam.0 as *mut _), ch);
                }
                handled = Some(LRESULT(0));
            } else {
                handled = rt.search.handle_window_msg(msg, wparam, lparam);
            }
        }
    });
    handled.unwrap_or_else(|| DefWindowProcW(hwnd, msg, wparam, lparam))
}

impl AppRuntime {
    fn ensure_peek_webview(&mut self) {
        self.peek.ensure_webview(|msg| {
            ACTIVE_CONTROLLER.with(|c| {
                if let Some(ptr) = *c.borrow() {
                    unsafe { (*ptr).peek.handle_rpc(msg); }
                }
            });
        });
    }

    fn ensure_settings_webview(&mut self) {
        self.settings.ensure_webview(|msg| {
            ACTIVE_CONTROLLER.with(|c| {
                if let Some(ptr) = *c.borrow() {
                    unsafe { (*ptr).settings.handle_rpc(msg); }
                }
            });
        });
    }

    fn open_settings(&mut self, view: &str, anchor: Option<&str>) {
        if self.launcher.visible {
            let handoff = get_window_rect(self.launcher.hwnd)
                .map(|rc| (rc, self.launcher.maximized, self.launcher.restore_bounds));
            self.launcher.blur_held = handoff.is_some();
            self.settings.show_with_handoff(view, anchor, handoff);
        } else {
            self.settings.show(view, anchor);
        }
        self.ensure_settings_webview();
    }

    fn open_peek(&mut self, path: &str) {
        self.ensure_peek_webview();
        self.peek.source_hwnd = None;
        let _ = self.peek.open_file(path, None, None, false);
    }

    fn handle_peek_trigger(&mut self, command: usize, target_hwnd: HWND) {
        if *self.shared.kb_hook_paused_peek.lock().unwrap() {
            return;
        }
        match command {
            0 => self.peek.hide(),
            1 => {
                self.ensure_peek_webview();
                self.peek.open_from_explorer(target_hwnd, false);
            }
            2 => {
                self.ensure_peek_webview();
                self.peek.open_from_explorer(target_hwnd, true);
            }
            37 | 38 => {
                let _ = self.peek.step_sibling(-1);
            }
            39 | 40 => {
                let _ = self.peek.step_sibling(1);
            }
            _ => {}
        }
    }

    fn dispatch_cli_args(&mut self, args: &[String]) {
        let cmd = args.first().map(String::as_str).unwrap_or("--background");
        match cmd {
            "--show" => self.launcher.show(Some("launcher"), None),
            "--background" => {}
            "--toggle" => self.launcher.toggle(),
            "--settings" => self.open_settings("settings", None),
            "--peek-settings" => self.open_settings("settings", Some("quickpeek")),
            "--search" => self.search.show_global(),
            "--search-settings" => self.open_settings("settings", Some("quicksearch")),
            "--preview" => {
                if let Some(path) = args.get(1) {
                    self.open_peek(path);
                }
            }
            "--exit" => unsafe {
                PostQuitMessage(0);
            },
            _ => {}
        }
    }

    fn handle_global_msg(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_CTRL_HANDOFF_TO_LAUNCHER => {
                let handoff = self.shared.pending_launcher_handoff.lock().unwrap().take();
                if let Some((rect, maximized, restore_bounds)) = handoff {
                    self.launcher.show_from_handoff(rect, maximized, restore_bounds);
                    self.settings.hide_for_handoff();
                }
                Some(LRESULT(0))
            }
            WM_TRAY_ICON => {
                let evt = lparam.0 as u32 & 0xFFFF;
                match evt {
                    WM_LBUTTONUP => {
                        self.launcher.toggle();
                    }
                    WM_RBUTTONUP => {
                        let g_paused = self.mouse_hook.as_ref().is_some_and(|m| m.is_paused());
                        let p_paused = *self.shared.kb_hook_paused_peek.lock().unwrap();
                        let s_paused = *self.shared.kb_hook_paused_search.lock().unwrap();
                        let upd_st = self.shared.updater.get_status();
                        let upd_label = if upd_st.phase == "available" {
                            format!("立即更新 ({})", upd_st.latest_version)
                        } else {
                            "检查更新".to_string()
                        };
                        let cmd = self
                            .tray
                            .as_ref()
                            .map(|t| t.show_context_menu(g_paused, p_paused, s_paused, &upd_label))
                            .unwrap_or(0);
                        match cmd {
                            CMD_SHOW_LAUNCHER => {
                                self.launcher.show(Some("launcher"), None);
                            }
                            CMD_QUICK_SEARCH => {
                                self.search.show_global();
                            }
                            CMD_RECENT_PEEK => {
                                if let Some(p) = self.peek.last_path.clone() {
                                    self.open_peek(&p);
                                }
                            }
                            CMD_GESTURES => {
                                self.open_settings("gestures", None);
                            }
                            CMD_TOGGLE_GESTURE_PAUSE => {
                                if let Some(ref m) = self.mouse_hook {
                                    m.set_paused(!m.is_paused());
                                }
                            }
                            CMD_TOGGLE_PEEK_PAUSE => {
                                let mut g = self.shared.kb_hook_paused_peek.lock().unwrap();
                                *g = !*g;
                            }
                            CMD_TOGGLE_SEARCH_PAUSE => {
                                let mut g = self.shared.kb_hook_paused_search.lock().unwrap();
                                *g = !*g;
                            }
                            CMD_CHECK_UPDATE => {
                                self.open_settings("settings", Some("system"));
                                let mirror = self.shared.state.read().unwrap().update.mirror_prefix.clone();
                                let updater = self.shared.updater.clone();
                                let _ = std::thread::spawn(move || {
                                    updater.check_for_update(&mirror, |_| {});
                                });
                            }
                            CMD_SETTINGS => {
                                self.open_settings("settings", None);
                            }
                            CMD_EXIT => unsafe { PostQuitMessage(0); },
                            _ => {}
                        }
                    }
                    NIN_BALLOONUSERCLICK => {
                        self.open_settings("settings", Some("system"));
                    }
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_CTRL_IPC => {
                let cmds: Vec<Vec<String>> = self
                    .shared
                    .pending_ipc
                    .lock()
                    .ok()
                    .map(|mut q| std::mem::take(&mut *q))
                    .unwrap_or_default();
                for args in cmds {
                    self.dispatch_cli_args(&args);
                }
                Some(LRESULT(0))
            }
            WM_CTRL_GESTURE => {
                let cmds: Vec<GestureCommand> = self
                    .shared
                    .pending_gestures
                    .lock()
                    .ok()
                    .map(|mut q| std::mem::take(&mut *q))
                    .unwrap_or_default();
                for cmd in cmds {
                    match cmd {
                        GestureCommand::ToggleLauncher => {
                            self.launcher.toggle();
                        }
                        GestureCommand::ToggleQuickSearch => {
                            self.search.toggle_global();
                        }
                        GestureCommand::OpenSettings => {
                            self.open_settings("gestures", None);
                        }
                        GestureCommand::QuickPeekSelected { target_hwnd } => {
                            self.ensure_peek_webview();
                            self.peek.open_from_explorer(HWND(target_hwnd as *mut _), false);
                        }
                        GestureCommand::LaunchApp { app_entry_id, name } => {
                            let st_ro = self.shared.state.read().unwrap().clone();
                            for a in st_ro
                                .launcher
                                .categories
                                .iter()
                                .flat_map(|c| c.items.iter())
                                .filter(|i| i.id == app_entry_id)
                            {
                                let r = crate::native::launcher::launch(a);
                                if !r.ok {
                                    let _ = self.shared.logger.write(&format!("手势启动失败({name}): {:?}", r.error_message));
                                }
                                break;
                            }
                        }
                        GestureCommand::MouseActivity => {
                            if let Some(ref kb) = self.kb_hook {
                                kb.notify_mouse_activity();
                            }
                        }
                        GestureCommand::ReportError { message } => {
                            let _ = self.shared.logger.write(&message);
                        }
                    }
                }
                Some(LRESULT(0))
            }
            WM_CTRL_INDEX_STATUS => {
                let status = serde_json::to_value(self.shared.index.status()).unwrap_or(Value::Null);
                if self.settings.loaded && self.settings.visible {
                    self.settings.post(&json!({ "type": "searchIndexStatus", "data": status }));
                }
                self.search.push_index_status(status);
                Some(LRESULT(0))
            }
            WM_CTRL_STATE_COMMITTED => {
                let pair = self.shared.pending_state_commit.lock().ok().and_then(|mut g| g.take());
                if let Some((old, next)) = pair {
                    let glass_changed = serde_json::to_string(&old.glass).ok() != serde_json::to_string(&next.glass).ok();
                    let gesture_changed = serde_json::to_string(&old.gesture).ok() != serde_json::to_string(&next.gesture).ok();
                    let peek_changed = serde_json::to_string(&old.peek).ok() != serde_json::to_string(&next.peek).ok();
                    let search_changed = serde_json::to_string(&old.search).ok() != serde_json::to_string(&next.search).ok();
                    if search_changed {
                        self.shared.index.reload(next.search.clone());
                        if let Some(ref kb) = self.kb_hook {
                            kb.reload_search(&next.search);
                        }
                    }
                    if search_changed || glass_changed {
                        self.search.sync_settings();
                    }
                    if gesture_changed {
                        if let Some(ref m) = self.mouse_hook {
                            m.refresh_settings(&next.gesture);
                        }
                    }
                    if peek_changed {
                        if let Some(ref kb) = self.kb_hook {
                            let _ = kb.reload_peek(&next.peek);
                        }
                    }
                    if peek_changed || glass_changed {
                        self.peek.sync_settings();
                    }
                    self.settings.on_state_committed(&next.glass);
                    self.launcher.on_state_committed(&old.glass, &next.glass);
                }
                Some(LRESULT(0))
            }
            WM_CTRL_OPEN_SEARCH => {
                self.search.show_global();
                Some(LRESULT(0))
            }
            WM_CTRL_OPEN_PEEK_RECENT => {
                if let Some(p) = self.peek.last_path.clone() {
                    self.open_peek(&p);
                }
                Some(LRESULT(0))
            }
            WM_CTRL_OPEN_PREVIEW => {
                let pending = self.shared.pending_preview.lock().unwrap().take();
                if let Some((path, source)) = pending {
                    self.ensure_peek_webview();
                    let source = source.map(|(raw, desktop)| (HWND(raw as *mut _), desktop));
                    let _ = self.peek.open_from_search(&path, source);
                }
                Some(LRESULT(0))
            }
            WM_CTRL_OPEN_SETTINGS => {
                let route = self.shared.pending_settings_route.lock().unwrap().take();
                let (view, sec) = route.unwrap_or_else(|| ("settings".to_string(), None));
                self.open_settings(&view, sec.as_deref());
                Some(LRESULT(0))
            }
            WM_CTRL_QUIT => unsafe {
                PostQuitMessage(0);
                Some(LRESULT(0))
            },
            WM_TIMER => {
                match wparam.0 {
                    TIMER_MAINTENANCE => {
                        self.peek.maybe_release_idle();
                        self.settings.maybe_release_idle();
                    }
                    TIMER_DIALOG_POLL => {
                        let sc = self.shared.state.read().unwrap().search.clone();
                        let ev = self.dialog_watcher.configure(sc.enabled && sc.file_dialog_dock, sc.enabled && sc.quick_switch)
                            .or_else(|| self.dialog_watcher.poll(self.search.hwnd));
                        if let Some(event) = ev {
                            match event {
                                DialogWatchEvent::Dock { hwnd, bounds, switched_folder } => {
                                    self.search.dock_dialog(HWND(hwnd as *mut _), bounds, switched_folder.as_deref());
                                }
                                DialogWatchEvent::Undock => self.search.undock_dialog(),
                            }
                        }
                    }
                    TIMER_AUTO_UPDATE => {
                        if !self.auto_update_fired && self.started_at.elapsed() >= Duration::from_secs(8) {
                            self.auto_update_fired = true;
                            let upd_cfg = self.shared.state.read().unwrap().update.clone();
                            if upd_cfg.auto_check && ReleaseUpdater::should_auto_check(&upd_cfg.last_checked_utc) {
                                let updater = self.shared.updater.clone();
                                let mirror = upd_cfg.mirror_prefix.clone();
                                let _ = std::thread::spawn(move || {
                                    updater.check_for_update(&mirror, |_| {});
                                });
                            }
                        }
                    }
                    _ => {}
                }
                Some(LRESULT(0))
            }
            _ => None,
        }
    }
}

pub fn resolve_primary_startup_args(initial_args: &[String]) -> Vec<String> {
    if initial_args.is_empty() {
        vec!["--background".to_string()]
    } else if initial_args[0] == "--relaunch" {
        vec!["--show".to_string()]
    } else {
        initial_args.to_vec()
    }
}

pub fn run_app(paths: AppPaths, initial_args: Vec<String>, preview_mode: bool) -> i32 {
    enable_per_monitor_dpi();
    let _ = paths.ensure_directories();

    let ipc = SingleInstanceIpc::new();
    if !ipc.is_primary() {
        let forward = if initial_args.is_empty() {
            vec!["--show".to_string()]
        } else if initial_args[0] == "--relaunch" {
            std::thread::sleep(Duration::from_millis(800));
            vec!["--show".to_string()]
        } else {
            initial_args
        };
        if forward[0] == "--exit" {
            let _ = ipc.send(&forward);
            return 0;
        }
        return if ipc.send(&forward) { 0 } else { 1 };
    }

    unsafe {
        let _ = OleInitialize(None);
    }

    let store = AtomicConfigStore::new(paths.clone());
    let state = store.load().unwrap_or_else(|_| crate::core::models::default_state());
    let logger = RollingLogger::new(&paths);
    let index = Arc::new(DirectoryIndexProvider::new(&paths));
    let updater = Arc::new(ReleaseUpdater::new(paths.clone(), &state.update.last_checked_utc));
    let shared_backdrop = Arc::new(BackdropCapture::new());
    let launcher_res = Arc::new(Lite2allsResources::new(&paths, shared_backdrop.clone()));
    let settings_res = Arc::new(Lite2allsResources::new(&paths, shared_backdrop));
    let peek_res = Arc::new(Lite2allsResources::new(&paths, Arc::new(BackdropCapture::new())));
    let search_res = Arc::new(Lite2allsResources::new(&paths, Arc::new(BackdropCapture::new())));

    let shared = Arc::new(SharedState {
        state: RwLock::new(state.clone()),
        store: Mutex::new(store),
        logger,
        index: index.clone(),
        updater: updater.clone(),
        preview_mode,
        main_hwnd: Mutex::new(0),
        pending_ipc: Mutex::new(Vec::new()),
        pending_gestures: Mutex::new(Vec::new()),
        pending_preview: Mutex::new(None),
        pending_settings_route: Mutex::new(None),
        pending_launcher_handoff: Mutex::new(None),
        pending_state_commit: Mutex::new(None),
        kb_hook_paused_peek: Mutex::new(false),
        kb_hook_paused_search: Mutex::new(false),
    });

    let cb = Arc::new(CallbacksImpl(shared.clone()));
    let launcher = LauncherHost::create(paths.clone(), launcher_res, cb.clone(), launcher_wnd_proc);
    let settings = SettingsHost::create(paths.clone(), settings_res, cb.clone(), settings_wnd_proc);
    let peek = PeekHost::create(paths.clone(), peek_res, cb.clone(), peek_wnd_proc, office_wnd_proc);
    let search = SearchHost::create(paths.clone(), search_res, cb.clone(), search_wnd_proc);

    *shared.main_hwnd.lock().unwrap() = launcher.hwnd.0 as isize;
    let tray = TrayIcon::new(launcher.hwnd);
    if let Some(ver) = updater.consume_just_updated_marker() {
        tray.show_balloon("Lite2allsRust 已更新", &format!("已更新至 v{ver}"));
    }

    let shared_for_ipc = shared.clone();
    ipc.start(move |args| {
        if let Ok(mut q) = shared_for_ipc.pending_ipc.lock() {
            q.push(args);
        }
        shared_for_ipc.post_main(WM_CTRL_IPC, 0, 0);
    });

    let shared_for_idx = shared.clone();
    let shared_for_log = shared.clone();
    index.set_callbacks(
        move || shared_for_idx.post_main(WM_CTRL_INDEX_STATUS, 0, 0),
        move |msg| { let _ = shared_for_log.logger.write(&msg); },
    );
    index.start(state.search.clone());

    let kb_hook = KeyboardHookService::new(peek.hwnd, &state.peek, search.hwnd, &state.search);
    let shared_for_gesture = shared.clone();
    let mut mouse_hook = MouseHookService::new(&state.gesture, move |cmd| {
        if let Ok(mut q) = shared_for_gesture.pending_gestures.lock() {
            q.push(cmd);
        }
        shared_for_gesture.post_main(WM_CTRL_GESTURE, 0, 0);
    });
    mouse_hook.set_search_hwnd(search.hwnd);
    mouse_hook.start();

    let mut runtime = Box::new(AppRuntime {
        shared: shared.clone(),
        launcher,
        settings,
        peek,
        search,
        tray: Some(tray),
        kb_hook: Some(kb_hook),
        mouse_hook: Some(mouse_hook),
        dialog_watcher: FileDialogWatcher::new(),
        started_at: Instant::now(),
        auto_update_fired: false,
    });

    let rt_ptr: *mut AppRuntime = &mut *runtime;
    ACTIVE_CONTROLLER.with(|cell| *cell.borrow_mut() = Some(rt_ptr));

    unsafe {
        SetTimer(runtime.launcher.hwnd, TIMER_MAINTENANCE, 10_000, None);
        SetTimer(runtime.launcher.hwnd, TIMER_DIALOG_POLL, 250, None);
        SetTimer(runtime.launcher.hwnd, TIMER_AUTO_UPDATE, 8_500, None);
    }

    let first_args = resolve_primary_startup_args(&initial_args);
    runtime.dispatch_cli_args(&first_args);

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            if msg.message == WM_QUIT {
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    // Clean shutdown
    ACTIVE_CONTROLLER.with(|cell| *cell.borrow_mut() = None);
    if let Some(mut kb) = runtime.kb_hook.take() {
        kb.stop();
    }
    if let Some(mut mh) = runtime.mouse_hook.take() {
        mh.stop();
    }
    if let Some(mut t) = runtime.tray.take() {
        t.remove();
    }
    runtime.peek.release_webview();
    runtime.settings.release_webview();
    runtime.launcher.revoke_drop();
    runtime.peek.reset_office();
    shared.index.stop();
    ipc.stop();
    unsafe {
        OleUninitialize();
    }
    0
}
