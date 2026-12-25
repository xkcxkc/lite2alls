use crate::core::logger::RollingLogger;
use crate::core::models::AppState;
use crate::core::paths::AppPaths;
use crate::core::search_index::CompactFileIndex;
use crate::core::store::AtomicConfigStore;
use crate::host::launcher_host::{LauncherCallbacks, LauncherHost};
use crate::host::peek_host::{PeekCallbacks, PeekHost};
use crate::host::resources::Lite2allsResources;
use crate::host::search_host::{SearchCallbacks, SearchHost};
use crate::host::tray::{
    TrayIcon, CMD_CHECK_UPDATE, CMD_EXIT, CMD_GESTURES, CMD_QUICK_SEARCH, CMD_RECENT_PEEK,
    CMD_SETTINGS, CMD_SHOW_LAUNCHER, CMD_TOGGLE_GESTURE_PAUSE, CMD_TOGGLE_PEEK_PAUSE,
    CMD_TOGGLE_SEARCH_PAUSE, NIN_BALLOONUSERCLICK, WM_TRAY_ICON,
};
use crate::native::backdrop::BackdropCapture;
use crate::native::file_dialog::{DialogWatchEvent, FileDialogWatcher};
use crate::native::ipc::SingleInstanceIpc;
use crate::native::keyboard_hook::{
    KeyboardHookService, WM_EXPLORER_TYPE, WM_PEEK_TRIGGER, WM_SEARCH_TRIGGER,
};
use crate::native::mouse_hook::{GestureCommand, MouseHookService};
use crate::native::scanner::DirectoryIndexProvider;
use crate::native::updater::ReleaseUpdater;
use crate::native::win32::{enable_per_monitor_dpi, to_wide_null};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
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

const TIMER_MAINTENANCE: usize = 1;
const TIMER_DIALOG_POLL: usize = 2;
const TIMER_AUTO_UPDATE: usize = 3;

thread_local! {
    static ACTIVE_CONTROLLER: RefCell<Option<*mut AppRuntime>> = const { RefCell::new(None) };
}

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
    pending_preview_path: Mutex<Option<String>>,
    pending_settings_section: Mutex<Option<String>>,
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
        if let Ok(mut g) = self.0.state.write() {
            *g = next.clone();
        }
        if !self.0.preview_mode {
            let _ = self.0.store.lock().unwrap().save(&mut next);
        }
        self.0.index.reload(next.search);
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
}

