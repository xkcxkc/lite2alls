//! L2SI 紧凑索引、Windows 目录枚举与多根广度优先调度。
use super::{models::SearchSettings, pinyin, store};
use chrono::{DateTime, Utc};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    env, fs,
    io::{self, Error, ErrorKind},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};
use windows::{
    core::{GUID, PCWSTR},
    Win32::{
        Foundation::{E_INVALIDARG, HANDLE},
        Storage::FileSystem::{
            FindClose, FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, FindNextFileW,
            GetDriveTypeW, GetLogicalDrives, FIND_FIRST_EX_FLAGS, FIND_FIRST_EX_LARGE_FETCH,
            WIN32_FIND_DATAW,
        },
        System::Com::CoTaskMemFree,
        UI::Shell::{
            FOLDERID_CommonPrograms, FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads,
            FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Programs, FOLDERID_Videos,
            SHGetKnownFolderPath, KF_FLAG_DEFAULT,
        },
    },
};

const DIRECTORY: u8 = 1;
const DELETED: u8 = 2;
const NON_ASCII: u8 = 4;
const BLOCK: usize = 1 << 20;
const HEADER: &[u8; 8] = b"L2SI\x01\0\0\0";

fn invalid() -> Error {
    Error::new(ErrorKind::InvalidData, "索引数据无效")
}
pub(super) fn days(date: DateTime<Utc>) -> i16 {
    (date.timestamp().div_euclid(86400) - 10957).clamp(i16::MIN as i64, i16::MAX as i64) as i16
}

pub(super) fn normalize(path: &str) -> io::Result<String> {
    if path.trim().is_empty() || path.contains('\0') {
        return Err(invalid());
    }
    let full = std::path::absolute(path)?;
    let s = full.to_str().ok_or_else(invalid)?;
    Ok(if full.parent().is_none() {
        s
    } else {
        s.trim_end_matches(['\\', '/'])
    }
    .to_string())
}

// 使用 Windows 单码元大小写映射，避免把 ß 扩展为 SS 后合并两个不同的目录。
pub(super) fn path_key(path: &str) -> String {
    if path.is_ascii() {
        return path.to_ascii_uppercase();
    }
    let mut wide: Vec<u16> = path.encode_utf16().collect();
    // SAFETY: 原地转换，绑定传递切片的精确长度。
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::CharUpperBuffW(&mut wide);
    }
    String::from_utf16_lossy(&wide)
}

fn valid_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && !name.bytes().any(|b| b < 32 || b"\\/:\"<>|?*".contains(&b))
}

#[derive(Clone, Copy)]
pub(super) struct Entry {
    pub parent: i32,
    offset: u32,
    length: u16,
    py_offset: u32,
    py_len: u8,
    flags: u8,
    pub depth: u8,
    pub modified: i16,
}
impl Entry {
    pub fn directory(self) -> bool {
        self.flags & DIRECTORY != 0
    }
    pub fn deleted(self) -> bool {
        self.flags & DELETED != 0
    }
}

#[derive(Clone, Default)]
struct Pool(Vec<u8>);
impl Pool {
    fn append(&mut self, s: &str) -> io::Result<u32> {
        let len = self.0.len();
        // 原版按 1 MiB 分块，记录不能跨块，块尾空隙也写入缓存。
        let pos = if len % BLOCK + s.len() > BLOCK {
            len.next_multiple_of(BLOCK)
        } else {
            len
        };
        if pos + s.len() > i32::MAX as usize {
            return Err(invalid());
        }
        self.0.resize(pos, 0);
        self.0.extend_from_slice(s.as_bytes());
        Ok(pos as u32)
    }
    fn get(&self, pos: u32, len: usize) -> Option<&str> {
        let start = pos as usize;
        if start % BLOCK + len > BLOCK {
            return None;
        }
        std::str::from_utf8(self.0.get(start..start + len)?).ok()
    }
}

#[derive(Clone, Default)]
pub struct CompactFileIndex {
    pub(super) entries: Vec<Entry>,
    names: Pool,
    initials: Pool,
    folders: HashMap<String, i32>,
    folder_bytes: usize,
    // 文件槽只存序号加一，零为空槽，负数为墓碑。
    slots: Vec<i32>,
    occupied: usize,
    files: usize,
}

