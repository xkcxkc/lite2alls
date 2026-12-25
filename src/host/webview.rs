use crate::native::win32::to_wide_null;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use windows::core::{GUID, HRESULT, PCWSTR};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::Com::{CoTaskMemFree, IStream};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Shell::SHCreateMemStream;

pub const S_OK: i32 = 0;
pub const E_NOINTERFACE: i32 = -2147467262;
pub const COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL: i32 = 0;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct EventRegistrationToken {
    pub value: i64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct CoreWebView2Color {
    pub a: u8,
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

// Verified exact IIDs from Microsoft.Web.WebView2.Core.dll 1.0.2903.40
const IID_IUNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_C000_000000000046);
const IID_CONTROLLER2: GUID = GUID::from_u128(0xc979903e_d4ca_4228_92eb_47ee3fa96eab);
const IID_CONTROLLER4: GUID = GUID::from_u128(0x97d418d5_a426_4e49_a151_e1a10f327d9e);
const IID_WEB_MESSAGE_ARGS2: GUID = GUID::from_u128(0x06fc7ab7_c90c_4297_9389_33ca01cf6d5e);
const IID_WEBVIEW2_FILE: GUID = GUID::from_u128(0xf2c19559_6bc1_4583_a757_90021be9afec);
const IID_ENV_COMPLETED: GUID = GUID::from_u128(0x4e8a3389_c9d8_4bd2_b6b5_124fee6cc14d);
const IID_CTRL_COMPLETED: GUID = GUID::from_u128(0x6c4819f3_c9b7_4260_8127_c9f5bde7f68c);
const IID_RES_REQUESTED: GUID = GUID::from_u128(0xab00b74c_15f1_4646_80e8_e76341d25d71);
const IID_WEB_MSG_RECEIVED: GUID = GUID::from_u128(0x57213f19_00e6_49fa_8e07_898ea01ecbd2);
const IID_NEW_WINDOW_REQ: GUID = GUID::from_u128(0xd4c185fe_c81c_4989_97af_2d3fa7ab5651);
const IID_NAV_COMPLETED: GUID = GUID::from_u128(0xd33a35bf_1c49_4f98_93ab_006e0533fe1c);

// Helper: read vtable function pointer at exact slot
#[inline]
unsafe fn vtable_fn<T: Copy>(obj: *mut c_void, slot: usize) -> T {
    let vt = *(obj as *const *const *const c_void);
    let ptr = *vt.add(slot);
    std::mem::transmute_copy(&ptr)
}

#[inline]
pub unsafe fn com_add_ref(obj: *mut c_void) {
    if !obj.is_null() {
        let f: unsafe extern "system" fn(*mut c_void) -> u32 = vtable_fn(obj, 1);
        f(obj);
    }
}

#[inline]
pub unsafe fn com_release(obj: *mut c_void) {
    if !obj.is_null() {
        let f: unsafe extern "system" fn(*mut c_void) -> u32 = vtable_fn(obj, 2);
        f(obj);
    }
}

#[inline]
pub unsafe fn com_qi(obj: *mut c_void, iid: &GUID) -> *mut c_void {
    if obj.is_null() {
        return std::ptr::null_mut();
    }
    let f: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32 =
        vtable_fn(obj, 0);
    let mut out: *mut c_void = std::ptr::null_mut();
    if f(obj, iid, &mut out) == S_OK {
        out
    } else {
        std::ptr::null_mut()
    }
}

pub unsafe fn take_pwstr(pw: *mut u16) -> String {
    if pw.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while *pw.add(len) != 0 {
        len += 1;
    }
    let s = String::from_utf16_lossy(std::slice::from_raw_parts(pw, len));
    CoTaskMemFree(Some(pw as *const c_void));
    s
}

pub fn make_mem_stream(bytes: &[u8]) -> Option<IStream> {
    unsafe {
        if bytes.is_empty() {
            SHCreateMemStream(Some(&[]))
        } else {
            SHCreateMemStream(Some(bytes))
        }
    }
}

// ===== Raw COM callback wrapper (exact IUnknown + Invoke[3]) =====
#[repr(C)]
struct CallbackVtbl {
    qi: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    invoke: unsafe extern "system" fn(*mut c_void, isize, *mut c_void) -> i32,
}

#[repr(C)]
struct CallbackBox {
    vtbl: *const CallbackVtbl,
    refs: AtomicU32,
    iid: GUID,
    handler: Box<dyn Fn(isize, *mut c_void) -> i32>,
}

unsafe extern "system" fn cb_qi(this: *mut c_void, riid: *const GUID, ppv: *mut *mut c_void) -> i32 {
    if ppv.is_null() {
        return -2147467261; // E_POINTER
    }
    let b = &*(this as *const CallbackBox);
    if !riid.is_null() && (*riid == IID_IUNKNOWN || *riid == b.iid) {
        *ppv = this;
        cb_add_ref(this);
        S_OK
    } else {
        *ppv = std::ptr::null_mut();
        E_NOINTERFACE
    }
}

unsafe extern "system" fn cb_add_ref(this: *mut c_void) -> u32 {
    let b = &*(this as *const CallbackBox);
    b.refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn cb_release(this: *mut c_void) -> u32 {
    let b = &*(this as *const CallbackBox);
    let prev = b.refs.fetch_sub(1, Ordering::AcqRel);
    if prev == 1 {
        let _ = Box::from_raw(this as *mut CallbackBox);
    }
    prev - 1
}

unsafe extern "system" fn cb_invoke(this: *mut c_void, a: isize, b_ptr: *mut c_void) -> i32 {
    let b = &*(this as *const CallbackBox);
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (b.handler)(a, b_ptr)));
    res.unwrap_or(-2147467259)
}

