//! 透明磨砂原生单行输入框（支持选区、剪贴板、中文 IME 预编辑与候选框定位）。
use crate::native::d2d::{
    draw_line, draw_text, fill_rect, measure_text_width, rect_f, Color, ThemePalette,
};
use crate::native::win32::{get_clipboard_text, set_clipboard_text};
use std::ffi::c_void;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget;
use windows::Win32::UI::Input::Ime::{
    ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext, ImmSetCompositionWindow,
    CFS_POINT, COMPOSITIONFORM, GCS_COMPSTR, GCS_CURSORPOS, GCS_RESULTSTR,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_SHIFT};

#[derive(Default, Clone)]
pub struct NativeTextInput {
    pub text: String,
    pub cursor: usize, // char index in `text`
    pub sel_anchor: Option<usize>,
    pub ime_comp: String,
    pub ime_cursor: usize,
    pub ime_active: bool,
    pub focused: bool,
    pub caret_visible: bool,
    pub scroll_x: f32,
    pub last_rect: D2D_RECT_F,
    pub font_size: f32,
    dragging: bool,
}

impl NativeTextInput {
    pub fn new(font_size: f32) -> Self {
        Self {
            font_size,
            caret_visible: true,
            ..Default::default()
        }
    }

    pub fn is_composing(&self) -> bool {
        self.ime_active || !self.ime_comp.is_empty()
    }

    pub fn char_len(&self) -> usize {
        self.text.chars().count()
    }

    fn byte_idx(s: &str, char_idx: usize) -> usize {
        s.char_indices()
            .nth(char_idx)
            .map(|(i, _)| i)
            .unwrap_or(s.len())
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.cursor = self.char_len();
        self.sel_anchor = None;
        self.ime_comp.clear();
        self.ime_active = false;
        self.caret_visible = true;
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.sel_anchor = None;
        self.ime_comp.clear();
        self.ime_active = false;
        self.scroll_x = 0.0;
    }

    pub fn select_all(&mut self) {
        let len = self.char_len();
        if len > 0 {
            self.sel_anchor = Some(0);
            self.cursor = len;
        }
    }

    pub fn has_selection(&self) -> bool {
        self.sel_anchor.is_some_and(|a| a != self.cursor)
    }

    pub fn selection_range(&self) -> Option<(usize, usize)> {
        let a = self.sel_anchor?;
        if a == self.cursor {
            None
        } else {
            Some((a.min(self.cursor), a.max(self.cursor)))
        }
    }

    pub fn selected_text(&self) -> Option<String> {
        let (s, e) = self.selection_range()?;
        let sb = Self::byte_idx(&self.text, s);
        let eb = Self::byte_idx(&self.text, e);
        Some(self.text[sb..eb].to_string())
    }

    pub fn delete_selection(&mut self) -> bool {
        let Some((s, e)) = self.selection_range() else {
            return false;
        };
        let sb = Self::byte_idx(&self.text, s);
        let eb = Self::byte_idx(&self.text, e);
        self.text.replace_range(sb..eb, "");
        self.cursor = s;
        self.sel_anchor = None;
        true
    }

    pub fn insert_str(&mut self, s: &str) {
        let clean: String = s.chars().filter(|&c| !c.is_control()).collect();
        if clean.is_empty() {
            return;
        }
        self.delete_selection();
        let bi = Self::byte_idx(&self.text, self.cursor);
        self.text.insert_str(bi, &clean);
        self.cursor += clean.chars().count();
        self.caret_visible = true;
    }

    pub fn backspace(&mut self) -> bool {
        if self.delete_selection() {
            return true;
        }
        if self.cursor == 0 {
            return false;
        }
        let end_b = Self::byte_idx(&self.text, self.cursor);
        let start_b = Self::byte_idx(&self.text, self.cursor - 1);
        self.text.replace_range(start_b..end_b, "");
        self.cursor -= 1;
        self.caret_visible = true;
        true
    }