impl CompactFileIndex {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn file_count(&self) -> usize {
        self.files
    }
    pub fn folder_count(&self) -> usize {
        self.folders.len()
    }
    pub fn empty(&self) -> bool {
        self.files == 0 && self.folders.is_empty()
    }
    pub fn needs_compaction(&self) -> bool {
        self.entries.len() - self.files - self.folders.len() > 4096.max(self.entries.len() / 4)
    }
    pub fn estimated_memory_bytes(&self) -> usize {
        self.entries.capacity() * std::mem::size_of::<Entry>()
            + 4 * self.slots.capacity()
            + self.names.0.capacity()
            + self.initials.0.capacity()
            + self.folder_bytes
            + self.folders.capacity() * std::mem::size_of::<(String, i32)>()
    }
    pub(super) fn name(&self, e: Entry) -> &str {
        self.names
            .get(e.offset, e.length as usize)
            .expect("名称已校验")
    }
    pub(super) fn name_bytes(&self, e: Entry) -> &[u8] {
        &self.names.0[e.offset as usize..e.offset as usize + e.length as usize]
    }
    pub(super) fn py(&self, e: Entry) -> &[u8] {
        &self.initials.0[e.py_offset as usize..e.py_offset as usize + e.py_len as usize]
    }
    pub(super) fn entry(&self, id: i32) -> Entry {
        self.entries[id as usize]
    }
    pub fn get_full_path(&self, mut id: i32) -> String {
        let mut parts = Vec::new();
        while id >= 0 {
            let e = self.entry(id);
            parts.push(self.name(e));
            id = e.parent;
        }
        let mut path = String::new();
        for part in parts.into_iter().rev() {
            if !path.is_empty() && !path.ends_with('\\') {
                path.push('\\');
            }
            path.push_str(part);
        }
        path
    }
    pub fn get_parent_path(&self, id: i32) -> String {
        self.get_full_path(self.entry(id).parent)
    }

