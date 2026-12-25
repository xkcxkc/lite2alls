use crate::core::dtw::DtwRecognizer;
use crate::core::hotkey::{FullScreenPolicy, ShortcutParser};
use crate::core::models::{GestureActionType, GestureRule, GestureSettings};
use crate::native::overlay::{GestureHudWindow, TrailOverlayWindow};
use crate::native::win32::{
    current_pid, get_class_name, get_cursor_pos, get_desktop_window, get_foreground_window,
    get_module_handle, get_shell_window, get_window_bounds, monitor_bounds_for_window,
    resolve_process_name, root_window, set_foreground, window_from_point, window_pid, window_style,
};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    keybd_event, mouse_event, GetAsyncKeyState, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
    MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, MsgWaitForMultipleObjectsEx, PeekMessageW, PostMessageW,
    PostThreadMessageW, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, HHOOK,
    MSLLHOOKSTRUCT, MSG, MWMO_INPUTAVAILABLE, PM_REMOVE, QS_ALLINPUT, WH_MOUSE_LL,
    WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEHWHEEL, WM_MOUSEWHEEL, WM_QUIT,
    WM_RBUTTONDOWN, WM_RBUTTONUP, WM_XBUTTONDOWN,
};

const EVENT_SYSTEM_FOREGROUND: u32 = 0x0003;
const WINEVENT_OUTOFCONTEXT: u32 = 0x0000;

#[derive(Debug, Clone)]
pub enum GestureCommand {
    ToggleLauncher,
    ToggleQuickSearch,
    OpenSettings,
    QuickPeekSelected { target_hwnd: isize },
    LaunchApp { app_entry_id: String, name: String },
    ReportError { message: String },
    MouseActivity,
}

struct Options {
    enabled: bool,
    ignore_full_screen: bool,
    threshold_sq: f64,
    timeout_ms: u32,
    excluded: HashSet<String>,
    fs_allowed: HashSet<String>,
    settings: GestureSettings,
}

impl Options {
    fn from_settings(s: &GestureSettings) -> Self {
        let sd = s.start_distance.max(1) as f64;
        Self {
            enabled: s.enabled,
            ignore_full_screen: s.ignore_full_screen,
            threshold_sq: sd * sd,
            timeout_ms: s.timeout_ms.max(1) as u32,
            excluded: s
                .exclude_processes
                .iter()
                .map(|p| p.to_ascii_lowercase())
                .collect(),
            fs_allowed: s
                .full_screen_allow_processes
                .iter()
                .map(|p| p.to_ascii_lowercase())
                .collect(),
            settings: s.clone(),
        }
    }
}

struct Stroke {
    window: isize,
    fg_at_start: isize,
    is_desktop: bool,
    start_time: u32,
    epoch: u64,
    app: String,
    origin: POINT,
    last: POINT,
    drawing: bool,
    timed_out: bool,
    path: Vec<(f32, f32)>,
}

struct HookInner {
    own_pid: u32,
    paused: AtomicBool,
    stopped: AtomicBool,
    epoch: AtomicU64,
    event_count: AtomicU64,
    suppress_up: AtomicBool,
    options: RwLock<Arc<Options>>,
    current: Mutex<Option<Stroke>>,
    pid_cache: Mutex<HashMap<u32, String>>,
    fg_cached: AtomicIsize,
    search_hwnd: AtomicIsize,
    settings_sig: Mutex<String>,
    callback: Arc<dyn Fn(GestureCommand) + Send + Sync>,
    pending_finished: Mutex<Vec<Stroke>>,
    pending_clicks: Mutex<Vec<(isize, u64)>>,
}

static GLOBAL_MOUSE: Mutex<Option<Arc<HookInner>>> = Mutex::new(None);
static GLOBAL_MOUSE_HOOK: AtomicIsize = AtomicIsize::new(0);

