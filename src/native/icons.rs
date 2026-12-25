use crate::core::icon_cache::IconCacheStore;
use crate::native::win32::{from_wide_slice, to_wide_null};
use base64::Engine as _;
use std::ffi::c_void;
use std::io::Cursor;
use std::mem::size_of;
use std::path::Path;
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, SelectObject, BITMAP,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::Storage::FileSystem::{
    GetDriveTypeW, GetFileAttributesW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_OFFLINE,
    FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN, INVALID_FILE_ATTRIBUTES,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, IShellLinkW, SHCreateItemFromParsingName, SHGetFileInfoW,
    SHGetImageList, ShellLink, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_SYSICONINDEX,
    SHIL_EXTRALARGE, SHIL_JUMBO, SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};

const DRIVE_UNKNOWN: u32 = 0;
const DRIVE_NO_ROOT_DIR: u32 = 1;
const DRIVE_REMOTE: u32 = 4;
const DRIVE_CDROM: u32 = 5;
const RECALL_FLAGS: u32 = FILE_ATTRIBUTE_OFFLINE.0
    | FILE_ATTRIBUTE_RECALL_ON_OPEN.0
    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0;

#[derive(Debug, Clone, Default)]
pub struct ShortcutInfo {
    pub target_path: String,
    pub arguments: String,
    pub working_directory: String,
    pub icon_path: String,
    pub icon_index: i32,
}

pub fn has_per_file_icon(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        ".exe" | ".lnk" | ".ico" | ".url" | ".msi" | ".scr" | ".cpl"
    )
}

pub fn is_safe_local_file_attributes(attrs: u32) -> bool {
    attrs != INVALID_FILE_ATTRIBUTES && (attrs & (FILE_ATTRIBUTE_DIRECTORY.0 | RECALL_FLAGS)) == 0
}

fn has_drive_root(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() >= 3 && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
}

pub fn is_remote_or_slow_path(path: &str) -> bool {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return true;
    }
    let effective = if trimmed.len() >= 8 && trimmed[..8].eq_ignore_ascii_case(r"\\?\unc\") {
        return true;
    } else if let Some(rest) = trimmed.strip_prefix(r"\\?\") {
        rest
    } else if trimmed.starts_with(r"\\") {
        return true;
    } else {
        trimmed
    };
    if !has_drive_root(effective) {
        return true;
    }
    let root = format!("{}\\", &effective[..2]);
    let w_root = to_wide_null(&root);
    let drive = unsafe { GetDriveTypeW(PCWSTR(w_root.as_ptr())) };
    matches!(drive, DRIVE_REMOTE | DRIVE_CDROM | DRIVE_UNKNOWN | DRIVE_NO_ROOT_DIR)
}

