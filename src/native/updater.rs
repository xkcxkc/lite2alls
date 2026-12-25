use crate::core::paths::AppPaths;
use crate::core::update_logic::UpdateLogic;
use crate::core::version::AppVersion;
use crate::native::win32::to_wide_null;
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use std::ffi::c_void;
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use windows::core::PCWSTR;
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
    WINHTTP_FLAG_SECURE, WINHTTP_OPTION_REDIRECT_POLICY,
    WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS, WINHTTP_OPTION_SECURE_PROTOCOLS,
    WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

const WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2: u32 = 0x0000_0800;
const MARKER_FILE_NAME: &str = "just-updated.txt";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct UpdateStatusDto {
    pub current_version: String,
    pub phase: String,
    pub latest_version: String,
    pub release_name: String,
    pub release_notes: String,
    pub release_url: String,
    pub published_at: String,
    pub asset_name: String,
    pub asset_size: u64,
    pub expected_sha256: String,
    pub progress: i32,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub message: String,
    pub writable_install_dir: bool,
    pub install_dir: String,
    pub last_checked_utc: String,
}

impl Default for UpdateStatusDto {
    fn default() -> Self {
        let install_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_string_lossy().to_string()))
            .unwrap_or_default();
        let writable = !install_dir.is_empty() && UpdateLogic::can_write_install_dir(&install_dir);
        Self {
            current_version: AppVersion::CURRENT.to_string(),
            phase: "idle".into(),
            latest_version: String::new(),
            release_name: String::new(),
            release_notes: String::new(),
            release_url: AppVersion::RELEASES_PAGE_URL.to_string(),
            published_at: String::new(),
            asset_name: String::new(),
            asset_size: 0,
            expected_sha256: String::new(),
            progress: 0,
            downloaded_bytes: 0,
            total_bytes: 0,
            message: String::new(),
            writable_install_dir: writable,
            install_dir,
            last_checked_utc: String::new(),
        }
    }
}

struct ParsedUrl {
    host: String,
    port: u16,
    path: String,
    https: bool,
}

fn parse_url(url: &str) -> Result<ParsedUrl, String> {
    let trimmed = url.trim();
    let (https, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (false, r)
    } else {
        return Err("仅支持 HTTP/HTTPS 地址".into());
    };
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let (host, port) = if let Some((h, p_s)) = authority.rsplit_once(':') {
        let p = p_s.parse::<u16>().map_err(|_| "无效端口号".to_string())?;
        (h.to_string(), p)
    } else {
        (authority.to_string(), if https { 443 } else { 80 })
    };
    if host.is_empty() {
        return Err("URL 缺少主机名".into());
    }
    Ok(ParsedUrl {
        host,
        port,
        path: path.to_string(),
        https,
    })
}