unsafe extern "system" fn fg_event_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _id_event_thread: u32,
    _time: u32,
) {
    let maybe_inner = GLOBAL_MOUSE.lock().ok().and_then(|g| g.clone());
    if let Some(inner) = maybe_inner {
        if inner.stopped.load(Ordering::Acquire) {
            return;
        }
        let next = hwnd.0 as isize;
        let prev = inner.fg_cached.swap(next, Ordering::AcqRel);
        if next != prev {
            inner.epoch.fetch_add(1, Ordering::Release);
            if let Ok(mut g) = inner.current.lock() {
                if g.take().is_some() {
                    inner.suppress_up.store(true, Ordering::Release);
                }
            }
        }
    }
}

unsafe extern "system" fn mouse_hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let hhook = HHOOK(GLOBAL_MOUSE_HOOK.load(Ordering::Acquire) as *mut _);
    if code >= 0 {
        let maybe_inner = GLOBAL_MOUSE.lock().ok().and_then(|g| g.clone());
        if let Some(inner) = maybe_inner {
            inner.event_count.fetch_add(1, Ordering::Relaxed);
            if !inner.stopped.load(Ordering::Acquire) {
                let msg = wparam.0 as u32;
                let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
                let injected = (info.flags & 3) != 0; // LLMHF_INJECTED | LLMHF_LOWER_IL_INJECTED
                if !injected {
                    if matches!(
                        msg,
                        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN | WM_MOUSEWHEEL | WM_MOUSEHWHEEL
                    ) {
                        (inner.callback)(GestureCommand::MouseActivity);
                    }
                    let has_stroke = inner.current.lock().ok().is_some_and(|g| g.is_some());
                    if msg == WM_RBUTTONDOWN || msg == WM_RBUTTONUP || (msg == WM_MOUSEMOVE && has_stroke) {
                        if record_event(&inner, msg, info.pt, info.time) {
                            return LRESULT(1);
                        }
                    }
                }
            }
        }
    }
    CallNextHookEx(hhook, code, wparam, lparam)
}

fn cached_process_name(inner: &HookInner, pid: u32) -> String {
    if pid == 0 {
        return String::new();
    }
    if let Ok(g) = inner.pid_cache.lock() {
        if let Some(name) = g.get(&pid) {
            return name.clone();
        }
    }
    let name = resolve_process_name(pid);
    if !name.is_empty() {
        if let Ok(mut g) = inner.pid_cache.lock() {
            if g.len() >= 128 {
                g.clear();
            }
            g.insert(pid, name.clone());
        }
    }
    name
}

fn should_pass_through(inner: &HookInner, pt: POINT, opts: &Options) -> Option<(HWND, HWND, String, bool)> {
    if inner.paused.load(Ordering::Acquire) || !opts.enabled {
        return None;
    }
    if unsafe { GetAsyncKeyState(1) < 0 } {
        return None;
    }
    let hit = window_from_point(pt);
    let root = root_window(hit);
    if root.0.is_null() {
        return None;
    }
    let pid = window_pid(root);
    if pid == 0 || pid == inner.own_pid {
        return None;
    }
    let cls = get_class_name(root);
    if cls.is_empty() || FullScreenPolicy::is_system_ignored_class(&cls) {
        return None;
    }
    let fg = get_foreground_window();
    // Immediately sync fg_cached on right-button down so the 500ms fallback poll never
    // mistakes a recent foreground switch for a mid-stroke switch and cancels the gesture.
    inner.fg_cached.store(fg.0 as isize, Ordering::Release);
    let proc_name = cached_process_name(inner, pid);
    if !proc_name.is_empty() && opts.excluded.contains(&proc_name.to_ascii_lowercase()) {
        return None;
    }
    let is_desk = FullScreenPolicy::is_desktop_class(&cls)
        || root == get_desktop_window()
        || root == get_shell_window();
    let allowed_fs = !proc_name.is_empty() && opts.fs_allowed.contains(&proc_name.to_ascii_lowercase());
    if opts.ignore_full_screen && !is_desk && !allowed_fs {
        if let (Some(rc), Some(mon)) = (get_window_bounds(root), monitor_bounds_for_window(root)) {
            let style = window_style(root);
            if FullScreenPolicy::is_full_screen(
                &cls,
                style,
                [rc.left, rc.top, rc.right, rc.bottom],
                [mon.left, mon.top, mon.right, mon.bottom],
                is_desk,
                opts.ignore_full_screen,
                allowed_fs,
            ) {
                return None;
            }
        }
    }
    Some((root, fg, proc_name, is_desk))
}

