//! 原生 Direct2D、DirectWrite 与静态液态玻璃渲染。
use crate::core::models::GlassSettings;
use crate::native::backdrop::BackdropSnapshot;
use crate::native::win32::to_wide_null;
use base64::Engine;
use std::collections::{HashMap, VecDeque};
use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;
use windows::core::{Interface, IUnknown, PCWSTR};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BEZIER_SEGMENT, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_HOLLOW,
    D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F,
    D2D_SIZE_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1PathGeometry, ID2D1SolidColorBrush,
    ID2D1StrokeStyle, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL,
    D2D1_QUADRATIC_BEZIER_SEGMENT, D2D1_SWEEP_DIRECTION_CLOCKWISE,
    D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
    D2D1_BITMAP_PROPERTIES, D2D1_CAP_STYLE_ROUND, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_LINE_JOIN_ROUND,
    D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_RANGE, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

const D2DERR_RECREATE_TARGET: i32 = -2003238900i32; // 0x8899000C
const MAX_ICON_CACHE: usize = 256;

#[derive(Clone, Copy, Debug)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const fn rgba(r: u8, g: u8, b: u8, a: f32) -> Self {
        Self {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a,
        }
    }
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self::rgba(r, g, b, 1.0)
    }
    pub fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }
    pub fn to_d2d(self) -> D2D1_COLOR_F {
        D2D1_COLOR_F { r: self.r, g: self.g, b: self.b, a: self.a }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct RectF {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl RectF {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
        D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }
    }
}

pub fn rect_f(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }
}

pub fn pt_in_rect(r: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

#[derive(Clone, Copy, Debug)]
pub struct ThemePalette {
    pub is_dark: bool,
    pub pill: Color,
    pub layer: Color,
    pub lift: Color,
    pub hair: Color,
    pub shine: Color,
    pub solid: Color,
    pub bg_fallback: Color,
    pub tint: Color,
    pub sidebar_tint: Color,
    pub divider: Color,
    pub border: Color,
    pub surface: Color,
    pub surface_hover: Color,
    pub input_bg: Color,
    pub input_border: Color,
    pub input_focus_border: Color,
    pub pill_bg: Color,
    pub pill_active_bg: Color,
    pub accent: Color,
    pub accent_soft: Color,
    pub accent_hover: Color,
    pub text_primary: Color,
    pub text_secondary: Color,
    pub text_muted: Color,
    pub highlight_bg: Color,
    pub highlight_text: Color,
    pub ok: Color,
    pub warn: Color,
    pub danger: Color,
    pub shadow_rim: Color,
}

impl ThemePalette {
    pub fn resolve(glass: &GlassSettings, luminance: f64) -> Self {
        let is_dark = is_dark_appearance(glass, luminance);
        let t = glass.tint_opacity.clamp(0.15, 0.92) as f32;
        if is_dark {
            Self {
                is_dark: true,
                pill: Color::rgba(101, 134, 182, 0.32),
                layer: Color::rgba(120, 147, 192, 0.09),
                lift: Color::rgba(120, 147, 192, 0.16),
                hair: Color::rgba(214, 228, 255, 0.115),
                shine: Color::rgba(255, 255, 255, 0.24),
                solid: Color::rgb(8, 98, 201),
                bg_fallback: Color::rgb(24, 31, 44),
                tint: Color::rgba(20, 26, 38, (0.58 + t * 0.34).min(0.95)),
                sidebar_tint: Color::rgba(8, 14, 25, 0.23),
                divider: Color::rgba(214, 228, 255, 0.115),
                border: Color::rgba(214, 228, 255, 0.115),
                surface: Color::rgba(120, 147, 192, 0.09),
                surface_hover: Color::rgba(120, 147, 192, 0.16),
                input_bg: Color::rgba(120, 147, 192, 0.09),
                input_border: Color::rgba(214, 228, 255, 0.115),
                input_focus_border: Color::rgba(96, 165, 250, 0.72),
                pill_bg: Color::rgba(255, 255, 255, 0.08),
                pill_active_bg: Color::rgba(101, 134, 182, 0.32),
                accent: Color::rgb(192, 226, 255),
                accent_soft: Color::rgba(59, 130, 246, 0.22),
                accent_hover: Color::rgba(59, 130, 246, 0.30),
                text_primary: Color::rgb(251, 252, 255),
                text_secondary: Color::rgb(237, 242, 252),
                text_muted: Color::rgba(237, 242, 252, 0.68),
                highlight_bg: Color::rgba(59, 130, 246, 0.30),
                highlight_text: Color::rgb(192, 226, 255),
                ok: Color::rgb(52, 211, 153),
                warn: Color::rgb(251, 191, 36),
                danger: Color::rgb(255, 208, 210),
                shadow_rim: Color::rgba(0, 0, 0, 0.22),
            }
        } else {
            Self {
                is_dark: false,
                pill: Color::rgba(255, 255, 255, 0.74),
                layer: Color::rgba(255, 255, 255, 0.27),
                lift: Color::rgba(255, 255, 255, 0.58),
                hair: Color::rgba(24, 45, 78, 0.11),
                shine: Color::rgba(255, 255, 255, 0.84),
                solid: Color::rgb(9, 99, 204),
                bg_fallback: Color::rgb(236, 241, 248),
                tint: Color::rgba(244, 248, 253, (0.58 + t * 0.36).min(0.95)),
                sidebar_tint: Color::rgba(224, 234, 247, 0.27),
                divider: Color::rgba(24, 45, 78, 0.11),
                border: Color::rgba(24, 45, 78, 0.11),
                surface: Color::rgba(255, 255, 255, 0.27),
                surface_hover: Color::rgba(255, 255, 255, 0.58),
                input_bg: Color::rgba(255, 255, 255, 0.27),
                input_border: Color::rgba(24, 45, 78, 0.11),
                input_focus_border: Color::rgba(37, 99, 235, 0.55),
                pill_bg: Color::rgba(15, 23, 42, 0.055),
                pill_active_bg: Color::rgba(255, 255, 255, 0.74),
                accent: Color::rgb(0, 68, 147),
                accent_soft: Color::rgba(59, 130, 246, 0.14),
                accent_hover: Color::rgba(59, 130, 246, 0.20),
                text_primary: Color::rgb(16, 24, 36),
                text_secondary: Color::rgb(48, 59, 77),
                text_muted: Color::rgba(48, 59, 77, 0.72),
                highlight_bg: Color::rgba(37, 99, 235, 0.13),
                highlight_text: Color::rgb(0, 68, 147),
                ok: Color::rgb(16, 185, 129),
                warn: Color::rgb(217, 119, 6),
                danger: Color::rgb(161, 26, 41),
                shadow_rim: Color::rgba(15, 23, 42, 0.10),
            }
        }
    }
}

fn is_dark_appearance(glass: &GlassSettings, luminance: f64) -> bool {
    if glass.appearance.eq_ignore_ascii_case("dark") {
        true
    } else if glass.appearance.eq_ignore_ascii_case("light") {
        false
    } else {
        luminance < 0.52
    }
}

#[derive(Hash, PartialEq, Eq, Clone, Copy)]
struct FormatKey {
    size_tenths: u32,
    weight: i32,
    align: u8,   // 0=left, 1=center, 2=right
    valign: u8,  // 0=center, 1=top
    wrap: bool,
    ellipsis: bool,
}

thread_local! {
    static FACTORY_CACHE: std::cell::RefCell<Option<D2dFactory>> = const { std::cell::RefCell::new(None) };
    static ICON_GEOMETRIES: std::cell::RefCell<HashMap<GlassIcon, ID2D1PathGeometry>> = Default::default();
}

#[derive(Clone)]
pub struct D2dFactory {
    pub d2d: ID2D1Factory,
    pub dwrite: IDWriteFactory,
    pub round_stroke: Option<ID2D1StrokeStyle>,
    formats: std::rc::Rc<std::cell::RefCell<HashMap<FormatKey, IDWriteTextFormat>>>,
}

impl D2dFactory {
    pub fn get() -> Result<Self, String> {
        FACTORY_CACHE.with(|cell| {
            if let Some(ref f) = *cell.borrow() {
                return Ok(f.clone());
            }
            let d2d: ID2D1Factory = unsafe {
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
            }
            .map_err(|e| format!("D2D1CreateFactory 失败: {e}"))?;
            let dwrite: IDWriteFactory = unsafe {
                DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
            }
            .map_err(|e| format!("DWriteCreateFactory 失败: {e}"))?;
            let round_stroke = unsafe {
                d2d.CreateStrokeStyle(
                    &D2D1_STROKE_STYLE_PROPERTIES {
                        startCap: D2D1_CAP_STYLE_ROUND,
                        endCap: D2D1_CAP_STYLE_ROUND,
                        lineJoin: D2D1_LINE_JOIN_ROUND,
                        ..Default::default()
                    },
                    None,
                )
                .ok()
            };
            let inst = Self {
                d2d,
                dwrite,
                round_stroke,
                formats: std::rc::Rc::new(std::cell::RefCell::new(HashMap::new())),
            };
            *cell.borrow_mut() = Some(inst.clone());
            Ok(inst)
        })
    }

    pub fn text_format(
        &self,
        size: f32,
        weight: DWRITE_FONT_WEIGHT,
        align: u8,
        valign: u8,
        wrap: bool,
        ellipsis: bool,
    ) -> Result<IDWriteTextFormat, String> {
        let key = FormatKey {
            size_tenths: (size * 10.0).round() as u32,
            weight: weight.0,
            align,
            valign,
            wrap,
            ellipsis,
        };
        if let Some(fmt) = self.formats.borrow().get(&key) {
            return Ok(fmt.clone());
        }
        let family = to_wide_null("Microsoft YaHei UI");
        let locale = to_wide_null("zh-CN");
        let fmt = unsafe {
            let f = self
                .dwrite
                .CreateTextFormat(
                    PCWSTR(family.as_ptr()),
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    PCWSTR(locale.as_ptr()),
                )
                .map_err(|e| format!("CreateTextFormat 失败: {e}"))?;
            let _ = f.SetTextAlignment(match align {
                1 => DWRITE_TEXT_ALIGNMENT_CENTER,
                2 => DWRITE_TEXT_ALIGNMENT_TRAILING,
                _ => DWRITE_TEXT_ALIGNMENT_LEADING,
            });
            let _ = f.SetParagraphAlignment(if valign == 1 {
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR
            } else {
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER
            });
            let _ = f.SetWordWrapping(if wrap {
                DWRITE_WORD_WRAPPING_WRAP
            } else {
                DWRITE_WORD_WRAPPING_NO_WRAP
            });
            if ellipsis {
                if let Ok(sign) = self.dwrite.CreateEllipsisTrimmingSign(&f) {
                    let _ = f.SetTrimming(
                        &DWRITE_TRIMMING {
                            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                            delimiter: 0,
                            delimiterCount: 0,
                        },
                        Some(&sign),
                    );
                }
            }
            f
        };
        self.formats.borrow_mut().insert(key, fmt.clone());
        Ok(fmt)
    }

    pub fn make_layout(
        &self,
        text: &str,
        fmt: &IDWriteTextFormat,
        max_w: f32,
        max_h: f32,
    ) -> Option<IDWriteTextLayout> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            self.dwrite
                .CreateTextLayout(&wide, fmt, max_w.max(1.0), max_h.max(1.0))
                .ok()
        }
    }
}

