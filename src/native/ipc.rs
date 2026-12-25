use crate::native::win32::to_wide_null;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, ERROR_ALREADY_EXISTS, ERROR_PIPE_BUSY,
    ERROR_PIPE_CONNECTED, HANDLE, HLOCAL,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY,
    TOKEN_USER,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FlushFileBuffers, ReadFile, WriteFile, FILE_FLAGS_AND_ATTRIBUTES,
    FILE_SHARE_NONE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, SetNamedPipeHandleState,
    WaitNamedPipeW, PIPE_READMODE_MESSAGE, PIPE_TYPE_MESSAGE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, GetCurrentProcessId, OpenProcessToken,
};

const GENERIC_READ: u32 = 0x80000000;
const GENERIC_WRITE: u32 = 0x40000000;

pub fn current_session_id() -> u32 {
    unsafe {
        let mut sid = 0u32;
        let _ = ProcessIdToSessionId(GetCurrentProcessId(), &mut sid);
        sid
    }
}

pub fn current_user_sid_string() -> Option<String> {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return None;
        }
        let mut needed = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
        if needed == 0 {
            let _ = CloseHandle(token);
            return None;
        }
        let mut buf = vec![0u8; needed as usize];
        let ok = GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr() as *mut c_void),
            needed,
            &mut needed,
        )
        .is_ok();
        let _ = CloseHandle(token);
        if !ok {
            return None;
        }
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut str_sid = PWSTR::null();
        if ConvertSidToStringSidW(user.User.Sid, &mut str_sid).is_err() || str_sid.is_null() {
            return None;
        }
        let mut len = 0usize;
        while *str_sid.0.add(len) != 0 {
            len += 1;
        }
        let out = String::from_utf16_lossy(std::slice::from_raw_parts(str_sid.0, len));
        let _ = LocalFree(HLOCAL(str_sid.0 as *mut c_void));
        Some(out)
    }
}

pub fn valid_args(args: &[String]) -> bool {
    if args.is_empty() {
        return false;
    }
    let cmd = args[0].as_str();
    if cmd == "--preview" {
        return args.len() == 2 && !args[1].trim().is_empty();
    }
    args.len() == 1
        && matches!(
            cmd,
            "--show"
                | "--background"
                | "--exit"
                | "--settings"
                | "--peek-settings"
                | "--toggle"
                | "--search"
                | "--search-settings"
        )
}

pub struct SingleInstanceIpc {
    mutex_handle: Option<HANDLE>,
    pipe_path: String,
    user_sid: String,
    is_primary: bool,
    stopped: Arc<AtomicBool>,
    started: AtomicBool,
    server_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

unsafe impl Send for SingleInstanceIpc {}
unsafe impl Sync for SingleInstanceIpc {}

impl SingleInstanceIpc {
    pub fn new() -> Self {
        Self::with_suffix("")
    }

    pub fn with_suffix(suffix: &str) -> Self {
        let user_sid = current_user_sid_string().unwrap_or_else(|| "UNKNOWN".to_string());
        let session_id = current_session_id();
        let mutex_name = format!(r"Local\Lite2alls.v1.{user_sid}{suffix}");
        let pipe_path = format!(r"\\.\pipe\Lite2alls.IPC.{session_id}{suffix}");

        let (mutex_handle, is_primary) = unsafe {
            let w_name = to_wide_null(&mutex_name);
            match CreateMutexW(None, false, PCWSTR(w_name.as_ptr())) {
                Ok(h) => {
                    let already = GetLastError() == ERROR_ALREADY_EXISTS;
                    if already {
                        let _ = CloseHandle(h);
                        (None, false)
                    } else {
                        (Some(h), true)
                    }
                }
                Err(_) => (None, false),
            }
        };

        Self {
            mutex_handle,
            pipe_path,
            user_sid,
            is_primary,
            stopped: Arc::new(AtomicBool::new(false)),
            started: AtomicBool::new(false),
            server_thread: Mutex::new(None),
        }
    }

    pub fn is_primary(&self) -> bool {
        self.is_primary
    }

    pub fn start<F>(&self, on_receive: F)
    where
        F: Fn(Vec<String>) + Send + Sync + 'static,
    {
        if !self.is_primary {
            return;
        }
        if self.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let stopped = self.stopped.clone();
        let pipe_path = self.pipe_path.clone();
        let user_sid = self.user_sid.clone();
        let cb = Arc::new(on_receive);

        let handle = std::thread::Builder::new()
            .name("Lite2alls.IPC".into())
            .spawn(move || Self::listen_loop(pipe_path, user_sid, stopped, cb))
            .ok();
        if let Ok(mut guard) = self.server_thread.lock() {
            *guard = handle;
        }
    }