fn record_event(inner: &HookInner, msg: u32, pt: POINT, time: u32) -> bool {
    let opts = inner.options.read().ok().map(|g| g.clone());
    let Some(opts) = opts else { return false };

    if msg == WM_RBUTTONDOWN {
        if let Ok(mut g) = inner.current.lock() {
            if g.take().is_some() {
                inner.suppress_up.store(true, Ordering::Release);
            }
        }
        inner.suppress_up.store(false, Ordering::Release);
        let Some((win, fg, proc_name, is_desk)) = should_pass_through(inner, pt, &opts) else {
            return false;
        };
        let stroke = Stroke {
            window: win.0 as isize,
            fg_at_start: fg.0 as isize,
            is_desktop: is_desk,
            start_time: time,
            epoch: inner.epoch.load(Ordering::Acquire),
            app: proc_name,
            origin: pt,
            last: pt,
            drawing: false,
            timed_out: false,
            path: Vec::with_capacity(64),
        };
        if let Ok(mut g) = inner.current.lock() {
            *g = Some(stroke);
            return true;
        }
        return false;
    }

    let mut guard = match inner.current.lock() {
        Ok(g) => g,
        Err(_) => return false,
    };
    let Some(stroke) = guard.as_mut() else {
        if msg == WM_RBUTTONUP && inner.suppress_up.swap(false, Ordering::AcqRel) {
            return true;
        }
        return false;
    };

    if !stroke.drawing && time.wrapping_sub(stroke.start_time) >= opts.timeout_ms {
        stroke.timed_out = true;
    }
    if !stroke.timed_out && (pt.x != stroke.last.x || pt.y != stroke.last.y) {
        let dx = (pt.x - stroke.origin.x) as f64;
        let dy = (pt.y - stroke.origin.y) as f64;
        if stroke.drawing || dx * dx + dy * dy >= opts.threshold_sq {
            if !stroke.drawing {
                stroke.path.push((stroke.origin.x as f32, stroke.origin.y as f32));
                stroke.drawing = true;
            }
            if stroke.path.len() >= 8192 {
                // Downsample preserving endpoints and recent detail
                let mut compact = Vec::with_capacity(4097);
                compact.push(stroke.path[0]);
                for i in 1..4096 {
                    compact.push(stroke.path[2 * i]);
                }
                stroke.path = compact;
            }
            stroke.last = pt;
            stroke.path.push((pt.x as f32, pt.y as f32));
        }
    }

    if msg != WM_RBUTTONUP {
        return false;
    }

    let finished = guard.take().unwrap();
    drop(guard);
    if finished.drawing {
        if let Ok(mut q) = inner.pending_finished.lock() {
            q.push(finished);
        }
    } else if let Ok(mut q) = inner.pending_clicks.lock() {
        q.push((finished.fg_at_start, finished.epoch));
    }
    true
}