pub fn expand_env_vars(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '%' {
            if let Some(end_rel) = chars[i + 1..].iter().position(|&c| c == '%') {
                let end = i + 1 + end_rel;
                let var: String = chars[i + 1..end].iter().collect();
                if !var.is_empty() {
                    if let Ok(val) = std::env::var(&var) {
                        out.push_str(&val);
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn is_blocked_shortcut_ref(raw_ref: &str) -> bool {
    if raw_ref.trim().is_empty() {
        return false;
    }
    let expanded = expand_env_vars(raw_ref).trim().to_string();
    if !expanded.starts_with(r"\\") && !has_drive_root(&expanded) {
        return false;
    }
    if is_remote_or_slow_path(&expanded) {
        return true;
    }
    let w = to_wide_null(&expanded);
    let attrs = unsafe { GetFileAttributesW(PCWSTR(w.as_ptr())) };
    attrs != INVALID_FILE_ATTRIBUTES && (attrs & RECALL_FLAGS) != 0
}

pub fn is_safe_local_icon_source(path: &str) -> bool {
    if is_remote_or_slow_path(path) {
        return false;
    }
    let w = to_wide_null(path);
    let attrs = unsafe { GetFileAttributesW(PCWSTR(w.as_ptr())) };
    if !is_safe_local_file_attributes(attrs) {
        return false;
    }
    let is_lnk = Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
    if !is_lnk {
        return true;
    }
    match read_shortcut(Path::new(path)) {
        Ok(link) => {
            let r = if !link.icon_path.is_empty() {
                &link.icon_path
            } else {
                &link.target_path
            };
            !is_blocked_shortcut_ref(r)
        }
        Err(_) => false,
    }
}

pub fn read_shortcut(lnk_path: &Path) -> Result<ShortcutInfo, String> {
    let is_lnk = lnk_path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
    if !is_lnk {
        return Err("需要 .lnk 快捷方式。".into());
    }
    let full = std::fs::canonicalize(lnk_path).unwrap_or_else(|_| lnk_path.to_path_buf());
    let full_str = full
        .to_string_lossy()
        .strip_prefix(r"\\?\")
        .map(str::to_string)
        .unwrap_or_else(|| full.to_string_lossy().to_string());
    let w_path = to_wide_null(&full_str);

    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let should_uninit = init.is_ok();
        let res = (|| -> Result<ShortcutInfo, String> {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("创建 ShellLink 失败: {e}"))?;
            let persist: IPersistFile = link
                .cast()
                .map_err(|e| format!("转换 IPersistFile 失败: {e}"))?;
            persist
                .Load(PCWSTR(w_path.as_ptr()), STGM_READ)
                .map_err(|e| format!("加载快捷方式失败: {e}"))?;
            let mut buf = vec![0u16; 32768];
            let mut info = ShortcutInfo::default();

            let _ = link.GetPath(&mut buf, std::ptr::null_mut(), 0);
            info.target_path = from_wide_slice(&buf);

            buf.fill(0);
            let _ = link.GetArguments(&mut buf);
            info.arguments = from_wide_slice(&buf);

            buf.fill(0);
            let _ = link.GetWorkingDirectory(&mut buf);
            info.working_directory = from_wide_slice(&buf);

            buf.fill(0);
            let mut icon_idx = 0i32;
            let _ = link.GetIconLocation(&mut buf, &mut icon_idx);
            info.icon_path = from_wide_slice(&buf);
            info.icon_index = icon_idx;
            Ok(info)
        })();
        if should_uninit {
            CoUninitialize();
        }
        res
    }
}

fn encode_rgba_png(rgba: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    if width == 0 || height == 0 || rgba.len() != (width * height * 4) as usize {
        return None;
    }
    let mut out = Vec::new();
    {
        let mut cursor = Cursor::new(&mut out);
        let mut encoder = png::Encoder::new(&mut cursor, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(rgba).ok()?;
    }
    Some(out)
}

fn hbitmap_to_rgba(hbmp: HBITMAP, has_mask: Option<HBITMAP>) -> Option<(Vec<u8>, u32, u32)> {
    unsafe {
        let mut bm = BITMAP::default();
        if GetObjectW(hbmp, size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut c_void)) == 0 {
            return None;
        }
        let width = bm.bmWidth;
        let height = bm.bmHeight.abs();
        if width <= 0 || height <= 0 || width > 1024 || height > 1024 {
            return None;
        }
        let hdc = CreateCompatibleDC(None);
        if hdc.is_invalid() {
            return None;
        }
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bgra = vec![0u8; (width * height * 4) as usize];
        let old = SelectObject(hdc, hbmp);
        let _lines = GetDIBits(
            hdc,
            hbmp,
            0,
            height as u32,
            Some(bgra.as_mut_ptr() as *mut c_void),
            &mut bmi,
            DIB_RGB_COLORS,
        );
        SelectObject(hdc, old);

        let any_alpha = bgra.chunks_exact(4).any(|p| p[3] != 0);
        if !any_alpha {
            if let Some(mask) = has_mask {
                let mut mask_bgra = vec![0u8; (width * height * 4) as usize];
                let old_m = SelectObject(hdc, mask);
                let ml = GetDIBits(
                    hdc,
                    mask,
                    0,
                    height as u32,
                    Some(mask_bgra.as_mut_ptr() as *mut c_void),
                    &mut bmi,
                    DIB_RGB_COLORS,
                );
                SelectObject(hdc, old_m);
                if ml > 0 {
                    for (px, mk) in bgra.chunks_exact_mut(4).zip(mask_bgra.chunks_exact(4)) {
                        px[3] = if mk[0] == 0 { 255 } else { 0 };
                    }
                } else {
                    for px in bgra.chunks_exact_mut(4) {
                        px[3] = 255;
                    }
                }
            } else {
                for px in bgra.chunks_exact_mut(4) {
                    px[3] = 255;
                }
            }
        }
        let _ = DeleteDC(hdc);

        // Convert BGRA -> RGBA
        let mut rgba = Vec::with_capacity(bgra.len());
        for px in bgra.chunks_exact(4) {
            rgba.push(px[2]);
            rgba.push(px[1]);
            rgba.push(px[0]);
            rgba.push(px[3]);
        }
        Some((rgba, width as u32, height as u32))
    }
}

fn alpha_bounds_ok(rgba: &[u8], width: u32, height: u32, jumbo: bool) -> bool {
    let mut left = width;
    let mut top = height;
    let mut right: Option<u32> = None;
    let mut bottom = 0u32;
    for y in 0..height {
        for x in 0..width {
            let a = rgba[((y * width + x) * 4 + 3) as usize];
            if a < 16 {
                continue;
            }
            left = left.min(x);
            top = top.min(y);
            right = Some(right.map_or(x, |r| r.max(x)));
            bottom = bottom.max(y);
        }
    }
    let Some(r) = right else {
        return false;
    };
    if !jumbo {
        return true;
    }
    let vw = (r - left + 1) as u64;
    let vh = (bottom - top + 1) as u64;
    let total = width as u64 * height as u64;
    vw * vh >= total / 12
}

fn hicon_to_png(hicon: HICON, jumbo: bool) -> Option<Vec<u8>> {
    unsafe {
        let mut info = ICONINFO::default();
        if GetIconInfo(hicon, &mut info).is_err() {
            return None;
        }
        let res = if !info.hbmColor.is_invalid() {
            let mask = if !info.hbmMask.is_invalid() {
                Some(info.hbmMask)
            } else {
                None
            };
            hbitmap_to_rgba(info.hbmColor, mask)
        } else {
            None
        };
        if !info.hbmColor.is_invalid() {
            let _ = DeleteObject(info.hbmColor);
        }
        if !info.hbmMask.is_invalid() {
            let _ = DeleteObject(info.hbmMask);
        }
        let (rgba, w, h) = res?;
        if !alpha_bounds_ok(&rgba, w, h, jumbo) {
            return None;
        }
        encode_rgba_png(&rgba, w, h)
    }
}

fn from_image_list(index: i32, list_size: u32, jumbo: bool) -> Option<Vec<u8>> {
    unsafe {
        let list: windows::Win32::UI::Controls::IImageList = SHGetImageList(list_size as i32).ok()?;
        let hicon = list.GetIcon(index, 1 /* ILD_TRANSPARENT */).ok()?;
        if hicon.is_invalid() {
            return None;
        }
        let png = hicon_to_png(hicon, jumbo);
        let _ = DestroyIcon(hicon);
        png
    }
}

fn from_shell_item_factory(path: &str, size: i32) -> Option<Vec<u8>> {
    let w_path = to_wide_null(path);
    unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(w_path.as_ptr()), None).ok()?;
        let hbmp = factory
            .GetImage(SIZE { cx: size, cy: size }, SIIGBF_ICONONLY)
            .ok()?;
        let res = hbitmap_to_rgba(hbmp, None);
        let _ = DeleteObject(hbmp);
        let (rgba, w, h) = res?;
        if !alpha_bounds_ok(&rgba, w, h, false) {
            return None;
        }
        encode_rgba_png(&rgba, w, h)
    }
}

pub fn extract_search_icon_png(path: &str) -> Option<Vec<u8>> {
    if !is_safe_local_icon_source(path) {
        return None;
    }
    let w_path = to_wide_null(path);
    unsafe {
        let mut shfi = SHFILEINFOW::default();
        let size = size_of::<SHFILEINFOW>() as u32;
        if SHGetFileInfoW(PCWSTR(w_path.as_ptr()), Default::default(), Some(&mut shfi), size, SHGFI_SYSICONINDEX) != 0 {
            if let Some(png) = from_image_list(shfi.iIcon, SHIL_EXTRALARGE, false) {
                return Some(png);
            }
        }
        shfi = SHFILEINFOW::default();
        if SHGetFileInfoW(
            PCWSTR(w_path.as_ptr()),
            Default::default(),
            Some(&mut shfi),
            size,
            SHGFI_ICON | SHGFI_LARGEICON,
        ) != 0
            && !shfi.hIcon.is_invalid()
        {
            let png = hicon_to_png(shfi.hIcon, false);
            let _ = DestroyIcon(shfi.hIcon);
            if png.is_some() {
                return png;
            }
        }
    }
    from_shell_item_factory(path, 48)
}

pub fn extract_search_icon_data_url(path: &str) -> String {
    match extract_search_icon_png(path) {
        Some(png) => format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(&png)),
        None => String::new(),
    }
}

pub fn extract_extension_icon_data_url(ext_or_folder: &str) -> String {
    use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL};
    use windows::Win32::UI::Shell::SHGFI_USEFILEATTRIBUTES;
    let is_folder = ext_or_folder == "<folder>";
    let dummy = if is_folder {
        "folder".to_string()
    } else {
        format!("file{ext_or_folder}")
    };
    let w_dummy = to_wide_null(&dummy);
    let attrs = if is_folder { FILE_ATTRIBUTE_DIRECTORY } else { FILE_ATTRIBUTE_NORMAL };
    unsafe {
        let mut shfi = SHFILEINFOW::default();
        let size = size_of::<SHFILEINFOW>() as u32;
        if SHGetFileInfoW(
            PCWSTR(w_dummy.as_ptr()),
            attrs,
            Some(&mut shfi),
            size,
            SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES,
        ) != 0
            && !shfi.hIcon.is_invalid()
        {
            let png = hicon_to_png(shfi.hIcon, false);
            let _ = DestroyIcon(shfi.hIcon);
            if let Some(bytes) = png {
                return format!(
                    "data:image/png;base64,{}",
                    base64::engine::general_purpose::STANDARD.encode(&bytes)
                );
            }
        }
    }
    String::new()
}

