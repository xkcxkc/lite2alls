use crate::core::hotkey::{DoubleCtrlDetector, HotkeySpec};
use crate::core::models::{PeekSettings, SearchSettings};
use crate::native::explorer::{is_explorer_or_desktop_foreground, is_in_file_list_safe_to_trigger};
use crate::native::win32::{get_foreground_window, get_module_handle};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyState};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetAncestor, MsgWaitForMultipleObjectsEx, PeekMessageW,
    PostMessageW, PostThreadMessageW, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx,
    GA_ROOTOWNER, HHOOK, KBDLLHOOKSTRUCT, MSG, MWMO_INPUTAVAILABLE, PM_REMOVE, QS_ALLINPUT,
    WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
};
use windows::Win32::System::Threading::GetCurrentThreadId;

pub const WM_PEEK_TRIGGER: u32 = 0x8000 + 41;
pub const WM_SEARCH_TRIGGER: u32 = 0x8000 + 42;
pub const WM_EXPLORER_TYPE: u32 = 0x8000 + 43;
pub const WM_SEARCH_PEEK: u32 = 0x8000 + 44;

struct SharedKeyboardState {
    peek_host: AtomicIsize,
    search_host: AtomicIsize,
    enabled: AtomicBool,
    search_enabled: AtomicBool,
    search_active: AtomicBool,
    search_composing: AtomicBool,
    consume_space_until_up: AtomicBool,
    explorer_type_to_search: AtomicBool,
    navigation: AtomicBool,
    recording: AtomicBool,
    stopped: AtomicBool,
    showing: AtomicBool,
    suppressed: AtomicBool,
    input_focused: AtomicBool,
    allow_h_arrows: AtomicBool,
    allow_v_arrows: AtomicBool,
    interval_ms: AtomicI32,
    last_toggle_ms: AtomicU32,
    hotkey: RwLock<HotkeySpec>,
    detector: DoubleCtrlDetector,
    clock: Instant,
}

static GLOBAL_KB_STATE: Mutex<Option<Arc<SharedKeyboardState>>> = Mutex::new(None);
static GLOBAL_KB_HOOK: AtomicIsize = AtomicIsize::new(0);

#[inline]
fn key_down(vk: i32) -> bool {
    unsafe { GetAsyncKeyState(vk) < 0 }
}

fn is_ctrl_space(vk: i32, ctrl: bool, alt: bool, shift: bool, win: bool) -> bool {
    vk == 0x20 && ctrl && !alt && !shift && !win
}

pub fn should_intercept_search_peek(
    vk: i32,
    ctrl: bool,
    alt: bool,
    shift: bool,
    win: bool,
    search_active: bool,
    search_composing: bool,
    search_fg: bool,
) -> bool {
    is_ctrl_space(vk, ctrl, alt, shift, win) && search_active && !search_composing && search_fg
}

fn consume_captured_space(captured: &AtomicBool, vk: i32, down: bool, up: bool) -> bool {
    if vk != 0x20 || !(down || up) || !captured.load(Ordering::Acquire) {
        return false;
    }
    if up {
        captured.store(false, Ordering::Release);
    }
    true
}