fn execute_rule(inner: &HookInner, rule: &GestureRule, stroke: &Stroke, opts: &Options) {
    let search_hwnd = inner.search_hwnd.load(Ordering::Acquire);
    if search_hwnd != 0
        && stroke.fg_at_start == search_hwnd
        && !matches!(
            rule.action_type.as_str(),
            GestureActionType::TOGGLE_LAUNCHER
                | GestureActionType::TOGGLE_QUICK_SEARCH
                | GestureActionType::OPEN_SETTINGS
        )
    {
        return;
    }

    match rule.action_type.as_str() {
        GestureActionType::TOGGLE_LAUNCHER => (inner.callback)(GestureCommand::ToggleLauncher),
        GestureActionType::TOGGLE_QUICK_SEARCH => {
            (inner.callback)(GestureCommand::ToggleQuickSearch)
        }
        GestureActionType::OPEN_SETTINGS => (inner.callback)(GestureCommand::OpenSettings),
        GestureActionType::QUICK_PEEK_SELECTED => {
            (inner.callback)(GestureCommand::QuickPeekSelected {
                target_hwnd: stroke.window,
            })
        }
        GestureActionType::LAUNCH_APP => {
            let id = if rule.app_entry_id.trim().is_empty() {
                rule.action_value.clone()
            } else {
                rule.app_entry_id.clone()
            };
            (inner.callback)(GestureCommand::LaunchApp {
                app_entry_id: id,
                name: rule.name.clone(),
            });
        }
        GestureActionType::SHORTCUT => {
            if let Some((msg, wp)) = ShortcutParser::try_parse_chrome_message(&rule.action_value) {
                if msg == 274
                    && wp == 40022
                    && stroke.app.eq_ignore_ascii_case("chrome.exe")
                    && rule.app.eq_ignore_ascii_case(&stroke.app)
                {
                    unsafe {
                        let _ = PostMessageW(HWND(stroke.window as *mut _), msg, WPARAM(wp as usize), LPARAM(0));
                    }
                }
                return;
            }
            if !ShortcutParser::validate_action(&rule.action_type, &rule.action_value, &rule.app) {
                return;
            }
            let Ok(keys) = ShortcutParser::keys_for(&rule.action_value) else {
                return;
            };
            let mut to_press: Vec<u8> = Vec::with_capacity(keys.len());
            for k in keys {
                if unsafe { GetAsyncKeyState(k as i32) >= 0 } && !to_press.contains(&k) {
                    to_press.push(k);
                }
            }
            if inner.stopped.load(Ordering::Acquire)
                || inner.paused.load(Ordering::Acquire)
                || !opts.enabled
                || stroke.epoch != inner.epoch.load(Ordering::Acquire)
            {
                return;
            }
            let target_win = HWND(stroke.window as *mut _);
            if !stroke.is_desktop
                && stroke.window != 0
                && target_win != get_foreground_window()
            {
                set_foreground(target_win);
                if target_win != get_foreground_window() {
                    return;
                }
            }
            unsafe {
                let mut sent = 0usize;
                for &k in &to_press {
                    keybd_event(k, 0, KEYBD_EVENT_FLAGS(0), 0);
                    sent += 1;
                }
                while sent > 0 {
                    sent -= 1;
                    keybd_event(to_press[sent], 0, KEYEVENTF_KEYUP, 0);
                }
            }
        }
        _ => {}
    }
}

pub struct MouseHookService {
    inner: Arc<HookInner>,
    thread_id: Arc<AtomicU32>,
    thread: Option<JoinHandle<()>>,
}

impl MouseHookService {
    pub fn new<F>(settings: &GestureSettings, callback: F) -> Self
    where
        F: Fn(GestureCommand) + Send + Sync + 'static,
    {
        let inner = Arc::new(HookInner {
            own_pid: current_pid(),
            paused: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            epoch: AtomicU64::new(0),
            event_count: AtomicU64::new(0),
            suppress_up: AtomicBool::new(false),
            options: RwLock::new(Arc::new(Options::from_settings(settings))),
            current: Mutex::new(None),
            pid_cache: Mutex::new(HashMap::new()),
            fg_cached: AtomicIsize::new(0),
            search_hwnd: AtomicIsize::new(0),
            settings_sig: Mutex::new(serde_json::to_string(settings).unwrap_or_default()),
            callback: Arc::new(callback),
            pending_finished: Mutex::new(Vec::new()),
            pending_clicks: Mutex::new(Vec::new()),
        });
        Self {
            inner,
            thread_id: Arc::new(AtomicU32::new(0)),
            thread: None,
        }
    }

    pub fn start(&mut self) {
        if self.thread.is_some() {
            return;
        }
        let inner = self.inner.clone();
        let tid = self.thread_id.clone();
        self.thread = std::thread::Builder::new()
            .name("Lite2alls.MouseGesture".into())
            .spawn(move || Self::pump_loop(inner, tid))
            .ok();
    }