    pub fn delete_forward(&mut self) -> bool {
        if self.delete_selection() {
            return true;
        }
        let len = self.char_len();
        if self.cursor >= len {
            return false;
        }
        let start_b = Self::byte_idx(&self.text, self.cursor);
        let end_b = Self::byte_idx(&self.text, self.cursor + 1);
        self.text.replace_range(start_b..end_b, "");
        self.caret_visible = true;
        true
    }

    pub fn move_cursor(&mut self, next: usize, extend: bool) {
        let clamped = next.min(self.char_len());
        if extend {
            if self.sel_anchor.is_none() {
                self.sel_anchor = Some(self.cursor);
            }
        } else {
            self.sel_anchor = None;
        }
        self.cursor = clamped;
        self.caret_visible = true;
    }

    pub fn handle_key_down(&mut self, vk: u32) -> (bool, bool) {
        // returns (handled, text_changed)
        if self.is_composing() {
            return (false, false);
        }
        let ctrl = unsafe { (GetKeyState(VK_CONTROL.0 as i32) & -32768) != 0 };
        let shift = unsafe { (GetKeyState(VK_SHIFT.0 as i32) & -32768) != 0 };
        match vk {
            0x25 => {
                // VK_LEFT
                if !shift && self.has_selection() {
                    let (s, _) = self.selection_range().unwrap();
                    self.move_cursor(s, false);
                } else {
                    self.move_cursor(self.cursor.saturating_sub(1), shift);
                }
                (true, false)
            }
            0x27 => {
                // VK_RIGHT
                if !shift && self.has_selection() {
                    let (_, e) = self.selection_range().unwrap();
                    self.move_cursor(e, false);
                } else {
                    self.move_cursor(self.cursor + 1, shift);
                }
                (true, false)
            }
            0x24 => {
                // VK_HOME
                self.move_cursor(0, shift);
                (true, false)
            }
            0x23 => {
                // VK_END
                self.move_cursor(self.char_len(), shift);
                (true, false)
            }
            0x2E => (true, self.delete_forward()), // VK_DELETE
            0x08 => (true, self.backspace()),      // VK_BACK
            0x41 if ctrl => {
                // Ctrl+A
                self.select_all();
                (true, false)
            }
            0x43 if ctrl => {
                // Ctrl+C
                if let Some(sel) = self.selected_text() {
                    let _ = set_clipboard_text(&sel);
                    (true, false)
                } else {
                    (false, false)
                }
            }
            0x58 if ctrl => {
                // Ctrl+X
                if let Some(sel) = self.selected_text() {
                    let _ = set_clipboard_text(&sel);
                    let changed = self.delete_selection();
                    (true, changed)
                } else {
                    (false, false)
                }
            }
            0x56 if ctrl => {
                // Ctrl+V
                if let Some(clip) = get_clipboard_text() {
                    let line = clip.replace(['\r', '\n'], " ");
                    if !line.is_empty() {
                        self.insert_str(&line);
                        return (true, true);
                    }
                }
                (true, false)
            }
            _ => (false, false),
        }
    }

    pub fn handle_char(&mut self, ch_u16: u16) -> bool {
        if self.is_composing() {
            return false;
        }
        let ctrl = unsafe { (GetKeyState(VK_CONTROL.0 as i32) & -32768) != 0 };
        if ctrl {
            return false;
        }
        let Some(c) = char::from_u32(ch_u16 as u32) else {
            return false;
        };
        if c.is_control() {
            return false;
        }
        let mut buf = [0u8; 4];
        self.insert_str(c.encode_utf8(&mut buf));
        true
    }

    pub fn handle_ime_start(&mut self, hwnd: HWND, scale: f64) {
        self.ime_active = true;
        self.position_ime_window(hwnd, scale);
    }