    fn slot(&self, parent: i32, name: &[u8]) -> usize {
        let hash = name.iter().fold(parent as u32, |h, b| {
            h.wrapping_mul(16777619) ^ u32::from(b.to_ascii_lowercase())
        });
        let mask = self.slots.len() - 1;
        let mut pos = hash as usize & mask;
        let mut empty = None;
        loop {
            let v = self.slots[pos];
            if v == 0 {
                return empty.unwrap_or(pos);
            }
            if v < 0 {
                empty.get_or_insert(pos);
            } else {
                let e = self.entry(v - 1);
                if e.parent == parent && self.name_bytes(e).eq_ignore_ascii_case(name) {
                    return pos;
                }
            }
            pos = (pos + 1) & mask;
        }
    }
    fn file(&self, parent: i32, name: &str) -> Option<i32> {
        if self.slots.is_empty() {
            return None;
        }
        let v = self.slots[self.slot(parent, name.as_bytes())];
        (v > 0).then_some(v - 1)
    }
    fn insert_slot(&mut self, id: i32) -> io::Result<()> {
        let e = self.entry(id);
        let pos = self.slot(e.parent, self.name_bytes(e));
        if self.slots[pos] > 0 {
            return Err(invalid());
        }
        if self.slots[pos] == 0 {
            self.occupied += 1;
        }
        self.slots[pos] = id + 1;
        Ok(())
    }
    fn register(&mut self, id: i32) -> io::Result<()> {
        let e = self.entry(id);
        if e.deleted() {
            return Ok(());
        }
        if e.directory() {
            let path = path_key(&self.get_full_path(id));
            self.folder_bytes += path.len();
            if self.folders.insert(path, id).is_some() {
                return Err(invalid());
            }
        } else {
            if self.occupied * 4 >= self.slots.len() * 3 {
                let size = self.slots.len();
                let capacity = if self.files * 2 >= size {
                    (size * 2).max(16)
                } else {
                    size
                };
                let previous = std::mem::replace(&mut self.slots, vec![0; capacity]);
                self.occupied = 0;
                for old in previous.into_iter().filter(|&v| v > 0) {
                    self.insert_slot(old - 1)?;
                }
            }
            self.insert_slot(id)?;
            self.files += 1;
        }
        Ok(())
    }
    fn folder(&self, path: &str) -> Option<i32> {
        self.folders.get(&path_key(path)).copied()
    }
    pub(super) fn find(&self, path: &str) -> Option<i32> {
        if let Some(id) = self.folder(path) {
            return Some(id);
        }
        let path = Path::new(path);
        self.file(
            self.folder(path.parent()?.to_str()?)?,
            path.file_name()?.to_str()?,
        )
    }
    pub fn add_path(
        &mut self,
        path: &str,
        directory: bool,
        modified: DateTime<Utc>,
    ) -> io::Result<i32> {
        self.add_normalized(&normalize(path)?, directory, days(modified))
    }
    fn add_normalized(&mut self, path: &str, directory: bool, modified: i16) -> io::Result<i32> {
        if directory {
            if let Some(id) = self.folder(path) {
                self.entries[id as usize].modified = modified;
                return Ok(id);
            }
        }
        let full = Path::new(path);
        let Some(dir) = full.parent() else {
            return self.add(-1, path, directory, modified);
        };
        let parent = if let Some((owner, id)) = dir
            .ancestors()
            .find_map(|p| self.folder(p.to_str()?).map(|id| (p, id)))
        {
            let mut parent = id;
            for part in dir.strip_prefix(owner).map_err(|_| invalid())?.iter() {
                parent = self.add(parent, part.to_str().ok_or_else(invalid)?, true, 0)?;
            }
            parent
        } else {
            self.add(-1, dir.to_str().ok_or_else(invalid)?, true, 0)?
        };
        self.add(
            parent,
            full.file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(invalid)?,
            directory,
            modified,
        )
    }
    pub fn add_entry(
        &mut self,
        parent: i32,
        name: &str,
        directory: bool,
        modified: DateTime<Utc>,
    ) -> io::Result<i32> {
        self.add(parent, name, directory, days(modified))
    }
    fn add(&mut self, parent: i32, name: &str, directory: bool, modified: i16) -> io::Result<i32> {
        let normalized;
        let (name, depth) = if parent == -1 && directory {
            normalized = normalize(name)?;
            (normalized.as_str(), 0)
        } else {
            let p = self.entries.get(parent as usize).ok_or_else(invalid)?;
            if !p.directory() || p.deleted() || !valid_name(name) {
                return Err(invalid());
            }
            (name, p.depth.saturating_add(1))
        };
        let length = u16::try_from(name.len()).map_err(|_| invalid())?;
        let offset = self.names.append(name)?;
        let existing = if directory {
            if parent < 0 {
                self.folder(name)
            } else {
                self.folder(&join(&self.get_full_path(parent), name))
            }
        } else {
            self.file(parent, name)
        };
        if let Some(id) = existing {
            self.names.0.truncate(offset as usize);
            self.entries[id as usize].modified = modified;
            return Ok(id);
        }
        let mut e = Entry {
            parent,
            offset,
            length,
            py_offset: 0,
            py_len: 0,
            depth,
            modified,
            flags: u8::from(directory),
        };
        if !name.is_ascii() {
            e.flags |= NON_ASCII;
            let mut py = pinyin::initials(name);
            py.truncate(255);
            if !py.is_empty() {
                e.py_offset = self.initials.append(&py)?;
                e.py_len = py.len() as u8;
            }
        }
        let id = self.entries.len() as i32;
        self.entries.push(e);
        self.register(id)?;
        Ok(id)
    }
    fn delete(&mut self, id: i32) {
        let e = self.entry(id);
        if e.directory() {
            let path = path_key(&self.get_full_path(id));
            self.folders.remove(&path);
            self.folder_bytes -= path.len();
        } else {
            let pos = self.slot(e.parent, self.name_bytes(e));
            self.slots[pos] = -1;
            self.files -= 1;
        }
        self.entries[id as usize].flags |= DELETED;
    }
    pub fn mark_deleted(&mut self, path: &str) -> bool {
        normalize(path).is_ok_and(|src| self.change(&src, None).is_ok())
    }
    pub fn rename_entry(&mut self, source: &str, target: &str) -> bool {
        let (Ok(src), Ok(dst)) = (normalize(source), normalize(target)) else {
            return false;
        };
        self.change(&src, Some(&dst)).is_ok()
    }
    fn change(&mut self, src: &str, target: Option<&str>) -> io::Result<()> {
        let id = self.find(src).ok_or_else(invalid)?;
        let original = self.entry(id);
        if let Some(dst) = target {
            if src == dst {
                return Ok(());
            }
            if self.find(dst).is_some_and(|other| other != id)
                || (original.directory() && path_key(dst) != path_key(src) && within(dst, src))
                || (!original.directory() && Path::new(dst).parent().is_none())
            {
                return Err(invalid());
            }
            for p in Path::new(dst).ancestors() {
                let s = p.to_str().ok_or_else(invalid)?;
                if self.folder(s).is_some() {
                    break;
                }
                if s != dst && self.find(s).is_some() {
                    return Err(invalid());
                }
                if p.parent().is_some()
                    && !valid_name(p.file_name().and_then(|s| s.to_str()).unwrap_or(""))
                {
                    return Err(invalid());
                }
            }
            if dst.len() > u16::MAX as usize
                || self.names.0.len() + BLOCK + dst.len() > i32::MAX as usize
                || self.initials.0.len() + BLOCK + dst.len() > i32::MAX as usize
            {
                return Err(invalid());
            }
        }
        self.delete(id);
        let replacement = match target {
            None => -1,
            Some(dst) if original.parent < 0 => self.add(-1, dst, true, original.modified)?,
            Some(dst) => self.add_normalized(dst, original.directory(), original.modified)?,
        };
        if !original.directory() {
            return Ok(());
        }
        // 所有父记录先于子记录，前向扫描即可传播移动或删除，复用名称和拼音字节。
        let mut moved = HashMap::from([(id, replacement)]);
        for i in id + 1..self.entries.len() as i32 {
            let mut e = self.entry(i);
            if e.deleted() {
                continue;
            }
            let Some(&parent) = moved.get(&e.parent) else {
                continue;
            };
            self.delete(i);
            let mut next = -1;
            if parent >= 0 {
                e.parent = parent;
                e.depth = self.entry(parent).depth.saturating_add(1);
                next = self.entries.len() as i32;
                self.entries.push(e);
                self.register(next)?;
            }
            if e.directory() {
                moved.insert(i, next);
            }
        }
        Ok(())
    }