/// 将 BGRA 桌面像素切片下采样至 1/2 并执行 3 遍可分离盒式模糊（O(W*H)，近似高斯）。
pub fn blur_bgra_half(bmp_bytes: &[u8], src_w: i32, src_h: i32, blur_radius: f32) -> (Vec<u8>, u32, u32) {
    if src_w <= 0 || src_h <= 0 {
        return (Vec::new(), 0, 0);
    }
    let header_off = if bmp_bytes.len() >= 54 && &bmp_bytes[0..2] == b"BM" {
        54usize
    } else {
        0usize
    };
    let sw = src_w as usize;
    let sh = src_h as usize;
    let Some(byte_len) = sw.checked_mul(sh).and_then(|count| count.checked_mul(4)) else {
        return (Vec::new(), 0, 0);
    };
    if bmp_bytes.len().saturating_sub(header_off) < byte_len {
        return (Vec::new(), 0, 0);
    }
    let src = &bmp_bytes[header_off..];
    let dw = (sw / 2).max(1);
    let dh = (sh / 2).max(1);
    let mut cur = vec![0u8; dw * dh * 4];
    let src_stride = sw * 4;
    for (y, dst) in cur.chunks_exact_mut(dw * 4).enumerate() {
        let sy0 = (y * 2).min(sh - 1);
        let sy1 = (sy0 + 1).min(sh - 1);
        let top = &src[sy0 * src_stride..(sy0 + 1) * src_stride];
        let bottom = &src[sy1 * src_stride..(sy1 + 1) * src_stride];
        if sw == 1 {
            for channel in 0..3 {
                dst[channel] = ((u16::from(top[channel]) + u16::from(bottom[channel])) / 2) as u8;
            }
            dst[3] = 255;
            continue;
        }
        for ((pixel, top), bottom) in dst.chunks_exact_mut(4).zip(top.chunks_exact(8)).zip(bottom.chunks_exact(8)) {
            for channel in 0..3 {
                let sum = u16::from(top[channel]) + u16::from(top[channel + 4])
                    + u16::from(bottom[channel]) + u16::from(bottom[channel + 4]);
                pixel[channel] = (sum >> 2) as u8;
            }
            pixel[3] = 255;
        }
    }
    let radius = ((blur_radius * 0.45).round() as usize).clamp(0, 18);
    if radius > 0 && dw > 1 && dh > 1 {
        let mut tmp = vec![0u8; dw * dh * 4];
        let win = (radius * 2 + 1) as u32;
        // 窗口最多 37 项，24 位向上取整倒数保持每个和的整数商精确。
        let reciprocal = (1u32 << 24).div_ceil(win);
        let average = |sum: u32| ((sum * reciprocal) >> 24) as u8;
        let mut sums = vec![[0u32; 3]; dw];
        let stride = dw * 4;
        let neighbors: Vec<_> = (0..dw)
            .map(|x| (x.saturating_sub(radius) * 4, (x + radius + 1).min(dw - 1) * 4))
            .collect();
        for _ in 0..3 {
            // 水平滑动窗口
            for (dst, row) in tmp.chunks_exact_mut(stride).zip(cur.chunks_exact(stride)) {
                let mut sb = row[0] as u32 * (radius as u32 + 1);
                let mut sg = row[1] as u32 * (radius as u32 + 1);
                let mut sr = row[2] as u32 * (radius as u32 + 1);
                for i in 1..=radius {
                    let sx = i.min(dw - 1) * 4;
                    sb += row[sx] as u32;
                    sg += row[sx + 1] as u32;
                    sr += row[sx + 2] as u32;
                }
                for (pixel, &(sub_x, add_x)) in dst.chunks_exact_mut(4).zip(&neighbors) {
                    pixel.copy_from_slice(&[average(sb), average(sg), average(sr), 255]);
                    let add = &row[add_x..add_x + 3];
                    let sub = &row[sub_x..sub_x + 3];
                    sb = sb + add[0] as u32 - sub[0] as u32;
                    sg = sg + add[1] as u32 - sub[1] as u32;
                    sr = sr + add[2] as u32 - sub[2] as u32;
                }
            }
            // 为每列保留滑动和，按行连续访问源和目标纹理。
            for (sum, pixel) in sums.iter_mut().zip(tmp[..stride].chunks_exact(4)) {
                *sum = std::array::from_fn(|channel| u32::from(pixel[channel]) * (radius as u32 + 1));
            }
            for offset in 1..=radius {
                let row = offset.min(dh - 1) * stride;
                for (sum, pixel) in sums.iter_mut().zip(tmp[row..row + stride].chunks_exact(4)) {
                    for channel in 0..3 {
                        sum[channel] += u32::from(pixel[channel]);
                    }
                }
            }
            for (y, dst) in cur.chunks_exact_mut(stride).enumerate() {
                let sub = y.saturating_sub(radius) * stride;
                let add = (y + radius + 1).min(dh - 1) * stride;
                for (((pixel, sum), top), bottom) in dst.chunks_exact_mut(4).zip(&mut sums)
                    .zip(tmp[sub..sub + stride].chunks_exact(4))
                    .zip(tmp[add..add + stride].chunks_exact(4))
                {
                    for channel in 0..3 {
                        pixel[channel] = average(sum[channel]);
                        sum[channel] += u32::from(bottom[channel]);
                        sum[channel] -= u32::from(top[channel]);
                    }
                    pixel[3] = 255;
                }
            }
        }
    }
    (cur, dw as u32, dh as u32)
}


