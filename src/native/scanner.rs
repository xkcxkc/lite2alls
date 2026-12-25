use crate::core::models::SearchSettings;
use crate::core::paths::AppPaths;
use crate::core::search_index::CompactFileIndex;
use crate::native::icons::extract_search_icon_data_url;
use crate::native::win32::{from_wide_slice, to_wide_null};
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FindClose, FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW,
    FindNextFileW, GetDriveTypeW, ReadDirectoryChangesW, FILE_ACTION_ADDED, FILE_ACTION_REMOVED,
    FILE_ACTION_RENAMED_NEW_NAME, FILE_ACTION_RENAMED_OLD_NAME, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
    FILE_NOTIFY_INFORMATION, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FIND_FIRST_EX_LARGE_FETCH, OPEN_EXISTING, WIN32_FIND_DATAW,
};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

const DRIVE_FIXED: u32 = 3;
const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;
const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;

#[derive(Debug, Clone)]
pub struct LocalDirEntry {
    pub name: String,
    pub full_path: String,
    pub is_directory: bool,
    pub modified_utc: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct SearchIndexStatus {
    pub provider_name: String,
    pub enabled: bool,
    pub scanning: bool,
    pub has_snapshot: bool,
    pub file_count: usize,
    pub folder_count: usize,
    pub estimated_memory_bytes: usize,
    pub elapsed_ms: u64,
    pub error: Option<String>,
    pub truncated: bool,
}

pub type SharedFileIndex = Arc<RwLock<CompactFileIndex>>;

pub fn within_root(path: &str, root: &str) -> bool {
    let p_len = path.len();
    let r_len = root.len();
    if p_len < r_len || !path.is_char_boundary(r_len) {
        return false;
    }
    if !path[..r_len].eq_ignore_ascii_case(root) {
        return false;
    }
    p_len == r_len || root.ends_with('\\') || path.as_bytes().get(r_len) == Some(&b'\\')
}

pub fn has_excluded_parent(root: &str, path: &str, settings: &SearchSettings) -> bool {
    if !within_root(path, root) {
        return true;
    }
    let mut start = root.len();
    if path.as_bytes().get(start) == Some(&b'\\') {
        start += 1;
    }
    while let Some(rel_end) = path[start..].find('\\') {
        let seg = &path[start..start + rel_end];
        if settings.is_excluded_directory(seg) {
            return true;
        }
        start += rel_end + 1;
    }
    false
}

pub fn normalize_root(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return None;
    }
    let expanded = crate::native::icons::expand_env_vars(trimmed);
    let p = Path::new(&expanded);
    if !p.is_dir() {
        return None;
    }
    let mut s = expanded.replace('/', "\\");
    if s.len() > 3 {
        s = s.trim_end_matches('\\').to_string();
    } else if s.len() == 2 && s.as_bytes()[1] == b':' {
        s.push('\\');
    }
    Some(s)
}

fn add_dedup_root(roots: &mut Vec<String>, raw: &str) {
    let Some(path) = normalize_root(raw) else {
        return;
    };
    let mut pos = roots.len();
    let mut i = roots.len();
    while i > 0 {
        i -= 1;
        if within_root(&path, &roots[i]) {
            return;
        }
        if within_root(&roots[i], &path) {
            roots.remove(i);
            pos = i;
        }
    }
    roots.insert(pos, path);
}

fn known_downloads_dir() -> Option<String> {
    unsafe {
        if let Ok(pwstr) = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) {
            let s = pwstr.to_string().ok();
            CoTaskMemFree(Some(pwstr.0 as *const c_void));
            if s.as_deref().is_some_and(|v| !v.is_empty()) {
                return s;
            }
        }
    }
    std::env::var_os("USERPROFILE").map(|u| Path::new(&u).join("Downloads").to_string_lossy().to_string())
}

pub fn personal_folders() -> Vec<String> {
    let mut roots = Vec::new();
    if let Some(u) = std::env::var_os("USERPROFILE") {
        let base = Path::new(&u);
        for sub in ["Desktop", "Documents", "Pictures", "Videos", "Music"] {
            add_dedup_root(&mut roots, &base.join(sub).to_string_lossy());
        }
    }
    if let Some(dl) = known_downloads_dir() {
        add_dedup_root(&mut roots, &dl);
    }
    for var in ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"] {
        if let Ok(v) = std::env::var(var) {
            add_dedup_root(&mut roots, &v);
        }
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        add_dedup_root(
            &mut roots,
            &format!(r"{appdata}\Microsoft\Windows\Start Menu\Programs"),
        );
    }
    if let Ok(pd) = std::env::var("ProgramData") {
        add_dedup_root(
            &mut roots,
            &format!(r"{pd}\Microsoft\Windows\Start Menu\Programs"),
        );
    }
    roots
}