    pub fn save_binary(&self, path: impl AsRef<Path>, fingerprint: &str) -> io::Result<()> {
        let path = std::path::absolute(path)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = Vec::with_capacity(
            25 + fingerprint.len()
                + self.names.0.len()
                + self.initials.0.len()
                + 19 * self.entries.len(),
        );
        out.extend(HEADER);
        let mut len = fingerprint.len();
        while len >= 128 {
            out.push(len as u8 | 128);
            len >>= 7;
        }
        out.push(len as u8);
        out.extend(fingerprint.as_bytes());
        for pool in [&self.names, &self.initials] {
            out.extend((pool.0.len() as i32).to_le_bytes());
            out.extend(&pool.0);
        }
        out.extend((self.entries.len() as i32).to_le_bytes());
        for e in &self.entries {
            out.extend(e.parent.to_le_bytes());
            out.extend(e.offset.to_le_bytes());
            out.extend(e.length.to_le_bytes());
            out.extend(e.py_offset.to_le_bytes());
            out.extend([e.py_len, e.flags, e.depth]);
            out.extend(e.modified.to_le_bytes());
        }
        store::publish(&path, &out)
    }
    pub fn try_load_binary(&mut self, path: impl AsRef<Path>, expected: &str) -> bool {
        use std::io::Read;
        const MAX_CACHE: u64 = 1 << 30;
        let load = || {
            let f = fs::File::open(path)?;
            let size = f.metadata()?.len();
            if size > MAX_CACHE {
                return Err(invalid());
            }
            let mut bytes = Vec::with_capacity(size as usize);
            f.take(size + 1).read_to_end(&mut bytes)?;
            if bytes.len() as u64 != size {
                return Err(invalid());
            }
            Self::decode(&bytes, expected)
        };
        match load() {
            Ok(index) => {
                *self = index;
                true
            }
            Err(_) => false,
        }
    }
    fn decode(bytes: &[u8], expected: &str) -> io::Result<Self> {
        let (fp, mut rest) = header(bytes)?;
        if fp != expected {
            return Err(invalid());
        }
        fn count(rest: &mut &[u8]) -> io::Result<usize> {
            let (word, tail) = rest.split_at_checked(4).ok_or_else(invalid)?;
            *rest = tail;
            usize::try_from(i32::from_le_bytes(word.try_into().unwrap())).map_err(|_| invalid())
        }
        fn pool(rest: &mut &[u8]) -> io::Result<Pool> {
            let size = count(rest)?;
            let (data, tail) = rest.split_at_checked(size).ok_or_else(invalid)?;
            *rest = tail;
            Ok(Pool(data.to_vec()))
        }
        let names = pool(&mut rest)?;
        let initials = pool(&mut rest)?;
        let n = count(&mut rest)?;
        if n.checked_mul(19) != Some(rest.len()) {
            return Err(invalid());
        }
        // 一次性预留有效文件所需的槽位，避免载入大缓存时反复重算散列。
        let files = rest
            .chunks_exact(19)
            .filter(|b| b[15] & (DIRECTORY | DELETED) == 0)
            .count();
        let capacity = (files * 4).div_ceil(3).next_power_of_two().max(16);
        let mut index = Self {
            names,
            initials,
            entries: Vec::with_capacity(n),
            slots: vec![0; capacity],
            ..Self::default()
        };
        // 深度字段到 255 就饱和，不能用于限制恶意父链造成的路径展开。
        let mut path_lengths: Vec<u16> = Vec::with_capacity(n);
        for (id, b) in rest.chunks_exact(19).enumerate() {
            let e = Entry {
                parent: i32::from_le_bytes(b[0..4].try_into().unwrap()),
                offset: u32::from_le_bytes(b[4..8].try_into().unwrap()),
                length: u16::from_le_bytes(b[8..10].try_into().unwrap()),
                py_offset: u32::from_le_bytes(b[10..14].try_into().unwrap()),
                py_len: b[14],
                flags: b[15],
                depth: b[16],
                modified: i16::from_le_bytes(b[17..19].try_into().unwrap()),
            };
            let name = index
                .names
                .get(e.offset, e.length as usize)
                .ok_or_else(invalid)?;
            if e.parent < -1
                || e.parent >= id as i32
                || e.flags > 7
                || name.is_empty()
                || index.initials.get(e.py_offset, e.py_len as usize).is_none()
                || (e.py_len != 0 && e.flags & NON_ASCII == 0)
            {
                return Err(invalid());
            }
            if e.parent < 0 {
                if !e.directory() || e.depth != 0 || (!e.deleted() && normalize(name)? != name) {
                    return Err(invalid());
                }
            } else {
                let p = index.entry(e.parent);
                if !p.directory()
                    || (p.deleted() && !e.deleted())
                    || e.depth != p.depth.saturating_add(1)
                    || !valid_name(name)
                {
                    return Err(invalid());
                }
            }
            let prefix = if e.parent < 0 {
                0
            } else {
                usize::from(path_lengths[e.parent as usize]) + 1
            };
            let length = prefix + name.encode_utf16().count();
            if length > 32767 || index.folder_bytes > 512 * 1024 * 1024 {
                return Err(invalid());
            }
            path_lengths.push(length as u16);
            index.entries.push(e);
            index.register(id as i32)?;
        }
        Ok(index)
    }
}

