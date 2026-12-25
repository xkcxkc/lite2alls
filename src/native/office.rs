use crate::native::win32::{from_wide_slice, to_wide_null};
use std::ffi::c_void;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use windows::core::{GUID, HRESULT, IUnknown, Interface, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, RECT};
use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
use windows::Win32::System::Com::{
    CoCreateInstance, IStream, CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER,
    STATSTG, STREAM_SEEK, STGM, STGM_READ,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CLASSES_ROOT, KEY_READ, REG_SZ,
    REG_VALUE_TYPE,
};
use windows::Win32::UI::Shell::PropertiesSystem::{
    IInitializeWithFile, IInitializeWithStream,
};
use windows::Win32::UI::Shell::{IPreviewHandler, IPreviewHandlerVisuals};

const HANDLER_KEY: &str = r"\ShellEx\{8895b1c6-b41f-4c1c-a562-0d564250836f}";
const CLSCTX_ACTIVATE_32_BIT_SERVER: u32 = 0x40000;
const MAX_MEMORY_BYTES: u64 = 128 * 1024 * 1024;

static PENDING_DELETES: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

#[derive(Debug, Clone)]
pub struct OfficeResult {
    pub ok: bool,
    pub error_code: String,
    pub error_message: String,
}

impl OfficeResult {
    pub fn success() -> Self {
        Self {
            ok: true,
            error_code: String::new(),
            error_message: String::new(),
        }
    }

    pub fn failure(hr: i32, msg: &str) -> Self {
        let code = format!("0x{:08X}", hr as u32);
        let detail = match code.as_str() {
            "0x80070520" => "当前登录会话无法启动 Office 预览处理程序，请重新登录 Windows 后重试。",
            "0x80040154" => "未注册 Office 预览处理程序，请检查 Office 安装。",
            "0x80004002" => "预览处理程序不支持此文件的初始化方式。",
            "0x80070005" => "当前用户无权读取文件或启动 Office 预览处理程序。",
            _ => msg,
        };
        Self {
            ok: false,
            error_code: code.clone(),
            error_message: format!("Office 预览失败（{code}）{detail}"),
        }
    }
}

