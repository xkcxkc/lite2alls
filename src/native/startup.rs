use crate::core::paths::AppPaths;
use crate::native::icons::read_shortcut;
use crate::native::win32::{from_wide_slice, to_wide_null};
use chrono::Local;
use serde::Serialize;
use std::path::{Path, PathBuf};
use windows::core::PCWSTR;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegEnumValueW, RegOpenKeyExW,
    RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ,
    KEY_SET_VALUE, REG_BINARY, REG_OPTION_NON_VOLATILE, REG_SZ, REG_VALUE_TYPE,
};

const CURRENT_VERSION: &str = r"Software\Microsoft\Windows\CurrentVersion\";
const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APPROVAL_PREFIX: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\";
const VALUE_NAME: &str = "Lite2alls";
const MOUSE_LINK: &str = "MouseInc.exe.lnk";

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct StartupStatus {
    pub registered: bool,
    pub disabled_by_windows: bool,
    pub enabled: bool,
    pub right_ink: bool,
    pub mouse_inc: bool,
    pub geek_desk: bool,
    pub right_desk: bool,
    pub right_peek: bool,
    pub error_message: Option<String>,
}

fn startup_command() -> String {
    let exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    format!("\"{exe}\" --background")
}

fn reg_read_string(root: HKEY, subkey: &str, name: &str) -> Option<String> {
    let w_sub = to_wide_null(subkey);
    let w_name = to_wide_null(name);
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(root, PCWSTR(w_sub.as_ptr()), 0, KEY_READ, &mut hkey).is_err() {
            return None;
        }
        let mut val_type = REG_VALUE_TYPE::default();
        let mut size = 0u32;
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR(w_name.as_ptr()),
            None,
            Some(&mut val_type),
            None,
            Some(&mut size),
        )
        .is_ok()
            && size > 0;
        let result = if ok && (val_type == REG_SZ || val_type.0 == 2 /* REG_EXPAND_SZ */) {
            let mut buf = vec![0u16; (size as usize / 2) + 1];
            let mut bytes = size;
            if RegQueryValueExW(
                hkey,
                PCWSTR(w_name.as_ptr()),
                None,
                Some(&mut val_type),
                Some(buf.as_mut_ptr() as *mut u8),
                Some(&mut bytes),
            )
            .is_ok()
            {
                Some(from_wide_slice(&buf))
            } else {
                None
            }
        } else {
            None
        };
        let _ = RegCloseKey(hkey);
        result
    }
}

fn reg_read_binary(root: HKEY, subkey: &str, name: &str) -> Option<Vec<u8>> {
    let w_sub = to_wide_null(subkey);
    let w_name = to_wide_null(name);
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(root, PCWSTR(w_sub.as_ptr()), 0, KEY_READ, &mut hkey).is_err() {
            return None;
        }
        let mut val_type = REG_VALUE_TYPE::default();
        let mut size = 0u32;
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR(w_name.as_ptr()),
            None,
            Some(&mut val_type),
            None,
            Some(&mut size),
        )
        .is_ok()
            && size > 0;
        let result = if ok && val_type == REG_BINARY {
            let mut buf = vec![0u8; size as usize];
            let mut bytes = size;
            if RegQueryValueExW(
                hkey,
                PCWSTR(w_name.as_ptr()),
                None,
                Some(&mut val_type),
                Some(buf.as_mut_ptr()),
                Some(&mut bytes),
            )
            .is_ok()
            {
                buf.truncate(bytes as usize);
                Some(buf)
            } else {
                None
            }
        } else {
            None
        };
        let _ = RegCloseKey(hkey);
        result
    }
}

fn is_blocked(root: HKEY, group: &str, name: &str) -> bool {
    let subkey = format!("{APPROVAL_PREFIX}{group}");
    if let Some(state) = reg_read_binary(root, &subkey, name) {
        return !state.is_empty() && (state[0] == 3 || state[0] == 7);
    }
    false
}

fn has_run_item(root: HKEY, target_name: &str) -> bool {
    let w_sub = to_wide_null(RUN_SUBKEY);
    let needle = format!("\\{}.exe", target_name).to_ascii_lowercase();
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(root, PCWSTR(w_sub.as_ptr()), 0, KEY_READ, &mut hkey).is_err() {
            return false;
        }
        let mut idx = 0u32;
        let mut found = false;
        loop {
            let mut name_buf = [0u16; 512];
            let mut name_len = name_buf.len() as u32;
            let mut val_type = REG_VALUE_TYPE::default();
            let mut data_buf = vec![0u8; 4096];
            let mut data_len = data_buf.len() as u32;
            let status = RegEnumValueW(
                hkey,
                idx,
                windows::core::PWSTR(name_buf.as_mut_ptr()),
                &mut name_len,
                None,
                Some(&mut val_type.0),
                Some(data_buf.as_mut_ptr()),
                Some(&mut data_len),
            );
            if status.is_err() {
                break;
            }
            idx += 1;
            let val_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
            if val_type == REG_SZ || val_type.0 == 2 {
                let u16_slice = std::slice::from_raw_parts(
                    data_buf.as_ptr() as *const u16,
                    data_len as usize / 2,
                );
                let cmd = from_wide_slice(u16_slice);
                if cmd.trim().is_empty() {
                    continue;
                }
                let matched = val_name.eq_ignore_ascii_case(target_name)
                    || cmd.to_ascii_lowercase().contains(&needle);
                if matched && !is_blocked(root, "Run", &val_name) {
                    found = true;
                    break;
                }
            }
        }
        let _ = RegCloseKey(hkey);
        found
    }
}