fn header(bytes: &[u8]) -> io::Result<(&str, &[u8])> {
    let mut rest = bytes.strip_prefix(HEADER).ok_or_else(invalid)?;
    let mut len = 0usize;
    for shift in (0..35).step_by(7) {
        let (&byte, tail) = rest.split_first().ok_or_else(invalid)?;
        rest = tail;
        if shift == 28 && byte > 7 {
            return Err(invalid());
        }
        len |= ((byte & 127) as usize) << shift;
        if byte < 128 {
            let (fp, data) = rest.split_at_checked(len).ok_or_else(invalid)?;
            return Ok((std::str::from_utf8(fp).map_err(|_| invalid())?, data));
        }
    }
    Err(invalid())
}
pub fn read_fingerprint(path: impl AsRef<Path>) -> io::Result<String> {
    use std::io::Read;
    let mut data = Vec::new();
    fs::File::open(path)?.take(1 << 20).read_to_end(&mut data)?;
    Ok(header(&data)?.0.to_string())
}
pub fn fingerprint(roots: &[String], settings: &SearchSettings) -> String {
    format!(
        "DirectoryScanner/1|{}|{}|{}||{}",
        settings.max_indexed_files,
        if settings.show_hidden {
            "True"
        } else {
            "False"
        },
        roots.join("|"),
        settings.exclude_dir_names.join("|")
    )
}