pub fn resolve_search_roots(settings: &SearchSettings) -> Vec<String> {
    if !settings.custom_roots.is_empty() {
        let mut custom = Vec::new();
        for p in &settings.custom_roots {
            add_dedup_root(&mut custom, p);
        }
        return custom;
    }
    let mut roots = personal_folders();
    let sys_root = std::env::var("SystemRoot")
        .ok()
        .and_then(|s| s.get(..3).map(str::to_string))
        .unwrap_or_else(|| "C:\\".to_string());
    for letter in b'A'..=b'Z' {
        let drive = format!("{}:\\", letter as char);
        if drive.eq_ignore_ascii_case(&sys_root) {
            continue;
        }
        let w = to_wide_null(&drive);
        if unsafe { GetDriveTypeW(PCWSTR(w.as_ptr())) } == DRIVE_FIXED {
            add_dedup_root(&mut roots, &drive);
        }
    }
    roots.sort_by_key(|p| p.len() == 3 && p.ends_with(":\\"));
    roots
}

fn filetime_to_utc(low: u32, high: u32) -> DateTime<Utc> {
    let ticks = ((high as u64) << 32) | (low as u64);
    // Windows FILETIME epoch: 1601-01-01; Unix epoch offset = 11644473600 seconds
    let secs_100ns = ticks / 10_000_000;
    if secs_100ns < 11_644_473_600 {
        return DateTime::<Utc>::from_timestamp(0, 0).unwrap();
    }
    let unix_secs = (secs_100ns - 11_644_473_600) as i64;
    let nanos = ((ticks % 10_000_000) * 100) as u32;
    DateTime::<Utc>::from_timestamp(unix_secs, nanos)
        .unwrap_or_else(|| DateTime::<Utc>::from_timestamp(0, 0).unwrap())
}

fn find_first(pattern: &str) -> Option<(windows::Win32::Foundation::HANDLE, WIN32_FIND_DATAW)> {
    let w = to_wide_null(pattern);
    let mut data = WIN32_FIND_DATAW::default();
    unsafe {
        let h = FindFirstFileExW(
            PCWSTR(w.as_ptr()),
            FindExInfoBasic,
            &mut data as *mut _ as *mut c_void,
            FindExSearchNameMatch,
            None,
            FIND_FIRST_EX_LARGE_FETCH,
        );
        if let Ok(handle) = h {
            if handle != INVALID_HANDLE_VALUE {
                return Some((handle, data));
            }
        }
        let h2 = FindFirstFileExW(
            PCWSTR(w.as_ptr()),
            FindExInfoBasic,
            &mut data as *mut _ as *mut c_void,
            FindExSearchNameMatch,
            None,
            Default::default(),
        );
        if let Ok(handle) = h2 {
            if handle != INVALID_HANDLE_VALUE {
                return Some((handle, data));
            }
        }
    }
    None
}