unsafe extern "system" fn kb_hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let hhook = HHOOK(GLOBAL_KB_HOOK.load(Ordering::Acquire) as *mut _);
    if code >= 0 {
        let state = GLOBAL_KB_STATE.lock().ok().and_then(|g| g.clone());
        if let Some(st) = state {
            if !st.stopped.load(Ordering::Acquire) {
                let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
                // Ignore injected keys (LLKHF_INJECTED = 0x10)
                if (info.flags.0 & 0x10) == 0 {
                    let msg = wparam.0 as u32;
                    let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
                    let up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
                    let vk = info.vkCode as i32;
                    // 已拦截的空格保持到实际松开，期间切换焦点或开始录制也不会泄漏重复按键。
                    if consume_captured_space(&st.consume_space_until_up, vk, down, up) {
                        return LRESULT(1);
                    }
                    if st.recording.load(Ordering::Acquire) {
                        return CallNextHookEx(hhook, code, wparam, lparam);
                    }

                    let ctrl = matches!(vk, 0x11 | 0xA2 | 0xA3);
                    let search_on = st.search_enabled.load(Ordering::Acquire);

                    if search_on && (down || up) {
                        let now_ms = st.clock.elapsed().as_millis() as i64;
                        let interval = st.interval_ms.load(Ordering::Acquire) as i64;
                        if st.detector.on_key(vk, down, now_ms, interval) {
                            let target = HWND(st.search_host.load(Ordering::Acquire) as *mut _);
                            let fg = get_foreground_window();
                            let _ = PostMessageW(
                                target,
                                WM_SEARCH_TRIGGER,
                                WPARAM(0),
                                LPARAM(fg.0 as isize),
                            );
                        }
                    }

                    if search_on && down && vk == 0x20 && dispatch_search_peek(&st, vk) {
                        return LRESULT(1);
                    }

                    if search_on
                        && down
                        && ctrl
                        && (st.consume_space_until_up.load(Ordering::Acquire)
                            || key_down(16)
                            || key_down(18)
                            || key_down(91)
                            || key_down(92)
                            || key_down(1)
                            || key_down(2)
                            || key_down(4)
                            || key_down(5)
                            || key_down(6))
                    {
                        st.detector.on_mouse_activity();
                    }

                    if down
                        && search_on
                        && st.explorer_type_to_search.load(Ordering::Acquire)
                        && ((0x41..=0x5A).contains(&vk) || (0x30..=0x39).contains(&vk))
                        && !key_down(17)
                        && !key_down(18)
                        && !key_down(91)
                        && !key_down(92)
                    {
                        if let Some((explorer, _is_desktop)) = is_explorer_or_desktop_foreground() {
                            if is_in_file_list_safe_to_trigger(explorer) {
                                let caps = (GetKeyState(0x14) & 1) != 0;
                                let upper = key_down(16) ^ caps;
                                let ch = if (0x41..=0x5A).contains(&vk) && !upper {
                                    vk + 32
                                } else {
                                    vk
                                };
                                let target = HWND(st.search_host.load(Ordering::Acquire) as *mut _);
                                if PostMessageW(
                                    target,
                                    WM_EXPLORER_TYPE,
                                    WPARAM(ch as usize),
                                    LPARAM(explorer.0 as isize),
                                )
                                .is_ok()
                                {
                                    return LRESULT(1);
                                }
                            }
                        }
                    }

                    let peek_enabled = st.enabled.load(Ordering::Acquire);
                    if down
                        && !ctrl
                        && (peek_enabled || search_on && vk == 0x20)
                        && dispatch_peek(&st, vk, peek_enabled)
                    {
                        return LRESULT(1);
                    }
                }
            }
        }
    }
    CallNextHookEx(hhook, code, wparam, lparam)
}

fn dispatch_search_peek(st: &SharedKeyboardState, vk: i32) -> bool {
    let search_active = st.search_active.load(Ordering::Acquire);
    if !search_active {
        return false;
    }

    let search_hwnd = HWND(st.search_host.load(Ordering::Acquire) as *mut _);
    let fg = get_foreground_window();
    let search_fg = !search_hwnd.0.is_null()
        && (fg == search_hwnd || unsafe { GetAncestor(fg, GA_ROOTOWNER) } == search_hwnd);
    if !should_intercept_search_peek(
        vk,
        key_down(17),
        key_down(18),
        key_down(16),
        key_down(91) || key_down(92),
        search_active,
        st.search_composing.load(Ordering::Acquire),
        search_fg,
    ) {
        return false;
    }

    st.detector.reset();
    st.consume_space_until_up.store(true, Ordering::Release);
    unsafe {
        let _ = PostMessageW(search_hwnd, WM_SEARCH_PEEK, WPARAM(0), LPARAM(0));
    }
    true
}