fn join(path: &str, name: &str) -> String {
    format!("{}\\{}", path.trim_end_matches('\\'), name)
}
pub fn within(path: &str, root: &str) -> bool {
    path_key(path)
        .strip_prefix(&path_key(root))
        .is_some_and(|s| s.is_empty() || root.ends_with('\\') || s.starts_with('\\'))
}
fn add_root(roots: &mut Vec<String>, raw: &str) {
    if raw.trim().is_empty() {
        return;
    }
    let mut expanded = String::new();
    for (i, part) in raw.trim().split('%').enumerate() {
        if i % 2 == 0 {
            expanded.push_str(part);
        } else {
            expanded.push_str(&env::var(part).unwrap_or_else(|_| format!("%{part}%")));
        }
    }
    let Ok(path) = normalize(&expanded) else {
        return;
    };
    if !Path::new(&path).is_dir() || roots.iter().any(|r| within(&path, r)) {
        return;
    }
    let pos = roots
        .iter()
        .position(|r| within(r, &path))
        .unwrap_or(roots.len());
    roots.retain(|r| !within(r, &path));
    roots.insert(pos, path);
}
fn known(id: &GUID) -> Option<String> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0.cast()));
        s
    }
}
fn personal_folders() -> Vec<String> {
    let mut roots = vec![];
    for guid in [
        FOLDERID_Desktop,
        FOLDERID_Documents,
        FOLDERID_Downloads,
        FOLDERID_Pictures,
        FOLDERID_Videos,
        FOLDERID_Music,
    ] {
        if let Some(path) = known(&guid).or_else(|| {
            (guid == FOLDERID_Downloads)
                .then(|| join(&env::var("USERPROFILE").unwrap_or_default(), "Downloads"))
        }) {
            add_root(&mut roots, &path);
        }
    }
    for key in ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"] {
        if let Ok(s) = env::var(key) {
            add_root(&mut roots, &s);
        }
    }
    for guid in [FOLDERID_Programs, FOLDERID_CommonPrograms] {
        if let Some(path) = known(&guid) {
            add_root(&mut roots, &path);
        }
    }
    roots
}
pub fn resolve_roots(settings: &SearchSettings) -> Vec<String> {
    let mut roots = vec![];
    if !settings.custom_roots.is_empty() {
        for path in &settings.custom_roots {
            add_root(&mut roots, path);
        }
    } else {
        roots = personal_folders();
        let system = env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        let drives = unsafe { GetLogicalDrives() };
        for i in 0..26u8 {
            let drive = format!("{}:\\", (b'A' + i) as char);
            if drives & (1 << i) == 0 || drive[..2].eq_ignore_ascii_case(&system) {
                continue;
            }
            let wide: Vec<u16> = drive.encode_utf16().chain([0]).collect();
            if unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) } == 3 {
                add_root(&mut roots, &drive);
            }
        }
        roots.sort_by_key(|p| Path::new(p).parent().is_none());
    }
    roots.retain(|p| can_scan_root(p, settings));
    roots
}