fn should_include(data: &WIN32_FIND_DATAW, name: &str, settings: &SearchSettings) -> bool {
    if name == "." || name == ".." {
        return false;
    }
    let attrs = data.dwFileAttributes;
    if !settings.show_hidden && (attrs & FILE_ATTRIBUTE_HIDDEN.0) != 0 {
        return false;
    }
    if (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
        && (data.dwReserved0 == IO_REPARSE_TAG_SYMLINK
            || data.dwReserved0 == IO_REPARSE_TAG_MOUNT_POINT)
    {
        return false;
    }
    if (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0 && settings.is_excluded_directory(name) {
        return false;
    }
    true
}

pub fn list_direct_entries(dir: &str, show_hidden: bool) -> Vec<LocalDirEntry> {
    let mut out = Vec::new();
    if dir.trim().is_empty() || !Path::new(dir).is_dir() {
        return out;
    }
    let pattern = format!("{}\\*", dir.trim_end_matches(['\\', '/']));
    let Some((handle, mut data)) = find_first(&pattern) else {
        return out;
    };
    loop {
        let name = from_wide_slice(&data.cFileName);
        if name != "." && name != ".." {
            let attrs = data.dwFileAttributes;
            if show_hidden || (attrs & FILE_ATTRIBUTE_HIDDEN.0) == 0 {
                let full_path = format!("{}\\{name}", dir.trim_end_matches(['\\', '/']));
                out.push(LocalDirEntry {
                    name,
                    full_path,
                    is_directory: (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0,
                    modified_utc: filetime_to_utc(data.ftLastWriteTime.dwLowDateTime, data.ftLastWriteTime.dwHighDateTime),
                });
            }
        }
        if unsafe { FindNextFileW(handle, &mut data) }.is_err() {
            break;
        }
    }
    unsafe {
        let _ = FindClose(handle);
    }
    out
}

pub fn scan_roots(
    roots: &[String],
    settings: &SearchSettings,
    cancel: &AtomicBool,
    mut on_progress: Option<&mut dyn FnMut(&CompactFileIndex)>,
) -> (CompactFileIndex, bool) {
    let mut index = CompactFileIndex::new();
    let mut truncated = false;
    if !settings.enabled || cancel.load(Ordering::Acquire) {
        return (index, truncated);
    }
    let mut queue: VecDeque<(i32, String)> = VecDeque::new();
    let mut seen: HashSet<i32> = HashSet::new();
    let max_files = if settings.max_indexed_files > 0 {
        settings.max_indexed_files as usize
    } else {
        usize::MAX
    };

    for root in roots {
        if cancel.load(Ordering::Acquire) {
            break;
        }
        let Some(clean) = normalize_root(root) else {
            continue;
        };
        let now = Utc::now();
        if let Ok(id) = index.add_entry(-1, &clean, true, now) {
            if seen.insert(id) {
                queue.push_back((id, clean));
            }
        }
    }

    let mut last_notify = Instant::now();
    while let Some((dir_id, dir_path)) = queue.pop_front() {
        if cancel.load(Ordering::Acquire) {
            break;
        }
        let pattern = if dir_path.ends_with('\\') {
            format!("{dir_path}*")
        } else {
            format!("{dir_path}\\*")
        };
        let Some((handle, mut data)) = find_first(&pattern) else {
            continue;
        };
        loop {
            if cancel.load(Ordering::Acquire) {
                break;
            }
            let name = from_wide_slice(&data.cFileName);
            if should_include(&data, &name, settings) {
                let is_dir = (data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
                let mtime = filetime_to_utc(data.ftLastWriteTime.dwLowDateTime, data.ftLastWriteTime.dwHighDateTime);
                if !is_dir && index.file_count() >= max_files {
                    truncated = true;
                } else {
                    if let Ok(child_id) = index.add_entry(dir_id, &name, is_dir, mtime) {
                        if is_dir && seen.insert(child_id) {
                            let child_path = if dir_path.ends_with('\\') {
                                format!("{dir_path}{name}")
                            } else {
                                format!("{dir_path}\\{name}")
                            };
                            queue.push_back((child_id, child_path));
                        }
                    }
                }
            }
            if unsafe { FindNextFileW(handle, &mut data) }.is_err() {
                break;
            }
        }
        unsafe {
            let _ = FindClose(handle);
        }
        if let Some(ref mut cb) = on_progress {
            if last_notify.elapsed() >= Duration::from_millis(500) {
                cb(&index);
                last_notify = Instant::now();
            }
        }
    }

    (index, truncated)
}

#[derive(Debug, Clone)]
struct PendingChange {
    root: String,
    old_path: Option<String>,
    new_path: Option<String>,
}

struct ProviderInner {
    cache_path: PathBuf,
    settings: RwLock<Option<SearchSettings>>,
    snapshot: RwLock<SharedFileIndex>,
    status: RwLock<SearchIndexStatus>,
    session_id: AtomicU64,
    cancel_flag: Mutex<Arc<AtomicBool>>,
    disposed: AtomicBool,
    on_status: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    on_log: Mutex<Option<Arc<dyn Fn(String) + Send + Sync>>>,
}

pub struct DirectoryIndexProvider {
    inner: Arc<ProviderInner>,
}

impl DirectoryIndexProvider {
    pub fn new(paths: &AppPaths) -> Self {
        let status = SearchIndexStatus {
            provider_name: "DirectoryScanner".into(),
            ..Default::default()
        };
        Self {
            inner: Arc::new(ProviderInner {
                cache_path: paths.search_index_path.clone(),
                settings: RwLock::new(None),
                snapshot: RwLock::new(Arc::new(RwLock::new(CompactFileIndex::new()))),
                status: RwLock::new(status),
                session_id: AtomicU64::new(0),
                cancel_flag: Mutex::new(Arc::new(AtomicBool::new(false))),
                disposed: AtomicBool::new(false),
                on_status: Mutex::new(None),
                on_log: Mutex::new(None),
            }),
        }
    }

    pub fn set_callbacks<S, L>(&self, on_status: S, on_log: L)
    where
        S: Fn() + Send + Sync + 'static,
        L: Fn(String) + Send + Sync + 'static,
    {
        if let Ok(mut g) = self.inner.on_status.lock() {
            *g = Some(Arc::new(on_status));
        }
        if let Ok(mut g) = self.inner.on_log.lock() {
            *g = Some(Arc::new(on_log));
        }
    }

    pub fn snapshot(&self) -> SharedFileIndex {
        self.inner
            .snapshot
            .read()
            .map(|g| g.clone())
            .unwrap_or_else(|_| Arc::new(RwLock::new(CompactFileIndex::new())))
    }

    pub fn status(&self) -> SearchIndexStatus {
        self.inner.status.read().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn start(&self, settings: SearchSettings) {
        self.restart(Some(settings), false);
    }

    pub fn reload(&self, settings: SearchSettings) {
        self.restart(Some(settings), false);
    }

    pub fn trigger_rebuild(&self) {
        self.restart(None, true);
    }

    pub fn stop(&self) {
        self.inner.disposed.store(true, Ordering::Release);
        self.cancel_current();
    }

    fn cancel_current(&self) -> Arc<AtomicBool> {
        Self::cancel_current_inner(&self.inner)
    }

    fn cancel_current_inner(inner: &ProviderInner) -> Arc<AtomicBool> {
        let next = Arc::new(AtomicBool::new(false));
        if let Ok(mut g) = inner.cancel_flag.lock() {
            g.store(true, Ordering::Release);
            *g = next.clone();
        }
        next
    }

    fn emit_status(inner: &ProviderInner) {
        if let Ok(g) = inner.on_status.lock() {
            if let Some(ref cb) = *g {
                cb();
            }
        }
    }

    fn emit_log(inner: &ProviderInner, msg: String) {
        if let Ok(g) = inner.on_log.lock() {
            if let Some(ref cb) = *g {
                cb(msg);
            }
        }
    }

    fn restart(&self, next: Option<SearchSettings>, force: bool) {
        Self::restart_inner(&self.inner, next, force);
    }

    fn restart_inner(inner: &Arc<ProviderInner>, next: Option<SearchSettings>, force: bool) {
        if inner.disposed.load(Ordering::Acquire) {
            return;
        }
        let cfg = {
            let mut g = inner.settings.write().unwrap();
            if let Some(n) = next {
                if !force {
                    if let Some(ref prev) = *g {
                        if prev.enabled == n.enabled
                            && prev.max_indexed_files == n.max_indexed_files
                            && prev.show_hidden == n.show_hidden
                            && prev.custom_roots == n.custom_roots
                            && prev.exclude_dir_names == n.exclude_dir_names
                        {
                            return;
                        }
                    }
                }
                *g = Some(n.clone());
                n
            } else {
                match g.clone() {
                    Some(cur) => cur,
                    None => return,
                }
            }
        };

        let cancel = Self::cancel_current_inner(inner);
        let session = inner.session_id.fetch_add(1, Ordering::AcqRel) + 1;
        if !cfg.enabled {
            if let Ok(mut s) = inner.snapshot.write() {
                *s = Arc::new(RwLock::new(CompactFileIndex::new()));
            }
            if let Ok(mut st) = inner.status.write() {
                *st = SearchIndexStatus {
                    provider_name: "DirectoryScanner".into(),
                    enabled: false,
                    ..Default::default()
                };
            }
            Self::emit_status(inner);
            return;
        }

        if let Ok(mut st) = inner.status.write() {
            st.enabled = true;
            st.scanning = true;
            st.error = None;
        }
        Self::emit_status(inner);

        let inner = inner.clone();
        let _ = std::thread::Builder::new()
            .name("Lite2alls.DirectoryScanner".into())
            .spawn(move || Self::build_session(inner, cfg, session, cancel));
    }

    fn build_session(
        inner: Arc<ProviderInner>,
        cfg: SearchSettings,
        session: u64,
        cancel: Arc<AtomicBool>,
    ) {
        let started = Instant::now();
        let roots = resolve_search_roots(&cfg);
        if roots.is_empty() {
            if inner.session_id.load(Ordering::Acquire) == session {
                if let Ok(mut st) = inner.status.write() {
                    st.scanning = false;
                    st.error = Some("没有可用的文件搜索目录。".into());
                }
                Self::emit_status(&inner);
            }
            return;
        }

        let fingerprint = format!(
            "DirectoryScanner/1|{}|{}|{}||{}",
            cfg.max_indexed_files,
            cfg.show_hidden,
            roots.join("|"),
            cfg.exclude_dir_names.join("|")
        );

        // Load cached search.idx for instant results while rescanning
        if inner
            .snapshot
            .read()
            .is_ok_and(|g| g.read().is_ok_and(|i| i.empty()))
        {
            let mut cached = CompactFileIndex::new();
            if cached.try_load_binary(&inner.cache_path, &fingerprint) {
                if inner.session_id.load(Ordering::Acquire) == session && !cancel.load(Ordering::Acquire) {
                    let fc = cached.file_count();
                    let dc = cached.folder_count();
                    let mem = cached.estimated_memory_bytes();
                    if let Ok(mut snap) = inner.snapshot.write() {
                        *snap = Arc::new(RwLock::new(cached));
                    }
                    if let Ok(mut st) = inner.status.write() {
                        st.has_snapshot = true;
                        st.file_count = fc;
                        st.folder_count = dc;
                        st.estimated_memory_bytes = mem;
                    }
                    Self::emit_status(&inner);
                }
            }
        }

        let changes: Arc<Mutex<VecDeque<PendingChange>>> = Arc::new(Mutex::new(VecDeque::new()));
        // Start ReadDirectoryChangesW watchers BEFORE full scan
        for root in &roots {
            let r = root.clone();
            let c_flag = cancel.clone();
            let ch_q = changes.clone();
            let watch_cfg = cfg.clone();
            let _ = std::thread::Builder::new()
                .name("Lite2alls.DirWatcher".into())
                .spawn(move || Self::watch_root(r, c_flag, ch_q, watch_cfg));
        }

        let inner_prog = inner.clone();
        let mut prog_cb = |idx: &CompactFileIndex| {
            if inner_prog.session_id.load(Ordering::Acquire) != session {
                return;
            }
            if let Ok(mut st) = inner_prog.status.write() {
                st.file_count = idx.file_count();
                st.folder_count = idx.folder_count();
                st.estimated_memory_bytes = idx.estimated_memory_bytes();
                st.elapsed_ms = started.elapsed().as_millis() as u64;
            }
            Self::emit_status(&inner_prog);
        };
        let (mut fresh, truncated) = scan_roots(&roots, &cfg, &cancel, Some(&mut prog_cb));
        if cancel.load(Ordering::Acquire) || inner.session_id.load(Ordering::Acquire) != session {
            return;
        }

        // Apply any changes observed during scan
        if let Ok(mut q) = changes.lock() {
            while let Some(ev) = q.pop_front() {
                Self::apply_change(&mut fresh, &ev, &cfg);
            }
        }

        fresh.compact_capacity();
        let fc = fresh.file_count();
        let dc = fresh.folder_count();
        let mem = fresh.estimated_memory_bytes();
        // 直接 move 进 snapshot，立即释放旧缓存快照，绝不在监听循环中保留局部 Arc 副本。
        if let Ok(mut snap) = inner.snapshot.write() {
            *snap = Arc::new(RwLock::new(fresh));
        }
        // 在旧快照释放后，短暂借用读锁流式写盘（零整库复制）。
        if let Some(active) = inner.snapshot.read().ok().map(|g| g.clone()) {
            if let Ok(guard) = active.read() {
                let _ = guard.save_binary(&inner.cache_path, &fingerprint);
            }
        }
        if let Ok(mut st) = inner.status.write() {
            st.scanning = false;
            st.has_snapshot = true;
            st.truncated = truncated;
            st.file_count = fc;
            st.folder_count = dc;
            st.estimated_memory_bytes = mem;
            st.elapsed_ms = started.elapsed().as_millis() as u64;
            st.error = None;
        }
        Self::emit_status(&inner);

        // Keep polling watcher queue for live in-place incremental updates
        let mut compaction_scheduled = false;
        while !cancel.load(Ordering::Acquire) && inner.session_id.load(Ordering::Acquire) == session {
            std::thread::sleep(Duration::from_millis(800));
            let batch: Vec<PendingChange> = changes
                .lock()
                .ok()
                .map(|mut q| q.drain(..).collect())
                .unwrap_or_default();
            if batch.is_empty() {
                continue;
            }
            let Some(active) = inner.snapshot.read().ok().map(|g| g.clone()) else {
                continue;
            };
            let (changed, fc, dc, mem, needs_compact) = {
                let mut idx = active.write().unwrap_or_else(|e| e.into_inner());
                let mut changed = false;
                for ev in batch {
                    if Self::apply_change(&mut idx, &ev, &cfg) {
                        changed = true;
                    }
                }
                (
                    changed,
                    idx.file_count(),
                    idx.folder_count(),
                    idx.estimated_memory_bytes(),
                    idx.needs_compaction(),
                )
            };
            if changed && inner.session_id.load(Ordering::Acquire) == session {
                if let Ok(mut st) = inner.status.write() {
                    st.file_count = fc;
                    st.folder_count = dc;
                    st.estimated_memory_bytes = mem;
                }
                Self::emit_status(&inner);
            }
            if needs_compact && !compaction_scheduled && inner.session_id.load(Ordering::Acquire) == session {
                compaction_scheduled = true;
                let inner_c = inner.clone();
                let cancel_c = cancel.clone();
                let _ = std::thread::Builder::new()
                    .name("Lite2alls.IndexCompact".into())
                    .spawn(move || {
                        for _ in 0..50 {
                            if cancel_c.load(Ordering::Acquire) || inner_c.disposed.load(Ordering::Acquire) {
                                return;
                            }
                            std::thread::sleep(Duration::from_millis(100));
                        }
                        if inner_c.session_id.load(Ordering::Acquire) == session {
                            Self::restart_inner(&inner_c, None, true);
                        }
                    });
            }
        }
        let _ = Self::emit_log;
    }

    fn apply_change(index: &mut CompactFileIndex, ev: &PendingChange, cfg: &SearchSettings) -> bool {
        use std::os::windows::fs::MetadataExt;
        let max_files = if cfg.max_indexed_files > 0 {
            cfg.max_indexed_files as usize
        } else {
            usize::MAX
        };
        let can_index_new = |newp: &str| -> Option<bool> {
            if has_excluded_parent(&ev.root, newp, cfg) {
                return None;
            }
            let meta = std::fs::metadata(newp).ok()?;
            let attrs = meta.file_attributes();
            if !cfg.show_hidden && (attrs & FILE_ATTRIBUTE_HIDDEN.0) != 0 {
                return None;
            }
            let is_dir = meta.is_dir();
            if is_dir
                && cfg.is_excluded_directory(
                    Path::new(newp).file_name().and_then(|s| s.to_str()).unwrap_or(""),
                )
            {
                return None;
            }
            if !is_dir && index.file_count() >= max_files && !index.contains_file(newp) {
                return None;
            }
            Some(is_dir)
        };
        match (&ev.old_path, &ev.new_path) {
            (Some(old), None) => index.mark_deleted(old),
            (Some(old), Some(newp)) => {
                if let Some(is_dir) = can_index_new(newp) {
                    if index.rename_entry(old, newp) {
                        true
                    } else {
                        index.mark_deleted(old);
                        let _ = index.add_path(newp, is_dir, Utc::now());
                        true
                    }
                } else {
                    index.mark_deleted(old)
                }
            }
            (None, Some(newp)) => {
                if let Some(is_dir) = can_index_new(newp) {
                    let _ = index.add_path(newp, is_dir, Utc::now());
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    fn watch_root(
        root: String,
        cancel: Arc<AtomicBool>,
        queue: Arc<Mutex<VecDeque<PendingChange>>>,
        settings: SearchSettings,
    ) {
        let w_root = to_wide_null(&root);
        let dir_handle = unsafe {
            CreateFileW(
                PCWSTR(w_root.as_ptr()),
                FILE_LIST_DIRECTORY.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                None,
            )
        };
        let Ok(handle) = dir_handle else {
            return;
        };
        if handle == INVALID_HANDLE_VALUE {
            return;
        }
        let mut buf = vec![0u8; 65536];
        let mut pending_old: Option<String> = None;

        while !cancel.load(Ordering::Acquire) {
            let mut bytes_returned = 0u32;
            let ok = unsafe {
                ReadDirectoryChangesW(
                    handle,
                    buf.as_mut_ptr() as *mut c_void,
                    buf.len() as u32,
                    true,
                    FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME,
                    Some(&mut bytes_returned),
                    None,
                    None,
                )
            };
            if ok.is_err() || bytes_returned == 0 {
                if cancel.load(Ordering::Acquire) {
                    break;
                }
                std::thread::sleep(Duration::from_secs(5));
                continue;
            }
            let mut offset = 0usize;
            while offset + std::mem::size_of::<FILE_NOTIFY_INFORMATION>() <= bytes_returned as usize {
                let info = unsafe { &*(buf.as_ptr().add(offset) as *const FILE_NOTIFY_INFORMATION) };
                let name_len = (info.FileNameLength / 2) as usize;
                let name_ptr = unsafe { buf.as_ptr().add(offset + 12) as *const u16 };
                let rel = unsafe { String::from_utf16_lossy(std::slice::from_raw_parts(name_ptr, name_len)) };
                let full = if root.ends_with('\\') {
                    format!("{root}{rel}")
                } else {
                    format!("{root}\\{rel}")
                };

                match info.Action {
                    FILE_ACTION_ADDED => {
                        if !has_excluded_parent(&root, &full, &settings) {
                            if let Ok(mut q) = queue.lock() {
                                if q.len() < 4096 {
                                    q.push_back(PendingChange {
                                        root: root.clone(),
                                        old_path: None,
                                        new_path: Some(full),
                                    });
                                }
                            }
                        }
                    }
                    FILE_ACTION_REMOVED => {
                        if !has_excluded_parent(&root, &full, &settings) {
                            if let Ok(mut q) = queue.lock() {
                                if q.len() < 4096 {
                                    q.push_back(PendingChange {
                                        root: root.clone(),
                                        old_path: Some(full),
                                        new_path: None,
                                    });
                                }
                            }
                        }
                    }
                    FILE_ACTION_RENAMED_OLD_NAME => pending_old = Some(full),
                    FILE_ACTION_RENAMED_NEW_NAME => {
                        let old = pending_old
                            .take()
                            .filter(|p| !has_excluded_parent(&root, p, &settings));
                        let new_p = (!has_excluded_parent(&root, &full, &settings)).then_some(full);
                        if old.is_some() || new_p.is_some() {
                            if let Ok(mut q) = queue.lock() {
                                if q.len() < 4096 {
                                    q.push_back(PendingChange {
                                        root: root.clone(),
                                        old_path: old,
                                        new_path: new_p,
                                    });
                                }
                            }
                        }
                    }
                    _ => {}
                }
                if info.NextEntryOffset == 0 {
                    break;
                }
                offset += info.NextEntryOffset as usize;
            }
        }
        unsafe {
            let _ = CloseHandle(handle);
        }
    }
}

impl Drop for DirectoryIndexProvider {
    fn drop(&mut self) {
        self.stop();
    }
}

// ===== Background STA SearchIconLoader =====

#[derive(Debug, Clone)]
pub struct SearchIconJob {
    pub row: usize,
    pub path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchIconUpdate {
    pub row: usize,
    pub src: String,
}

struct CachedIcon {
    src: String,
    expires: Instant,
}

struct IconBatch {
    version: u64,
    jobs: Vec<SearchIconJob>,
    publish: Arc<dyn Fn(u64, Vec<SearchIconUpdate>) + Send + Sync>,
}

struct IconWorkerState {
    stopped: bool,
    pending: Option<IconBatch>,
}

pub struct SearchIconLoader {
    capacity: usize,
    cache: Arc<Mutex<(VecDeque<String>, HashMap<String, CachedIcon>)>>,
    work: Arc<(Mutex<IconWorkerState>, Condvar)>,
    worker: Option<JoinHandle<()>>,
}

impl Default for SearchIconLoader {
    fn default() -> Self {
        Self::new(512)
    }
}

impl SearchIconLoader {
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        let cache = Arc::new(Mutex::new((VecDeque::new(), HashMap::new())));
        let work = Arc::new((
            Mutex::new(IconWorkerState {
                stopped: false,
                pending: None,
            }),
            Condvar::new(),
        ));
        let c_clone = cache.clone();
        let w_clone = work.clone();
        let worker = std::thread::Builder::new()
            .name("Lite2alls.SearchIconWorker".into())
            .spawn(move || Self::worker_loop(cap, c_clone, w_clone))
            .ok();
        Self {
            capacity: cap,
            cache,
            work,
            worker,
        }
    }

    pub fn try_get_cached(&self, path: &str) -> Option<String> {
        let key = path.to_ascii_lowercase();
        let mut g = self.cache.lock().ok()?;
        let (order, map) = &mut *g;
        let entry = map.get(&key)?;
        if entry.expires <= Instant::now() {
            map.remove(&key);
            order.retain(|k| k != &key);
            return None;
        }
        let src = entry.src.clone();
        order.retain(|k| k != &key);
        order.push_front(key);
        Some(src)
    }

    pub fn cancel_pending(&self) {
        if let Ok(mut g) = self.work.0.lock() {
            g.pending = None;
        }
    }

    pub fn enqueue<F>(&self, version: u64, jobs: Vec<SearchIconJob>, publish: F)
    where
        F: Fn(u64, Vec<SearchIconUpdate>) + Send + Sync + 'static,
    {
        if let Ok(mut g) = self.work.0.lock() {
            if g.stopped {
                return;
            }
            g.pending = Some(IconBatch {
                version,
                jobs,
                publish: Arc::new(publish),
            });
            self.work.1.notify_one();
        }
    }

    fn worker_loop(
        capacity: usize,
        cache: Arc<Mutex<(VecDeque<String>, HashMap<String, CachedIcon>)>>,
        work: Arc<(Mutex<IconWorkerState>, Condvar)>,
    ) {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        loop {
            let batch = {
                let mut g = work.0.lock().unwrap();
                while !g.stopped && g.pending.is_none() {
                    g = work.1.wait(g).unwrap();
                }
                if g.stopped {
                    break;
                }
                g.pending.take()
            };
            let Some(mut batch) = batch else { continue };
            batch.jobs.sort_by_key(|j| j.row);
            let mut ready: Vec<SearchIconUpdate> = Vec::new();
            let mut timer = Instant::now();
            for job in batch.jobs {
                if work.0.lock().ok().is_some_and(|g| g.stopped || g.pending.is_some()) {
                    ready.clear();
                    break;
                }
                let src = Self::get_or_extract(&cache, capacity, &job.path);
                if !src.is_empty() {
                    if ready.is_empty() {
                        timer = Instant::now();
                    }
                    ready.push(SearchIconUpdate { row: job.row, src });
                }
                if ready.len() >= 4 || (!ready.is_empty() && timer.elapsed() >= Duration::from_millis(25)) {
                    (batch.publish)(batch.version, std::mem::take(&mut ready));
                }
            }
            if !ready.is_empty() && !work.0.lock().ok().is_some_and(|g| g.stopped || g.pending.is_some()) {
                (batch.publish)(batch.version, ready);
            }
        }
        unsafe {
            CoUninitialize();
        }
    }

    fn get_or_extract(
        cache: &Mutex<(VecDeque<String>, HashMap<String, CachedIcon>)>,
        capacity: usize,
        path: &str,
    ) -> String {
        let key = path.to_ascii_lowercase();
        if let Ok(g) = cache.lock() {
            if let Some(e) = g.1.get(&key) {
                if e.expires > Instant::now() {
                    return e.src.clone();
                }
            }
        }
        let src = extract_search_icon_data_url(path);
        let ttl = if src.is_empty() {
            Duration::from_secs(30)
        } else {
            Duration::from_secs(600)
        };
        if let Ok(mut g) = cache.lock() {
            let (order, map) = &mut *g;
            order.retain(|k| k != &key);
            order.push_front(key.clone());
            map.insert(
                key,
                CachedIcon {
                    src: src.clone(),
                    expires: Instant::now() + ttl,
                },
            );
            while map.len() > capacity {
                if let Some(evict) = order.pop_back() {
                    map.remove(&evict);
                } else {
                    break;
                }
            }
        }
        src
    }

    #[allow(dead_code)]
    fn _unused_cap(&self) -> usize {
        self.capacity
    }
}

impl Drop for SearchIconLoader {
    fn drop(&mut self) {
        if let Ok(mut g) = self.work.0.lock() {
            g.stopped = true;
            g.pending = None;
            self.work.1.notify_all();
        }
        if let Some(jh) = self.worker.take() {
            let _ = jh.join();
        }
    }
}