fn http_get_to<F>(url: &str, timeout_ms: i32, mut on_chunk: F) -> Result<(u32, u64), String>
where
    F: FnMut(&[u8], u64, u64) -> Result<(), String>,
{
    let parsed = parse_url(url)?;
    let w_ua = to_wide_null(&format!("Lite2allsRust-Updater/{}", AppVersion::CURRENT));
    let w_host = to_wide_null(&parsed.host);
    let w_path = to_wide_null(&parsed.path);
    let w_verb = to_wide_null("GET");
    let w_headers = to_wide_null("Accept: application/vnd.github+json\r\n");

    unsafe {
        let session = WinHttpOpen(
            PCWSTR(w_ua.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            return Err("WinHttpOpen 失败".into());
        }
        let tls = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2;
        let _ = WinHttpSetOption(
            Some(session),
            WINHTTP_OPTION_SECURE_PROTOCOLS,
            Some(std::slice::from_raw_parts(&tls as *const u32 as *const u8, 4)),
        );
        let redir = WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS;
        let _ = WinHttpSetOption(
            Some(session),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(std::slice::from_raw_parts(&redir as *const u32 as *const u8, 4)),
        );
        let _ = WinHttpSetTimeouts(session, timeout_ms, timeout_ms, timeout_ms, timeout_ms);

        let conn = WinHttpConnect(session, PCWSTR(w_host.as_ptr()), parsed.port, 0);
        if conn.is_null() {
            let _ = WinHttpCloseHandle(session);
            return Err("WinHttpConnect 失败".into());
        }
        let flags = if parsed.https { WINHTTP_FLAG_SECURE } else { Default::default() };
        let req = WinHttpOpenRequest(
            conn,
            PCWSTR(w_verb.as_ptr()),
            PCWSTR(w_path.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        );
        if req.is_null() {
            let _ = WinHttpCloseHandle(conn);
            let _ = WinHttpCloseHandle(session);
            return Err("WinHttpOpenRequest 失败".into());
        }

        let res = (|| -> Result<(u32, u64), String> {
            let hdr_slice = &w_headers[..w_headers.len() - 1];
            WinHttpSendRequest(req, Some(hdr_slice), None, 0, 0, 0)
                .map_err(|e| format!("发送请求失败: {e}"))?;
            WinHttpReceiveResponse(req, std::ptr::null_mut())
                .map_err(|e| format!("接收响应失败: {e}"))?;

            let mut status = 0u32;
            let mut status_len = 4u32;
            let _ = WinHttpQueryHeaders(
                req,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut status as *mut u32 as *mut c_void),
                &mut status_len,
                std::ptr::null_mut(),
            );
            let mut content_len = 0u32;
            let mut cl_len = 4u32;
            let _ = WinHttpQueryHeaders(
                req,
                WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut content_len as *mut u32 as *mut c_void),
                &mut cl_len,
                std::ptr::null_mut(),
            );
            let total = content_len as u64;
            if status != 200 {
                return Err(format!("HTTP 状态码 {status}"));
            }

            let mut downloaded = 0u64;
            let mut buf = vec![0u8; 32768];
            loop {
                let mut avail = 0u32;
                if WinHttpQueryDataAvailable(req, &mut avail).is_err() || avail == 0 {
                    break;
                }
                let want = (avail as usize).min(buf.len());
                let mut read = 0u32;
                WinHttpReadData(req, buf.as_mut_ptr() as *mut c_void, want as u32, &mut read)
                    .map_err(|e| format!("读取响应数据失败: {e}"))?;
                if read == 0 {
                    break;
                }
                downloaded += read as u64;
                on_chunk(&buf[..read as usize], downloaded, total)?;
            }
            Ok((status, downloaded))
        })();

        let _ = WinHttpCloseHandle(req);
        let _ = WinHttpCloseHandle(conn);
        let _ = WinHttpCloseHandle(session);
        res
    }
}

pub struct ReleaseUpdater {
    status: Arc<Mutex<UpdateStatusDto>>,
    download_url: Arc<Mutex<String>>,
    paths: AppPaths,
}

impl ReleaseUpdater {
    pub fn new(paths: AppPaths, last_checked_utc: &str) -> Self {
        let mut dto = UpdateStatusDto::default();
        dto.last_checked_utc = last_checked_utc.to_string();
        Self {
            status: Arc::new(Mutex::new(dto)),
            download_url: Arc::new(Mutex::new(String::new())),
            paths,
        }
    }