#[derive(Clone, Copy)]
struct SampleAxis {
    low: usize,
    high: usize,
    weight: f32,
}

impl SampleAxis {
    #[inline]
    fn new(pos: f32, size: u32) -> Self {
        let pos = pos.clamp(0.0, (size - 1) as f32);
        let low = pos as usize;
        Self {
            low,
            high: (low + 1).min(size as usize - 1),
            weight: pos - low as f32,
        }
    }
}

struct GlassImage {
    pixels: Vec<u8>,
    width: u32,
    height: u32,
}

impl GlassImage {
    fn from_half((pixels, width, height): (Vec<u8>, u32, u32)) -> Self {
        Self { pixels, width, height }
    }

    #[inline(always)]
    fn sample(&self, x: SampleAxis, y: SampleAxis) -> [f32; 3] {
        let stride = self.width as usize * 4;
        let a = y.low * stride + x.low * 4;
        let b = y.low * stride + x.high * 4;
        let c = y.high * stride + x.low * 4;
        let d = y.high * stride + x.high * 4;
        let texel = |offset| -> &[u8; 4] { self.pixels[offset..offset + 4].try_into().unwrap() };
        let (a, b, c, d) = (texel(a), texel(b), texel(c), texel(d));
        #[cfg(target_arch = "x86_64")]
        {
            use std::arch::x86_64::*;
            // x86-64 保证 SSE2，四个字节分别展开到独立的浮点通道。
            unsafe {
                let zero = _mm_setzero_si128();
                let unpack = |pixel: &[u8; 4]| {
                    let packed = _mm_cvtsi32_si128(i32::from_le_bytes(*pixel));
                    _mm_cvtepi32_ps(_mm_unpacklo_epi16(_mm_unpacklo_epi8(packed, zero), zero))
                };
                let (a, b, c, d) = (unpack(a), unpack(b), unpack(c), unpack(d));
                let wx = _mm_set1_ps(x.weight);
                let wy = _mm_set1_ps(y.weight);
                let top = _mm_add_ps(a, _mm_mul_ps(_mm_sub_ps(b, a), wx));
                let bottom = _mm_add_ps(c, _mm_mul_ps(_mm_sub_ps(d, c), wx));
                let sampled = _mm_mul_ps(
                    _mm_add_ps(top, _mm_mul_ps(_mm_sub_ps(bottom, top), wy)),
                    _mm_set1_ps(1.0 / 255.0),
                );
                let mut bgra = [0.0; 4];
                _mm_storeu_ps(bgra.as_mut_ptr(), sampled);
                [bgra[2], bgra[1], bgra[0]]
            }
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            let channel = |idx: usize| {
                let top = mix(a[idx] as f32, b[idx] as f32, x.weight);
                let bottom = mix(c[idx] as f32, d[idx] as f32, x.weight);
                mix(top, bottom, y.weight) * (1.0 / 255.0)
            };
            [channel(2), channel(1), channel(0)]
        }
    }

    #[inline]
    fn at(&self, x: f32, y: f32, w: f32, h: f32) -> [f32; 3] {
        self.sample(
            SampleAxis::new(x * (self.width as f32 / w) - 0.5, self.width),
            SampleAxis::new(y * (self.height as f32 / h) - 0.5, self.height),
        )
    }
}

#[inline(always)]
fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline(always)]
fn saturate(rgb: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = rgb;
    let grey = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    [mix(grey, r, 1.18), mix(grey, g, 1.18), mix(grey, b, 1.18)]
}

fn dark_compression(peak: f32) -> f32 {
    if peak <= 0.213 {
        1.0
    } else {
        ((0.213 + 0.065 * (1.0 - (-(peak - 0.213) / 0.12).exp())) / peak).min(1.0)
    }
}

fn light_white_mix(low: f32) -> f32 {
    let floor_light = 0.774 + 0.071 * (low / 0.845).clamp(0.0, 1.0).powi(4);
    ((floor_light - low) / (1.0 - low).max(0.001)).clamp(0.0, 1.0)
}

#[inline(always)]
fn fract_pos(x: f32) -> f32 {
    x - (x as u32 as f32)
}

#[inline]
fn gaussian(x: f32, sigma: f32) -> f32 {
    (-0.5 * x * x / (sigma * sigma)).exp()
}

struct GlassOptics {
    blur: GlassImage,
    sharp: Option<GlassImage>,
    w: f32,
    h: f32,
    radius: f32,
    scale: f32,
    liquid: f32,
    tint_w: f32,
    refraction: f32,
    dispersion: f32,
    dark_comp_lut: [f32; 256],
    light_white_lut: [f32; 256],
}

impl GlassOptics {
    #[inline(always)]
    fn tint<const DARK: bool>(&self, lens: [f32; 3]) -> [f32; 3] {
        let tint = if DARK { [0.048, 0.071, 0.12] } else { [0.966, 0.98, 1.0] };
        let [r, g, b] = [
            mix(lens[0], tint[0], self.tint_w),
            mix(lens[1], tint[1], self.tint_w),
            mix(lens[2], tint[2], self.tint_w),
        ];
        // 饱和度和色散可能将通道推到 0..1 之外，沿用原曲线处理这些值。
        if DARK {
            let peak = r.max(g).max(b);
            let compression = if peak > 1.0 {
                dark_compression(peak)
            } else {
                self.dark_comp_lut[(peak.clamp(0.0, 1.0) * 255.0 + 0.5) as usize]
            };
            [r * compression, g * compression, b * compression]
        } else {
            let low = r.min(g).min(b);
            let white = if low < 0.0 {
                light_white_mix(low)
            } else {
                self.light_white_lut[(low.clamp(0.0, 1.0) * 255.0 + 0.5) as usize]
            };
            [mix(r, 1.0, white), mix(g, 1.0, white), mix(b, 1.0, white)]
        }
    }

    fn edge<const DARK: bool>(&self, x: f32, y: f32) -> [f32; 3] {
        let px = x - self.w * 0.5;
        let py = y - self.h * 0.5;
        let qx = px.abs() - (self.w * 0.5 - self.radius);
        let qy = py.abs() - (self.h * 0.5 - self.radius);
        let outer_x = qx.max(0.0);
        let outer_y = qy.max(0.0);
        let length = (outer_x * outer_x + outer_y * outer_y).sqrt();
        let distance = length + qx.max(qy).min(0.0) - self.radius;
        let (nx, ny) = if length > 0.0 {
            (px.signum() * outer_x / length, py.signum() * outer_y / length)
        } else if qx > qy {
            (px.signum(), 0.0)
        } else {
            (0.0, py.signum())
        };
        let depth = (-distance).max(0.0) / self.scale.max(0.5);

        let slope = 0.94 * (1.0 - depth / 26.0).max(0.0);
        let cosine = (1.0 - slope * slope).max(0.0).sqrt();
        let t = (depth / 10.0).min(1.0);
        let rim = 1.0 - t * t * (3.0 - 2.0 * t);
        let mut sample = if let Some(sharp) = &self.sharp {
            // GLSL refract(I, N, eta)，其中 I = (0, 0, -1)，I·N = -cosine。
            const ETA: f32 = 1.0 / 1.48;
            let k = 1.0 - ETA * ETA * (1.0 - cosine * cosine);
            let normal_factor = ETA * cosine - k.sqrt();
            let ray_z = -ETA + normal_factor * cosine;
            let bend = normal_factor * slope * self.refraction / (-ray_z).max(0.1);
            let at_x = x + nx * bend;
            let at_y = y + ny * bend;
            let blur_sample = self.blur.at(at_x, at_y, self.w, self.h);
            if rim > 0.0 {
                let sharp_sample = sharp.at(at_x, at_y, self.w, self.h);
                let mut lens = std::array::from_fn(|i| mix(blur_sample[i], sharp_sample[i], 0.72 * rim));
                let split = self.dispersion * rim;
                if split > 0.001 {
                    let red = sharp.at(at_x + nx * split, at_y + ny * split, self.w, self.h)[0];
                    let blue = sharp.at(at_x - nx * split, at_y - ny * split, self.w, self.h)[2];
                    lens[0] += 0.55 * (red - sharp_sample[0]);
                    lens[2] += 0.55 * (blue - sharp_sample[2]);
                }
                lens
            } else {
                blur_sample
            }
        } else {
            self.blur.at(x, y, self.w, self.h)
        };

        sample = saturate(sample);
        let base = self.tint::<DARK>(sample);
        let top = 0.5 + 0.5 * (nx * -0.48 + ny * -0.877);
        let fresnel = 0.04 + 0.96 * (1.0 - cosine).powi(5);
        let shade = 1.0 - 0.105 * gaussian(depth - 2.15, 1.15);
        let shine = gaussian(depth - 0.52, 0.5) * (0.18 + 0.43 * top)
            + (0.32 * fresnel + 0.024 * top) * gaussian(depth, 6.0) * self.liquid;
        let shine_rgb = [0.95, 0.98, 1.0];
        std::array::from_fn(|i| {
            mix(base[i], sample[i], 0.14 * rim * self.liquid) * shade + shine_rgb[i] * shine
        })
    }

