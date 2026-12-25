use crate::core::models::{GestureRule, GestureSettings};
use crate::native::win32::{
    get_module_handle, window_ex_style, is_window_visible, primary_screen_rect,
    to_wide_null, virtual_screen_rect,
};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::Once;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW,
    SelectObject, SetBkMode, SetTextColor, AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, DT_CALCRECT,
    DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, FW_BOLD, FW_NORMAL,
    HBITMAP, HDC, HGDIOBJ, TRANSPARENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindow, RegisterClassW, SetWindowPos,
    ShowWindow, UpdateLayeredWindow, GW_HWNDPREV, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOREDRAW,
    SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, ULW_ALPHA, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

static REGISTER_OVERLAY_CLASS: Once = Once::new();
const OVERLAY_CLASS: &str = "Lite2allsRust.LayeredOverlay";

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn ensure_overlay_class() {
    REGISTER_OVERLAY_CLASS.call_once(|| {
        let name = to_wide_null(OVERLAY_CLASS);
        let hinst: HINSTANCE = get_module_handle().into();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(overlay_wnd_proc),
            hInstance: hinst,
            lpszClassName: PCWSTR(name.as_ptr()),
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassW(&wc);
        }
    });
}

#[derive(Clone, Copy)]
struct Rgba {
    r: u8,
    g: u8,
    b: u8,
    a: u8,
}

impl Rgba {
    fn from_hex(hex: &str, matched: bool) -> Self {
        let s = hex.trim();
        if s.len() == 7 && s.starts_with('#') {
            if let Ok(rgb) = u32::from_str_radix(&s[1..], 16) {
                return Self {
                    r: ((rgb >> 16) & 0xFF) as u8,
                    g: ((rgb >> 8) & 0xFF) as u8,
                    b: (rgb & 0xFF) as u8,
                    a: 255,
                };
            }
        }
        if matched {
            Self { r: 245, g: 158, b: 66, a: 255 }
        } else {
            Self { r: 148, g: 163, b: 184, a: 255 }
        }
    }

    fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }
}

