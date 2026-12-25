use crate::core::models::AppEntry;
use crate::native::icons::expand_env_vars;
use crate::native::win32::{allow_set_foreground, to_wide_null};
use std::fs::File;
use std::io::Read;
use std::mem::size_of;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{GetLastError, HWND};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const SHELL_LINK_CLSID: [u8; 16] = [
    0x01, 0x14, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
];
const SLDF_RUNAS_USER: u32 = 0x0000_2000;
const ERROR_ELEVATION_REQUIRED: i32 = 740;
const ERROR_CANCELLED: u32 = 1223;
const DETACHED_PROCESS: u32 = 0x0000_0008;

#[derive(Debug, Clone)]
pub struct LaunchResult {
    pub ok: bool,
    pub error_message: Option<String>,
}

impl LaunchResult {
    pub fn success() -> Self {
        Self {
            ok: true,
            error_message: None,
        }
    }
    pub fn err(msg: impl Into<String>) -> Self {
        Self {
            ok: false,
            error_message: Some(msg.into()),
        }
    }
}

#[derive(Debug, Clone)]
struct LaunchSpec {
    file: String,
    arguments: Option<String>,
    working_directory: Option<String>,
    use_link: bool,
    force_elevate: bool,
    can_direct_exe: bool,
}

pub fn has_lnk_run_as_user(lnk_path: &str) -> bool {
    if lnk_path.trim().is_empty() || !Path::new(lnk_path).is_file() {
        return false;
    }
    let Ok(mut f) = File::open(lnk_path) else {
        return false;
    };
    let mut header = [0u8; 24];
    if f.read_exact(&mut header).is_err() {
        return false;
    }
    let header_size = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    if header_size != 0x4C {
        return false;
    }
    if header[4..20] != SHELL_LINK_CLSID {
        return false;
    }
    let flags = u32::from_le_bytes([header[20], header[21], header[22], header[23]]);
    (flags & SLDF_RUNAS_USER) != 0
}

fn local_path(path: &str) -> Option<String> {
    let trimmed = path.trim().trim_matches('"');
    if trimmed.is_empty() {
        None
    } else {
        Some(expand_env_vars(trimmed))
    }
}

fn is_web_url(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    (lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("ms-settings:")
        || lower.starts_with("shell:"))
        && raw.contains(':')
}