    fn render<const DARK: bool>(&self, bytes: &mut [u8], width: usize) {
        let src_scale_x = self.blur.width as f32 / self.w;
        let columns: Vec<_> = (0..width)
            .map(|col| {
                let x = col as f32 + 0.5;
                (SampleAxis::new(x * src_scale_x - 0.5, self.blur.width), x * 0.06711056)
            })
            .collect();
        let height = bytes.len() / (width * 4);
        let threads = if height >= 128 {
            std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 8)
        } else {
            1
        };
        if threads == 1 {
            self.render_rows::<DARK>(bytes, &columns, 0);
            return;
        }
        let rows_per_chunk = height.div_ceil(threads);
        let columns = &columns;
        std::thread::scope(|scope| {
            let (first, remaining) = bytes.split_at_mut(rows_per_chunk * width * 4);
            for (chunk, rows) in remaining.chunks_mut(rows_per_chunk * width * 4).enumerate() {
                scope.spawn(move || self.render_rows::<DARK>(rows, columns, (chunk + 1) * rows_per_chunk));
            }
            self.render_rows::<DARK>(first, columns, 0);
        });
    }

    fn render_rows<const DARK: bool>(&self, bytes: &mut [u8], columns: &[(SampleAxis, f32)], row_offset: usize) {
        let width = columns.len();
        let bezel = 26.0 * self.scale;
        let src_scale_y = self.blur.height as f32 / self.h;
        let left = (bezel - 0.5).ceil().max(0.0) as usize;
        let right = (self.w - bezel - 0.5).ceil().max(left as f32) as usize;
        for (row, line) in bytes.chunks_exact_mut(width * 4).enumerate() {
            let y = (row_offset + row) as f32 + 0.5;
            let axis_y = SampleAxis::new(y * src_scale_y - 0.5, self.blur.height);
            let inner_row = y >= bezel && y < self.h - bezel;
            let y_noise = y * 0.00583715;
            for (col, (pixel, &(axis_x, x_noise))) in line.chunks_exact_mut(4).zip(columns).enumerate() {
                let rgb = if inner_row && col >= left && col < right {
                    self.tint::<DARK>(saturate(self.blur.sample(axis_x, axis_y)))
                } else {
                    self.edge::<DARK>(col as f32 + 0.5, y)
                };
                let noise = (fract_pos(52.982 * fract_pos(x_noise + y_noise)) - 0.5) * 0.01;
                let quantize = |channel: f32| ((channel + noise).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                pixel.copy_from_slice(&[quantize(rgb[2]), quantize(rgb[1]), quantize(rgb[0]), 255]);
            }
        }
    }
}

/// 将静态桌面快照合成为不透明、预乘 BGRA 玻璃纹理。空快照使用同色调渐变。
pub fn render_liquid_glass_bgra(
    src_bmp: &[u8], src_w: i32, src_h: i32, out_w: u32, out_h: u32,
    scale: f32, corner_radius_dip: f32, glass: &GlassSettings, luminance: f64,
) -> Vec<u8> {
    let Some(len) = (out_w as usize).checked_mul(out_h as usize).and_then(|n| n.checked_mul(4)) else {
        return Vec::new();
    };
    if len == 0 {
        return Vec::new();
    }

    let is_dark = is_dark_appearance(glass, luminance);
    let liquid = f32::from(glass.material_mode.eq_ignore_ascii_case("liquid"));
    let radius = glass.blur_radius as f32;
    let make_blur = || GlassImage::from_half(blur_bgra_half(src_bmp, src_w, src_h, radius * (1.0 + 0.32 * (1.0 - liquid))));
    let make_sharp = || GlassImage::from_half(blur_bgra_half(src_bmp, src_w, src_h, (radius * 0.28).max(1.0)));
    let pixel_count = i64::from(src_w) * i64::from(src_h);
    let header = usize::from(src_bmp.len() >= 54 && src_bmp.starts_with(b"BM")) * 54;
    let parallel_blur = liquid > 0.5 && src_w > 0 && src_h > 0 && pixel_count >= 65_536
        && pixel_count as u64 <= (src_bmp.len() - header) as u64 / 4;
    let (mut blur, sharp) = if parallel_blur {
        std::thread::scope(|scope| {
            let sharp = scope.spawn(make_sharp);
            (make_blur(), Some(sharp.join().expect("锐化模糊线程失败")))
        })
    } else {
        let blur = make_blur();
        let sharp = (liquid > 0.5 && blur.width > 0).then(make_sharp);
        (blur, sharp)
    };
    if blur.width == 0 {
        let pixels = if is_dark {
            vec![50, 34, 26, 255, 59, 41, 32, 255, 41, 28, 21, 255, 51, 34, 26, 255]
        } else {
            vec![248, 238, 228, 255, 252, 246, 238, 255, 246, 233, 222, 255, 250, 242, 232, 255]
        };
        blur = GlassImage { pixels, width: 2, height: 2 };
    }
    let scale = scale.max(0.01);
    let optics = GlassOptics {
        blur, sharp,
        w: out_w as f32,
        h: out_h as f32,
        radius: (corner_radius_dip * scale).clamp(0.0, out_w.min(out_h) as f32 * 0.5),
        scale,
        liquid,
        tint_w: (glass.tint_opacity as f32 + 0.055 * (1.0 - liquid) + 0.05 * (luminance as f32 - 0.5).abs()).clamp(0.04, 0.97),
        refraction: 48.0 * glass.refraction_strength as f32 * scale,
        dispersion: 1.6 * glass.dispersion_strength as f32 * scale,
        dark_comp_lut: std::array::from_fn(|i| dark_compression(i as f32 / 255.0)),
        light_white_lut: std::array::from_fn(|i| light_white_mix(i as f32 / 255.0)),
    };
    let mut output = vec![0; len];
    if is_dark {
        optics.render::<true>(&mut output, out_w as usize);
    } else {
        optics.render::<false>(&mut output, out_w as usize);
    }
    output
}

pub fn decode_png_to_premul_bgra(bytes: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let w = info.width;
    let h = info.height;
    if w == 0 || h == 0 || w > 1024 || h > 1024 {
        return None;
    }
    let src = &buf[..info.buffer_size()];
    let mut out = vec![0u8; (w as usize) * (h as usize) * 4];
    match info.color_type {
        png::ColorType::Rgba => {
            for (d, s) in out.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                let a = s[3] as u32;
                d[0] = ((s[2] as u32 * a + 127) / 255) as u8;
                d[1] = ((s[1] as u32 * a + 127) / 255) as u8;
                d[2] = ((s[0] as u32 * a + 127) / 255) as u8;
                d[3] = s[3];
            }
        }
        png::ColorType::Rgb => {
            for (d, s) in out.chunks_exact_mut(4).zip(src.chunks_exact(3)) {
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
                d[3] = 255;
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for (d, s) in out.chunks_exact_mut(4).zip(src.chunks_exact(2)) {
                let a = s[1] as u32;
                let v = ((s[0] as u32 * a + 127) / 255) as u8;
                d[0] = v;
                d[1] = v;
                d[2] = v;
                d[3] = s[1];
            }
        }
        png::ColorType::Grayscale => {
            for (d, &v) in out.chunks_exact_mut(4).zip(src.iter()) {
                d[0] = v;
                d[1] = v;
                d[2] = v;
                d[3] = 255;
            }
        }
        _ => return None,
    }
    Some((out, w, h))
}