fn dispatch_peek(st: &SharedKeyboardState, vk: i32, peek_enabled: bool) -> bool {
    let spec = match st.hotkey.read() {
        Ok(g) => g.clone(),
        Err(_) => return false,
    };
    let visible = st.showing.load(Ordering::Acquire);
    let peek_hwnd = HWND(st.peek_host.load(Ordering::Acquire) as *mut _);
    let fg = get_foreground_window();
    let peek_fg = visible
        && !peek_hwnd.0.is_null()
        && (fg == peek_hwnd || unsafe { GetAncestor(fg, GA_ROOTOWNER) } == peek_hwnd);

    let nav = st.navigation.load(Ordering::Acquire);
    let horizontal = peek_fg && nav && st.allow_h_arrows.load(Ordering::Acquire) && (vk == 37 || vk == 39);
    let vertical = peek_fg && nav && st.allow_v_arrows.load(Ordering::Acquire) && (vk == 38 || vk == 40);
    let arrow = horizontal || vertical;

    if peek_fg && (st.suppressed.load(Ordering::Acquire) || st.input_focused.load(Ordering::Acquire)) {
        return false;
    }
    if vk != spec.virtual_key && !(peek_fg && matches!(vk, 27 | 0x20)) && !arrow {
        return false;
    }

    let ctrl = key_down(17);
    let alt = key_down(18);
    let shift = key_down(16);
    let win = key_down(91) || key_down(92);
    let matched = spec.matches(vk, ctrl, alt, shift, win);
    let ctrl_space_close = peek_fg && is_ctrl_space(vk, ctrl, alt, shift, win);
    if !peek_enabled && !ctrl_space_close {
        return false;
    }

    let (command, target_fg) = if peek_fg {
        if matched || vk == 27 || ctrl_space_close {
            (0usize, fg)
        } else if arrow && !ctrl && !alt && !shift && !win {
            (vk as usize, fg)
        } else {
            return false;
        }
    } else if matched {
        let Some((exp_hwnd, is_desktop)) = is_explorer_or_desktop_foreground() else {
            return false;
        };
        if !is_in_file_list_safe_to_trigger(exp_hwnd) {
            return false;
        }
        (if is_desktop { 2usize } else { 1usize }, exp_hwnd)
    } else {
        return false;
    };

    let throttled = if command < 3 && !ctrl_space_close {
        let now = st.clock.elapsed().as_millis() as u32;
        let prev = st.last_toggle_ms.load(Ordering::Acquire);
        let throttled = prev != 0 && now.wrapping_sub(prev) < 180;
        if !throttled {
            st.last_toggle_ms.store(now, Ordering::Release);
        }
        throttled
    } else {
        false
    };
    let handled = throttled || unsafe {
        PostMessageW(
            peek_hwnd,
            WM_PEEK_TRIGGER,
            WPARAM(command),
            LPARAM(target_fg.0 as isize),
        )
        .is_ok()
    };
    if handled && ctrl_space_close {
        st.detector.reset();
        st.consume_space_until_up.store(true, Ordering::Release);
    }
    handled
}

pub struct KeyboardHookService {
    state: Arc<SharedKeyboardState>,
    thread_id: Arc<AtomicU32>,
    thread: Option<JoinHandle<()>>,
}

impl KeyboardHookService {
    pub fn new(
        peek_hwnd: HWND,
        peek_settings: &PeekSettings,
        search_hwnd: HWND,
        search_settings: &SearchSettings,
    ) -> Self {
        let spec = HotkeySpec::try_parse(&peek_settings.trigger_hotkey)
            .unwrap_or_else(|_| HotkeySpec::try_parse("Space").unwrap());
        let state = Arc::new(SharedKeyboardState {
            peek_host: AtomicIsize::new(peek_hwnd.0 as isize),
            search_host: AtomicIsize::new(search_hwnd.0 as isize),
            enabled: AtomicBool::new(peek_settings.enabled),
            search_enabled: AtomicBool::new(search_settings.enabled),
            search_active: AtomicBool::new(false),
            search_composing: AtomicBool::new(false),
            consume_space_until_up: AtomicBool::new(false),
            explorer_type_to_search: AtomicBool::new(search_settings.explorer_type_to_search),
            navigation: AtomicBool::new(peek_settings.enable_arrow_navigation),
            recording: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            showing: AtomicBool::new(false),
            suppressed: AtomicBool::new(false),
            input_focused: AtomicBool::new(false),
            allow_h_arrows: AtomicBool::new(true),
            allow_v_arrows: AtomicBool::new(true),
            interval_ms: AtomicI32::new(search_settings.double_ctrl_interval_ms),
            last_toggle_ms: AtomicU32::new(0),
            hotkey: RwLock::new(spec),
            detector: DoubleCtrlDetector::default(),
            clock: Instant::now(),
        });

        let thread_id = Arc::new(AtomicU32::new(0));
        let st_clone = state.clone();
        let tid_clone = thread_id.clone();

        let thread = std::thread::Builder::new()
            .name("Lite2alls.KeyboardHook".into())
            .spawn(move || Self::pump_loop(st_clone, tid_clone))
            .ok();

        Self {
            state,
            thread_id,
            thread,
        }
    }