fn resolve(entry: &AppEntry) -> Result<LaunchSpec, String> {
    let link = local_path(&entry.lnk_path);
    let has_valid_link = link.as_deref().is_some_and(|l| {
        Path::new(l).is_file()
            && Path::new(l)
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
    });

    let raw_target = entry.target_path.trim().trim_matches('"');
    let web = is_web_url(raw_target);
    let local_target = if web {
        Some(raw_target.to_string())
    } else {
        local_path(raw_target)
    };

    let target_is_normal_exe = !web
        && local_target.as_deref().is_some_and(|t| {
            Path::new(t).is_file()
                && Path::new(t)
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
                && !t.to_ascii_lowercase().contains(r"\windows\installer\")
        });

    let link_run_as = has_valid_link && link.as_deref().is_some_and(has_lnk_run_as_user);
    let use_link = has_valid_link && (!target_is_normal_exe || link_run_as || entry.run_as_admin);
    let file = if use_link {
        link.clone().unwrap_or_default()
    } else if web {
        raw_target.to_string()
    } else {
        local_target.clone().unwrap_or_default()
    };

    if file.trim().is_empty() {
        return Err("找不到可启动的目标，请检查路径。".into());
    }
    if !web && Path::new(&file).is_absolute() && !Path::new(&file).exists() {
        return Err(format!("找不到目标文件或文件夹：{file}"));
    }

    let mut folder = local_path(&entry.working_directory).filter(|d| Path::new(d).is_dir());
    if !web && !use_link && folder.is_none() && Path::new(&file).is_absolute() {
        folder = Path::new(&file)
            .parent()
            .filter(|p| p.is_dir())
            .map(|p| p.to_string_lossy().to_string());
    }

    let args = if use_link || entry.arguments.trim().is_empty() {
        None
    } else {
        Some(entry.arguments.clone())
    };

    Ok(LaunchSpec {
        file,
        arguments: args,
        working_directory: folder,
        use_link,
        force_elevate: entry.run_as_admin || link_run_as,
        can_direct_exe: !use_link && !web && !entry.run_as_admin && target_is_normal_exe,
    })
}

fn try_launch_direct(spec: &LaunchSpec) -> (Option<LaunchResult>, bool, bool) {
    let mut cmd = Command::new(&spec.file);
    if let Some(args) = &spec.arguments {
        cmd.raw_arg(args);
    }
    if let Some(dir) = &spec.working_directory {
        cmd.current_dir(dir);
    }
    cmd.creation_flags(DETACHED_PROCESS);
    match cmd.spawn() {
        Ok(_child) => (Some(LaunchResult::success()), false, false),
        Err(e) => {
            let code = e.raw_os_error().unwrap_or(0);
            if code == ERROR_ELEVATION_REQUIRED {
                return (None, true, true);
            }
            if matches!(code, 1920 | 193 | 5) {
                return (None, true, false);
            }
            (
                Some(LaunchResult::err(format!("{e} (错误码 {code})"))),
                false,
                false,
            )
        }
    }
}

fn execute_shell(spec: &LaunchSpec, owner: HWND, elevate: bool) -> LaunchResult {
    allow_set_foreground();
    let w_verb = elevate.then(|| to_wide_null("runas"));
    let w_file = to_wide_null(&spec.file);
    let w_params = spec
        .arguments
        .as_deref()
        .filter(|_| !spec.use_link)
        .map(to_wide_null);
    let w_dir = spec.working_directory.as_deref().map(to_wide_null);

    let mut req = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        hwnd: owner,
        lpVerb: w_verb
            .as_ref()
            .map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr())),
        lpFile: PCWSTR(w_file.as_ptr()),
        lpParameters: w_params
            .as_ref()
            .map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr())),
        lpDirectory: w_dir
            .as_ref()
            .map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };

    unsafe {
        if ShellExecuteExW(&mut req).is_err() {
            let err = GetLastError().0;
            if err == ERROR_CANCELLED {
                return LaunchResult::err(
                    "已取消启动（权限确认被取消，或被系统安全/杀软策略拦截，错误码 1223）。",
                );
            }
            return LaunchResult::err(format!("Windows 无法启动该目标 (错误码 {err})"));
        }
    }
    LaunchResult::success()
}

pub fn launch(entry: &AppEntry) -> LaunchResult {
    let spec = match resolve(entry) {
        Ok(s) => s,
        Err(e) => return LaunchResult::err(e),
    };
    let mut elevate = spec.force_elevate;
    if spec.can_direct_exe {
        let (res, _needs_shell, needs_elev) = try_launch_direct(&spec);
        if let Some(r) = res {
            return r;
        }
        if needs_elev {
            elevate = true;
        }
    }
    execute_shell(&spec, HWND::default(), elevate)
}

pub fn launch_async<F>(entry: AppEntry, owner_raw: isize, on_done: F)
where
    F: FnOnce(LaunchResult) + Send + 'static,
{
    let spec = match resolve(&entry) {
        Ok(s) => s,
        Err(e) => {
            on_done(LaunchResult::err(e));
            return;
        }
    };
    let mut elevate = spec.force_elevate;
    if spec.can_direct_exe {
        let (res, _needs_shell, needs_elev) = try_launch_direct(&spec);
        if let Some(r) = res {
            on_done(r);
            return;
        }
        if needs_elev {
            elevate = true;
        }
    }
    let _ = std::thread::Builder::new()
        .name("Lite2alls.Launch".into())
        .spawn(move || {
            let owner = HWND(owner_raw as *mut std::ffi::c_void);
            on_done(execute_shell(&spec, owner, elevate));
        });
}