type BackdropKey = (i64, u32, u32, i32, i32, bool, i32, i32, i32, i32, i32);

#[derive(Default)]
pub struct BackdropTexture {
    key: Option<BackdropKey>,
    bitmap: Option<ID2D1Bitmap>,
}

impl BackdropTexture {
    pub fn clear(&mut self) {
        self.key = None;
        self.bitmap = None;
    }

    fn update(
        &mut self, rt: &ID2D1HwndRenderTarget, out_w: u32, out_h: u32, scale: f32,
        radius: f32, glass: &GlassSettings, snapshot: Option<&Arc<BackdropSnapshot>>,
    ) -> Option<&ID2D1Bitmap> {
        let bp = |value: f64| (value * 10_000.0).round() as i32;
        let appearance = if glass.appearance.eq_ignore_ascii_case("dark") {
            1
        } else if glass.appearance.eq_ignore_ascii_case("light") {
            0
        } else {
            -1
        };
        let (seq, input, w, h, luminance) = snapshot.map_or(
            (-1, &[][..], 0, 0, 0.85),
            |s| (s.seq, s.bmp_bytes.as_slice(), s.width, s.height, s.luminance),
        );
        let key = (seq, out_w, out_h, (scale * 10.0).round() as i32,
            (radius * 10.0).round() as i32, glass.material_mode.eq_ignore_ascii_case("liquid"),
            appearance, glass.blur_radius, bp(glass.refraction_strength),
            bp(glass.dispersion_strength), bp(glass.tint_opacity));
        if self.key != Some(key) || self.bitmap.is_none() {
            let bgra = render_liquid_glass_bgra(input, w, h, out_w, out_h, scale, radius, glass, luminance);
            self.bitmap = if bgra.is_empty() { None } else { IconBitmapCache::upload(rt, &bgra, out_w, out_h) };
            self.key = Some(key);
        }
        self.bitmap.as_ref()
    }
}

pub struct IconBitmapCache {
    order: VecDeque<String>,
    map: HashMap<String, Option<ID2D1Bitmap>>,
}

impl Default for IconBitmapCache {
    fn default() -> Self {
        Self::new()
    }
}

impl IconBitmapCache {
    pub fn new() -> Self {
        Self { order: VecDeque::new(), map: HashMap::new() }
    }
    pub fn clear(&mut self) {
        self.order.clear();
        self.map.clear();
    }
    fn upload(rt: &ID2D1HwndRenderTarget, bgra: &[u8], w: u32, h: u32) -> Option<ID2D1Bitmap> {
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        unsafe {
            rt.CreateBitmap(
                D2D_SIZE_U { width: w, height: h },
                Some(bgra.as_ptr() as *const _),
                w * 4,
                &props,
            )
            .ok()
        }
    }
    fn insert(&mut self, key: String, val: Option<ID2D1Bitmap>) {
        if !self.map.contains_key(&key) {
            self.order.push_front(key.clone());
        }
        self.map.insert(key, val);
        while self.map.len() > MAX_ICON_CACHE {
            if let Some(ev) = self.order.pop_back() {
                self.map.remove(&ev);
            } else {
                break;
            }
        }
    }
    pub fn get_file(
        &mut self,
        rt: &ID2D1HwndRenderTarget,
        key: &str,
        path: &Path,
    ) -> Option<ID2D1Bitmap> {
        if let Some(v) = self.map.get(key) {
            return v.clone();
        }
        let bmp = std::fs::read(path)
            .ok()
            .and_then(|bytes| decode_png_to_premul_bgra(&bytes))
            .and_then(|(bgra, w, h)| Self::upload(rt, &bgra, w, h));
        self.insert(key.to_string(), bmp.clone());
        bmp
    }
    pub fn get_data_url(
        &mut self,
        rt: &ID2D1HwndRenderTarget,
        key: &str,
        data_url: &str,
    ) -> Option<ID2D1Bitmap> {
        if let Some(v) = self.map.get(key) {
            return v.clone();
        }
        let b64 = data_url
            .strip_prefix("data:image/png;base64,")
            .unwrap_or("");
        let bmp = if !b64.is_empty() {
            base64::engine::general_purpose::STANDARD
                .decode(b64)
                .ok()
                .and_then(|bytes| decode_png_to_premul_bgra(&bytes))
                .and_then(|(bgra, w, h)| Self::upload(rt, &bgra, w, h))
        } else {
            None
        };
        self.insert(key.to_string(), bmp.clone());
        bmp
    }
    pub fn remove_prefix(&mut self, prefix: &str) {
        self.map.retain(|k, _| !k.starts_with(prefix));
        self.order.retain(|k| !k.starts_with(prefix));
    }
}

pub struct WindowRenderer {
    pub factory: D2dFactory,
    pub rt: Option<ID2D1HwndRenderTarget>,
    pub backdrop: BackdropTexture,
    pub icons: IconBitmapCache,
    width_px: u32,
    height_px: u32,
    dpi: u32,
}

impl WindowRenderer {
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            factory: D2dFactory::get()?,
            rt: None,
            backdrop: BackdropTexture::default(),
            icons: IconBitmapCache::new(),
            width_px: 0,
            height_px: 0,
            dpi: 96,
        })
    }

    pub fn clear_device_resources(&mut self) {
        self.backdrop.clear();
        self.icons.clear();
        self.rt = None;
    }

    pub fn ensure_target(&mut self, hwnd: HWND, w_px: u32, h_px: u32, dpi: u32) -> Result<ID2D1HwndRenderTarget, String> {
        let w = w_px.max(1);
        let h = h_px.max(1);
        let d = dpi.max(96);
        if let Some(ref rt) = self.rt {
            if w != self.width_px || h != self.height_px {
                unsafe {
                    let _ = rt.Resize(&D2D_SIZE_U { width: w, height: h });
                }
                self.width_px = w;
                self.height_px = h;
            }
            if d != self.dpi {
                unsafe {
                    rt.SetDpi(d as f32, d as f32);
                }
                self.dpi = d;
            }
            return Ok(rt.clone());
        }
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: d as f32,
            dpiY: d as f32,
            ..Default::default()
        };
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd,
            pixelSize: D2D_SIZE_U { width: w, height: h },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        let rt = unsafe { self.factory.d2d.CreateHwndRenderTarget(&props, &hwnd_props) }
            .map_err(|e| format!("CreateHwndRenderTarget 失败: {e}"))?;
        unsafe {
            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            rt.SetDpi(d as f32, d as f32);
        }
        self.width_px = w;
        self.height_px = h;
        self.dpi = d;
        self.rt = Some(rt.clone());
        Ok(rt)
    }

    pub fn end_draw(&mut self, rt: &ID2D1HwndRenderTarget) {
        let hr = unsafe { rt.EndDraw(None, None) };
        if let Err(e) = hr {
            if e.code().0 == D2DERR_RECREATE_TARGET {
                self.clear_device_resources();
            }
        }
    }

    pub fn draw_glass_background(
        &mut self, rt: &ID2D1HwndRenderTarget, w_px: u32, h_px: u32, scale: f32,
        corner_radius_dip: f32, glass: &GlassSettings, snapshot: Option<&Arc<BackdropSnapshot>>,
        palette: &ThemePalette,
    ) {
        let bounds = rect_f(0.0, 0.0, w_px as f32 / scale, h_px as f32 / scale);
        unsafe { rt.Clear(Some(&palette.bg_fallback.to_d2d())); }
        if let Some(bmp) = self.backdrop.update(rt, w_px, h_px, scale, corner_radius_dip, glass, snapshot) {
            unsafe {
                rt.DrawBitmap(bmp, Some(&bounds), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
            }
        }
    }
}

pub fn make_brush(rt: &ID2D1HwndRenderTarget, c: Color) -> Option<ID2D1SolidColorBrush> {
    unsafe { rt.CreateSolidColorBrush(&c.to_d2d(), None).ok() }
}

pub fn fill_rect(rt: &ID2D1HwndRenderTarget, r: D2D_RECT_F, c: Color) {
    if let Some(b) = make_brush(rt, c) {
        unsafe {
            rt.FillRectangle(&r, &b);
        }
    }
}

