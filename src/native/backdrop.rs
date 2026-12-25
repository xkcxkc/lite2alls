use std::ffi::c_void;
use std::mem::size_of;
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, GetDC,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC,
    HGDIOBJ, ROP_CODE, SRCCOPY,
};

const CAPTUREBLT: u32 = 0x4000_0000;
const MAX_SNAPSHOT_PIXELS: i64 = 16_777_216;
const MAX_REGION_PIXELS: i64 = 33_554_432;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScreenRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone)]
pub struct BackdropSnapshot {
    pub seq: i64,
    pub bmp_bytes: Vec<u8>,
    pub luminance: f64,
    pub width: i32,
    pub height: i32,
}

struct DibState {
    dc: HDC,
    dib: HBITMAP,
    previous: HGDIOBJ,
    pixels: *mut u8,
    width: i32,
    height: i32,
    screen_bgra: Option<Vec<u8>>,
    screen_bounds: ScreenRect,
    sequence: i64,
}

unsafe impl Send for DibState {}

impl DibState {
    fn new() -> Self {
        Self {
            dc: HDC::default(),
            dib: HBITMAP::default(),
            previous: HGDIOBJ::default(),
            pixels: std::ptr::null_mut(),
            width: 0,
            height: 0,
            screen_bgra: None,
            screen_bounds: ScreenRect::default(),
            sequence: 0,
        }
    }

    fn release_dib(&mut self) {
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
        self.width = 0;
        self.height = 0;
    }

    fn prepare(&mut self, screen: HDC, w: i32, h: i32) -> Result<(), String> {
        if w == self.width && h == self.height && !self.dib.is_invalid() {
            return Ok(());
        }
        self.release_dib();
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let dc = CreateCompatibleDC(screen);
            if dc.is_invalid() {
                return Err("无法创建兼容 DC".into());
            }
            let mut bits: *mut c_void = std::ptr::null_mut();
            let dib = CreateDIBSection(screen, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
                .map_err(|e| format!("无法创建背景位图: {e}"))?;
            if dib.is_invalid() || bits.is_null() {
                let _ = DeleteDC(dc);
                return Err("无法分配背景位图".into());
            }
            let prev = SelectObject(dc, dib);
            if prev.is_invalid() || prev.0 as isize == -1 {
                let _ = DeleteObject(dib);
                let _ = DeleteDC(dc);
                return Err("无法选择背景位图".into());
            }
            self.dc = dc;
            self.dib = dib;
            self.previous = prev;
            self.pixels = bits as *mut u8;
            self.width = w;
            self.height = h;
        }
        Ok(())
    }
}

impl Drop for DibState {
    fn drop(&mut self) {
        self.release_dib();
    }
}

pub fn write_bmp_header(bmp: &mut [u8], w: i32, h: i32) {
    let total_len = bmp.len() as u32;
    bmp[0] = b'B';
    bmp[1] = b'M';
    bmp[2..6].copy_from_slice(&total_len.to_le_bytes());
    bmp[6..10].copy_from_slice(&0u32.to_le_bytes());
    bmp[10..14].copy_from_slice(&54u32.to_le_bytes());
    bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
    bmp[18..22].copy_from_slice(&w.to_le_bytes());
    bmp[22..26].copy_from_slice(&(-h).to_le_bytes());
    bmp[26..28].copy_from_slice(&1u16.to_le_bytes());
    bmp[28..30].copy_from_slice(&32u16.to_le_bytes());
    bmp[30..54].fill(0);
}

pub fn compute_luminance_from_bgra(data: &[u8], width: i32, height: i32, offset: usize) -> f64 {
    if width <= 0 || height <= 0 || offset > data.len() {
        return 0.0;
    }
    let avail = (data.len() - offset) / 4;
    if (width as usize).saturating_mul(height as usize) > avail {
        return 0.0;
    }
    let dx = (width / 64).max(1) as usize;
    let dy = (height / 64).max(1) as usize;
    let w = width as usize;
    let h = height as usize;
    let mut total = 0.0f64;
    let mut count = 0u64;
    let mut y = dy / 2;
    while y < h {
        let mut x = dx / 2;
        while x < w {
            let i = offset + (y * w + x) * 4;
            let b = data[i] as f64;
            let g = data[i + 1] as f64;
            let r = data[i + 2] as f64;
            total += r * 0.2126 + g * 0.7152 + b * 0.0722;
            count += 1;
            x += dx;
        }
        y += dy;
    }
    if count == 0 {
        0.0
    } else {
        (total / (count as f64 * 255.0)).min(1.0)
    }
}

