use super::models::GestureSettings;
use std::collections::HashSet;

/// 键盘和鼠标钩子可共享同一个检测器，锁只覆盖状态更新。
#[derive(Debug, Default)]
pub struct DoubleCtrlDetector(std::sync::Mutex<CtrlState>);

impl DoubleCtrlDetector {
    fn state(&self) -> std::sync::MutexGuard<'_, CtrlState> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn reset(&self) {
        *self.state() = CtrlState::default();
    }

    pub fn on_mouse_activity(&self) {
        self.state().interrupt();
    }

    pub fn on_key(&self, vk: i32, down: bool, now_ms: i64, interval_ms: impl Into<i64>) -> bool {
        self.state().on_key(vk, down, now_ms, interval_ms.into())
    }
}

#[derive(Debug, Default)]
struct CtrlState {
    held: u8,
    other_keys: HashSet<i32>,
    dirty: bool,
    down_at: i64,
    first_up: Option<i64>,
    blocked_until: i64,
}

impl CtrlState {
    fn interrupt(&mut self) {
        self.first_up = None;
        self.dirty |= self.held != 0;
    }

    fn on_key(&mut self, vk: i32, down: bool, now_ms: i64, interval_ms: i64) -> bool {
        let bit = match vk {
            0xa2 => 1,
            0xa3 => 2,
            0x11 => 4,
            _ => {
                if down {
                    self.other_keys.insert(vk);
                } else {
                    self.other_keys.remove(&vk);
                }
                self.interrupt();
                return false;
            }
        };
        if down {
            if self.held & bit == 0 {
                self.dirty =
                    self.held != 0 || !self.other_keys.is_empty() || now_ms < self.blocked_until;
                self.held |= bit;
                self.down_at = now_ms;
            }
            return false;
        }
        if self.held & bit == 0 {
            return false;
        }
        self.held &= !bit;
        let first = self.first_up.take();
        if self.dirty || !(0..=350).contains(&now_ms.saturating_sub(self.down_at)) {
            return false;
        }
        if first.is_some_and(|time| {
            time >= 0 && (0..=interval_ms).contains(&now_ms.saturating_sub(time))
        }) {
            self.blocked_until = now_ms.saturating_add(250);
            return true;
        }
        self.first_up = Some(now_ms);
        false
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickSwitchWindow {
    FileDialog,
    Explorer,
    SearchBar,
    TaskbarOrSwitcher,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickSwitchRequest {
    pub dialog: isize,
    pub path: String,
}

#[derive(Debug, Default)]
pub struct QuickSwitchTracker {
    dialog: isize,
    initial_path: String,
    explorer_path: Option<String>,
    started: i64,
}

impl QuickSwitchTracker {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn same_folder(a: &str, b: &str) -> bool {
        let normalize = |p: &str| {
            p.trim_end_matches(['\\', '/'])
                .replace('/', "\\")
                .to_uppercase()
        };
        !a.trim().is_empty() && !b.trim().is_empty() && normalize(a) == normalize(b)
    }

    pub fn observe(
        &mut self,
        kind: QuickSwitchWindow,
        hwnd: isize,
        path: &str,
        now_ms: i64,
    ) -> Option<QuickSwitchRequest> {
        use QuickSwitchWindow::*;
        if !(0..=15000).contains(&now_ms.saturating_sub(self.started)) {
            self.reset();
        }
        match kind {
            SearchBar | TaskbarOrSwitcher => {}
            FileDialog if hwnd != 0 => {
                if hwnd == self.dialog {
                    if let Some(target) = self.explorer_path.take() {
                        let current = if path.trim().is_empty() {
                            &self.initial_path
                        } else {
                            path
                        };
                        let same = Self::same_folder(current, &target);
                        self.reset();
                        return (!same).then_some(QuickSwitchRequest {
                            dialog: hwnd,
                            path: target,
                        });
                    }
                }
                self.dialog = hwnd;
                self.initial_path = path.to_owned();
                self.explorer_path = None;
                self.started = now_ms;
            }
            Explorer if self.dialog != 0 && hwnd != 0 && !path.trim().is_empty() => {
                self.explorer_path = Some(path.to_owned());
            }
            _ => self.reset(),
        }
        None
    }
}

pub struct FullScreenPolicy;

impl FullScreenPolicy {
    pub fn is_desktop_class(name: &str) -> bool {
        name.eq_ignore_ascii_case("Progman") || name.eq_ignore_ascii_case("WorkerW")
    }

    pub fn is_system_ignored_class(name: &str) -> bool {
        matches!(
            name,
            "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "NotifyIconOverflowWindow"
                | "TopLevelWindowForOverflowXamlIsland"
                | "#32768"
        )
    }

    /// 两组坐标均依次为左、上、右、下，可含负坐标。
    pub fn is_full_screen(
        class: &str,
        style: u32,
        rect: [i32; 4],
        monitor: [i32; 4],
        shell: bool,
        ignore: bool,
        allowed: bool,
    ) -> bool {
        const MAXIMIZED_FRAME: u32 = 0x01000000 | 0x00c00000 | 0x00040000;
        ignore
            && !shell
            && !Self::is_desktop_class(class)
            && !allowed
            && style & MAXIMIZED_FRAME != MAXIMIZED_FRAME
            && rect[0] <= monitor[0]
            && rect[1] <= monitor[1]
            && rect[2] >= monitor[2]
            && rect[3] >= monitor[3]
    }

    pub fn is_full_screen_window(
        class: &str,
        process: &str,
        style: u32,
        rect: [i32; 4],
        monitor: [i32; 4],
        shell: bool,
        settings: &GestureSettings,
    ) -> bool {
        Self::is_full_screen(
            class,
            style,
            rect,
            monitor,
            shell,
            settings.ignore_full_screen,
            !settings.should_ignore_full_screen(process),
        )
    }
}

// 保留 WinForms Keys 的键名和别名。首个键名用于显示，数字键、字母和功能键另行处理。
const KEY_NAMES: &[(u8, &str)] = &[
    (0, "None"),
    (1, "LButton"),
    (2, "RButton"),
    (3, "Cancel"),
    (4, "MButton"),
    (5, "XButton1"),
    (6, "XButton2"),
    (8, "Back"),
    (9, "Tab"),
    (10, "LineFeed"),
    (12, "Clear"),
    (13, "Enter Return"),
    (16, "ShiftKey"),
    (17, "ControlKey"),
    (18, "Menu"),
    (19, "Pause"),
    (20, "CapsLock Capital"),
    (21, "KanaMode HanguelMode HangulMode"),
    (23, "JunjaMode"),
    (24, "FinalMode"),
    (25, "HanjaMode KanjiMode"),
    (27, "Escape"),
    (28, "IMEConvert"),
    (29, "IMENonconvert"),
    (30, "IMEAccept IMEAceept"),
    (31, "IMEModeChange"),
    (32, "Space"),
    (33, "PageUp Prior"),
    (34, "PageDown Next"),
    (35, "End"),
    (36, "Home"),
    (37, "Left"),
    (38, "Up"),
    (39, "Right"),
    (40, "Down"),
    (41, "Select"),
    (42, "Print"),
    (43, "Execute"),
    (44, "PrintScreen Snapshot"),
    (45, "Insert"),
    (46, "Delete"),
    (47, "Help"),
    (91, "LWin"),
    (92, "RWin"),
    (93, "Apps"),
    (95, "Sleep"),
    (106, "Multiply"),
    (107, "Add"),
    (108, "Separator"),
    (109, "Subtract"),
    (110, "Decimal"),
    (111, "Divide"),
    (144, "NumLock"),
    (145, "Scroll"),
    (160, "LShiftKey"),
    (161, "RShiftKey"),
    (162, "LControlKey"),
    (163, "RControlKey"),
    (164, "LMenu"),
    (165, "RMenu"),
    (166, "BrowserBack"),
    (167, "BrowserForward"),
    (168, "BrowserRefresh"),
    (169, "BrowserStop"),
    (170, "BrowserSearch"),
    (171, "BrowserFavorites"),
    (172, "BrowserHome"),
    (173, "VolumeMute"),
    (174, "VolumeDown"),
    (175, "VolumeUp"),
    (176, "MediaNextTrack"),
    (177, "MediaPreviousTrack"),
    (178, "MediaStop"),
    (179, "MediaPlayPause"),
    (180, "LaunchMail"),
    (181, "SelectMedia"),
    (182, "LaunchApplication1"),
    (183, "LaunchApplication2"),
    (186, "OemSemicolon Oem1"),
    (187, "Oemplus"),
    (188, "Oemcomma"),
    (189, "OemMinus"),
    (190, "OemPeriod"),
    (191, "OemQuestion Oem2"),
    (192, "Oemtilde Oem3"),
    (219, "OemOpenBrackets Oem4"),
    (220, "OemPipe Oem5"),
    (221, "OemCloseBrackets Oem6"),
    (222, "OemQuotes Oem7"),
    (223, "Oem8"),
    (226, "OemBackslash Oem102"),
    (229, "ProcessKey"),
    (231, "Packet"),
    (246, "Attn"),
    (247, "Crsel"),
    (248, "Exsel"),
    (249, "EraseEof"),
    (250, "Play"),
    (251, "Zoom"),
    (252, "NoName"),
    (253, "Pa1"),
    (254, "OemClear"),
];

fn named_key(name: &str) -> Option<u8> {
    let upper = name.to_ascii_uppercase();
    match upper.as_bytes() {
        [c @ b'A'..=b'Z'] | [b'D', c @ b'0'..=b'9'] => Some(*c),
        [b'N', b'U', b'M', b'P', b'A', b'D', c @ b'0'..=b'9'] => Some(96 + *c - b'0'),
        [b'F', b'1'..=b'9'] | [b'F', b'1'..=b'2', b'0'..=b'9'] => {
            let n = upper[1..].parse::<u8>().ok()?;
            (n <= 24).then_some(111 + n)
        }
        _ => KEY_NAMES.iter().find_map(|(vk, names)| {
            names
                .split_ascii_whitespace()
                .any(|key| key.eq_ignore_ascii_case(name))
                .then_some(*vk)
        }),
    }
}

fn key_label(key: u8) -> String {
    match key {
        8 => "Backspace".into(),
        48..=57 | 65..=90 => char::from(key).to_string(),
        96..=105 => format!("NumPad{}", key - 96),
        112..=135 => format!("F{}", key - 111),
        _ => KEY_NAMES
            .iter()
            .find(|(vk, _)| *vk == key)
            .unwrap()
            .1
            .split_ascii_whitespace()
            .next()
            .unwrap()
            .into(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HotkeySpec {
    pub virtual_key: i32,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub display_label: String,
}

impl HotkeySpec {
    pub fn matches(&self, vk: i32, ctrl: bool, alt: bool, shift: bool, win: bool) -> bool {
        (self.virtual_key, self.ctrl, self.alt, self.shift, self.win) == (vk, ctrl, alt, shift, win)
    }

    pub fn parse(raw: &str) -> Result<Self, &'static str> {
        const INVALID: &str = "需要一个有效的主键，修饰键不可重复";
        let mut spec = Self::default();
        let mut key = None;
        for part in raw.split('+') {
            let token = part.trim().to_ascii_lowercase();
            let modifier = match token.as_str() {
                "ctrl" | "control" => &mut spec.ctrl,
                "alt" => &mut spec.alt,
                "shift" => &mut spec.shift,
                "win" | "windows" => &mut spec.win,
                _ => {
                    let vk = match token.as_str() {
                        "backspace" => 8,
                        "esc" => 27,
                        _ if token.len() == 1 && token.as_bytes()[0].is_ascii_digit() => {
                            token.as_bytes()[0]
                        }
                        _ => named_key(&token).ok_or(INVALID)?,
                    };
                    if matches!(vk, 0..=7 | 16..=18 | 91 | 92 | 160..=165)
                        || key.replace(vk).is_some()
                    {
                        return Err(INVALID);
                    }
                    continue;
                }
            };
            if *modifier {
                return Err(INVALID);
            }
            *modifier = true;
        }
        let vk = key.ok_or(INVALID)?;
        if !spec.ctrl && !spec.alt && !spec.win && !matches!(vk, 32 | 112..=123) {
            return Err("该按键需要搭配 Ctrl、Alt 或 Win");
        }
        let mut parts = Vec::new();
        for (enabled, label) in [
            (spec.ctrl, "Ctrl"),
            (spec.alt, "Alt"),
            (spec.shift, "Shift"),
            (spec.win, "Win"),
        ] {
            if enabled {
                parts.push(label);
            }
        }
        let label = key_label(vk);
        parts.push(&label);
        spec.display_label = parts.join(" + ");
        spec.virtual_key = i32::from(vk);
        Ok(spec)
    }

    pub fn try_parse(raw: &str) -> Result<Self, &'static str> {
        Self::parse(raw)
    }
}

pub fn keys_for(action: &str) -> Result<Vec<u8>, &'static str> {
    if action.trim().is_empty() {
        return Err("快捷键为空");
    }
    action
        .split('+')
        .map(|part| {
            let token = part.trim().to_ascii_uppercase();
            match token.as_str() {
                "CTRL" => Ok(17),
                "SHIFT" => Ok(16),
                "ALT" => Ok(18),
                "ESC" => Ok(27),
                "WIN" => Ok(91),
                _ => {
                    if let Ok(vk) = token.parse::<u8>() {
                        return Ok(vk);
                    }
                    token.split(',').try_fold(0u8, |keys, name| {
                        named_key(name.trim())
                            .map(|vk| keys | vk)
                            .ok_or("无法识别按键")
                    })
                }
            }
        })
        .collect()
}

pub fn try_parse_chrome_message(action: &str) -> Option<(u32, i32)> {
    let mut parts = action.split_whitespace();
    let msg = parts.next()?;
    let param = parts.next()?;
    if parts.next().is_some() || !msg.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some((msg.parse().ok()?, param.parse().ok()?))
}

pub fn validate_action(action_type: &str, value: &str, app: &str) -> bool {
    match action_type {
        "ToggleLauncher" | "ToggleQuickSearch" | "OpenSettings" | "QuickPeekSelected" => true,
        "LaunchApp" => !value.trim().is_empty(),
        "Shortcut" if try_parse_chrome_message(value).is_some() => {
            app.eq_ignore_ascii_case("chrome.exe")
        }
        "Shortcut" => !value.contains(',') && keys_for(value).is_ok_and(|keys| !keys.contains(&0)),
        _ => false,
    }
}

pub struct ShortcutParser;
impl ShortcutParser {
    pub fn keys_for(action: &str) -> Result<Vec<u8>, &'static str> {
        keys_for(action)
    }
    pub fn try_parse_chrome_message(action: &str) -> Option<(u32, i32)> {
        try_parse_chrome_message(action)
    }
    pub fn validate_action(kind: &str, value: &str, app: &str) -> bool {
        validate_action(kind, value, app)
    }
}