pub fn fill_rounded_rect(rt: &ID2D1HwndRenderTarget, r: D2D_RECT_F, radius: f32, c: Color) {
    if let Some(b) = make_brush(rt, c) {
        let rr = D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius };
        unsafe {
            rt.FillRoundedRectangle(&rr, &b);
        }
    }
}

pub fn stroke_rounded_rect(
    rt: &ID2D1HwndRenderTarget,
    r: D2D_RECT_F,
    radius: f32,
    c: Color,
    width: f32,
) {
    if let Some(b) = make_brush(rt, c) {
        let rr = D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius };
        unsafe {
            rt.DrawRoundedRectangle(&rr, &b, width, None);
        }
    }
}

pub fn draw_glass_pill(
    rt: &ID2D1HwndRenderTarget, r: D2D_RECT_F, radius: f32, fill: Color, shine: Color, hair: Color,
) {
    fill_rounded_rect(rt, r, radius, fill);
    stroke_rounded_rect(rt, r, radius, hair, 1.0);
    let inset = radius * 0.45;
    let y = r.top + 1.0 + radius * 0.16;
    draw_line(rt, r.left + inset, y, r.right - inset, y, shine, 1.0);
}

pub fn draw_rounded_bitmap(rt: &ID2D1HwndRenderTarget, bitmap: &ID2D1Bitmap, r: D2D_RECT_F, radius: f32) {
    unsafe {
        let Ok(brush) = rt.CreateBitmapBrush(bitmap, None, None) else { return };
        let size = bitmap.GetSize();
        brush.SetTransform(&Matrix3x2 {
            M11: (r.right - r.left) / size.width,
            M22: (r.bottom - r.top) / size.height,
            M31: r.left,
            M32: r.top,
            ..Default::default()
        });
        rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }, &brush);
    }
}

pub fn draw_line(rt: &ID2D1HwndRenderTarget, x0: f32, y0: f32, x1: f32, y1: f32, c: Color, w: f32) {
    if let Some(b) = make_brush(rt, c) {
        let stroke = D2dFactory::get().ok().and_then(|f| f.round_stroke);
        unsafe {
            rt.DrawLine(
                D2D_POINT_2F { x: x0, y: y0 },
                D2D_POINT_2F { x: x1, y: y1 },
                &b,
                w,
                stroke.as_ref(),
            );
        }
    }
}

pub fn draw_circle(rt: &ID2D1HwndRenderTarget, cx: f32, cy: f32, r: f32, c: Color, fill: bool, w: f32) {
    if let Some(b) = make_brush(rt, c) {
        let el = windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE {
            point: D2D_POINT_2F { x: cx, y: cy },
            radiusX: r,
            radiusY: r,
        };
        unsafe {
            if fill {
                rt.FillEllipse(&el, &b);
            } else {
                rt.DrawEllipse(&el, &b, w, None);
            }
        }
    }
}

pub fn draw_text(
    rt: &ID2D1HwndRenderTarget,
    text: &str,
    rect: D2D_RECT_F,
    color: Color,
    size: f32,
    bold: bool,
    align: u8,
    ellipsis: bool,
) {
    let Ok(factory) = D2dFactory::get() else { return };
    let weight = if bold { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
    let Ok(fmt) = factory.text_format(size, weight, align, 0, false, ellipsis) else { return };
    let Some(brush) = make_brush(rt, color) else { return };
    let wide: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        rt.DrawText(&wide, &fmt, &rect, &brush, D2D1_DRAW_TEXT_OPTIONS_CLIP, windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL);
    }
}

pub fn draw_text_wrapped(
    rt: &ID2D1HwndRenderTarget,
    text: &str,
    rect: D2D_RECT_F,
    color: Color,
    size: f32,
    bold: bool,
    align: u8,
    valign: u8,
) {
    let Ok(factory) = D2dFactory::get() else { return };
    let weight = if bold { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
    let Ok(fmt) = factory.text_format(size, weight, align, valign, true, true) else { return };
    let Some(brush) = make_brush(rt, color) else { return };
    let wide: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        rt.DrawText(&wide, &fmt, &rect, &brush, D2D1_DRAW_TEXT_OPTIONS_CLIP, windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL);
    }
}

pub fn draw_highlighted_text(
    rt: &ID2D1HwndRenderTarget,
    text: &str,
    rect: D2D_RECT_F,
    base_color: Color,
    highlight_color: Color,
    ranges_utf16: &[[usize; 2]],
    size: f32,
    bold_base: bool,
) {
    let Ok(factory) = D2dFactory::get() else { return };
    let weight = if bold_base { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
    let Ok(fmt) = factory.text_format(size, weight, 0, 0, false, true) else { return };
    let Some(layout) = factory.make_layout(text, &fmt, rect.right - rect.left, rect.bottom - rect.top) else { return };
    let Some(base_brush) = make_brush(rt, base_color) else { return };
    let hl_brush = make_brush(rt, highlight_color);
    let hl_unk: Option<IUnknown> = hl_brush.as_ref().and_then(|b| b.cast().ok());
    let total_u16 = text.encode_utf16().count();
    unsafe {
        for &[start, len] in ranges_utf16 {
            if len == 0 || start >= total_u16 {
                continue;
            }
            let clamped_len = len.min(total_u16 - start);
            let tr = DWRITE_TEXT_RANGE {
                startPosition: start as u32,
                length: clamped_len as u32,
            };
            let _ = layout.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, tr);
            if let Some(ref u) = hl_unk {
                let _ = layout.SetDrawingEffect(u, tr);
            }
        }
        rt.DrawTextLayout(
            D2D_POINT_2F { x: rect.left, y: rect.top },
            &layout,
            &base_brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
        );
    }
}

pub fn measure_text_width(text: &str, size: f32, bold: bool) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let Ok(factory) = D2dFactory::get() else { return text.len() as f32 * size * 0.6 };
    let weight = if bold { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
    let Ok(fmt) = factory.text_format(size, weight, 0, 0, false, false) else {
        return text.len() as f32 * size * 0.6;
    };
    let Some(layout) = factory.make_layout(text, &fmt, 4096.0, 128.0) else {
        return text.len() as f32 * size * 0.6;
    };
    let mut metrics = Default::default();
    if unsafe { layout.GetMetrics(&mut metrics) }.is_ok() {
        metrics.widthIncludingTrailingWhitespace
    } else {
        text.len() as f32 * size * 0.6
    }
}

pub fn name_badge_color(name: &str) -> Color {
    let palette = [
        Color::rgb(59, 130, 246),
        Color::rgb(16, 185, 129),
        Color::rgb(245, 158, 11),
        Color::rgb(139, 92, 246),
        Color::rgb(236, 72, 153),
        Color::rgb(14, 165, 233),
        Color::rgb(99, 102, 241),
        Color::rgb(20, 184, 166),
    ];
    let h = name.bytes().fold(2166136261u32, |a, b| a.wrapping_mul(16777619) ^ b as u32);
    palette[(h as usize) % palette.len()]
}

// ===== 矢量图标 =====

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CategoryIcon {
    System,
    Tool,
    Chat,
    Code,
    Office,
    Media,
    Game,
    Star,
    Layers,
    Folder,
}