    pub fn handle_ime_composition(&mut self, hwnd: HWND, lparam: isize, scale: f64) -> bool {
        let mut changed = false;
        unsafe {
            let himc = ImmGetContext(hwnd);
            if himc.0.is_null() {
                return false;
            }
            if (lparam as u32 & GCS_RESULTSTR.0) != 0 {
                let bytes = ImmGetCompositionStringW(himc, GCS_RESULTSTR, None, 0);
                if bytes > 0 {
                    let mut buf = vec![0u16; (bytes as usize) / 2];
                    ImmGetCompositionStringW(
                        himc,
                        GCS_RESULTSTR,
                        Some(buf.as_mut_ptr() as *mut c_void),
                        bytes as u32,
                    );
                    let res = String::from_utf16_lossy(&buf);
                    self.insert_str(&res);
                    self.ime_comp.clear();
                    self.ime_cursor = 0;
                    changed = true;
                }
            }
            if (lparam as u32 & GCS_COMPSTR.0) != 0 {
                let bytes = ImmGetCompositionStringW(himc, GCS_COMPSTR, None, 0);
                if bytes > 0 {
                    let mut buf = vec![0u16; (bytes as usize) / 2];
                    ImmGetCompositionStringW(
                        himc,
                        GCS_COMPSTR,
                        Some(buf.as_mut_ptr() as *mut c_void),
                        bytes as u32,
                    );
                    self.ime_comp = String::from_utf16_lossy(&buf);
                    let cur = ImmGetCompositionStringW(himc, GCS_CURSORPOS, None, 0);
                    self.ime_cursor = (cur.max(0) as usize).min(self.ime_comp.chars().count());
                } else {
                    self.ime_comp.clear();
                    self.ime_cursor = 0;
                }
            }
            let _ = ImmReleaseContext(hwnd, himc);
        }
        self.position_ime_window(hwnd, scale);
        changed
    }

    pub fn handle_ime_end(&mut self) {
        self.ime_active = false;
        self.ime_comp.clear();
        self.ime_cursor = 0;
    }

    pub fn position_ime_window(&self, hwnd: HWND, scale: f64) {
        let caret_dip_x = self.caret_screen_x();
        let caret_dip_y = self.last_rect.bottom;
        let form = COMPOSITIONFORM {
            dwStyle: CFS_POINT,
            ptCurrentPos: windows::Win32::Foundation::POINT {
                x: (caret_dip_x * scale as f32).round() as i32,
                y: (caret_dip_y * scale as f32).round() as i32,
            },
            rcArea: Default::default(),
        };
        unsafe {
            let himc = ImmGetContext(hwnd);
            if !himc.0.is_null() {
                let _ = ImmSetCompositionWindow(himc, &form);
                let _ = ImmReleaseContext(hwnd, himc);
            }
        }
    }

    fn hit_char_index(&self, local_x: f32) -> usize {
        let target = local_x + self.scroll_x;
        if target <= 0.0 || self.text.is_empty() {
            return 0;
        }
        let chars: Vec<char> = self.text.chars().collect();
        let mut prev_w = 0.0f32;
        let mut acc = String::new();
        for (i, ch) in chars.iter().enumerate() {
            acc.push(*ch);
            let w = measure_text_width(&acc, self.font_size, false);
            if target < (prev_w + w) * 0.5 {
                return i;
            }
            prev_w = w;
        }
        chars.len()
    }

    pub fn on_pointer_down(&mut self, x: f32) {
        self.focused = true;
        self.dragging = true;
        let idx = self.hit_char_index(x - self.last_rect.left);
        self.cursor = idx;
        self.sel_anchor = Some(idx);
        self.caret_visible = true;
    }

    pub fn on_pointer_move(&mut self, x: f32) {
        if self.dragging {
            let idx = self.hit_char_index(x - self.last_rect.left);
            self.cursor = idx;
        }
    }

    pub fn on_pointer_up(&mut self) {
        self.dragging = false;
        if self.sel_anchor == Some(self.cursor) {
            self.sel_anchor = None;
        }
    }