static CALLBACK_VTBL: CallbackVtbl = CallbackVtbl {
    qi: cb_qi,
    add_ref: cb_add_ref,
    release: cb_release,
    invoke: cb_invoke,
};

fn make_callback<F>(iid: GUID, f: F) -> *mut c_void
where
    F: Fn(isize, *mut c_void) -> i32 + 'static,
{
    Box::into_raw(Box::new(CallbackBox {
        vtbl: &CALLBACK_VTBL,
        refs: AtomicU32::new(1),
        iid,
        handler: Box::new(f),
    })) as *mut c_void
}

// ===== WebView2Loader.dll dynamic loader =====
type CreateEnvFn = unsafe extern "system" fn(
    browser_executable_folder: *const u16,
    user_data_folder: *const u16,
    environment_options: *mut c_void,
    handler: *mut c_void,
) -> i32;

fn locate_loader_dll() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("WebView2Loader.dll"));
            if let Some(p1) = dir.parent() {
                candidates.push(p1.join("WebView2Loader.dll"));
                candidates.push(p1.join("assets").join("WebView2Loader.dll"));
                if let Some(p2) = p1.parent() {
                    candidates.push(p2.join("WebView2Loader.dll"));
                    candidates.push(p2.join("assets").join("WebView2Loader.dll"));
                }
            }
        }
    }
    candidates.push(PathBuf::from(r"F:\杂\Lite2allsRust\assets\WebView2Loader.dll"));
    candidates.into_iter().find(|p| p.is_file())
}

static LOADER_FN: OnceLock<Result<usize, String>> = OnceLock::new();

pub fn resolve_create_env_fn() -> Result<CreateEnvFn, String> {
    let addr = LOADER_FN.get_or_init(|| {
        let dll_path = locate_loader_dll()
            .ok_or_else(|| "找不到 WebView2Loader.dll".to_string())?;
        let w_dll = to_wide_null(&dll_path.to_string_lossy());
        unsafe {
            let hmod = LoadLibraryW(PCWSTR(w_dll.as_ptr()))
                .map_err(|e| format!("加载 WebView2Loader.dll 失败: {e}"))?;
            let proc = GetProcAddress(hmod, windows::core::s!("CreateCoreWebView2EnvironmentWithOptions"))
                .ok_or_else(|| "缺少导出函数 CreateCoreWebView2EnvironmentWithOptions".to_string())?;
            Ok(proc as usize)
        }
    });
    match addr {
        Ok(ptr) => Ok(unsafe { std::mem::transmute::<usize, CreateEnvFn>(*ptr) }),
        Err(e) => Err(e.clone()),
    }
}