pub fn resolve_category_icon(icon_key: &str, name: &str) -> CategoryIcon {
    const GROUPS: &[(CategoryIcon, &[&str])] = &[
        (CategoryIcon::System, &["系统", "system", "monitor"]),
        (CategoryIcon::Tool, &["工具", "tool", "wrench"]),
        (CategoryIcon::Chat, &["社交", "通讯", "聊天", "chat", "social"]),
        (CategoryIcon::Code, &["开发", "编程", "code", "dev"]),
        (CategoryIcon::Office, &["办公", "文档", "office", "work"]),
        (CategoryIcon::Media, &["影音", "视频", "音乐", "media", "play"]),
        (CategoryIcon::Game, &["游戏", "game"]),
        (CategoryIcon::Star, &["收藏", "常用", "star", "favorite"]),
        (CategoryIcon::Layers, &["设计", "图形", "design"]),
    ];
    for value in [icon_key, name] {
        let value = value.to_ascii_lowercase();
        for &(kind, keywords) in GROUPS {
            if keywords.iter().any(|keyword| value.contains(keyword)) {
                return kind;
            }
        }
    }
    CategoryIcon::Folder
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
enum GlassIcon {
    Category(CategoryIcon),
    Grid,
    Gesture,
    Settings,
    Search,
    Import,
    Refresh,
    Shield,
}

#[derive(Clone, Copy)]
enum PathCommand {
    Move(f32, f32),
    Line(f32, f32),
    Quad(f32, f32, f32, f32),
    Cubic(f32, f32, f32, f32, f32, f32),
    Arc(f32, f32, bool, bool, f32, f32),
    Close,
}

fn icon_path(kind: GlassIcon) -> &'static [PathCommand] {
    use PathCommand::*;
    // web/js/icons.js 的 24×24 路径，控制点已转换为绝对坐标。
    match kind {
        GlassIcon::Category(CategoryIcon::System) => &[
            Move(5.0, 4.0),
            Line(19.0, 4.0),
            Quad(21.0, 4.0, 21.0, 6.0),
            Line(21.0, 15.0),
            Quad(21.0, 17.0, 19.0, 17.0),
            Line(5.0, 17.0),
            Quad(3.0, 17.0, 3.0, 15.0),
            Line(3.0, 6.0),
            Quad(3.0, 4.0, 5.0, 4.0),
            Close,
            Move(12.0, 17.0),
            Line(12.0, 20.0),
            Move(8.0, 20.0),
            Line(16.0, 20.0),
        ],
        GlassIcon::Category(CategoryIcon::Tool) => &[
            Move(21.0, 7.0),
            Arc(6.0, 6.0, false, true, 13.2, 14.5),
            Line(6.7, 20.7),
            Arc(2.5, 2.5, false, true, 3.3, 17.2),
            Line(9.6, 10.8),
            Arc(6.0, 6.0, false, true, 17.0, 3.0),
            Line(13.0, 7.0),
            Line(17.0, 11.0),
            Close,
        ],
        GlassIcon::Category(CategoryIcon::Chat) => &[
            Move(20.0, 15.0),
            Arc(8.0, 8.0, true, false, 5.0, 14.0),
            Line(3.0, 20.0),
            Line(9.0, 18.5),
            Arc(8.0, 8.0, false, false, 20.0, 15.0),
            Close,
            Move(8.0, 11.0),
            Line(8.1, 11.0),
            Move(11.9, 11.0),
            Line(12.0, 11.0),
            Move(16.0, 11.0),
            Line(16.1, 11.0),
        ],
        GlassIcon::Category(CategoryIcon::Code) => &[
            Move(7.0, 7.0),
            Line(2.0, 12.0),
            Line(7.0, 17.0),
            Move(17.0, 7.0),
            Line(22.0, 12.0),
            Line(17.0, 17.0),
            Move(14.0, 3.0),
            Line(10.0, 21.0),
        ],
        GlassIcon::Category(CategoryIcon::Office) => &[
            Move(9.0, 7.0),
            Line(9.0, 5.0),
            Quad(9.0, 3.0, 11.0, 3.0),
            Line(13.0, 3.0),
            Quad(15.0, 3.0, 15.0, 5.0),
            Line(15.0, 7.0),
            Move(4.0, 7.0),
            Line(20.0, 7.0),
            Quad(22.0, 7.0, 22.0, 9.0),
            Line(22.0, 18.0),
            Quad(22.0, 20.0, 20.0, 20.0),
            Line(4.0, 20.0),
            Quad(2.0, 20.0, 2.0, 18.0),
            Line(2.0, 9.0),
            Quad(2.0, 7.0, 4.0, 7.0),
            Close,
            Move(2.0, 12.0),
            Quad(12.0, 15.0, 22.0, 12.0),
            Move(12.0, 13.0),
            Line(12.0, 15.0),
        ],
        GlassIcon::Category(CategoryIcon::Media) => &[
            Move(21.0, 12.0),
            Arc(9.0, 9.0, true, true, 3.0, 12.0),
            Arc(9.0, 9.0, true, true, 21.0, 12.0),
            Close,
            Move(10.0, 8.0),
            Line(16.0, 12.0),
            Line(10.0, 16.0),
            Close,
        ],
        GlassIcon::Category(CategoryIcon::Game) => &[
            Move(8.0, 6.0),
            Line(16.0, 6.0),
            Quad(20.0, 6.0, 21.0, 12.0),
            Quad(22.0, 18.0, 20.0, 19.0),
            Quad(18.0, 20.0, 15.0, 16.0),
            Line(9.0, 16.0),
            Quad(6.0, 20.0, 4.0, 19.0),
            Quad(2.0, 18.0, 3.0, 12.0),
            Quad(4.0, 6.0, 8.0, 6.0),
            Close,
            Move(6.0, 11.0),
            Line(10.0, 11.0),
            Move(8.0, 9.0),
            Line(8.0, 13.0),
            Move(15.0, 11.0),
            Line(15.1, 11.0),
            Move(17.6, 13.0),
            Line(17.7, 13.0),
        ],
        GlassIcon::Category(CategoryIcon::Star) => &[
            Move(12.0, 2.0),
            Line(15.0, 8.0),
            Line(22.0, 9.0),
            Line(17.0, 14.0),
            Line(18.2, 21.0),
            Line(12.0, 17.7),
            Line(5.8, 21.0),
            Line(7.0, 14.0),
            Line(2.0, 9.0),
            Line(9.0, 8.0),
            Close,
        ],
        GlassIcon::Category(CategoryIcon::Layers) => &[
            Move(2.0, 7.0),
            Line(12.0, 2.0),
            Line(22.0, 7.0),
            Line(12.0, 12.0),
            Close,
            Move(2.0, 12.0),
            Line(12.0, 17.0),
            Line(22.0, 12.0),
            Move(2.0, 17.0),
            Line(12.0, 22.0),
            Line(22.0, 17.0),
        ],
        GlassIcon::Category(CategoryIcon::Folder) => &[
            Move(3.0, 6.0),
            Quad(3.0, 4.0, 5.0, 4.0),
            Line(10.0, 4.0),
            Line(12.0, 7.0),
            Line(19.0, 7.0),
            Quad(21.0, 7.0, 21.0, 9.0),
            Line(21.0, 18.0),
            Quad(21.0, 20.0, 19.0, 20.0),
            Line(5.0, 20.0),
            Quad(3.0, 20.0, 3.0, 18.0),
            Close,
        ],
        GlassIcon::Grid => &[
            Move(4.0, 3.0),
            Line(9.0, 3.0),
            Quad(10.0, 3.0, 10.0, 4.0),
            Line(10.0, 9.0),
            Quad(10.0, 10.0, 9.0, 10.0),
            Line(4.0, 10.0),
            Quad(3.0, 10.0, 3.0, 9.0),
            Line(3.0, 4.0),
            Quad(3.0, 3.0, 4.0, 3.0),
            Close,
            Move(15.0, 3.0),
            Line(20.0, 3.0),
            Quad(21.0, 3.0, 21.0, 4.0),
            Line(21.0, 9.0),
            Quad(21.0, 10.0, 20.0, 10.0),
            Line(15.0, 10.0),
            Quad(14.0, 10.0, 14.0, 9.0),
            Line(14.0, 4.0),
            Quad(14.0, 3.0, 15.0, 3.0),
            Close,
            Move(4.0, 14.0),
            Line(9.0, 14.0),
            Quad(10.0, 14.0, 10.0, 15.0),
            Line(10.0, 20.0),
            Quad(10.0, 21.0, 9.0, 21.0),
            Line(4.0, 21.0),
            Quad(3.0, 21.0, 3.0, 20.0),
            Line(3.0, 15.0),
            Quad(3.0, 14.0, 4.0, 14.0),
            Close,
            Move(15.0, 14.0),
            Line(20.0, 14.0),
            Quad(21.0, 14.0, 21.0, 15.0),
            Line(21.0, 20.0),
            Quad(21.0, 21.0, 20.0, 21.0),
            Line(15.0, 21.0),
            Quad(14.0, 21.0, 14.0, 20.0),
            Line(14.0, 15.0),
            Quad(14.0, 14.0, 15.0, 14.0),
            Close,
        ],
        GlassIcon::Gesture => &[
            Move(3.0, 16.0),
            Cubic(5.0, 9.0, 10.0, 1.0, 13.0, 4.0),
            Cubic(16.0, 7.0, 7.0, 19.0, 10.0, 20.0),
            Cubic(13.0, 21.0, 15.0, 10.0, 17.0, 12.0),
            Cubic(19.0, 14.0, 17.0, 18.0, 21.0, 15.0),
        ],
        GlassIcon::Settings => &[
            Move(10.0, 2.0),
            Line(14.0, 2.0),
            Line(14.7, 4.5),
            Line(16.7, 5.4),
            Line(19.1, 4.3),
            Line(21.2, 7.8),
            Line(19.3, 9.8),
            Line(19.3, 13.0),
            Line(21.3, 15.0),
            Line(19.3, 18.5),
            Line(16.7, 17.8),
            Line(14.7, 18.9),
            Line(14.0, 22.0),
            Line(10.0, 22.0),
            Line(9.1, 19.0),
            Line(7.1, 18.0),
            Line(4.7, 18.7),
            Line(2.7, 15.2),
            Line(4.5, 13.2),
            Line(4.5, 10.2),
            Line(2.7, 8.2),
            Line(5.0, 4.6),
            Line(7.2, 5.6),
            Line(9.2, 4.7),
            Close,
            Move(16.0, 12.0),
            Arc(4.0, 4.0, true, false, 8.0, 12.0),
            Arc(4.0, 4.0, true, false, 16.0, 12.0),
            Close,
        ],
        GlassIcon::Search => &[
            Move(17.0, 10.0),
            Arc(7.0, 7.0, true, true, 3.0, 10.0),
            Arc(7.0, 7.0, true, true, 17.0, 10.0),
            Close,
            Move(15.0, 15.0),
            Line(21.0, 21.0),
        ],
        GlassIcon::Import => &[
            Move(12.0, 3.0),
            Line(12.0, 15.0),
            Move(7.0, 10.0),
            Line(12.0, 15.0),
            Line(17.0, 10.0),
            Move(3.0, 15.0),
            Line(3.0, 18.0),
            Quad(3.0, 21.0, 6.0, 21.0),
            Line(18.0, 21.0),
            Quad(21.0, 21.0, 21.0, 18.0),
            Line(21.0, 15.0),
        ],
        GlassIcon::Refresh => &[
            Move(20.0, 11.0),
            Arc(8.0, 8.0, true, false, 19.0, 16.0),
            Move(20.0, 4.0),
            Line(20.0, 11.0),
            Line(13.0, 11.0),
        ],
        GlassIcon::Shield => &[
            Move(12.0, 2.0),
            Line(4.0, 5.0),
            Line(4.0, 11.0),
            Quad(4.0, 18.0, 12.0, 22.0),
            Quad(20.0, 18.0, 20.0, 11.0),
            Line(20.0, 5.0),
            Close,
            Move(12.0, 3.0),
            Line(12.0, 21.0),
            Move(4.0, 11.0),
            Line(20.0, 11.0),
        ],
    }
}