pub struct BackdropCapture {
    state: Mutex<DibState>,
    latest: Mutex<Option<Arc<BackdropSnapshot>>>,
}

impl Default for BackdropCapture {
    fn default() -> Self {
        Self::new()
    }
}

impl BackdropCapture {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(DibState::new()),
            latest: Mutex::new(None),
        }
    }

    // 与 C# 一致：不设置 WDA_EXCLUDEFROMCAPTURE，确保所有截图工具均可正常捕获窗口。
    pub fn exclude_from_capture(_hwnd: HWND) -> bool {
        false
    }

    pub fn latest(&self) -> Option<Arc<BackdropSnapshot>> {
        self.latest.lock().ok().and_then(|g| g.clone())
    }

    pub fn has_screen_snapshot(&self) -> bool {
        self.state
            .lock()
            .ok()
            .is_some_and(|s| s.screen_bgra.is_some())
    }

    pub fn clear_screen_snapshot(&self) {
        if let Ok(mut s) = self.state.lock() {
            s.screen_bgra = None;
            s.screen_bounds = ScreenRect::default();
            s.release_dib();
        }
        if let Ok(mut l) = self.latest.lock() {
            *l = None;
        }
    }

    pub fn set_synthetic_screen(&self, bgra: Vec<u8>, bounds: ScreenRect) -> Result<(), String> {
        let expected = (bounds.width as i64) * (bounds.height as i64) * 4;
        if bounds.width <= 0 || bounds.height <= 0 || expected != bgra.len() as i64 {
            return Err("合成背景尺寸与缓冲区不匹配".into());
        }
        if let Ok(mut s) = self.state.lock() {
            s.screen_bgra = Some(bgra);
            s.screen_bounds = bounds;
        }
        Ok(())
    }

    pub fn capture_screen_snapshot(&self, bounds: ScreenRect) -> bool {
        let w = bounds.width;
        let h = bounds.height;
        if w <= 0 || h <= 0 || (w as i64) * (h as i64) > MAX_SNAPSHOT_PIXELS {
            self.clear_screen_snapshot();
            return false;
        }
        unsafe {
            let screen = GetDC(HWND::default());
            if screen.is_invalid() {
                self.clear_screen_snapshot();
                return false;
            }
            let ok = (|| {
                let mut s = self.state.lock().ok()?;
                s.prepare(screen, w, h).ok()?;
                let copied = BitBlt(s.dc, 0, 0, w, h, screen, bounds.x, bounds.y, SRCCOPY).is_ok()
                    || BitBlt(
                        s.dc,
                        0,
                        0,
                        w,
                        h,
                        screen,
                        bounds.x,
                        bounds.y,
                        ROP_CODE(SRCCOPY.0 | CAPTUREBLT),
                    )
                    .is_ok();
                if !copied {
                    s.screen_bgra = None;
                    s.screen_bounds = ScreenRect::default();
                    return None;
                }
                let _ = GdiFlush();
                let byte_len = (w as usize) * (h as usize) * 4;
                let data = std::slice::from_raw_parts(s.pixels, byte_len).to_vec();
                s.screen_bgra = Some(data);
                s.screen_bounds = bounds;
                Some(())
            })()
            .is_some();
            ReleaseDC(HWND::default(), screen);
            if !ok {
                self.clear_screen_snapshot();
            }
            ok
        }
    }

    pub fn slice_region(&self, win: ScreenRect) -> Option<Arc<BackdropSnapshot>> {
        let w = win.width;
        let h = win.height;
        if w <= 0 || h <= 0 || (w as i64) * (h as i64) > MAX_REGION_PIXELS {
            return None;
        }
        let mut s = self.state.lock().ok()?;
        let src = s.screen_bgra.as_ref()?;
        let sb = s.screen_bounds;
        if sb.width <= 0 || sb.height <= 0 {
            return None;
        }
        let sw = sb.width;
        let sh = sb.height;
        let ox = win.x - sb.x;
        let oy = win.y - sb.y;
        let dst_stride = (w as usize) * 4;
        let src_stride = (sw as usize) * 4;
        let mut bmp = vec![0u8; 54 + dst_stride * (h as usize)];
        write_bmp_header(&mut bmp, w, h);

        let inside = ox >= 0 && oy >= 0 && ox + w <= sw && oy + h <= sh;
        if inside {
            for y in 0..(h as usize) {
                let s_off = (oy as usize + y) * src_stride + (ox as usize) * 4;
                let d_off = 54 + y * dst_stride;
                bmp[d_off..d_off + dst_stride].copy_from_slice(&src[s_off..s_off + dst_stride]);
            }
        } else {
            for y in 0..h {
                let sy = (oy + y).clamp(0, sh - 1) as usize;
                let src_row = sy * src_stride;
                let dst_row = 54 + (y as usize) * dst_stride;
                let copy_left = ox.max(0);
                let copy_right = (ox + w).min(sw);
                let left_clamp = (-ox).clamp(0, w) as usize;
                for x in 0..left_clamp {
                    bmp[dst_row + x * 4..dst_row + x * 4 + 4]
                        .copy_from_slice(&src[src_row..src_row + 4]);
                }
                if copy_right > copy_left {
                    let s_start = src_row + (copy_left as usize) * 4;
                    let d_start = dst_row + ((copy_left - ox) as usize) * 4;
                    let len = ((copy_right - copy_left) as usize) * 4;
                    bmp[d_start..d_start + len].copy_from_slice(&src[s_start..s_start + len]);
                }
                let right_start = (copy_right - ox).max(0) as usize;
                let p = src_row + ((sw - 1) as usize) * 4;
                for x in right_start..(w as usize) {
                    bmp[dst_row + x * 4..dst_row + x * 4 + 4].copy_from_slice(&src[p..p + 4]);
                }
            }
        }

        s.sequence += 1;
        let lum = compute_luminance_from_bgra(&bmp, w, h, 54);
        let snap = Arc::new(BackdropSnapshot {
            seq: s.sequence,
            bmp_bytes: bmp,
            luminance: lum,
            width: w,
            height: h,
        });
        if let Ok(mut lg) = self.latest.lock() {
            *lg = Some(snap.clone());
        }
        Some(snap)
    }

    pub fn capture_region(&self, rect: ScreenRect) -> Result<Arc<BackdropSnapshot>, String> {
        let w = rect.width;
        let h = rect.height;
        if w <= 0 || h <= 0 || (w as i64) * (h as i64) > MAX_REGION_PIXELS {
            return Err("背景捕获区域超出范围".into());
        }
        unsafe {
            let screen = GetDC(HWND::default());
            if screen.is_invalid() {
                return Err("无法获取屏幕 DC".into());
            }
            let res = (|| -> Result<Arc<BackdropSnapshot>, String> {
                let mut s = self.state.lock().map_err(|_| "背景捕获锁失败".to_string())?;
                s.prepare(screen, w, h)?;
                let ok = BitBlt(s.dc, 0, 0, w, h, screen, rect.x, rect.y, SRCCOPY).is_ok()
                    || BitBlt(
                        s.dc,
                        0,
                        0,
                        w,
                        h,
                        screen,
                        rect.x,
                        rect.y,
                        ROP_CODE(SRCCOPY.0 | CAPTUREBLT),
                    )
                    .is_ok();
                if !ok {
                    return Err("BitBlt 屏幕捕获失败".into());
                }
                let _ = GdiFlush();
                let payload = (w as usize) * (h as usize) * 4;
                let mut bmp = vec![0u8; 54 + payload];
                write_bmp_header(&mut bmp, w, h);
                std::ptr::copy_nonoverlapping(s.pixels, bmp[54..].as_mut_ptr(), payload);
                s.sequence += 1;
                let lum = compute_luminance_from_bgra(&bmp, w, h, 54);
                let snap = Arc::new(BackdropSnapshot {
                    seq: s.sequence,
                    bmp_bytes: bmp,
                    luminance: lum,
                    width: w,
                    height: h,
                });
                if let Ok(mut lg) = self.latest.lock() {
                    *lg = Some(snap.clone());
                }
                Ok(snap)
            })();
            ReleaseDC(HWND::default(), screen);
            res
        }
    }
}