pub fn check_webview2_runtime() -> Option<String> {
    let loader = locate_loader_dll()?;
    let _ = Path::new(&loader);
    // Quick registry check for Edge WebView2 Runtime version
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
        KEY_READ, REG_SZ, REG_VALUE_TYPE,
    };
    let keys = [
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"),
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"),
        (HKEY_CURRENT_USER, r"Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"),
    ];
    for (root, sub) in keys {
        let w_sub = to_wide_null(sub);
        let w_val = to_wide_null("pv");
        unsafe {
            let mut hk = HKEY::default();
            if RegOpenKeyExW(root, PCWSTR(w_sub.as_ptr()), 0, KEY_READ, &mut hk).is_ok() {
                let mut vt = REG_VALUE_TYPE::default();
                let mut sz = 0u32;
                let ok = RegQueryValueExW(hk, PCWSTR(w_val.as_ptr()), None, Some(&mut vt), None, Some(&mut sz)).is_ok();
                let ver = if ok && vt == REG_SZ && sz > 0 {
                    let mut buf = vec![0u16; sz as usize / 2 + 1];
                    let mut bytes = sz;
                    if RegQueryValueExW(hk, PCWSTR(w_val.as_ptr()), None, Some(&mut vt), Some(buf.as_mut_ptr() as *mut u8), Some(&mut bytes)).is_ok() {
                        Some(crate::native::win32::from_wide_slice(&buf))
                    } else {
                        None
                    }
                } else {
                    None
                };
                let _ = RegCloseKey(hk);
                if ver.as_deref().is_some_and(|v| !v.is_empty() && v != "0.0.0.0") {
                    return ver;
                }
            }
        }
    }
    None
}

// ===== Shared Environment Cache =====
static SHARED_ENV: Mutex<Option<(PathBuf, usize)>> = Mutex::new(None);

pub fn get_or_create_environment<F>(user_data_dir: &Path, on_ready: F) -> Result<(), String>
where
    F: Fn(Result<*mut c_void, String>) + 'static,
{
    let _ = std::fs::create_dir_all(user_data_dir);
    if let Ok(g) = SHARED_ENV.lock() {
        if let Some((ref dir, raw)) = *g {
            if dir == user_data_dir && raw != 0 {
                let env_ptr = raw as *mut c_void;
                unsafe { com_add_ref(env_ptr); }
                on_ready(Ok(env_ptr));
                return Ok(());
            }
        }
    }

    let create_fn = resolve_create_env_fn()?;
    let w_data = to_wide_null(&user_data_dir.to_string_lossy());
    let dir_owned = user_data_dir.to_path_buf();
    let handler = make_callback(IID_ENV_COMPLETED, move |hr, env_ptr| {
        if hr as i32 == S_OK && !env_ptr.is_null() {
            unsafe { com_add_ref(env_ptr); }
            if let Ok(mut g) = SHARED_ENV.lock() {
                // Keep one ref alive in global cache
                unsafe { com_add_ref(env_ptr); }
                *g = Some((dir_owned.clone(), env_ptr as usize));
            }
            on_ready(Ok(env_ptr));
        } else {
            on_ready(Err(format!("创建 WebView2 Environment 失败 (HR=0x{:08X})", hr as u32)));
        }
        S_OK
    });
    let hr = unsafe { create_fn(std::ptr::null(), w_data.as_ptr(), std::ptr::null_mut(), handler) };
    unsafe { com_release(handler); }
    if hr != S_OK {
        return Err(format!("CreateCoreWebView2EnvironmentWithOptions 调用失败 (HR=0x{:08X})", hr as u32));
    }
    Ok(())
}

// ===== Safe Wrappers for Resource Request / WebMessage =====
pub struct ResourceRequestInfo {
    pub uri: String,
    pub method: String,
    pub range: Option<String>,
    pub context: i32,
}

pub unsafe fn read_resource_request(args: *mut c_void) -> Option<ResourceRequestInfo> {
    if args.is_null() {
        return None;
    }
    let get_req: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 = vtable_fn(args, 3);
    let get_ctx: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32 = vtable_fn(args, 7);
    let mut req: *mut c_void = std::ptr::null_mut();
    if get_req(args, &mut req) != S_OK || req.is_null() {
        return None;
    }
    let mut ctx = 0i32;
    let _ = get_ctx(args, &mut ctx);

    let get_uri: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> i32 = vtable_fn(req, 3);
    let get_method: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> i32 = vtable_fn(req, 5);
    let get_headers: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 = vtable_fn(req, 9);

    let mut uri_p: *mut u16 = std::ptr::null_mut();
    let mut method_p: *mut u16 = std::ptr::null_mut();
    let _ = get_uri(req, &mut uri_p);
    let _ = get_method(req, &mut method_p);
    let uri = take_pwstr(uri_p);
    let method = take_pwstr(method_p);

    let mut range = None;
    let mut hdrs: *mut c_void = std::ptr::null_mut();
    if get_headers(req, &mut hdrs) == S_OK && !hdrs.is_null() {
        let w_range = to_wide_null("Range");
        let contains: unsafe extern "system" fn(*mut c_void, *const u16, *mut i32) -> i32 = vtable_fn(hdrs, 5);
        let mut has = 0i32;
        if contains(hdrs, w_range.as_ptr(), &mut has) == S_OK && has != 0 {
            let get_hdr: unsafe extern "system" fn(*mut c_void, *const u16, *mut *mut u16) -> i32 = vtable_fn(hdrs, 3);
            let mut val_p: *mut u16 = std::ptr::null_mut();
            if get_hdr(hdrs, w_range.as_ptr(), &mut val_p) == S_OK {
                let v = take_pwstr(val_p);
                if !v.is_empty() {
                    range = Some(v);
                }
            }
        }
        com_release(hdrs);
    }
    com_release(req);
    Some(ResourceRequestInfo { uri, method, range, context: ctx })
}