    pub fn get_status(&self) -> UpdateStatusDto {
        self.status.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn consume_just_updated_marker(&self) -> Option<String> {
        let marker = self.paths.updates_dir.join(MARKER_FILE_NAME);
        if marker.is_file() {
            let ver = fs::read_to_string(&marker).ok().map(|s| s.trim().trim_start_matches('\u{feff}').to_string());
            let _ = fs::remove_file(&marker);
            self.cleanup_stale_files();
            return ver.filter(|v| !v.is_empty());
        }
        self.cleanup_stale_files();
        None
    }

    pub fn should_auto_check(last_checked_utc: &str) -> bool {
        if last_checked_utc.trim().is_empty() {
            return true;
        }
        match DateTime::parse_from_rfc3339(last_checked_utc) {
            Ok(dt) => (Utc::now() - dt.with_timezone(&Utc)).num_hours() >= 24,
            Err(_) => true,
        }
    }

    fn cleanup_stale_files(&self) {
        let Ok(entries) = fs::read_dir(&self.paths.updates_dir) else {
            return;
        };
        let cutoff = std::time::SystemTime::now()
            .checked_sub(std::time::Duration::from_secs(12 * 3600));
        for entry in entries.flatten() {
            let p = entry.path();
            let old = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .zip(cutoff)
                .is_some_and(|(m, c)| m < c);
            if old {
                if p.is_dir() {
                    let _ = fs::remove_dir_all(&p);
                } else {
                    let _ = fs::remove_file(&p);
                }
            }
        }
    }

    pub fn check_for_update<F>(&self, mirror_prefix: &str, on_update: F) -> UpdateStatusDto
    where
        F: Fn(UpdateStatusDto),
    {
        {
            let mut st = self.status.lock().unwrap();
            if matches!(st.phase.as_str(), "checking" | "downloading" | "verifying" | "applying") {
                return st.clone();
            }
            st.phase = "checking".into();
            st.progress = 0;
            st.downloaded_bytes = 0;
            st.total_bytes = 0;
            st.message = "正在检查更新…".into();
            st.writable_install_dir = UpdateLogic::can_write_install_dir(&st.install_dir);
            on_update(st.clone());
        }

        let api_url = AppVersion::LATEST_RELEASE_API_URL;
        let fetch_json = |url: &str| -> Result<String, String> {
            let mut bytes = Vec::new();
            http_get_to(url, 15_000, |chunk, downloaded, _| {
                if downloaded > 4 * 1024 * 1024 {
                    return Err("Release 元数据过大".into());
                }
                bytes.extend_from_slice(chunk);
                Ok(())
            })?;
            String::from_utf8(bytes).map_err(|e| e.to_string())
        };

        let raw = fetch_json(api_url).or_else(|e| {
            let m = mirror_prefix.trim();
            if !m.is_empty() {
                if let Ok(mirrored) = UpdateLogic::build_request_url(api_url, m) {
                    return fetch_json(&mirrored);
                }
            }
            Err(e)
        });

        let mut st = self.status.lock().unwrap();
        match raw {
            Ok(body_str) => match serde_json::from_str::<Value>(&body_str) {
                Ok(root) => {
                    let tag = root.get("tag_name").and_then(Value::as_str).unwrap_or("").to_string();
                    let name = root.get("name").and_then(Value::as_str).unwrap_or(&tag).to_string();
                    let notes = root.get("body").and_then(Value::as_str).unwrap_or("").to_string();
                    let html_url = root.get("html_url").and_then(Value::as_str).unwrap_or(AppVersion::RELEASES_PAGE_URL).to_string();
                    let pub_at = root.get("published_at").and_then(Value::as_str).unwrap_or("").to_string();
                    let sha = UpdateLogic::extract_sha256(&notes).unwrap_or_default();

                    let mut asset_name = String::new();
                    let mut asset_url = String::new();
                    let mut asset_size = 0u64;
                    if let Some(assets) = root.get("assets").and_then(Value::as_array) {
                        for a in assets {
                            let n = a.get("name").and_then(Value::as_str).unwrap_or("");
                            let u = a.get("browser_download_url").and_then(Value::as_str).unwrap_or("");
                            if n.to_ascii_lowercase().contains("rust") && n.to_ascii_lowercase().ends_with("-win-x64.zip") && !u.is_empty() {
                                asset_name = n.to_string();
                                asset_url = u.to_string();
                                asset_size = a.get("size").and_then(Value::as_u64).unwrap_or(0);
                                break;
                            }
                        }
                    }

                    st.last_checked_utc = Utc::now().to_rfc3339();
                    st.release_name = name;
                    st.release_notes = notes;
                    st.release_url = if UpdateLogic::is_allowed_official_host(&html_url) {
                        html_url
                    } else {
                        AppVersion::RELEASES_PAGE_URL.to_string()
                    };
                    st.published_at = pub_at;
                    st.latest_version = tag.clone();
                    st.expected_sha256 = sha;

                    if UpdateLogic::is_newer(&tag, AppVersion::CURRENT) && !asset_url.is_empty() {
                        st.phase = "available".into();
                        st.asset_name = asset_name;
                        st.asset_size = asset_size;
                        st.message = format!("发现新版本 {tag}");
                        *self.download_url.lock().unwrap() = asset_url;
                    } else {
                        st.phase = "up_to_date".into();
                        st.message = "当前已是最新版本".into();
                    }
                }
                Err(e) => {
                    st.phase = "error".into();
                    st.message = format!("解析更新信息失败: {e}");
                }
            },
            Err(e) => {
                st.phase = "error".into();
                st.message = format!("检查更新失败: {e}");
            }
        }
        let snap = st.clone();
        drop(st);
        on_update(snap.clone());
        snap
    }

    pub fn apply_update<F>(&self, mirror_prefix: &str, on_update: F) -> Result<(), String>
    where
        F: Fn(UpdateStatusDto),
    {
        let dl_url = self.download_url.lock().unwrap().clone();
        let (expected_sha, install_dir, asset_name) = {
            let mut st = self.status.lock().unwrap();
            if dl_url.is_empty() {
                return Err("没有可下载的更新包".into());
            }
            st.phase = "downloading".into();
            st.progress = 0;
            st.message = "正在下载更新包…".into();
            on_update(st.clone());
            (st.expected_sha256.clone(), st.install_dir.clone(), st.asset_name.clone())
        };

        fs::create_dir_all(&self.paths.updates_dir).map_err(|e| e.to_string())?;
        let part_path = self.paths.updates_dir.join(format!("{asset_name}.part"));
        let zip_path = self.paths.updates_dir.join(&asset_name);
        let target_url = if !mirror_prefix.trim().is_empty() {
            UpdateLogic::build_request_url(&dl_url, mirror_prefix).unwrap_or(dl_url)
        } else {
            dl_url
        };

        let mut file = File::create(&part_path).map_err(|e| e.to_string())?;
        let dl_res = http_get_to(&target_url, 30_000, |chunk, downloaded, total| {
            file.write_all(chunk).map_err(|e| e.to_string())?;
            let pct = if total > 0 {
                ((downloaded * 100) / total).min(100) as i32
            } else {
                0
            };
            let mut st = self.status.lock().unwrap();
            st.downloaded_bytes = downloaded;
            st.total_bytes = total;
            st.progress = pct;
            on_update(st.clone());
            Ok(())
        });
        drop(file);
        if let Err(e) = dl_res {
            let _ = fs::remove_file(&part_path);
            let mut st = self.status.lock().unwrap();
            st.phase = "error".into();
            st.message = format!("下载失败: {e}");
            on_update(st.clone());
            return Err(e);
        }
        let _ = fs::rename(&part_path, &zip_path);

        {
            let mut st = self.status.lock().unwrap();
            st.phase = "verifying".into();
            st.message = "正在校验并解压更新包…".into();
            on_update(st.clone());
        }

        if !expected_sha.is_empty() {
            let actual = UpdateLogic::compute_file_sha256(&zip_path).map_err(|e| e.to_string())?;
            if !actual.eq_ignore_ascii_case(&expected_sha) {
                let _ = fs::remove_file(&zip_path);
                let mut st = self.status.lock().unwrap();
                st.phase = "error".into();
                st.message = "SHA-256 校验失败，已中止更新".into();
                on_update(st.clone());
                return Err("SHA-256 mismatch".into());
            }
        }

        let extract_dir = self.paths.updates_dir.join("staging");
        if extract_dir.exists() {
            let _ = fs::remove_dir_all(&extract_dir);
        }
        let source_root = UpdateLogic::safe_extract_zip(&zip_path, &extract_dir)
            .map_err(|e| e.to_string())?;
        UpdateLogic::validate_staged_payload(&source_root).map_err(|e| e.to_string())?;

        let script = UpdateLogic::build_apply_script(
            std::process::id(),
            &install_dir,
            &source_root.to_string_lossy(),
            &extract_dir.to_string_lossy(),
            &zip_path.to_string_lossy(),
            &self.paths.logs_dir.join("lite2alls.log").to_string_lossy(),
            &self.paths.updates_dir.join(MARKER_FILE_NAME).to_string_lossy(),
            &self.get_status().latest_version,
        );
        let ps1 = self.paths.updates_dir.join("apply-update.ps1");
        fs::write(&ps1, script.as_bytes()).map_err(|e| e.to_string())?;

        {
            let mut st = self.status.lock().unwrap();
            st.phase = "applying".into();
            st.message = "正在重启并应用更新…".into();
            on_update(st.clone());
        }

        Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-WindowStyle",
                "Hidden",
                "-File",
                &ps1.to_string_lossy(),
            ])
            .spawn()
            .map_err(|e| format!("启动更新脚本失败: {e}"))?;
        let _ = Path::new(&install_dir);
        Ok(())
    }
}