    pub fn caret_screen_x(&self) -> f32 {
        let pre_b = Self::byte_idx(&self.text, self.cursor);
        let pre_w = measure_text_width(&self.text[..pre_b], self.font_size, false);
        let comp_pre_b = Self::byte_idx(&self.ime_comp, self.ime_cursor);
        let comp_w = measure_text_width(&self.ime_comp[..comp_pre_b], self.font_size, false);
        self.last_rect.left + pre_w + comp_w - self.scroll_x
    }

    pub fn draw(
        &mut self,
        rt: &ID2D1HwndRenderTarget,
        rect: D2D_RECT_F,
        placeholder: &str,
        palette: &ThemePalette,
    ) {
        self.last_rect = rect;
        let avail_w = (rect.right - rect.left).max(10.0);
        let pre_b = Self::byte_idx(&self.text, self.cursor);
        let caret_raw_x = measure_text_width(&self.text[..pre_b], self.font_size, false)
            + measure_text_width(&self.ime_comp, self.font_size, false);
        if caret_raw_x - self.scroll_x > avail_w - 4.0 {
            self.scroll_x = (caret_raw_x - avail_w + 8.0).max(0.0);
        } else if caret_raw_x - self.scroll_x < 0.0 {
            self.scroll_x = caret_raw_x.max(0.0);
        }

        let display_empty = self.text.is_empty() && self.ime_comp.is_empty();
        unsafe {
            rt.PushAxisAlignedClip(&rect, windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
        if display_empty {
            draw_text(rt, placeholder, rect, palette.text_muted, self.font_size, false, 0, true);
        } else {
            let draw_x = rect.left - self.scroll_x;
            // 选区背景
            if let Some((s, e)) = self.selection_range() {
                let sb = Self::byte_idx(&self.text, s);
                let eb = Self::byte_idx(&self.text, e);
                let sx = draw_x + measure_text_width(&self.text[..sb], self.font_size, false);
                let ex = draw_x + measure_text_width(&self.text[..eb], self.font_size, false);
                fill_rect(
                    rt,
                    rect_f(sx, rect.top + 3.0, (ex - sx).max(1.0), (rect.bottom - rect.top - 6.0).max(4.0)),
                    palette.accent_soft,
                );
            }
            let prefix = &self.text[..pre_b];
            let suffix = &self.text[pre_b..];
            let pre_w = measure_text_width(prefix, self.font_size, false);
            let comp_w = measure_text_width(&self.ime_comp, self.font_size, false);
            if !prefix.is_empty() {
                draw_text(
                    rt,
                    prefix,
                    rect_f(draw_x, rect.top, 4096.0, rect.bottom - rect.top),
                    palette.text_primary,
                    self.font_size,
                    false,
                    0,
                    false,
                );
            }
            if !self.ime_comp.is_empty() {
                let cx = draw_x + pre_w;
                draw_text(
                    rt,
                    &self.ime_comp,
                    rect_f(cx, rect.top, 4096.0, rect.bottom - rect.top),
                    palette.accent,
                    self.font_size,
                    false,
                    0,
                    false,
                );
                let uy = (rect.top + rect.bottom) * 0.5 + self.font_size * 0.62;
                draw_line(rt, cx, uy, cx + comp_w, uy, palette.accent, 1.4);
            }
            if !suffix.is_empty() {
                draw_text(
                    rt,
                    suffix,
                    rect_f(draw_x + pre_w + comp_w, rect.top, 4096.0, rect.bottom - rect.top),
                    palette.text_primary,
                    self.font_size,
                    false,
                    0,
                    false,
                );
            }
        }
        if self.focused && self.caret_visible {
            let cx = self.caret_screen_x().clamp(rect.left, rect.right - 1.0);
            let cy0 = (rect.top + rect.bottom) * 0.5 - self.font_size * 0.62;
            let cy1 = (rect.top + rect.bottom) * 0.5 + self.font_size * 0.62;
            let caret_c: Color = palette.accent;
            draw_line(rt, cx, cy0, cx, cy1, caret_c, 1.5);
        }
        unsafe {
            rt.PopAxisAlignedClip();
        }
    }
}