fn startup_folder(shared: bool) -> Option<PathBuf> {
    if shared {
        std::env::var_os("ProgramData").map(|pd| {
            PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs\Startup")
        })
    } else {
        std::env::var_os("APPDATA").map(|ad| {
            PathBuf::from(ad).join(r"Microsoft\Windows\Start Menu\Programs\Startup")
        })
    }
}

fn active_shortcut(shared: bool, file: &str) -> bool {
    let Some(dir) = startup_folder(shared) else {
        return false;
    };
    let path = dir.join(file);
    path.is_file()
        && !is_blocked(HKEY_CURRENT_USER, "StartupFolder", file)
        && (!shared || !is_blocked(HKEY_LOCAL_MACHINE, "StartupFolder", file))
}

pub fn get_status() -> StartupStatus {
    let _ = CURRENT_VERSION;
    let cmd = startup_command();
    let disabled_by_windows = is_blocked(HKEY_CURRENT_USER, "Run", VALUE_NAME);
    let registered = reg_read_string(HKEY_CURRENT_USER, RUN_SUBKEY, VALUE_NAME)
        .map(|v| v.eq_ignore_ascii_case(&cmd))
        .unwrap_or(false);
    let right_ink = has_run_item(HKEY_CURRENT_USER, "RightInk");
    let right_desk = has_run_item(HKEY_CURRENT_USER, "RightDesk");
    let right_peek = has_run_item(HKEY_CURRENT_USER, "RightPeek");
    let mouse_inc = active_shortcut(true, MOUSE_LINK);
    let geek_desk = has_run_item(HKEY_CURRENT_USER, "GeekDesk")
        || has_run_item(HKEY_LOCAL_MACHINE, "GeekDesk")
        || active_shortcut(false, "GeekDesk.lnk")
        || active_shortcut(false, "GeekDesk.exe.lnk")
        || active_shortcut(true, "GeekDesk.lnk")
        || active_shortcut(true, "GeekDesk.exe.lnk");

    StartupStatus {
        registered,
        disabled_by_windows,
        enabled: registered && !disabled_by_windows,
        right_ink,
        mouse_inc,
        geek_desk,
        right_desk,
        right_peek,
        error_message: None,
    }
}

pub fn set_enabled(enabled: bool) -> Result<StartupStatus, String> {
    let cmd = startup_command();
    if enabled {
        if cmd.chars().count() > 260 {
            return Err("程序路径过长，请将 Lite2allsRust 移到更短的路径后重试。".into());
        }
        let w_sub = to_wide_null(RUN_SUBKEY);
        let w_name = to_wide_null(VALUE_NAME);
        let w_cmd = to_wide_null(&cmd);
        unsafe {
            let mut hkey = HKEY::default();
            let err = RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(w_sub.as_ptr()),
                0,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE | KEY_READ,
                None,
                &mut hkey,
                None,
            );
            if err.is_err() {
                return Err(format!("无法打开 Run 注册表键: {err:?}"));
            }
            let bytes = std::slice::from_raw_parts(w_cmd.as_ptr() as *const u8, w_cmd.len() * 2);
            let set_res = RegSetValueExW(hkey, PCWSTR(w_name.as_ptr()), 0, REG_SZ, Some(bytes));
            let _ = RegCloseKey(hkey);
            if set_res.is_err() {
                return Err(format!("写入启动项失败: {set_res:?}"));
            }
        }
    } else {
        let current = reg_read_string(HKEY_CURRENT_USER, RUN_SUBKEY, VALUE_NAME);
        if current.as_deref().is_some_and(|v| v.eq_ignore_ascii_case(&cmd)) {
            let w_sub = to_wide_null(RUN_SUBKEY);
            let w_name = to_wide_null(VALUE_NAME);
            unsafe {
                let mut hkey = HKEY::default();
                if RegOpenKeyExW(
                    HKEY_CURRENT_USER,
                    PCWSTR(w_sub.as_ptr()),
                    0,
                    KEY_SET_VALUE,
                    &mut hkey,
                )
                .is_ok()
                {
                    let _ = RegDeleteValueW(hkey, PCWSTR(w_name.as_ptr()));
                    let _ = RegCloseKey(hkey);
                }
            }
        }
    }

    let status = get_status();
    if status.registered != enabled {
        return Err(status
            .error_message
            .unwrap_or_else(|| "启动项未保存。".into()));
    }
    Ok(status)
}

pub fn migrate_legacy_startup(paths: &AppPaths) -> Result<Option<PathBuf>, String> {
    let status = get_status();
    if let Some(err) = status.error_message {
        return Err(err);
    }
    if !status.mouse_inc {
        return Ok(None);
    }
    if !status.enabled {
        return Err("请先启用 Lite2alls 登录启动。".into());
    }
    let path = startup_folder(true)
        .map(|d| d.join(MOUSE_LINK))
        .ok_or_else(|| "无法解析公共启动目录".to_string())?;
    let info = read_shortcut(&path)?;
    let target_name = Path::new(&info.target_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    if !target_name.eq_ignore_ascii_case("MouseInc.exe") {
        return Err("公共快捷方式的目标与 MouseInc.exe 不匹配，已保留原文件。".into());
    }
    std::fs::create_dir_all(&paths.backups_dir).map_err(|e| e.to_string())?;
    let stamp = Local::now().format("%Y%m%d-%H%M%S");
    let suffix = format!("{:08x}", std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos());
    let backup = paths.backups_dir.join(format!("MouseInc-{stamp}-{suffix}.lnk"));
    std::fs::rename(&path, &backup).map_err(|e| format!("移动旧启动项失败: {e}"))?;
    if !backup.exists() || path.exists() {
        return Err(format!("请核查公共启动目录与备份文件 {}", backup.display()));
    }
    Ok(Some(backup))
}