impl PeekCallbacks for CallbacksImpl {
    fn get_state(&self) -> AppState {
        LauncherCallbacks::get_state(self)
    }
    fn commit_state(&self, next: AppState) {
        LauncherCallbacks::commit_state(self, next)
    }
    fn open_main_settings(&self, section: &str) {
        if let Ok(mut g) = self.0.pending_settings_section.lock() {
            *g = Some(section.to_string());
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
    fn search_snapshot(&self) -> Arc<CompactFileIndex> {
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
        if let Ok(mut g) = self.0.pending_preview_path.lock() {
            *g = Some(path.to_string());
        }
        self.0.post_main(WM_CTRL_OPEN_PREVIEW, 0, 0);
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
}

struct AppRuntime {
    shared: Arc<SharedState>,
    launcher: LauncherHost,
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
    fn handle_peek_trigger(&mut self, command: usize, target_hwnd: HWND) {
        if *self.shared.kb_hook_paused_peek.lock().unwrap() {
            return;
        }
        match command {
            0 => self.peek.hide(),
            1 => {
                self.peek.ensure_webview(|msg| {
                    ACTIVE_CONTROLLER.with(|c| {
                        if let Some(ptr) = *c.borrow() {
                            unsafe { (*ptr).peek.handle_rpc(msg); }
                        }
                    });
                });
                self.peek.open_from_explorer(target_hwnd, false);
            }
            2 => {
                self.peek.ensure_webview(|msg| {
                    ACTIVE_CONTROLLER.with(|c| {
                        if let Some(ptr) = *c.borrow() {
                            unsafe { (*ptr).peek.handle_rpc(msg); }
                        }
                    });
                });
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

    fn ensure_all_webviews(&mut self) {
        self.launcher.ensure_webview(|msg| {
            ACTIVE_CONTROLLER.with(|c| {
                if let Some(ptr) = *c.borrow() {
                    unsafe { (*ptr).launcher.handle_rpc(msg); }
                }
            });
        });
        self.peek.ensure_webview(|msg| {
            ACTIVE_CONTROLLER.with(|c| {
                if let Some(ptr) = *c.borrow() {
                    unsafe { (*ptr).peek.handle_rpc(msg); }
                }
            });
        });
        self.search.ensure_webview(|msg| {
            ACTIVE_CONTROLLER.with(|c| {
                if let Some(ptr) = *c.borrow() {
                    unsafe { (*ptr).search.handle_rpc(msg); }
                }
            });
        });
    }

    fn dispatch_cli_args(&mut self, args: &[String]) {
        let cmd = args.first().map(String::as_str).unwrap_or("--show");
        self.ensure_all_webviews();
        match cmd {
            "--show" => self.launcher.show(Some("launcher"), None),
            "--background" => {}
            "--toggle" => self.launcher.toggle(),
            "--settings" => self.launcher.show(Some("settings"), None),
            "--peek-settings" => self.launcher.show(Some("settings"), Some("quickpeek")),
            "--search" => self.search.show_global(),
            "--search-settings" => self.launcher.show(Some("settings"), Some("quicksearch")),
            "--preview" => {
                if let Some(path) = args.get(1) {
                    let _ = self.peek.open_file(path, None, None, false);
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
            WM_TRAY_ICON => {
                let evt = lparam.0 as u32 & 0xFFFF;
                match evt {
                    WM_LBUTTONUP => {
                        self.ensure_all_webviews();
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
                                self.ensure_all_webviews();
                                self.launcher.show(Some("launcher"), None);
                            }
                            CMD_QUICK_SEARCH => {
                                self.ensure_all_webviews();
                                self.search.show_global();
                            }
                            CMD_RECENT_PEEK => {
                                if let Some(p) = self.peek.last_path.clone() {
                                    self.ensure_all_webviews();
                                    let _ = self.peek.open_file(&p, None, None, false);
                                }
                            }
                            CMD_GESTURES => {
                                self.ensure_all_webviews();
                                self.launcher.show(Some("gestures"), None);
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
                                self.ensure_all_webviews();
                                self.launcher.show(Some("settings"), Some("system"));
                                let mirror = self.shared.state.read().unwrap().update.mirror_prefix.clone();
                                let updater = self.shared.updater.clone();
                                let _ = std::thread::spawn(move || {
                                    updater.check_for_update(&mirror, |_| {});
                                });
                            }
                            CMD_SETTINGS => {
                                self.ensure_all_webviews();
                                self.launcher.show(Some("settings"), None);
                            }
                            CMD_EXIT => unsafe { PostQuitMessage(0); },
                            _ => {}
                        }
                    }
                    NIN_BALLOONUSERCLICK => {
                        self.ensure_all_webviews();
                        self.launcher.show(Some("settings"), Some("system"));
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
                            self.ensure_all_webviews();
                            self.launcher.toggle();
                        }
                        GestureCommand::ToggleQuickSearch => {
                            self.ensure_all_webviews();
                            self.search.toggle_global();
                        }
                        GestureCommand::OpenSettings => {
                            self.ensure_all_webviews();
                            self.launcher.show(Some("gestures"), None);
                        }
                        GestureCommand::QuickPeekSelected { target_hwnd } => {
                            self.ensure_all_webviews();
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
                self.launcher.post(&json!({ "type": "searchIndexStatus", "data": status }));
                Some(LRESULT(0))
            }
            WM_CTRL_OPEN_SEARCH => {
                self.ensure_all_webviews();
                self.search.show_global();
                Some(LRESULT(0))
            }
            WM_CTRL_OPEN_PEEK_RECENT => {
                if let Some(p) = self.peek.last_path.clone() {
                    self.ensure_all_webviews();
                    let _ = self.peek.open_file(&p, None, None, false);
                }
                Some(LRESULT(0))
            }
            WM_CTRL_OPEN_PREVIEW => {
                let path_opt = self.shared.pending_preview_path.lock().unwrap().take();
                if let Some(p) = path_opt {
                    self.ensure_all_webviews();
                    let _ = self.peek.open_file(&p, None, None, false);
                }
                Some(LRESULT(0))
            }
            WM_CTRL_OPEN_SETTINGS => {
                let sec = self.shared.pending_settings_section.lock().unwrap().take();
                self.ensure_all_webviews();
                self.launcher.show(Some("settings"), sec.as_deref());
                Some(LRESULT(0))
            }
            WM_CTRL_QUIT => unsafe {
                PostQuitMessage(0);
                Some(LRESULT(0))
            },
            WM_TIMER => {
                match wparam.0 {
                    TIMER_MAINTENANCE => {
                        self.launcher.maybe_release_low_memory();
                        if let Some(ref m) = self.mouse_hook {
                            m.refresh_settings(&self.shared.state.read().unwrap().gesture);
                        }
                    }
                    TIMER_DIALOG_POLL => {
                        let sc = self.shared.state.read().unwrap().search.clone();
                        let ev = self.dialog_watcher.configure(sc.enabled && sc.file_dialog_dock, sc.enabled && sc.quick_switch)
                            .or_else(|| self.dialog_watcher.poll(self.search.hwnd));
                        if let Some(event) = ev {
                            match event {
                                DialogWatchEvent::Dock { hwnd, bounds, switched_folder } => {
                                    self.search.ensure_webview(|msg| {
                                        ACTIVE_CONTROLLER.with(|c| {
                                            if let Some(ptr) = *c.borrow() {
                                                unsafe { (*ptr).search.handle_rpc(msg); }
                                            }
                                        });
                                    });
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
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    let store = AtomicConfigStore::new(paths.clone());
    let state = store.load().unwrap_or_else(|_| crate::core::models::default_state());
    let logger = RollingLogger::new(&paths);
    let index = Arc::new(DirectoryIndexProvider::new(&paths));
    let updater = Arc::new(ReleaseUpdater::new(paths.clone(), &state.update.last_checked_utc));
    let capture = Arc::new(BackdropCapture::new());
    let resources = Arc::new(Lite2allsResources::new(&paths, capture));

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
        pending_preview_path: Mutex::new(None),
        pending_settings_section: Mutex::new(None),
        kb_hook_paused_peek: Mutex::new(false),
        kb_hook_paused_search: Mutex::new(false),
    });

    let cb = Arc::new(CallbacksImpl(shared.clone()));
    let launcher = LauncherHost::create(paths.clone(), resources.clone(), cb.clone(), launcher_wnd_proc);
    let peek = PeekHost::create(paths.clone(), resources.clone(), cb.clone(), peek_wnd_proc, office_wnd_proc);
    let search = SearchHost::create(paths.clone(), resources.clone(), cb.clone(), search_wnd_proc);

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

    let first_args = if initial_args.is_empty() {
        vec!["--show".to_string()]
    } else if initial_args[0] == "--relaunch" {
        vec!["--show".to_string()]
    } else {
        initial_args
    };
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
    runtime.peek.reset_office();
    shared.index.stop();
    ipc.stop();
    unsafe {
        CoUninitialize();
    }
    0
}