    pub fn set_search_hwnd(&self, hwnd: HWND) {
        self.inner.search_hwnd.store(hwnd.0 as isize, Ordering::Release);
    }

    pub fn set_paused(&self, paused: bool) {
        self.inner.paused.store(paused, Ordering::Release);
        if paused {
            self.cancel_current();
        }
    }

    pub fn is_paused(&self) -> bool {
        self.inner.paused.load(Ordering::Acquire)
    }

    pub fn refresh_settings(&self, settings: &GestureSettings) {
        let sig = serde_json::to_string(settings).unwrap_or_default();
        let changed = self
            .inner
            .settings_sig
            .lock()
            .ok()
            .map(|mut prev| {
                if *prev == sig {
                    false
                } else {
                    *prev = sig;
                    true
                }
            })
            .unwrap_or(true);
        if !changed {
            return;
        }
        if let Ok(mut g) = self.inner.options.write() {
            *g = Arc::new(Options::from_settings(settings));
        }
        self.cancel_current();
    }

    fn cancel_current(&self) {
        if let Ok(mut g) = self.inner.current.lock() {
            if g.take().is_some() {
                self.inner.suppress_up.store(true, Ordering::Release);
            }
        }
    }

    fn pump_loop(inner: Arc<HookInner>, tid_out: Arc<AtomicU32>) {
        let tid = unsafe { GetCurrentThreadId() };
        tid_out.store(tid, Ordering::Release);
        if let Ok(mut g) = GLOBAL_MOUSE.lock() {
            *g = Some(inner.clone());
        }

        let mut trail = TrailOverlayWindow::new();
        let mut hud = GestureHudWindow::new();
        let mut hook = HHOOK::default();
        let win_event = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(fg_event_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        inner.fg_cached.store(get_foreground_window().0 as isize, Ordering::Release);

        let install = |cur: &mut HHOOK| unsafe {
            if let Ok(next) = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook_proc), get_module_handle(), 0) {
                let prev = *cur;
                *cur = next;
                GLOBAL_MOUSE_HOOK.store(next.0 as isize, Ordering::Release);
                if !prev.0.is_null() {
                    let _ = UnhookWindowsHookEx(prev);
                }
            }
        };
        install(&mut hook);

        let mut last_fg_poll = Instant::now();
        let mut last_watchdog = Instant::now();
        let mut last_events = inner.event_count.load(Ordering::Relaxed);
        let mut last_cursor = get_cursor_pos();
        let mut last_path_len = 0usize;
        let mut msg = MSG::default();