fn create_icon_geometry(factory: &ID2D1Factory, kind: GlassIcon) -> windows::core::Result<ID2D1PathGeometry> {
    let point = |x, y| D2D_POINT_2F { x, y };
    unsafe {
        let geometry = factory.CreatePathGeometry()?;
        let sink = geometry.Open()?;
        let mut open = false;
        for &command in icon_path(kind) {
            match command {
                PathCommand::Move(x, y) => {
                    if open {
                        sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    }
                    sink.BeginFigure(point(x, y), D2D1_FIGURE_BEGIN_HOLLOW);
                    open = true;
                }
                PathCommand::Line(x, y) => sink.AddLine(point(x, y)),
                PathCommand::Quad(cx, cy, x, y) => sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                    point1: point(cx, cy), point2: point(x, y),
                }),
                PathCommand::Cubic(ax, ay, bx, by, x, y) => sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                    point1: point(ax, ay), point2: point(bx, by), point3: point(x, y),
                }),
                PathCommand::Arc(rx, ry, large, clockwise, x, y) => sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: point(x, y),
                    size: D2D_SIZE_F { width: rx, height: ry },
                    rotationAngle: 0.0,
                    sweepDirection: if clockwise { D2D1_SWEEP_DIRECTION_CLOCKWISE } else { D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE },
                    arcSize: if large { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
                }),
                PathCommand::Close => {
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    open = false;
                }
            }
        }
        if open {
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
        }
        sink.Close()?;
        Ok(geometry)
    }
}

fn draw_glass_icon(rt: &ID2D1HwndRenderTarget, kind: GlassIcon, cx: f32, cy: f32, size: f32, color: Color) {
    let (Ok(factory), Some(brush)) = (D2dFactory::get(), make_brush(rt, color)) else { return };
    let Some(geometry) = ICON_GEOMETRIES.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(path) = cache.get(&kind) {
            return Some(path.clone());
        }
        let path = create_icon_geometry(&factory.d2d, kind).ok()?;
        cache.insert(kind, path.clone());
        Some(path)
    }) else { return };
    let scale = size / 24.0;
    let transform = Matrix3x2 {
        M11: scale, M22: scale, M31: cx - size * 0.5, M32: cy - size * 0.5,
        ..Default::default()
    };
    unsafe {
        let mut previous = Matrix3x2::default();
        rt.GetTransform(&mut previous);
        rt.SetTransform(&transform);
        rt.DrawGeometry(&geometry, &brush, 1.75, factory.round_stroke.as_ref());
        rt.SetTransform(&previous);
    }
}

pub fn draw_category_icon(rt: &ID2D1HwndRenderTarget, kind: CategoryIcon, cx: f32, cy: f32, size: f32, color: Color) {
    draw_glass_icon(rt, GlassIcon::Category(kind), cx, cy, size, color);
}

pub enum VecIcon {
    Search,
    Close,
    Plus,
    Gear,
    Eye,
    Folder,
    Grid,
    Shield,
    Import,
    Gesture,
    Maximize,
    Refresh,
}

pub fn draw_vec_icon(rt: &ID2D1HwndRenderTarget, kind: VecIcon, cx: f32, cy: f32, s: f32, c: Color) {
    let r = s * 0.5;
    let sw = (s * 0.10).clamp(1.2, 2.0);
    match kind {
        VecIcon::Search => draw_glass_icon(rt, GlassIcon::Search, cx, cy, s, c),
        VecIcon::Close => {
            let d = r * 0.58;
            draw_line(rt, cx - d, cy - d, cx + d, cy + d, c, sw);
            draw_line(rt, cx + d, cy - d, cx - d, cy + d, c, sw);
        }
        VecIcon::Plus => {
            let d = r * 0.62;
            draw_line(rt, cx - d, cy, cx + d, cy, c, sw);
            draw_line(rt, cx, cy - d, cx, cy + d, c, sw);
        }
        VecIcon::Gear => draw_glass_icon(rt, GlassIcon::Settings, cx, cy, s, c),
        VecIcon::Eye => {
            let rx = r * 0.86;
            let ry = r * 0.50;
            let el = windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx, y: cy },
                radiusX: rx,
                radiusY: ry,
            };
            if let Some(b) = make_brush(rt, c) {
                unsafe {
                    rt.DrawEllipse(&el, &b, sw * 0.9, None);
                }
            }
            draw_circle(rt, cx, cy, r * 0.24, c, true, 1.0);
        }
        VecIcon::Folder => {
            let left = cx - r * 0.80;
            let top = cy - r * 0.45;
            let w = r * 1.60;
            let h = r * 1.05;
            fill_rounded_rect(rt, rect_f(left, top - r * 0.20, w * 0.44, r * 0.35), 2.0, c.with_alpha(c.a * 0.85));
            stroke_rounded_rect(rt, rect_f(left, top, w, h), 2.4, c, sw * 0.95);
        }
        VecIcon::Grid => draw_glass_icon(rt, GlassIcon::Grid, cx, cy, s, c),
        VecIcon::Shield => draw_glass_icon(rt, GlassIcon::Shield, cx, cy, s, c),
        VecIcon::Import => draw_glass_icon(rt, GlassIcon::Import, cx, cy, s, c),
        VecIcon::Gesture => draw_glass_icon(rt, GlassIcon::Gesture, cx, cy, s, c),
        VecIcon::Refresh => draw_glass_icon(rt, GlassIcon::Refresh, cx, cy, s, c),
        VecIcon::Maximize => {
            stroke_rounded_rect(rt, rect_f(cx - r * 0.55, cy - r * 0.55, r * 1.1, r * 1.1), 1.8, c, sw * 0.9);
        }
    }
}