pub struct LocalDirEntry {
    pub name: String,
    pub full_path: String,
    pub is_directory: bool,
    pub modified_utc: DateTime<Utc>,
}
struct Listing {
    handle: HANDLE,
    data: WIN32_FIND_DATAW,
}
impl Drop for Listing {
    fn drop(&mut self) {
        unsafe {
            let _ = FindClose(self.handle);
        }
    }
}
impl Listing {
    fn open(pattern: &str) -> Option<Self> {
        let wide: Vec<u16> = pattern.encode_utf16().chain([0]).collect();
        let mut data = WIN32_FIND_DATAW::default();
        let mut first = |flags| unsafe {
            FindFirstFileExW(
                PCWSTR(wide.as_ptr()),
                FindExInfoBasic,
                std::ptr::addr_of_mut!(data).cast(),
                FindExSearchNameMatch,
                None,
                flags,
            )
        };
        let handle = match first(FIND_FIRST_EX_LARGE_FETCH) {
            Err(e) if e.code() == E_INVALIDARG => first(FIND_FIRST_EX_FLAGS(0)).ok()?,
            result => result.ok()?,
        };
        Some(Self { handle, data })
    }
    fn advance(&mut self) -> bool {
        unsafe { FindNextFileW(self.handle, &mut self.data).is_ok() }
    }
    fn name(&self) -> String {
        let s = &self.data.cFileName;
        String::from_utf16_lossy(&s[..s.iter().position(|&c| c == 0).unwrap_or(s.len())])
    }
    fn directory(&self) -> bool {
        self.data.dwFileAttributes & 16 != 0
    }
    fn modified(&self) -> DateTime<Utc> {
        let t = self.data.ftLastWriteTime;
        let ticks = (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        DateTime::from_timestamp(
            (ticks / 10000000) as i64 - 11644473600,
            (ticks % 10000000) as u32 * 100,
        )
        .unwrap_or(DateTime::<Utc>::MIN_UTC)
    }
    fn visible(&self, name: &str, show_hidden: bool) -> bool {
        !matches!(name, "." | "..") && (show_hidden || self.data.dwFileAttributes & 2 == 0)
    }
    fn include(&self, name: &str, s: &SearchSettings) -> bool {
        self.visible(name, s.show_hidden)
            && !(self.data.dwFileAttributes & 1024 != 0
                && matches!(self.data.dwReserved0, 0xa000000c | 0xa0000003))
            && !(self.directory() && s.is_excluded_directory(name))
    }
}
fn read_info(path: &str, s: &SearchSettings) -> Option<(bool, DateTime<Utc>)> {
    if Path::new(path).parent().is_none() {
        return Some((true, DateTime::<Utc>::MIN_UTC));
    }
    let item = Listing::open(path)?;
    item.include(&item.name(), s)
        .then(|| (item.directory(), item.modified()))
}
pub fn can_scan_root(path: &str, s: &SearchSettings) -> bool {
    read_info(path, s).is_some_and(|v| v.0)
}
fn parents_included(root: &str, path: &str, s: &SearchSettings) -> bool {
    within(path, root)
        && Path::new(path)
            .ancestors()
            .skip(1)
            .filter_map(Path::to_str)
            .take_while(|p| p.len() > root.len())
            .all(|p| can_scan_root(p, s))
}
pub fn list_direct_entries(dir: &str, show_hidden: bool) -> Vec<LocalDirEntry> {
    let mut result = vec![];
    let Ok(dir) = normalize(dir) else {
        return result;
    };
    if let Some(mut it) = Listing::open(&join(&dir, "*")) {
        loop {
            let name = it.name();
            if it.visible(&name, show_hidden) {
                result.push(LocalDirEntry {
                    full_path: join(&dir, &name),
                    name,
                    is_directory: it.directory(),
                    modified_utc: it.modified(),
                });
            }
            if !it.advance() {
                break;
            }
        }
    }
    result
}

struct Walk {
    root: i32,
    personal: bool,
    pending: VecDeque<i32>,
    deep: VecDeque<i32>,
    current: Option<(i32, Listing)>,
    visited: usize,
}
impl Walk {
    fn new(root: i32, personal: bool) -> Self {
        Self {
            root,
            personal,
            pending: VecDeque::from([root]),
            deep: VecDeque::new(),
            current: None,
            visited: 0,
        }
    }
}
pub(super) fn check_cancel(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::new(ErrorKind::Interrupted, "操作已取消"));
    }
    Ok(())
}
fn at_limit(index: &CompactFileIndex, s: &SearchSettings) -> bool {
    s.max_indexed_files > 0 && index.files >= s.max_indexed_files as usize
}
fn run(
    index: &mut CompactFileIndex,
    s: &SearchSettings,
    mut active: VecDeque<Walk>,
    owners: &HashSet<i32>,
    cancel: &AtomicBool,
    mut progress: impl FnMut(&CompactFileIndex),
) -> io::Result<bool> {
    let budget = if s.max_indexed_files > 0 && !owners.is_empty() {
        (s.max_indexed_files as usize / owners.len()).max(1)
    } else {
        usize::MAX
    };
    let mut deep = VecDeque::new();
    // 每轮限制目录数、条目数和文件数。暂停时保留枚举句柄，取消时自动关闭。
    for _ in 0..2 {
        while let Some(mut walk) = active.pop_front() {
            let (mut dirs, mut entries, mut files) = (0, 0, 0);
            loop {
                check_cancel(cancel)?;
                if walk.current.is_none() {
                    let Some(parent) = walk.pending.pop_front() else {
                        if !walk.deep.is_empty() {
                            walk.pending = std::mem::take(&mut walk.deep);
                            walk.personal = true;
                            deep.push_back(walk);
                        }
                        break;
                    };
                    walk.current = Listing::open(&join(&index.get_full_path(parent), "*"))
                        .map(|it| (parent, it));
                }
                if let Some((parent, it)) = walk.current.as_mut() {
                    if entries >= 4096 || (!it.directory() && files >= budget) {
                        active.push_back(walk);
                        break;
                    }
                    entries += 1;
                    let name = it.name();
                    if it.include(&name, s) {
                        if !it.directory() {
                            if at_limit(index, s) && index.file(*parent, &name).is_none() {
                                return Ok(true);
                            }
                            files += 1;
                        }
                        let id = index.add_entry(*parent, &name, it.directory(), it.modified())?;
                        if it.directory() && !owners.contains(&id) {
                            if walk.personal || *parent == walk.root {
                                walk.pending.push_back(id);
                            } else {
                                walk.deep.push_back(id);
                            }
                        }
                        walk.visited += 1;
                        if walk.visited % 256 == 0 {
                            progress(index);
                        }
                    }
                    if it.advance() {
                        continue;
                    }
                    walk.current = None;
                }
                dirs += 1;
                if dirs == 64 {
                    active.push_back(walk);
                    break;
                }
            }
        }
        active = std::mem::take(&mut deep);
    }
    Ok(false)
}
pub fn scan_with_progress(
    roots: &[String],
    s: &SearchSettings,
    cancel: &AtomicBool,
    progress: impl FnMut(&CompactFileIndex),
) -> io::Result<(CompactFileIndex, bool)> {
    check_cancel(cancel)?;
    let mut index = CompactFileIndex::default();
    if !s.enabled {
        return Ok((index, false));
    }
    let mut owners = HashSet::new();
    let mut active = VecDeque::new();
    let auto = s.custom_roots.is_empty();
    let mut preferred = None;
    for raw in roots {
        check_cancel(cancel)?;
        if raw.trim().is_empty() {
            continue;
        }
        let root = normalize(raw)?;
        let Some((true, date)) = read_info(&root, s) else {
            continue;
        };
        let id = index.add_entry(-1, &root, true, date)?;
        if !owners.insert(id) {
            continue;
        }
        let drive = Path::new(&root).parent().is_none();
        active.push_back(Walk::new(id, auto && !drive));
        if auto && drive {
            for path in preferred.get_or_insert_with(personal_folders).iter() {
                check_cancel(cancel)?;
                if !parents_included(&root, path, s) {
                    continue;
                }
                if let Some((true, date)) = read_info(path, s) {
                    let folder = index.add_path(path, true, date)?;
                    if owners.insert(folder) {
                        active.push_back(Walk::new(folder, true));
                    }
                }
            }
        }
    }
    active.make_contiguous().sort_by_key(|w| !w.personal);
    let truncated = run(&mut index, s, active, &owners, cancel, progress)?;
    Ok((index, truncated))
}
pub fn scan(roots: &[String], s: &SearchSettings) -> io::Result<CompactFileIndex> {
    scan_with_progress(roots, s, &AtomicBool::new(false), |_| {}).map(|v| v.0)
}
pub fn apply_change(
    index: &mut CompactFileIndex,
    root: &str,
    old: Option<&str>,
    path: Option<&str>,
    s: &SearchSettings,
    cancel: &AtomicBool,
) -> io::Result<bool> {
    check_cancel(cancel)?;
    let Some((path, (dir, date))) = path
        .filter(|p| parents_included(root, p, s))
        .and_then(|p| read_info(p, s).map(|v| (p, v)))
    else {
        if let Some(src) = old {
            index.mark_deleted(src);
        }
        return Ok(false);
    };
    if let Some(src) = old {
        if index.rename_entry(src, path) {
            if !dir {
                return Ok(false);
            }
        } else {
            index.mark_deleted(src);
        }
    }
    if !dir
        && at_limit(index, s)
        && !index
            .find(path)
            .is_some_and(|id| !index.entry(id).directory())
    {
        return Ok(true);
    }
    let id = index.add_path(path, dir, date)?;
    if !dir {
        return Ok(false);
    }
    run(
        index,
        s,
        VecDeque::from([Walk::new(id, true)]),
        &HashSet::new(),
        cancel,
        |_| {},
    )
}