        while !inner.stopped.load(Ordering::Acquire) {
            unsafe {
                while PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        inner.stopped.store(true, Ordering::Release);
                        break;
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }

            // Re-emit native right clicks when user released before start distance
            let clicks: Vec<(isize, u64)> = inner
                .pending_clicks
                .lock()
                .ok()
                .map(|mut q| std::mem::take(&mut *q))
                .unwrap_or_default();
            for (fg_start, ep) in clicks {
                if fg_start == get_foreground_window().0 as isize && ep == inner.epoch.load(Ordering::Acquire) {
                    unsafe {
                        mouse_event(MOUSEEVENTF_RIGHTDOWN, 0, 0, 0, 0);
                        mouse_event(MOUSEEVENTF_RIGHTUP, 0, 0, 0, 0);
                    }
                }
            }

            // Process finished strokes
            let finished: Vec<Stroke> = inner
                .pending_finished
                .lock()
                .ok()
                .map(|mut q| std::mem::take(&mut *q))
                .unwrap_or_default();
            if !finished.is_empty() {
                trail.hide();
                hud.hide();
                last_path_len = 0;
                let opts = inner.options.read().ok().map(|g| g.clone());
                if let Some(opts) = opts {
                    for s in finished {
                        if !inner.paused.load(Ordering::Acquire)
                            && opts.enabled
                            && s.epoch == inner.epoch.load(Ordering::Acquire)
                            && s.fg_at_start == get_foreground_window().0 as isize
                        {
                            if let Some(rule) = DtwRecognizer::match_rule(&s.path, &s.app, &opts.settings) {
                                execute_rule(&inner, rule, &s, &opts);
                            }
                        }
                    }
                }
            }

            // Handle active stroke timeout & live overlay rendering
            let mut render_snapshot: Option<(Vec<(f32, f32)>, String)> = None;
            let mut hide_now = false;
            if let Ok(mut g) = inner.current.lock() {
                if let Some(ref mut s) = *g {
                    let now_fg = get_foreground_window().0 as isize;
                    if s.fg_at_start != now_fg || s.epoch != inner.epoch.load(Ordering::Acquire) {
                        inner.suppress_up.store(true, Ordering::Release);
                        *g = None;
                        hide_now = true;
                    } else if s.drawing {
                        if s.path.len() != last_path_len {
                            last_path_len = s.path.len();
                            render_snapshot = Some((s.path.clone(), s.app.clone()));
                        }
                    } else if s.timed_out {
                        let fg_ok = s.fg_at_start == now_fg;
                        *g = None;
                        if fg_ok {
                            unsafe {
                                mouse_event(MOUSEEVENTF_RIGHTDOWN, 0, 0, 0, 0);
                            }
                        }
                    }
                } else if last_path_len > 0 {
                    last_path_len = 0;
                    hide_now = true;
                }
            }

            if hide_now {
                trail.hide();
                hud.hide();
            } else if let Some((path, app_name)) = render_snapshot {
                let opts = inner.options.read().ok().map(|g| g.clone());
                if let Some(opts) = opts {
                    let matched = DtwRecognizer::match_rule(&path, &app_name, &opts.settings);
                    let trail_promoted = trail.render(&path, &opts.settings, matched.is_some());
                    let hud_updated = hud.render(matched, &opts.settings);
                    if !hud_updated && trail_promoted && hud.is_visible_overlay() {
                        hud.promote_topmost(false);
                    }
                }
            }

            // 500ms foreground poll
            if last_fg_poll.elapsed() >= Duration::from_millis(500) {
                last_fg_poll = Instant::now();
                let fg = get_foreground_window().0 as isize;
                let prev = inner.fg_cached.swap(fg, Ordering::AcqRel);
                if fg != prev {
                    inner.epoch.fetch_add(1, Ordering::Release);
                }
                if hook.0.is_null() {
                    install(&mut hook);
                }
            }

            // 30s watchdog hook health check
            if last_watchdog.elapsed() >= Duration::from_secs(30) {
                last_watchdog = Instant::now();
                if let Ok(mut c) = inner.pid_cache.lock() {
                    c.clear();
                }
                let cur_events = inner.event_count.load(Ordering::Relaxed);
                let cur_pos = get_cursor_pos();
                if hook.0.is_null()
                    || (cur_events == last_events
                        && (cur_pos.x != last_cursor.x || cur_pos.y != last_cursor.y))
                {
                    install(&mut hook);
                }
                last_events = cur_events;
                last_cursor = cur_pos;
            }

            let active_stroke = inner.current.lock().ok().is_some_and(|g| g.is_some());
            let wait_ms = if active_stroke { 15u32 } else { 250u32 };
            unsafe {
                let _ = MsgWaitForMultipleObjectsEx(
                    Some(&[]),
                    wait_ms,
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                );
            }
        }

        trail.hide();
        hud.hide();
        unsafe {
            if !win_event.is_invalid() {
                let _ = UnhookWinEvent(win_event);
            }
            if !hook.0.is_null() {
                let _ = UnhookWindowsHookEx(hook);
                GLOBAL_MOUSE_HOOK.store(0, Ordering::Release);
            }
        }
        if let Ok(mut g) = GLOBAL_MOUSE.lock() {
            *g = None;
        }
    }

    pub fn stop(&mut self) {
        self.inner.stopped.store(true, Ordering::Release);
        let tid = self.thread_id.load(Ordering::Acquire);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(jh) = self.thread.take() {
            let _ = jh.join();
        }
    }
}

impl Drop for MouseHookService {
    fn drop(&mut self) {
        self.stop();
    }
}