    fn create_pipe_instance(pipe_path: &str, user_sid: &str) -> Option<HANDLE> {
        // Deny NetworkSid (NU), Allow current user SID (FA)
        let sddl = if user_sid.starts_with("S-") {
            format!("D:P(D;;FA;;;NU)(A;;FA;;;{user_sid})")
        } else {
            "D:P(D;;FA;;;NU)(A;;FA;;;OW)".to_string()
        };
        let w_sddl = to_wide_null(&sddl);
        let w_pipe = to_wide_null(pipe_path);
        unsafe {
            let mut sd = PSECURITY_DESCRIPTOR::default();
            let sd_ok = ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(w_sddl.as_ptr()),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )
            .is_ok();
            let sa = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: if sd_ok { sd.0 } else { std::ptr::null_mut() },
                bInheritHandle: false.into(),
            };
            let h = CreateNamedPipeW(
                PCWSTR(w_pipe.as_ptr()),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT,
                PIPE_UNLIMITED_INSTANCES,
                4096,
                4096,
                1500,
                if sd_ok { Some(&sa) } else { None },
            );
            if sd_ok && !sd.0.is_null() {
                let _ = LocalFree(HLOCAL(sd.0));
            }
            if h.is_invalid() {
                None
            } else {
                Some(h)
            }
        }
    }

    fn listen_loop<F>(
        pipe_path: String,
        user_sid: String,
        stopped: Arc<AtomicBool>,
        on_receive: Arc<F>,
    ) where
        F: Fn(Vec<String>) + Send + Sync + 'static,
    {
        while !stopped.load(Ordering::Acquire) {
            let Some(pipe) = Self::create_pipe_instance(&pipe_path, &user_sid) else {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            unsafe {
                // 停止请求可能早于管道创建，此时唤醒连接尚无可用实例。
                if stopped.load(Ordering::Acquire) {
                    let _ = CloseHandle(pipe);
                    break;
                }
                let connected = ConnectNamedPipe(pipe, None).is_ok()
                    || GetLastError() == ERROR_PIPE_CONNECTED;
                if connected && !stopped.load(Ordering::Acquire) {
                    let mut buf = [0u8; 4096];
                    let mut read = 0u32;
                    if ReadFile(pipe, Some(&mut buf), Some(&mut read), None).is_ok() && read > 0 {
                        if let Ok(raw) = std::str::from_utf8(&buf[..read as usize]) {
                            let args: Vec<String> = raw
                                .split('\n')
                                .map(|s| s.trim_end_matches('\r').to_string())
                                .collect();
                            if valid_args(&args) {
                                on_receive(args);
                                let ack = [1u8];
                                let mut written = 0u32;
                                let _ = WriteFile(pipe, Some(&ack), Some(&mut written), None);
                                let _ = FlushFileBuffers(pipe);
                            }
                        }
                    }
                    let _ = DisconnectNamedPipe(pipe);
                }
                let _ = CloseHandle(pipe);
            }
        }
    }

    pub fn send(&self, args: &[String]) -> bool {
        self.send_with_timeout(args, Duration::from_millis(2000))
    }

    pub fn send_with_timeout(&self, args: &[String], timeout: Duration) -> bool {
        if self.stopped.load(Ordering::Acquire) || !valid_args(args) {
            return false;
        }
        let deadline = Instant::now() + timeout;
        let w_pipe = to_wide_null(&self.pipe_path);
        let pipe = loop {
            unsafe {
                match CreateFileW(
                    PCWSTR(w_pipe.as_ptr()),
                    GENERIC_READ | GENERIC_WRITE,
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAGS_AND_ATTRIBUTES(0),
                    HANDLE::default(),
                ) {
                    Ok(h) => break h,
                    Err(_) => {
                        let err = GetLastError();
                        if Instant::now() >= deadline {
                            return false;
                        }
                        if err == ERROR_PIPE_BUSY {
                            let remain = deadline
                                .saturating_duration_since(Instant::now())
                                .as_millis()
                                .clamp(10, 500) as u32;
                            let _ = WaitNamedPipeW(PCWSTR(w_pipe.as_ptr()), remain);
                        } else {
                            std::thread::sleep(Duration::from_millis(25));
                        }
                    }
                }
            }
        };

        let result = unsafe {
            let mode = PIPE_READMODE_MESSAGE;
            let _ = SetNamedPipeHandleState(pipe, Some(&mode), None, None);
            let payload = args.join("\n");
            let bytes = payload.as_bytes();
            let mut written = 0u32;
            let write_ok = WriteFile(pipe, Some(bytes), Some(&mut written), None).is_ok()
                && written as usize == bytes.len();
            let mut ok = false;
            if write_ok {
                let mut ack = [0u8; 1];
                let mut read = 0u32;
                if ReadFile(pipe, Some(&mut ack), Some(&mut read), None).is_ok()
                    && read == 1
                    && ack[0] == 1
                {
                    ok = true;
                }
            }
            let _ = CloseHandle(pipe);
            ok
        };
        result
    }

    pub fn stop(&self) {
        if self.stopped.swap(true, Ordering::SeqCst) {
            return;
        }
        // Wake up blocking ConnectNamedPipe with a dummy client connect.
        let w_pipe = to_wide_null(&self.pipe_path);
        unsafe {
            if let Ok(h) = CreateFileW(
                PCWSTR(w_pipe.as_ptr()),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                HANDLE::default(),
            ) {
                let _ = CloseHandle(h);
            }
        }
        if let Ok(mut guard) = self.server_thread.lock() {
            if let Some(jh) = guard.take() {
                let _ = jh.join();
            }
        }
    }
}

impl Drop for SingleInstanceIpc {
    fn drop(&mut self) {
        self.stop();
        if let Some(h) = self.mutex_handle.take() {
            unsafe {
                let _ = CloseHandle(h);
            }
        }
    }
}

pub fn detect_conflicting_processes() -> Vec<String> {
    let targets = ["RightInk", "MouseInc", "GeekDesk", "RightDesk", "RightPeek"];
    let my_session = current_session_id();
    let mut found = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return found;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let mut sid = u32::MAX;
                let _ = ProcessIdToSessionId(entry.th32ProcessID, &mut sid);
                if sid == my_session {
                    let end = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let exe = String::from_utf16_lossy(&entry.szExeFile[..end]);
                    let stem = exe.strip_suffix(".exe").or_else(|| exe.strip_suffix(".EXE")).unwrap_or(&exe);
                    for t in &targets {
                        if stem.eq_ignore_ascii_case(t) && !found.iter().any(|x: &String| x.eq_ignore_ascii_case(t)) {
                            found.push((*t).to_string());
                        }
                    }
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    found
}