#[inline]
fn blend_premul(dst: &mut [u8], src: Rgba, coverage: f32) {
    let sa = (src.a as f32 / 255.0) * coverage.clamp(0.0, 1.0);
    if sa <= 0.001 {
        return;
    }
    let inv = 1.0 - sa;
    let sr = src.r as f32 * sa;
    let sg = src.g as f32 * sa;
    let sb = src.b as f32 * sa;
    dst[0] = (sb + dst[0] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    dst[1] = (sg + dst[1] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    dst[2] = (sr + dst[2] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    dst[3] = (sa * 255.0 + dst[3] as f32 * inv).round().clamp(0.0, 255.0) as u8;
}

pub fn dist_to_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let dx = bx - ax;
    let dy = by - ay;
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 1e-6 {
        return ((px - ax).powi(2) + (py - ay).powi(2)).sqrt();
    }
    let t = (((px - ax) * dx + (py - ay) * dy) / len_sq).clamp(0.0, 1.0);
    let cx = ax + dx * t;
    let cy = ay + dy * t;
    ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
}

fn draw_aa_segment(buf: &mut [u8], w: i32, h: i32, ax: f32, ay: f32, bx: f32, by: f32, color: Rgba, thickness: f32) {
    let radius = (thickness * 0.5).max(0.4);
    let pad = radius.ceil() as i32 + 2;
    let x0 = (ax.min(bx).floor() as i32 - pad).max(0);
    let x1 = (ax.max(bx).ceil() as i32 + pad).min(w - 1);
    let y0 = (ay.min(by).floor() as i32 - pad).max(0);
    let y1 = (ay.max(by).ceil() as i32 + pad).min(h - 1);
    let stride = w as usize * 4;
    for y in y0..=y1 {
        let py = y as f32 + 0.5;
        for x in x0..=x1 {
            let px = x as f32 + 0.5;
            let d = dist_to_segment(px, py, ax, ay, bx, by);
            let cov = (radius + 0.6 - d).clamp(0.0, 1.0);
            if cov > 0.001 {
                let off = y as usize * stride + x as usize * 4;
                blend_premul(&mut buf[off..off + 4], color, cov);
            }
        }
    }
}

fn draw_aa_circle(buf: &mut [u8], w: i32, h: i32, cx: f32, cy: f32, radius: f32, color: Rgba) {
    let pad = radius.ceil() as i32 + 2;
    let x0 = (cx.floor() as i32 - pad).max(0);
    let x1 = (cx.ceil() as i32 + pad).min(w - 1);
    let y0 = (cy.floor() as i32 - pad).max(0);
    let y1 = (cy.ceil() as i32 + pad).min(h - 1);
    let stride = w as usize * 4;
    for y in y0..=y1 {
        let py = y as f32 + 0.5;
        for x in x0..=x1 {
            let px = x as f32 + 0.5;
            let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
            let cov = (radius + 0.6 - d).clamp(0.0, 1.0);
            if cov > 0.001 {
                let off = y as usize * stride + x as usize * 4;
                blend_premul(&mut buf[off..off + 4], color, cov);
            }
        }
    }
}

fn draw_aa_circle_ring(buf: &mut [u8], w: i32, h: i32, cx: f32, cy: f32, radius: f32, stroke: f32, color: Rgba) {
    let half = stroke * 0.5;
    let pad = (radius + half).ceil() as i32 + 2;
    let x0 = (cx.floor() as i32 - pad).max(0);
    let x1 = (cx.ceil() as i32 + pad).min(w - 1);
    let y0 = (cy.floor() as i32 - pad).max(0);
    let y1 = (cy.ceil() as i32 + pad).min(h - 1);
    let stride = w as usize * 4;
    for y in y0..=y1 {
        let py = y as f32 + 0.5;
        for x in x0..=x1 {
            let px = x as f32 + 0.5;
            let d = (((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - radius).abs();
            let cov = (half + 0.6 - d).clamp(0.0, 1.0);
            if cov > 0.001 {
                let off = y as usize * stride + x as usize * 4;
                blend_premul(&mut buf[off..off + 4], color, cov);
            }
        }
    }
}

fn capsule_sdf(px: f32, py: f32, left: f32, top: f32, right: f32, bottom: f32) -> f32 {
    let h = (bottom - top).max(0.0);
    let r = h * 0.5;
    let cy = top + r;
    let lx = left + r;
    let rx = (right - r).max(lx);
    dist_to_segment(px, py, lx, cy, rx, cy) - r
}

fn fill_polygon(buf: &mut [u8], w: i32, h: i32, pts: &[(f32, f32)], color: Rgba) {
    if pts.len() < 3 {
        return;
    }
    let min_x = pts.iter().map(|p| p.0).fold(f32::INFINITY, f32::min).floor() as i32;
    let max_x = pts.iter().map(|p| p.0).fold(f32::NEG_INFINITY, f32::max).ceil() as i32;
    let min_y = pts.iter().map(|p| p.1).fold(f32::INFINITY, f32::min).floor() as i32;
    let max_y = pts.iter().map(|p| p.1).fold(f32::NEG_INFINITY, f32::max).ceil() as i32;
    let stride = w as usize * 4;
    for y in min_y.max(0)..=max_y.min(h - 1) {
        let py = y as f32 + 0.5;
        for x in min_x.max(0)..=max_x.min(w - 1) {
            let px = x as f32 + 0.5;
            let mut inside = false;
            let mut j = pts.len() - 1;
            for i in 0..pts.len() {
                let (xi, yi) = pts[i];
                let (xj, yj) = pts[j];
                if (yi > py) != (yj > py) && px < (xj - xi) * (py - yi) / (yj - yi + 1e-9) + xi {
                    inside = !inside;
                }
                j = i;
            }
            if inside {
                let off = y as usize * stride + x as usize * 4;
                blend_premul(&mut buf[off..off + 4], color, 1.0);
            }
        }
    }
}

pub struct LayeredOverlay {
    hwnd: HWND,
    dc: HDC,
    dib: HBITMAP,
    previous: HGDIOBJ,
    pixels: *mut u8,
    surf_w: i32,
    surf_h: i32,
    visible: bool,
    last_ink: Option<RECT>,
}

impl LayeredOverlay {
    pub fn new() -> Self {
        ensure_overlay_class();
        let class_w = to_wide_null(OVERLAY_CLASS);
        let hinst: HINSTANCE = get_module_handle().into();
        let ex = WS_EX_NOACTIVATE
            | WS_EX_LAYERED
            | WS_EX_TOOLWINDOW
            | WS_EX_TRANSPARENT
            | WS_EX_TOPMOST;
        let hwnd = unsafe {
            CreateWindowExW(
                ex,
                PCWSTR(class_w.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                HWND::default(),
                None,
                hinst,
                None,
            )
            .unwrap_or_default()
        };
        Self {
            hwnd,
            dc: HDC::default(),
            dib: HBITMAP::default(),
            previous: HGDIOBJ::default(),
            pixels: std::ptr::null_mut(),
            surf_w: 0,
            surf_h: 0,
            visible: false,
            last_ink: None,
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn is_visible_overlay(&self) -> bool {
        self.visible && !self.hwnd.0.is_null() && is_window_visible(self.hwnd)
    }

    pub fn is_demoted_below_non_topmost(&self) -> bool {
        if self.hwnd.0.is_null() {
            return true;
        }
        if (window_ex_style(self.hwnd) & WS_EX_TOPMOST.0) == 0 {
            return true;
        }
        unsafe {
            let mut prev = GetWindow(self.hwnd, GW_HWNDPREV).unwrap_or_default();
            for _ in 0..512 {
                if prev.0.is_null() {
                    break;
                }
                if is_window_visible(prev) && (window_ex_style(prev) & WS_EX_TOPMOST.0) == 0 {
                    return true;
                }
                prev = GetWindow(prev, GW_HWNDPREV).unwrap_or_default();
            }
        }
        false
    }

    pub fn promote_topmost(&self, show: bool) {
        if self.hwnd.0.is_null() {
            return;
        }
        let common = SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE | SWP_NOREDRAW;
        unsafe {
            // 先撤销可能失真的置顶状态，再恢复置顶，全程不激活窗口 (v1.2.4 fix)。
            let _ = SetWindowPos(self.hwnd, HWND(-2isize as *mut c_void), 0, 0, 0, 0, common);
            let flags = if show { common | SWP_SHOWWINDOW } else { common };
            let _ = SetWindowPos(self.hwnd, HWND(-1isize as *mut c_void), 0, 0, 0, 0, flags);
        }
    }

    fn allocate(&mut self, w: i32, h: i32) -> bool {
        if !self.dib.is_invalid() && self.surf_w >= w && self.surf_h >= h {
            return true;
        }
        self.release_surface();
        let aw = (w + 127) & !127;
        let ah = (h + 63) & !63;
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: aw,
                biHeight: -ah,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return false;
            }
            let mut bits: *mut c_void = std::ptr::null_mut();
            let Ok(dib) = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
                let _ = DeleteDC(dc);
                return false;
            };
            if dib.is_invalid() || bits.is_null() {
                let _ = DeleteDC(dc);
                return false;
            }
            let prev = SelectObject(dc, dib);
            self.dc = dc;
            self.dib = dib;
            self.previous = prev;
            self.pixels = bits as *mut u8;
            self.surf_w = aw;
            self.surf_h = ah;
        }
        true
    }

    fn clear_surface(&mut self, ink: Option<RECT>) {
        if self.pixels.is_null() {
            return;
        }
        let stride = self.surf_w as usize * 4;
        let slice = unsafe { std::slice::from_raw_parts_mut(self.pixels, stride * self.surf_h as usize) };
        match (ink, self.last_ink) {
            (Some(_), Some(prev)) => {
                let x0 = (prev.left - 16).max(0) as usize;
                let y0 = (prev.top - 16).max(0) as usize;
                let x1 = (prev.right + 16).min(self.surf_w) as usize;
                let y1 = (prev.bottom + 16).min(self.surf_h) as usize;
                for y in y0..y1 {
                    let row = y * stride;
                    slice[row + x0 * 4..row + x1 * 4].fill(0);
                }
            }
            _ => {
                slice.fill(0);
            }
        }
        self.last_ink = ink;
    }

    pub fn paint_frame<F>(&mut self, area: RECT, ink: Option<RECT>, render: F) -> bool
    where
        F: FnOnce(&mut [u8], i32, i32),
    {
        let w = area.right - area.left;
        let h = area.bottom - area.top;
        if w <= 0 || h <= 0 || self.hwnd.0.is_null() {
            self.hide();
            return false;
        }
        if !self.allocate(w, h) {
            return false;
        }
        self.clear_surface(ink);
        let sw = self.surf_w;
        let sh = self.surf_h;
        let slice = unsafe { std::slice::from_raw_parts_mut(self.pixels, sw as usize * sh as usize * 4) };
        render(slice, sw, sh);

        let dst = POINT { x: area.left, y: area.top };
        let size = SIZE { cx: w, cy: h };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let ok = unsafe {
            UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&dst),
                Some(&size),
                self.dc,
                Some(&src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .is_ok()
        };
        if !ok {
            return false;
        }
        let need_show = !self.visible || !is_window_visible(self.hwnd);
        let promoted = need_show || self.is_demoted_below_non_topmost();
        if promoted {
            self.promote_topmost(true);
        }
        self.visible = true;
        promoted
    }

    fn release_surface(&mut self) {
        unsafe {
            if !self.dc.is_invalid() && !self.previous.is_invalid() {
                SelectObject(self.dc, self.previous);
            }
            if !self.dib.is_invalid() {
                let _ = DeleteObject(self.dib);
            }
            if !self.dc.is_invalid() {
                let _ = DeleteDC(self.dc);
            }
        }
        self.dc = HDC::default();
        self.dib = HBITMAP::default();
        self.previous = HGDIOBJ::default();
        self.pixels = std::ptr::null_mut();
        self.surf_w = 0;
        self.surf_h = 0;
        self.last_ink = None;
    }

    pub fn hide(&mut self) {
        if !self.hwnd.0.is_null() && (self.visible || is_window_visible(self.hwnd)) {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
        self.visible = false;
        self.release_surface();
    }
}

impl Drop for LayeredOverlay {
    fn drop(&mut self) {
        self.hide();
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
            self.hwnd = HWND::default();
        }
    }
}

pub struct TrailOverlayWindow {
    layer: LayeredOverlay,
}

impl Default for TrailOverlayWindow {
    fn default() -> Self {
        Self::new()
    }
}

impl TrailOverlayWindow {
    pub fn new() -> Self {
        Self {
            layer: LayeredOverlay::new(),
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.layer.hwnd()
    }

    pub fn is_visible_overlay(&self) -> bool {
        self.layer.is_visible_overlay()
    }

    pub fn is_demoted_below_non_topmost(&self) -> bool {
        self.layer.is_demoted_below_non_topmost()
    }

    pub fn promote_topmost(&self, show: bool) {
        self.layer.promote_topmost(show);
    }

    pub fn hide(&mut self) {
        self.layer.hide();
    }

    pub fn render(&mut self, raw: &[(f32, f32)], settings: &GestureSettings, matched: bool) -> bool {
        if raw.len() < 2 {
            return false;
        }
        let width = settings.trail_width.max(0.5) as f32;
        let hex = if matched {
            &settings.trail_color
        } else {
            &settings.fail_color
        };
        let color = Rgba::from_hex(hex, matched);
        let mut pts: Vec<(f32, f32)> = Vec::with_capacity(raw.len());
        pts.push(raw[0]);
        let (mut left, mut right) = (raw[0].0, raw[0].0);
        let (mut top, mut bottom) = (raw[0].1, raw[0].1);
        for (i, &p) in raw.iter().enumerate().skip(1) {
            let prev = *pts.last().unwrap();
            let d2 = (p.0 - prev.0).powi(2) + (p.1 - prev.1).powi(2);
            if d2 == 0.0 || (i < raw.len() - 1 && d2 < 2.8 * 2.8) {
                continue;
            }
            pts.push(p);
            left = left.min(p.0);
            top = top.min(p.1);
            right = right.max(p.0);
            bottom = bottom.max(p.1);
        }
        if pts.len() < 2 {
            self.hide();
            return false;
        }
        let area = virtual_screen_rect();
        let pad = (width * 6.0 + 8.0).ceil() as i32;
        let ink = RECT {
            left: (left as i32 - pad - area.left).max(0),
            top: (top as i32 - pad - area.top).max(0),
            right: (right as i32 + pad - area.left).min(area.right - area.left),
            bottom: (bottom as i32 + pad - area.top).min(area.bottom - area.top),
        };
        let ox = area.left as f32;
        let oy = area.top as f32;
        let smoothed = build_smoothed_polyline(&pts, ox, oy);
        self.layer.paint_frame(area, Some(ink), |buf, sw, sh| {
            stroke_polyline(buf, sw, sh, &smoothed, color.with_alpha(18), width * 3.0 + 5.0);
            stroke_polyline(buf, sw, sh, &smoothed, color.with_alpha(38), width * 2.0 + 2.0);
            stroke_polyline(buf, sw, sh, &smoothed, color.with_alpha(78), width + 2.0);
            stroke_polyline(buf, sw, sh, &smoothed, color, width);
            stroke_polyline(
                buf,
                sw,
                sh,
                &smoothed,
                Rgba { r: 255, g: 255, b: 255, a: 142 },
                (width * 0.32).max(0.6),
            );
            // Arrowhead at end
            let end = pts[pts.len() - 1];
            let mut k = pts.len() - 2;
            while k > 0 {
                let d2 = (end.0 - pts[k].0).powi(2) + (end.1 - pts[k].1).powi(2);
                if d2 >= width * width * 16.0 {
                    break;
                }
                k -= 1;
            }
            let len_raw = ((end.0 - pts[k].0).powi(2) + (end.1 - pts[k].1).powi(2)).sqrt();
            if len_raw >= 2.0 {
                let dx = (end.0 - pts[k].0) / len_raw;
                let dy = (end.1 - pts[k].1) / len_raw;
                let alen = (width * 4.6).min(len_raw + width);
                let half = alen * 0.39;
                let ex = end.0 - ox;
                let ey = end.1 - oy;
                let bx = ex - dx * alen;
                let by = ey - dy * alen;
                let poly = [
                    (ex + dx * width * 0.6, ey + dy * width * 0.6),
                    (bx - dy * half, by + dx * half),
                    (bx + dx * alen * 0.18, by + dy * alen * 0.18),
                    (bx + dy * half, by - dx * half),
                ];
                fill_polygon(buf, sw, sh, &poly, color);
            }
        })
    }
}

fn build_smoothed_polyline(pts: &[(f32, f32)], ox: f32, oy: f32) -> Vec<(f32, f32)> {
    let mut out = Vec::with_capacity(pts.len() * 4);
    let mut prev = (pts[0].0 - ox, pts[0].1 - oy);
    out.push(prev);
    for i in 1..pts.len().saturating_sub(1) {
        let a = (pts[i - 1].0 - ox, pts[i - 1].1 - oy);
        let b = (pts[i].0 - ox, pts[i].1 - oy);
        let c = (pts[i + 1].0 - ox, pts[i + 1].1 - oy);
        let next = ((b.0 + c.0) * 0.5, (b.1 + c.1) * 0.5);
        let dot = (b.0 - a.0) * (c.0 - b.0) + (b.1 - a.1) * (c.1 - b.1);
        if dot <= 0.0 {
            out.push(b);
            out.push(next);
        } else {
            // Quadratic Bezier sampling (4 segments)
            for s in 1..=4 {
                let t = s as f32 / 4.0;
                let u = 1.0 - t;
                let x = u * u * prev.0 + 2.0 * u * t * b.0 + t * t * next.0;
                let y = u * u * prev.1 + 2.0 * u * t * b.1 + t * t * next.1;
                out.push((x, y));
            }
        }
        prev = next;
    }
    let last = pts[pts.len() - 1];
    out.push((last.0 - ox, last.1 - oy));
    out
}

fn stroke_polyline(buf: &mut [u8], w: i32, h: i32, pts: &[(f32, f32)], color: Rgba, thickness: f32) {
    for win in pts.windows(2) {
        draw_aa_segment(buf, w, h, win[0].0, win[0].1, win[1].0, win[1].1, color, thickness);
    }
}

pub fn render_hud_bgra(
    label: &str,
    sublabel: Option<&str>,
    matched: bool,
    accent_hex: &str,
    font_size: f64,
    max_width: i32,
) -> (Vec<u8>, i32, i32) {
    let text = if label.trim().is_empty() {
        if matched { "手势" } else { "未匹配" }
    } else {
        label
    };
    let detail = sublabel.filter(|s| !s.trim().is_empty());
    let accent = Rgba::from_hex(accent_hex, matched);
    let em = (if font_size.is_nan() { 18.0 } else { font_size }).clamp(1.0, 256.0) as f32;
    let margin = 18i32;

    let (title_w, line_h) = measure_text(text, em, true);
    let (detail_w, detail_h) = detail.map(|s| measure_text(s, (em * 0.68).max(10.0), false)).unwrap_or((0, 0));
    let text_w = title_w.max(detail_w);
    let height = ((line_h + detail_h) as f32 + em * 1.14).ceil().max(46.0) as i32;
    let badge = (em * 1.68).max(26.0);
    let inset = (height as f32 - badge) * 0.5;
    let text_x = (margin as f32 + inset + badge + (em * 0.54).max(9.0)).round() as i32;
    let width = ((text_x as f32 + text_w as f32 + em * 0.98 + margin as f32).ceil() as i32)
        .min(max_width.max(80));
    let total_h = height + margin * 2;
    let mut buf = vec![0u8; width as usize * total_h as usize * 4];
    let stride = width as usize * 4;

    let left = margin as f32;
    let top = margin as f32;
    let right = (width - margin) as f32;
    let bottom = (margin + height) as f32;

    // Draw shadow + frosted dark glass capsule + top highlight + accent halo
    for y in 0..total_h {
        let py = y as f32 + 0.5;
        let t_grad = ((py - top) / (bottom - top).max(1.0)).clamp(0.0, 1.0);
        for x in 0..width {
            let px = x as f32 + 0.5;
            let off = y as usize * stride + x as usize * 4;
            let sd_shadow = capsule_sdf(px, py - 4.0, left, top, right, bottom);
            if sd_shadow < 12.5 {
                // Accumulate all 12 C# shadow layers through the interior so there is no hollow gap under the capsule.
                for i in (1..=12).rev() {
                    let radius = i as f32 + 0.5;
                    if sd_shadow < radius {
                        let scov = (radius - sd_shadow).clamp(0.0, 1.0);
                        let sa = (2 + (13 - i) * 2) as u8;
                        blend_premul(&mut buf[off..off + 4], Rgba { r: 6, g: 10, b: 19, a: sa }, scov);
                    }
                }
            }
            let sd = capsule_sdf(px, py, left, top, right, bottom);
            if sd < 0.5 {
                let cov = (0.5 - sd).clamp(0.0, 1.0);
                let gr = (49.0 + (18.0 - 49.0) * t_grad) as u8;
                let gg = (53.0 + (21.0 - 53.0) * t_grad) as u8;
                let gb = (65.0 + (29.0 - 65.0) * t_grad) as u8;
                let ga = (229.0 + (240.0 - 229.0) * t_grad) as u8;
                blend_premul(&mut buf[off..off + 4], Rgba { r: gr, g: gg, b: gb, a: ga }, cov);

                // Accent halo near badge
                let halo_cx = left + height as f32 * 0.5;
                let halo_cy = top - height as f32 * 0.1;
                let halo_r = height as f32 * 1.2;
                let hd = ((px - halo_cx).powi(2) + (py - halo_cy).powi(2)).sqrt();
                if hd < halo_r {
                    let ha = (1.0 - hd / halo_r).powi(2) * (57.0 / 255.0) * cov;
                    blend_premul(&mut buf[off..off + 4], accent.with_alpha((ha * 255.0) as u8), 1.0);
                }
                // Inner rim stroke (kept strictly inside capsule boundary to prevent white outer fringe)
                if sd >= -1.5 && sd <= 0.5 {
                    let rc = (1.0 - (sd + 0.5).abs()).clamp(0.0, 1.0) * cov;
                    blend_premul(&mut buf[off..off + 4], Rgba { r: 255, g: 255, b: 255, a: 48 }, rc);
                }
                // Top specular line strictly clipped to capsule interior
                if sd <= 0.0 && py >= top && py < top + 1.0 {
                    let u = ((px - left) / (right - left).max(1.0)).clamp(0.0, 1.0);
                    let spec = if u < 0.28 {
                        u / 0.28 * 156.0
                    } else if u < 0.62 {
                        156.0 + (92.0 - 156.0) * (u - 0.28) / 0.34
                    } else {
                        92.0 * (1.0 - (u - 0.62) / 0.38)
                    };
                    blend_premul(&mut buf[off..off + 4], Rgba { r: 255, g: 255, b: 255, a: spec as u8 }, cov);
                }
            }
        }
    }

    // Badge (vertical gradient alpha 100 -> 25 and rim 139 matching C# GestureHudWindow.cs)
    let bcx = left + inset + badge * 0.5;
    let bcy = top + inset + badge * 0.5;
    let br = badge * 0.5;
    {
        let pad = br.ceil() as i32 + 2;
        let x0 = (bcx.floor() as i32 - pad).max(0);
        let x1 = (bcx.ceil() as i32 + pad).min(width - 1);
        let y0 = (bcy.floor() as i32 - pad).max(0);
        let y1 = (bcy.ceil() as i32 + pad).min(total_h - 1);
        let b_top = bcy - br;
        let b_span = (br * 2.0).max(1.0);
        for y in y0..=y1 {
            let py = y as f32 + 0.5;
            let gt = ((py - b_top) / b_span).clamp(0.0, 1.0);
            let ga = (100.0 + (25.0 - 100.0) * gt).round() as u8;
            for x in x0..=x1 {
                let px = x as f32 + 0.5;
                let d = ((px - bcx).powi(2) + (py - bcy).powi(2)).sqrt();
                let cov = (br + 0.5 - d).clamp(0.0, 1.0);
                if cov > 0.001 {
                    let off = y as usize * stride + x as usize * 4;
                    blend_premul(&mut buf[off..off + 4], accent.with_alpha(ga), cov);
                }
            }
        }
    }
    draw_aa_circle_ring(&mut buf, width, total_h, bcx, bcy, br, 1.0, accent.with_alpha(139));
    let pen_w = (badge * 0.077).max(1.5);
    if matched {
        draw_aa_circle(&mut buf, width, total_h, bcx - 0.185 * badge, bcy + 0.185 * badge, 0.075 * badge, accent);
        draw_aa_segment(&mut buf, width, total_h, bcx - 0.06 * badge, bcy + 0.06 * badge, bcx + 0.18 * badge, bcy - 0.18 * badge, accent, pen_w);
        draw_aa_segment(&mut buf, width, total_h, bcx - 0.11 * badge, bcy - 0.18 * badge, bcx + 0.18 * badge, bcy - 0.18 * badge, accent, pen_w);
        draw_aa_segment(&mut buf, width, total_h, bcx + 0.18 * badge, bcy - 0.18 * badge, bcx + 0.18 * badge, bcy + 0.11 * badge, accent, pen_w);
    } else {
        for i in -1..=1 {
            draw_aa_circle(&mut buf, width, total_h, bcx + badge * 0.17 * i as f32, bcy, 0.054 * badge, accent);
        }
    }

    // Render crisp text mask via GDI onto offscreen DIB and alpha-composite onto HUD buffer.
    let text_color = if matched {
        Rgba { r: 255, g: 255, b: 255, a: 255 }
    } else {
        accent
    };
    let text_top = margin + (height - line_h - detail_h) / 2;
    let avail_w = (width - margin - text_x - (em * 0.8) as i32).max(1);
    draw_gdi_text_alpha(&mut buf, width, total_h, text, text_x, text_top, avail_w, line_h, em, true, text_color);
    if let Some(sub) = detail {
        draw_gdi_text_alpha(
            &mut buf,
            width,
            total_h,
            sub,
            text_x,
            text_top + line_h,
            avail_w,
            detail_h,
            (em * 0.68).max(10.0),
            false,
            Rgba { r: 220, g: 232, b: 249, a: 212 },
        );
    }

    (buf, width, total_h)
}

fn measure_text(text: &str, px_size: f32, bold: bool) -> (i32, i32) {
    let w_font = to_wide_null("Microsoft YaHei UI");
    let mut w_text = to_wide_null(text);
    unsafe {
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return ((text.chars().count() as f32 * px_size * 0.7) as i32, (px_size * 1.4) as i32);
        }
        let font = CreateFontW(
            -(px_size.round() as i32),
            0,
            0,
            0,
            if bold { FW_BOLD.0 as i32 } else { FW_NORMAL.0 as i32 },
            0,
            0,
            0,
            1,
            0,
            0,
            ANTIALIASED_QUALITY.0 as u32,
            0,
            PCWSTR(w_font.as_ptr()),
        );
        let old = SelectObject(dc, font);
        let mut rc = RECT::default();
        let len = (w_text.len().saturating_sub(1)) as i32;
        DrawTextW(dc, &mut w_text[..len.max(0) as usize], &mut rc, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
        SelectObject(dc, old);
        let _ = DeleteObject(font);
        let _ = DeleteDC(dc);
        ((rc.right - rc.left).max(1), (rc.bottom - rc.top).max(px_size.ceil() as i32))
    }
}

fn draw_gdi_text_alpha(
    dst: &mut [u8],
    dst_w: i32,
    dst_h: i32,
    text: &str,
    x: i32,
    y: i32,
    box_w: i32,
    box_h: i32,
    px_size: f32,
    bold: bool,
    color: Rgba,
) {
    if box_w <= 0 || box_h <= 0 || x >= dst_w || y >= dst_h {
        return;
    }
    let tw = box_w.min(dst_w - x);
    let th = box_h.min(dst_h - y);
    let w_font = to_wide_null("Microsoft YaHei UI");
    let mut w_text = to_wide_null(text);
    unsafe {
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: tw,
                biHeight: -th,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let Ok(dib) = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(dc);
            return;
        };
        let old_bmp = SelectObject(dc, dib);
        let slice = std::slice::from_raw_parts_mut(bits as *mut u8, tw as usize * th as usize * 4);
        slice.fill(0);

        let font = CreateFontW(
            -(px_size.round() as i32),
            0,
            0,
            0,
            if bold { FW_BOLD.0 as i32 } else { FW_NORMAL.0 as i32 },
            0,
            0,
            0,
            1,
            0,
            0,
            ANTIALIASED_QUALITY.0 as u32,
            0,
            PCWSTR(w_font.as_ptr()),
        );
        let old_font = SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0x00FF_FFFF));
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: tw,
            bottom: th,
        };
        let len = (w_text.len().saturating_sub(1)) as usize;
        DrawTextW(
            dc,
            &mut w_text[..len],
            &mut rc,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );

        let dst_stride = dst_w as usize * 4;
        let src_stride = tw as usize * 4;
        for row in 0..th {
            let dy = (y + row) as usize;
            for col in 0..tw {
                let s_off = row as usize * src_stride + col as usize * 4;
                let lum = (slice[s_off] as f32 + slice[s_off + 1] as f32 + slice[s_off + 2] as f32) / (3.0 * 255.0);
                if lum > 0.01 {
                    let d_off = dy * dst_stride + (x + col) as usize * 4;
                    blend_premul(&mut dst[d_off..d_off + 4], color, lum);
                }
            }
        }

        SelectObject(dc, old_font);
        SelectObject(dc, old_bmp);
        let _ = DeleteObject(font);
        let _ = DeleteObject(dib);
        let _ = DeleteDC(dc);
    }
}

pub struct GestureHudWindow {
    layer: LayeredOverlay,
    prev_text: String,
    prev_accent: String,
    prev_size: i32,
    prev_offset: i32,
    prev_matched: bool,
}

impl Default for GestureHudWindow {
    fn default() -> Self {
        Self::new()
    }
}

impl GestureHudWindow {
    pub fn new() -> Self {
        Self {
            layer: LayeredOverlay::new(),
            prev_text: String::new(),
            prev_accent: String::new(),
            prev_size: 0,
            prev_offset: 0,
            prev_matched: false,
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.layer.hwnd()
    }

    pub fn is_visible_overlay(&self) -> bool {
        self.layer.is_visible_overlay()
    }

    pub fn is_demoted_below_non_topmost(&self) -> bool {
        self.layer.is_demoted_below_non_topmost()
    }

    pub fn promote_topmost(&self, show: bool) {
        self.layer.promote_topmost(show);
    }

    pub fn hide(&mut self) {
        self.prev_size = 0;
        self.layer.hide();
    }

    pub fn render(&mut self, rule: Option<&GestureRule>, settings: &GestureSettings) -> bool {
        let matched = rule.is_some();
        let label = rule.map(|r| r.name.as_str()).unwrap_or("未匹配");
        let accent = if matched {
            settings.trail_color.as_str()
        } else {
            settings.fail_color.as_str()
        };
        if self.prev_text == label
            && self.prev_size == settings.hud_font_size
            && self.prev_accent == accent
            && self.prev_offset == settings.hud_offset
            && self.prev_matched == matched
        {
            if !self.is_visible_overlay() || self.is_demoted_below_non_topmost() {
                self.promote_topmost(true);
                return true;
            }
            return false;
        }
        let screen = primary_screen_rect();
        let sw = screen.right - screen.left;
        let (img, iw, ih) = render_hud_bgra(label, None, matched, accent, settings.hud_font_size as f64, sw);
        let y = (screen.bottom - settings.hud_offset - ih / 2)
            .clamp(screen.top, (screen.bottom - ih).max(screen.top));
        let x = screen.left + (sw - iw) / 2;
        let area = RECT {
            left: x,
            top: y,
            right: x + iw,
            bottom: y + ih,
        };
        let stride = iw as usize * 4;
        self.layer.paint_frame(area, None, |buf, bw, _| {
            let dst_stride = bw as usize * 4;
            for row in 0..ih as usize {
                buf[row * dst_stride..row * dst_stride + stride]
                    .copy_from_slice(&img[row * stride..row * stride + stride]);
            }
        });
        self.prev_text = label.to_string();
        self.prev_accent = accent.to_string();
        self.prev_size = settings.hud_font_size;
        self.prev_offset = settings.hud_offset;
        self.prev_matched = matched;
        true
    }
}