    fn pump_loop(st: Arc<SharedKeyboardState>, tid_out: Arc<AtomicU32>) {
        let tid = unsafe { GetCurrentThreadId() };
        tid_out.store(tid, Ordering::Release);
        if let Ok(mut g) = GLOBAL_KB_STATE.lock() {
            *g = Some(st.clone());
        }

        let mut hook = HHOOK::default();
        let reinstall = |cur: &mut HHOOK, state: &SharedKeyboardState| unsafe {
            let need = !state.stopped.load(Ordering::Acquire)
                && (state.enabled.load(Ordering::Acquire)
                    || state.search_enabled.load(Ordering::Acquire)
                    || state.consume_space_until_up.load(Ordering::Acquire));
            if !need {
                if !cur.0.is_null() {
                    let _ = UnhookWindowsHookEx(*cur);
                    *cur = HHOOK::default();
                    GLOBAL_KB_HOOK.store(0, Ordering::Release);
                }
                return;
            }
            if let Ok(next) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_hook_proc), get_module_handle(), 0) {
                let prev = *cur;
                *cur = next;
                GLOBAL_KB_HOOK.store(next.0 as isize, Ordering::Release);
                if !prev.0.is_null() {
                    let _ = UnhookWindowsHookEx(prev);
                }
            }
        };

        reinstall(&mut hook, &st);
        let mut last_check = Instant::now();
        let mut msg = MSG::default();

        while !st.stopped.load(Ordering::Acquire) {
            unsafe {
                while PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        st.stopped.store(true, Ordering::Release);
                        break;
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            if last_check.elapsed() >= Duration::from_secs(30) {
                reinstall(&mut hook, &st);
                last_check = Instant::now();
            }
            unsafe {
                let _ = MsgWaitForMultipleObjectsEx(
                    Some(&[]),
                    1000,
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                );
            }
        }

        unsafe {
            if !hook.0.is_null() {
                let _ = UnhookWindowsHookEx(hook);
                GLOBAL_KB_HOOK.store(0, Ordering::Release);
            }
        }
        if let Ok(mut g) = GLOBAL_KB_STATE.lock() {
            *g = None;
        }
    }

    pub fn reload_peek(&self, settings: &PeekSettings) -> Result<(), String> {
        let spec = HotkeySpec::try_parse(&settings.trigger_hotkey)?;
        if let Ok(mut g) = self.state.hotkey.write() {
            *g = spec;
        }
        self.state.navigation.store(settings.enable_arrow_navigation, Ordering::Release);
        self.state.enabled.store(settings.enabled, Ordering::Release);
        Ok(())
    }

    pub fn reload_search(&self, settings: &SearchSettings) {
        let prev_on = self.state.search_enabled.swap(settings.enabled, Ordering::AcqRel);
        let prev_iv = self.state.interval_ms.swap(settings.double_ctrl_interval_ms, Ordering::AcqRel);
        if prev_on != settings.enabled || prev_iv != settings.double_ctrl_interval_ms {
            self.state.detector.reset();
        }
        self.state
            .explorer_type_to_search
            .store(settings.explorer_type_to_search, Ordering::Release);
    }

    pub fn set_peek_hosts(&self, peek_hwnd: HWND, search_hwnd: HWND) {
        self.state.peek_host.store(peek_hwnd.0 as isize, Ordering::Release);
        self.state.search_host.store(search_hwnd.0 as isize, Ordering::Release);
    }

    pub fn set_search_active(&self, active: bool) {
        self.state.search_active.store(active, Ordering::Release);
    }

    pub fn set_search_composing(&self, composing: bool) {
        self.state.search_composing.store(composing, Ordering::Release);
    }

    pub fn set_showing(&self, showing: bool) {
        self.state.showing.store(showing, Ordering::Release);
    }

    pub fn set_suppressed(&self, suppressed: bool) {
        self.state.suppressed.store(suppressed, Ordering::Release);
    }

    pub fn set_input_focused(&self, focused: bool) {
        self.state.input_focused.store(focused, Ordering::Release);
    }

    pub fn set_arrow_capture(&self, horiz: bool, vert: bool) {
        self.state.allow_h_arrows.store(horiz, Ordering::Release);
        self.state.allow_v_arrows.store(vert, Ordering::Release);
    }

    pub fn notify_mouse_activity(&self) {
        if self.state.search_enabled.load(Ordering::Acquire) {
            self.state.detector.on_mouse_activity();
        }
    }

    pub fn pause_for_recording(&self, active: bool) {
        self.state.recording.store(active, Ordering::Release);
        self.state.detector.reset();
    }

    pub fn stop(&mut self) {
        self.state.stopped.store(true, Ordering::Release);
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

impl Drop for KeyboardHookService {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::{consume_captured_space, AtomicBool};

    #[test]
    fn captured_space_consumes_repeats_and_release_only() {
        let captured = AtomicBool::new(true);

        assert!(consume_captured_space(&captured, 0x20, true, false));
        assert!(!consume_captured_space(&captured, 0xA2, false, true));
        assert!(consume_captured_space(&captured, 0x20, true, false));
        assert!(consume_captured_space(&captured, 0x20, false, true));

        assert!(!consume_captured_space(&captured, 0x20, true, false));
        assert!(!consume_captured_space(&captured, 0x20, false, true));
    }
}