pub unsafe fn set_resource_response(
    env: *mut c_void,
    args: *mut c_void,
    status: i32,
    reason: &str,
    headers: &str,
    body: &[u8],
) -> bool {
    if env.is_null() || args.is_null() {
        return false;
    }
    let Some(stream) = make_mem_stream(body) else {
        return false;
    };
    let w_reason = to_wide_null(reason);
    let w_headers = to_wide_null(headers);
    let create_resp: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        i32,
        *const u16,
        *const u16,
        *mut *mut c_void,
    ) -> i32 = vtable_fn(env, 4);
    let mut resp: *mut c_void = std::ptr::null_mut();
    let stream_raw = windows::core::Interface::as_raw(&stream);
    let hr = create_resp(env, stream_raw, status, w_reason.as_ptr(), w_headers.as_ptr(), &mut resp);
    if hr == S_OK && !resp.is_null() {
        let put_resp: unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32 = vtable_fn(args, 5);
        let ok = put_resp(args, resp) == S_OK;
        com_release(resp);
        return ok;
    }
    false
}

pub struct WebMessageInfo {
    pub source: String,
    pub json: String,
    pub file_paths: Vec<String>,
}

pub unsafe fn read_web_message(args: *mut c_void) -> Option<WebMessageInfo> {
    if args.is_null() {
        return None;
    }
    let get_src: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> i32 = vtable_fn(args, 3);
    let get_json: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> i32 = vtable_fn(args, 4);
    let mut src_p: *mut u16 = std::ptr::null_mut();
    let mut json_p: *mut u16 = std::ptr::null_mut();
    let _ = get_src(args, &mut src_p);
    let _ = get_json(args, &mut json_p);
    let source = take_pwstr(src_p);
    let json = take_pwstr(json_p);

    let mut file_paths = Vec::new();
    let args2 = com_qi(args, &IID_WEB_MESSAGE_ARGS2);
    if !args2.is_null() {
        let get_objs: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 = vtable_fn(args2, 6);
        let mut coll: *mut c_void = std::ptr::null_mut();
        if get_objs(args2, &mut coll) == S_OK && !coll.is_null() {
            let get_count: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32 = vtable_fn(coll, 3);
            let get_item: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32 = vtable_fn(coll, 4);
            let mut count = 0u32;
            if get_count(coll, &mut count) == S_OK {
                for i in 0..count.min(256) {
                    let mut obj: *mut c_void = std::ptr::null_mut();
                    if get_item(coll, i, &mut obj) == S_OK && !obj.is_null() {
                        let f_obj = com_qi(obj, &IID_WEBVIEW2_FILE);
                        if !f_obj.is_null() {
                            let get_path: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> i32 = vtable_fn(f_obj, 3);
                            let mut pp: *mut u16 = std::ptr::null_mut();
                            if get_path(f_obj, &mut pp) == S_OK {
                                let p = take_pwstr(pp);
                                if !p.is_empty() {
                                    file_paths.push(p);
                                }
                            }
                            com_release(f_obj);
                        }
                        com_release(obj);
                    }
                }
            }
            com_release(coll);
        }
        com_release(args2);
    }

    Some(WebMessageInfo {
        source,
        json,
        file_paths,
    })
}

// ===== WebViewHost =====
pub struct WebViewHost {
    env: *mut c_void,
    controller: *mut c_void,
    webview: *mut c_void,
}