pub struct ShellIconExtractor {
    cache: IconCacheStore,
}

impl ShellIconExtractor {
    pub fn new(cache: IconCacheStore) -> Self {
        Self { cache }
    }

    pub fn resolve_shortcut(&self, lnk_path: &Path) -> Result<ShortcutInfo, String> {
        read_shortcut(lnk_path)
    }

    pub fn extract_best_icon_png(&self, path: &str) -> Option<(String, Vec<u8>)> {
        if path.trim().is_empty() {
            return None;
        }
        let w_path = to_wide_null(path);
        let mut data: Option<Vec<u8>> = None;
        unsafe {
            let mut shfi = SHFILEINFOW::default();
            let size = size_of::<SHFILEINFOW>() as u32;
            if SHGetFileInfoW(
                PCWSTR(w_path.as_ptr()),
                Default::default(),
                Some(&mut shfi),
                size,
                SHGFI_SYSICONINDEX,
            ) != 0
            {
                data = from_image_list(shfi.iIcon, SHIL_JUMBO, true)
                    .or_else(|| from_image_list(shfi.iIcon, SHIL_EXTRALARGE, false));
            }
            if data.is_none() {
                shfi = SHFILEINFOW::default();
                if SHGetFileInfoW(
                    PCWSTR(w_path.as_ptr()),
                    Default::default(),
                    Some(&mut shfi),
                    size,
                    SHGFI_ICON | SHGFI_LARGEICON,
                ) != 0
                    && !shfi.hIcon.is_invalid()
                {
                    data = hicon_to_png(shfi.hIcon, false);
                    let _ = DestroyIcon(shfi.hIcon);
                }
            }
        }
        if data.is_none() && Path::new(path).exists() {
            data = from_shell_item_factory(path, 128);
        }
        let png = data?;
        let hash = self.cache.save_png(&png).ok()?;
        Some((hash, png))
    }
}