fn parse_guid_str(s: &str) -> Option<GUID> {
    let cleaned = s.trim().trim_matches(|c| c == '{' || c == '}');
    if cleaned.len() != 36 {
        return None;
    }
    let parts: Vec<&str> = cleaned.split('-').collect();
    if parts.len() != 5 {
        return None;
    }
    let d1 = u32::from_str_radix(parts[0], 16).ok()?;
    let d2 = u16::from_str_radix(parts[1], 16).ok()?;
    let d3 = u16::from_str_radix(parts[2], 16).ok()?;
    let d4a = parts[3];
    let d4b = parts[4];
    if d4a.len() != 4 || d4b.len() != 12 {
        return None;
    }
    let mut d4 = [0u8; 8];
    d4[0] = u8::from_str_radix(&d4a[0..2], 16).ok()?;
    d4[1] = u8::from_str_radix(&d4a[2..4], 16).ok()?;
    for i in 0..6 {
        d4[2 + i] = u8::from_str_radix(&d4b[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(GUID::from_values(d1, d2, d3, d4))
}

pub fn resolve_clsid(ext: &str) -> Option<GUID> {
    if ext.trim().is_empty() {
        return None;
    }
    let mut normalized = ext.trim().to_ascii_lowercase();
    if !normalized.starts_with('.') {
        normalized.insert(0, '.');
    }
    let key_path = format!("{normalized}{HANDLER_KEY}");
    let w_key = to_wide_null(&key_path);
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CLASSES_ROOT,
            PCWSTR(w_key.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        )
        .is_ok()
        {
            let mut val_type = REG_VALUE_TYPE::default();
            let mut size = 0u32;
            let got = RegQueryValueExW(
                hkey,
                PCWSTR::null(),
                None,
                Some(&mut val_type),
                None,
                Some(&mut size),
            )
            .is_ok()
                && size > 0;
            let parsed = if got && val_type == REG_SZ {
                let mut buf = vec![0u16; (size as usize / 2) + 1];
                let mut bytes = size;
                if RegQueryValueExW(
                    hkey,
                    PCWSTR::null(),
                    None,
                    Some(&mut val_type),
                    Some(buf.as_mut_ptr() as *mut u8),
                    Some(&mut bytes),
                )
                .is_ok()
                {
                    parse_guid_str(&from_wide_slice(&buf))
                } else {
                    None
                }
            } else {
                None
            };
            let _ = RegCloseKey(hkey);
            if parsed.is_some() {
                return parsed;
            }
        }
    }

    match normalized.as_str() {
        ".xls" | ".xlsx" | ".xlsm" | ".xlsb" | ".xlt" | ".xltx" | ".xltm" => {
            parse_guid_str("00020827-0000-0000-C000-000000000046")
        }
        ".ppt" | ".pptx" | ".pptm" | ".pps" | ".ppsx" | ".ppsm" | ".pot" | ".potx" | ".potm" => {
            parse_guid_str("65235197-874B-4A07-BDC5-E65EA825B718")
        }
        ".doc" | ".docx" | ".docm" | ".dot" | ".dotx" | ".dotm" | ".rtf" => {
            parse_guid_str("84F66100-FF7C-4fb4-B0C0-02CD7FB668FE")
        }
        _ => None,
    }
}

fn activate_handler(clsid: &GUID) -> Result<IPreviewHandler, HRESULT> {
    let mut first_err = HRESULT(-2147221164i32); // REGDB_E_CLASSNOTREG 0x80040154
    for ctx in [
        windows::Win32::System::Com::CLSCTX(CLSCTX_ACTIVATE_32_BIT_SERVER | CLSCTX_LOCAL_SERVER.0),
        CLSCTX_LOCAL_SERVER,
        CLSCTX_INPROC_SERVER,
    ] {
        match unsafe { CoCreateInstance::<_, IPreviewHandler>(clsid, None, ctx) } {
            Ok(h) => return Ok(h),
            Err(e) => {
                if first_err.0 == -2147221164i32 {
                    first_err = e.code();
                }
            }
        }
    }
    Err(first_err)
}

fn load_file_to_stream(path: &Path) -> Result<IStream, (i32, String)> {
    let mut file = File::open(path).map_err(|e| (-2147024894i32, e.to_string()))?;
    let len = file.metadata().map_err(|e| (-2147467259i32, e.to_string()))?.len();
    if len > MAX_MEMORY_BYTES {
        return Err((-2147467259i32, "Office 内存预览超过 128 MiB".into()));
    }
    unsafe {
        let stream: IStream = CreateStreamOnHGlobal(windows::Win32::Foundation::HGLOBAL::default(), true)
            .map_err(|e| (e.code().0, format!("创建内存流失败: {e}")))?;
        let _ = stream.SetSize(len);
        let mut buf = vec![0u8; 81920];
        loop {
            let n = file.read(&mut buf).map_err(|e| (-2147467259i32, e.to_string()))?;
            if n == 0 {
                break;
            }
            let mut written = 0u32;
            let hr = stream.Write(buf.as_ptr() as *const c_void, n as u32, Some(&mut written));
            if hr.is_err() {
                return Err((hr.0, "写入预览流失败".into()));
            }
        }
        let mut pos = 0u64;
        let _ = stream.Seek(0, STREAM_SEEK(0), Some(&mut pos));
        Ok(stream)
    }
}

fn display_handler(handler: &IPreviewHandler, hwnd: HWND, w: i32, h: i32) -> Result<(), (i32, String)> {
    let rect = RECT {
        left: 0,
        top: 0,
        right: w.max(1),
        bottom: h.max(1),
    };
    unsafe {
        if let Ok(visuals) = handler.cast::<IPreviewHandlerVisuals>() {
            let _ = visuals.SetBackgroundColor(COLORREF(0x00FF_FFFF));
            let _ = visuals.SetTextColor(COLORREF(0x0000_0000));
        }
        handler
            .SetWindow(hwnd, &rect)
            .map_err(|e| (e.code().0, format!("SetWindow 失败: {e}")))?;
        handler
            .DoPreview()
            .map_err(|e| (e.code().0, format!("DoPreview 失败: {e}")))?;
        let _ = handler.SetRect(&rect);
    }
    Ok(())
}

pub struct OfficePreviewHost {
    handler: Option<IPreviewHandler>,
    stream: Option<IStream>,
    temp_path: Option<PathBuf>,
}

impl Default for OfficePreviewHost {
    fn default() -> Self {
        Self::new()
    }
}

impl OfficePreviewHost {
    pub fn new() -> Self {
        Self {
            handler: None,
            stream: None,
            temp_path: None,
        }
    }

    pub fn preview(&mut self, path: &Path, hwnd: HWND, width: i32, height: i32) -> OfficeResult {
        self.unload();
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| format!(".{s}"))
            .unwrap_or_default();
        let Some(clsid) = resolve_clsid(&ext) else {
            return OfficeResult::failure(-2147221164i32, "没有适用于该文件类型的预览处理程序。");
        };

        let handler = match activate_handler(&clsid) {
            Ok(h) => h,
            Err(hr) => return OfficeResult::failure(hr.0, "无法启动 Office 预览处理程序。"),
        };

        let mut stream_err: Option<(i32, String)> = None;
        if let Ok(init_stream) = handler.cast::<IInitializeWithStream>() {
            match load_file_to_stream(path) {
                Ok(stream) => {
                    let init_hr = unsafe { init_stream.Initialize(&stream, STGM_READ.0) };
                    if init_hr.is_ok() {
                        match display_handler(&handler, hwnd, width, height) {
                            Ok(()) => {
                                self.handler = Some(handler);
                                self.stream = Some(stream);
                                return OfficeResult::success();
                            }
                            Err(e) => stream_err = Some(e),
                        }
                    } else {
                        stream_err = Some((init_hr.unwrap_err().code().0, "流初始化失败".into()));
                    }
                }
                Err(e) => stream_err = Some(e),
            }
            // Release partially initialized handler before retrying with file path.
            unsafe {
                let _ = handler.Unload();
            }
            drop(init_stream);
            drop(handler);
        } else {
            drop(handler);
        }

        // Re-activate fresh instance for IInitializeWithFile
        let handler = match activate_handler(&clsid) {
            Ok(h) => h,
            Err(hr) => return OfficeResult::failure(hr.0, "无法启动 Office 预览处理程序。"),
        };
        let Ok(init_file) = handler.cast::<IInitializeWithFile>() else {
            unsafe {
                let _ = handler.Unload();
            }
            let (code, msg) = stream_err
                .unwrap_or((-2147467262i32, "处理程序不支持文件预览。".into()));
            return OfficeResult::failure(code, &msg);
        };

        let temp_dir = std::env::temp_dir().join("RightPeek-office");
        if let Err(e) = fs::create_dir_all(&temp_dir) {
            return OfficeResult::failure(-2147467259i32, &e.to_string());
        }
        let stamp = format!(
            "{}-{:x}{ext}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let temp_copy = temp_dir.join(stamp);
        if let Err(e) = fs::copy(path, &temp_copy) {
            return OfficeResult::failure(-2147467259i32, &e.to_string());
        }
        let w_temp = to_wide_null(&temp_copy.to_string_lossy());
        let init_res = unsafe { init_file.Initialize(PCWSTR(w_temp.as_ptr()), STGM_READ.0) };
        if let Err(e) = init_res {
            self.temp_path = Some(temp_copy);
            self.unload();
            return OfficeResult::failure(e.code().0, "文件初始化失败");
        }
        self.temp_path = Some(temp_copy);
        match display_handler(&handler, hwnd, width, height) {
            Ok(()) => {
                self.handler = Some(handler);
                OfficeResult::success()
            }
            Err((code, msg)) => {
                self.unload();
                OfficeResult::failure(code, &msg)
            }
        }
    }

    pub fn resize(&mut self, width: i32, height: i32) -> OfficeResult {
        if let Some(ref handler) = self.handler {
            let rect = RECT {
                left: 0,
                top: 0,
                right: width.max(1),
                bottom: height.max(1),
            };
            if let Err(e) = unsafe { handler.SetRect(&rect) } {
                self.unload();
                return OfficeResult::failure(e.code().0, "调整预览大小失败");
            }
        }
        OfficeResult::success()
    }

    pub fn unload(&mut self) {
        let prev = self.handler.take();
        let prev_stream = self.stream.take();
        let prev_temp = self.temp_path.take();
        if let Some(h) = prev {
            unsafe {
                let _ = h.Unload();
            }
        }
        drop(prev_stream);
        if let Some(p) = prev_temp {
            if let Ok(mut list) = PENDING_DELETES.lock() {
                list.push(p);
            }
            Self::cleanup();
        }
    }

    pub fn cleanup() {
        if let Ok(mut list) = PENDING_DELETES.lock() {
            list.retain(|p| fs::remove_file(p).is_err() && p.exists());
        }
    }

    #[allow(dead_code)]
    fn _unused_types(_s: STATSTG, _m: STGM, _u: IUnknown) {}
}

impl Drop for OfficePreviewHost {
    fn drop(&mut self) {
        self.unload();
    }
}