impl WebViewHost {
    pub fn create<R, M, N>(
        parent: HWND,
        user_data_dir: &Path,
        initial_url: &str,
        transparent: bool,
        on_resource: R,
        on_message: M,
        on_nav_done: N,
        on_created: impl Fn(Result<Self, String>) + 'static,
    ) -> Result<(), String>
    where
        R: Fn(*mut c_void, *mut c_void) + 'static,
        M: Fn(WebMessageInfo) + 'static,
        N: Fn(bool) + 'static,
    {
        let url_owned = initial_url.to_string();
        let on_res = std::rc::Rc::new(on_resource);
        let on_msg = std::rc::Rc::new(on_message);
        let on_nav = std::rc::Rc::new(on_nav_done);
        let on_done = std::rc::Rc::new(on_created);
        get_or_create_environment(user_data_dir, move |env_res| {
            let env = match env_res {
                Ok(e) => e,
                Err(err) => {
                    on_done(Err(err));
                    return;
                }
            };
            let on_res = on_res.clone();
            let on_msg = on_msg.clone();
            let on_nav = on_nav.clone();
            let on_done = on_done.clone();
            let url_c = url_owned.clone();

            let ctrl_handler = make_callback(IID_CTRL_COMPLETED, move |hr, ctrl| {
                if hr as i32 != S_OK || ctrl.is_null() {
                    unsafe { com_release(env); }
                    on_done(Err(format!("创建 WebView2 Controller 失败 (HR=0x{:08X})", hr as u32)));
                    return S_OK;
                }
                unsafe {
                    com_add_ref(ctrl);
                    // Configure transparent background (Controller2)
                    if transparent {
                        let c2 = com_qi(ctrl, &IID_CONTROLLER2);
                        if !c2.is_null() {
                            let put_bg: unsafe extern "system" fn(*mut c_void, CoreWebView2Color) -> i32 = vtable_fn(c2, 27);
                            let _ = put_bg(c2, CoreWebView2Color { a: 0, r: 0, g: 0, b: 0 });
                            com_release(c2);
                        }
                    }
                    // Allow external drop (Controller4)
                    let c4 = com_qi(ctrl, &IID_CONTROLLER4);
                    if !c4.is_null() {
                        let put_drop: unsafe extern "system" fn(*mut c_void, i32) -> i32 = vtable_fn(c4, 37);
                        let _ = put_drop(c4, 1);
                        com_release(c4);
                    }

                    // Get CoreWebView2 (slot 25)
                    let get_wv: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 = vtable_fn(ctrl, 25);
                    let mut wv: *mut c_void = std::ptr::null_mut();
                    if get_wv(ctrl, &mut wv) != S_OK || wv.is_null() {
                        com_release(ctrl);
                        com_release(env);
                        on_done(Err("获取 CoreWebView2 接口失败".into()));
                        return S_OK;
                    }

                    // Harden settings
                    let get_settings: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 = vtable_fn(wv, 3);
                    let mut settings: *mut c_void = std::ptr::null_mut();
                    if get_settings(wv, &mut settings) == S_OK && !settings.is_null() {
                        let put_status: unsafe extern "system" fn(*mut c_void, i32) -> i32 = vtable_fn(settings, 10);
                        let put_ctx: unsafe extern "system" fn(*mut c_void, i32) -> i32 = vtable_fn(settings, 14);
                        let put_host_obj: unsafe extern "system" fn(*mut c_void, i32) -> i32 = vtable_fn(settings, 16);
                        let put_zoom: unsafe extern "system" fn(*mut c_void, i32) -> i32 = vtable_fn(settings, 18);
                        let _ = put_status(settings, 0);
                        let _ = put_ctx(settings, 0);
                        let _ = put_host_obj(settings, 0);
                        let _ = put_zoom(settings, 0);
                        com_release(settings);
                    }

                    // AddWebResourceRequestedFilter (slot 57)
                    let w_filter = to_wide_null("https://lite2alls.local/*");
                    let add_filter: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32 = vtable_fn(wv, 57);
                    let _ = add_filter(wv, w_filter.as_ptr(), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL);

                    // add_WebResourceRequested (slot 55)
                    let on_res_c = on_res.clone();
                    let env_for_res = env;
                    let res_cb = make_callback(IID_RES_REQUESTED, move |_sender, args| {
                        on_res_c(env_for_res, args);
                        S_OK
                    });
                    let mut tok = EventRegistrationToken::default();
                    let add_res: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut EventRegistrationToken) -> i32 = vtable_fn(wv, 55);
                    let _ = add_res(wv, res_cb, &mut tok);
                    com_release(res_cb);

                    // add_WebMessageReceived (slot 34)
                    let on_msg_c = on_msg.clone();
                    let msg_cb = make_callback(IID_WEB_MSG_RECEIVED, move |_sender, args| {
                        if let Some(info) = read_web_message(args) {
                            on_msg_c(info);
                        }
                        S_OK
                    });
                    let add_msg: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut EventRegistrationToken) -> i32 = vtable_fn(wv, 34);
                    let _ = add_msg(wv, msg_cb, &mut tok);
                    com_release(msg_cb);

                    // Block popup windows via add_NewWindowRequested (slot 44)
                    let nw_cb = make_callback(IID_NEW_WINDOW_REQ, move |_sender, args| {
                        if !args.is_null() {
                            // ICoreWebView2NewWindowRequestedEventArgs::put_Handled is slot 7
                            let put_handled: unsafe extern "system" fn(*mut c_void, i32) -> i32 = vtable_fn(args, 7);
                            let _ = put_handled(args, 1);
                        }
                        S_OK
                    });
                    let add_nw: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut EventRegistrationToken) -> i32 = vtable_fn(wv, 44);
                    let _ = add_nw(wv, nw_cb, &mut tok);
                    com_release(nw_cb);

                    // add_NavigationCompleted (slot 15)
                    let on_nav_c = on_nav.clone();
                    let nav_cb = make_callback(IID_NAV_COMPLETED, move |_sender, _args| {
                        on_nav_c(true);
                        S_OK
                    });
                    let add_nav: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut EventRegistrationToken) -> i32 = vtable_fn(wv, 15);
                    let _ = add_nav(wv, nav_cb, &mut tok);
                    com_release(nav_cb);

                    // Size to parent client rect
                    let mut rc = RECT::default();
                    let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(parent, &mut rc);
                    let host = WebViewHost {
                        env,
                        controller: ctrl,
                        webview: wv,
                    };
                    host.set_bounds(rc);
                    host.set_visible(true);
                    host.navigate(&url_c);
                    on_done(Ok(host));
                }
                S_OK
            });

            let create_ctrl: unsafe extern "system" fn(*mut c_void, HWND, *mut c_void) -> i32 =
                unsafe { vtable_fn(env, 3) };
            let hr = unsafe { create_ctrl(env, parent, ctrl_handler) };
            unsafe { com_release(ctrl_handler); }
            if hr != S_OK {
                unsafe { com_release(env); }
            }
        })
    }

    pub fn navigate(&self, url: &str) {
        let w = to_wide_null(url);
        unsafe {
            let nav: unsafe extern "system" fn(*mut c_void, *const u16) -> i32 = vtable_fn(self.webview, 5);
            let _ = nav(self.webview, w.as_ptr());
        }
    }

    pub fn post_json(&self, json: &str) {
        let w = to_wide_null(json);
        unsafe {
            let post: unsafe extern "system" fn(*mut c_void, *const u16) -> i32 = vtable_fn(self.webview, 32);
            let _ = post(self.webview, w.as_ptr());
        }
    }

    pub fn set_bounds(&self, rect: RECT) {
        unsafe {
            let put: unsafe extern "system" fn(*mut c_void, RECT) -> i32 = vtable_fn(self.controller, 6);
            let _ = put(self.controller, rect);
        }
    }

    pub fn set_visible(&self, visible: bool) {
        unsafe {
            let put: unsafe extern "system" fn(*mut c_void, i32) -> i32 = vtable_fn(self.controller, 4);
            let _ = put(self.controller, if visible { 1 } else { 0 });
        }
    }

    pub fn notify_parent_position_changed(&self) {
        unsafe {
            let f: unsafe extern "system" fn(*mut c_void) -> i32 = vtable_fn(self.controller, 23);
            let _ = f(self.controller);
        }
    }

    pub fn move_focus(&self) {
        unsafe {
            let f: unsafe extern "system" fn(*mut c_void, i32) -> i32 = vtable_fn(self.controller, 12);
            let _ = f(self.controller, 0); // COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC
        }
    }

    pub fn close(&mut self) {
        unsafe {
            if !self.controller.is_null() {
                let close_fn: unsafe extern "system" fn(*mut c_void) -> i32 = vtable_fn(self.controller, 24);
                let _ = close_fn(self.controller);
                com_release(self.webview);
                com_release(self.controller);
                com_release(self.env);
                self.webview = std::ptr::null_mut();
                self.controller = std::ptr::null_mut();
                self.env = std::ptr::null_mut();
            }
        }
    }
}

impl Drop for WebViewHost {
    fn drop(&mut self) {
        self.close();
    }
}

#[allow(dead_code)]
fn _unused_hr(_h: HRESULT) {}
