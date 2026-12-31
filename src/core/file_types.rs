use super::models::GlassSettings;
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::{
    cmp::Ordering,
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
};

const BINARY: &str = "application/octet-stream";

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct PreviewMetadata {
    pub kind: &'static str,
    pub language: &'static str,
    pub extension: String,
    pub name: String,
    pub full_path: PathBuf,
    pub mime_type: &'static str,
    pub size: u64,
    pub modified_utc: Option<DateTime<Utc>>,
}

pub struct PreviewKind;
impl PreviewKind {
    pub const IMAGE: &'static str = "Image";
    pub const PDF: &'static str = "Pdf";
    pub const MARKDOWN: &'static str = "Markdown";
    pub const HTML: &'static str = "Html";
    pub const TEXT_CODE: &'static str = "TextCode";
    pub const WORD_DOCX: &'static str = "WordDocx";
    pub const OFFICE_NATIVE: &'static str = "OfficeNative";
    pub const VIDEO: &'static str = "Video";
    pub const AUDIO: &'static str = "Audio";
    pub const FOLDER: &'static str = "Folder";
    pub const CAD: &'static str = "Cad";
    pub const INFO_ONLY: &'static str = "InfoOnly";
}

fn file_name(path: &Path) -> String {
    path.to_string_lossy()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_owned()
}

// 兼容 .gitignore、.env 等只有扩展名的文件。
fn extension(name: &str) -> String {
    name.rfind('.')
        .filter(|&i| i + 1 < name.len())
        .map(|i| name[i..].to_ascii_lowercase())
        .unwrap_or_default()
}

fn file_kind(name: &str, ext: &str) -> (&'static str, &'static str) {
    match name.to_ascii_lowercase().as_str() {
        "dockerfile" => return ("TextCode", "dockerfile"),
        "makefile" => return ("TextCode", "makefile"),
        "license" | "readme" => return ("TextCode", "plaintext"),
        "cmakelists.txt" => return ("TextCode", "cmake"),
        _ => {}
    }
    match ext {
        ".png" | ".jpg" | ".jpeg" | ".webp" | ".gif" | ".bmp" | ".ico" | ".svg" | ".tif"
        | ".tiff" | ".jfif" | ".avif" => ("Image", ""),
        ".pdf" => ("Pdf", ""),
        ".dwg" => ("Cad", ""),
        ".dxf" => ("Cad", "plaintext"),
        ".md" | ".markdown" | ".mdown" => ("Markdown", "markdown"),
        ".docx" => ("WordDocx", ""),
        ".xlsx" | ".xls" | ".xlsm" | ".xlsb" | ".pptx" | ".ppt" | ".pptm" | ".doc" => {
            ("OfficeNative", "")
        }
        ".mp4" | ".m4v" | ".webm" | ".mov" | ".mkv" => ("Video", ""),
        ".mp3" | ".wav" | ".flac" | ".ogg" | ".m4a" | ".aac" | ".wma" => ("Audio", ""),
        ".html" | ".htm" | ".xhtml" => ("Html", "html"),
        _ => {
            let language = match ext {
                ".txt" | ".log" | ".gitignore" => "plaintext",
                ".ini" | ".cfg" | ".conf" | ".env" | ".editorconfig" => "ini",
                ".json" | ".jsonc" => "json",
                ".yaml" | ".yml" => "yaml",
                ".cs" => "csharp",
                ".py" => "python",
                ".js" | ".mjs" | ".cjs" | ".jsx" => "javascript",
                ".ts" | ".tsx" => "typescript",
                ".rs" => "rust",
                ".kt" => "kotlin",
                ".c" | ".h" => "c",
                ".cpp" | ".hpp" | ".cc" => "cpp",
                ".sh" | ".bash" => "bash",
                ".ps1" | ".psm1" => "powershell",
                ".bat" | ".cmd" => "batch",
                ".rb" => "ruby",
                _ => {
                    const LANGS: &[&str] = &[
                        "xml",
                        "toml",
                        "csv",
                        "tsv",
                        "go",
                        "java",
                        "css",
                        "scss",
                        "less",
                        "sql",
                        "lua",
                        "php",
                        "swift",
                        "dart",
                        "vue",
                        "svelte",
                        "cmake",
                        "gradle",
                        "tex",
                        "properties",
                    ];
                    let Some(language) = LANGS
                        .iter()
                        .copied()
                        .find(|&lang| ext.strip_prefix('.') == Some(lang))
                    else {
                        return ("InfoOnly", "");
                    };
                    language
                }
            };
            ("TextCode", language)
        }
    }
}

fn mime(ext: &str, kind: &str) -> &'static str {
    match ext {
        ".png" => "image/png",
        ".jpg" | ".jpeg" | ".jfif" => "image/jpeg",
        ".webp" => "image/webp",
        ".gif" => "image/gif",
        ".bmp" => "image/bmp",
        ".ico" => "image/x-icon",
        ".svg" => "image/svg+xml",
        ".tif" | ".tiff" => "image/tiff",
        ".avif" => "image/avif",
        ".pdf" => "application/pdf",
        ".dwg" => "image/vnd.dwg",
        ".dxf" => "application/dxf",
        ".md" | ".markdown" | ".mdown" => "text/markdown",
        ".csv" => "text/csv",
        ".tsv" => "text/tab-separated-values",
        ".json" => "application/json",
        ".xml" => "application/xml",
        ".htm" | ".html" | ".xhtml" => "text/html",
        ".css" => "text/css",
        ".mjs" | ".js" | ".cjs" => "text/javascript",
        ".docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        ".xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        ".pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        ".xlsm" => "application/vnd.ms-excel.sheet.macroEnabled.12",
        ".xlsb" => "application/vnd.ms-excel.sheet.binary.macroEnabled.12",
        ".pptm" => "application/vnd.ms-powerpoint.presentation.macroEnabled.12",
        ".doc" => "application/msword",
        ".xls" => "application/vnd.ms-excel",
        ".ppt" => "application/vnd.ms-powerpoint",
        ".mp4" | ".m4v" => "video/mp4",
        ".webm" => "video/webm",
        ".mov" => "video/quicktime",
        ".mkv" => "video/x-matroska",
        ".mp3" => "audio/mpeg",
        ".wav" => "audio/wav",
        ".flac" => "audio/flac",
        ".ogg" => "audio/ogg",
        ".m4a" => "audio/mp4",
        ".aac" => "audio/aac",
        ".wma" => "audio/x-ms-wma",
        _ if kind == "TextCode" => "text/plain",
        _ => BINARY,
    }
}

pub fn get_mime_type(path: impl AsRef<Path>) -> &'static str {
    let name = file_name(path.as_ref());
    let ext = extension(&name);
    mime(&ext, file_kind(&name, &ext).0)
}

pub fn classify(path: impl AsRef<Path>) -> PreviewMetadata {
    let path = path.as_ref();
    let name = file_name(path);
    let extension = extension(&name);
    let (kind, language) = if path.is_dir() {
        ("Folder", "")
    } else {
        file_kind(&name, &extension)
    };
    let mime_type = if kind == "Folder" {
        BINARY
    } else {
        mime(&extension, kind)
    };
    PreviewMetadata {
        kind,
        language,
        extension,
        name,
        full_path: path.to_owned(),
        mime_type,
        size: 0,
        modified_utc: None,
    }
}

pub struct FileTypeClassifier;
impl FileTypeClassifier {
    pub fn classify(path: impl AsRef<Path>) -> PreviewMetadata {
        classify(path)
    }
    pub fn get_mime_type(path: impl AsRef<Path>) -> &'static str {
        get_mime_type(path)
    }
}

pub struct WindowSizePlanner;
impl WindowSizePlanner {
    pub const MIN_LOGICAL_WIDTH: i32 = 480;
    pub const MIN_LOGICAL_HEIGHT: i32 = 360;

    #[cfg(windows)]
    pub fn try_read_image_dimensions(path: impl AsRef<Path>) -> Option<(i32, i32)> {
        use windows::{core::HSTRING, Win32::Graphics::GdiPlus as gdip};
        let path = path.as_ref();
        if !path.is_file() {
            return None;
        }
        let filename = HSTRING::from(path.as_os_str());
        let input = gdip::GdiplusStartupInput {
            GdiplusVersion: 1,
            ..Default::default()
        };
        let mut token = 0;
        let mut image = std::ptr::null_mut();
        let (mut w, mut h) = (0, 0);
        // 只在初始化成功后加载，确保每次成功加载的图像都在关闭 GDI+ 前释放。
        unsafe {
            if gdip::GdiplusStartup(&mut token, &input, std::ptr::null_mut()) != gdip::Ok {
                return None;
            }
            let size = if gdip::GdipLoadImageFromFile(&filename, &mut image) == gdip::Ok
                && !image.is_null()
            {
                let valid = gdip::GdipGetImageWidth(image, &mut w) == gdip::Ok
                    && gdip::GdipGetImageHeight(image, &mut h) == gdip::Ok
                    && w > 0
                    && h > 0;
                gdip::GdipDisposeImage(image);
                valid.then_some((w as i32, h as i32))
            } else {
                None
            };
            gdip::GdiplusShutdown(token);
            size
        }
    }

    pub fn compute_size(
        kind: &str,
        media_w: i32,
        media_h: i32,
        area: (i32, i32),
        dpi_scale: f64,
        glass: Option<&GlassSettings>,
        auto_size: bool,
    ) -> (i32, i32) {
        let scale = if dpi_scale > 0.25 && dpi_scale < 8. {
            dpi_scale
        } else {
            1.
        };
        let logical = |pixels: i32, fallback: f64| {
            if pixels > 0 {
                (f64::from(pixels) / scale).floor()
            } else {
                fallback
            }
        };
        let w = logical(area.0, 1920.);
        let h = logical(area.1, 1040.);
        let max_w = Self::MIN_LOGICAL_WIDTH.max((w * 0.94).floor() as i32);
        let max_h = Self::MIN_LOGICAL_HEIGHT.max((h * 0.94).floor() as i32);
        let fallback = glass
            .map(|g| (g.peek_width, g.peek_height))
            .unwrap_or((960, 680));
        let round = |x: f64| x.round_ties_even() as i32;
        let (width, height) = match kind {
            _ if !auto_size => fallback,
            "Image" if media_w > 0 && media_h > 0 => {
                let (mw, mh) = (f64::from(media_w), f64::from(media_h));
                let cap_w = (w * 0.72).max(520.) - 24.;
                let cap_h = (h * 0.76).max(420.) - 52. - 24.;
                let fit = 1f64.min(cap_w / mw).min(cap_h / mh);
                (
                    520.max(round(mw * fit).saturating_add(24)),
                    420.max(round(mh * fit).saturating_add(76)),
                )
            }
            "Image" => (920.min(round(w * 0.56)), 680.min(round(h * 0.65))),
            "Pdf" => {
                let height = 1160.min(round(h * 0.88));
                (round(f64::from(height) * 0.82).clamp(900, 1160), height)
            }
            "WordDocx" => {
                let height = 1080.min(round(h * 0.84));
                (round(f64::from(height) * 0.88).clamp(900, 1140), height)
            }
            "Cad" => (1160.min(round(w * 0.68)), 820.min(round(h * 0.76))),
            "OfficeNative" => (1360.min(round(w * 0.72)), 960.min(round(h * 0.80))),
            "Html" | "Markdown" | "TextCode" | "Folder" => {
                (1040.min(round(w * 0.62)), 760.min(round(h * 0.72)))
            }
            "Video" => (1000.min(round(w * 0.60)), 620.min(round(h * 0.58))),
            "Audio" => (540, 470),
            "InfoOnly" => (660, 560),
            _ => fallback,
        };
        (
            width.clamp(Self::MIN_LOGICAL_WIDTH, max_w),
            height.clamp(Self::MIN_LOGICAL_HEIGHT, max_h),
        )
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct SiblingNavInfo {
    pub index: usize,
    pub total: usize,
    pub can_prev: bool,
    pub can_next: bool,
    pub directory: Option<PathBuf>,
}

type NameComparer = fn(&str, &str) -> Ordering;

pub struct SiblingNavigator {
    comparer: NameComparer,
    files: Vec<PathBuf>,
    directory_mode: bool,
    custom_order: bool,
    current_dir: Option<PathBuf>,
    current_index: Option<usize>,
}

impl Default for SiblingNavigator {
    fn default() -> Self {
        Self::new(None)
    }
}

fn normalize(path: &Path, directory: bool) -> Option<PathBuf> {
    if path.as_os_str().is_empty() || path.to_string_lossy().trim().is_empty() {
        return None;
    }
    let mut full = std::path::absolute(path).ok()?;
    if directory && full.parent().is_some() {
        // 保留驱动器和共享根路径的分隔符，其他目录统一去掉尾部分隔符。
        if let Some(name) = full.file_name() {
            full = full.with_file_name(name);
        }
    }
    Some(full)
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy().to_uppercase()
}

fn has_kind(path: &Path, directory: bool) -> bool {
    if directory {
        path.is_dir()
    } else {
        path.is_file()
    }
}

#[cfg(windows)]
fn attributes(meta: &fs::Metadata) -> u32 {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes()
}

#[cfg(not(windows))]
fn attributes(meta: &fs::Metadata) -> u32 {
    if meta.is_symlink() {
        0x400
    } else {
        0
    }
}

fn hidden_or_system(meta: &fs::Metadata) -> bool {
    attributes(meta) & (0x02 | 0x04) != 0
}
fn is_link(meta: &fs::Metadata) -> bool {
    attributes(meta) & 0x400 != 0
}
fn is_directory(meta: &fs::Metadata) -> bool {
    meta.is_dir() || attributes(meta) & 0x10 != 0
}

fn ordinal(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

fn insensitive(a: &str, b: &str) -> Ordering {
    ordinal(&a.to_uppercase(), &b.to_uppercase())
}

fn number_span(s: &str) -> (&str, &str) {
    let size = s.bytes().take_while(u8::is_ascii_digit).count();
    s.split_at(size)
}

impl SiblingNavigator {
    pub fn new(comparer: Option<NameComparer>) -> Self {
        Self {
            comparer: comparer.unwrap_or(Self::natural_compare),
            files: Vec::new(),
            directory_mode: false,
            custom_order: false,
            current_dir: None,
            current_index: None,
        }
    }

    pub fn natural_compare(mut a: &str, mut b: &str) -> Ordering {
        while let (Some(ca), Some(cb)) = (a.chars().next(), b.chars().next()) {
            let cmp = if ca.is_ascii_digit() && cb.is_ascii_digit() {
                // 不将数字段转换为整数，避免长文件名溢出；数值相等时短数字段优先。
                let (na, ra) = number_span(a);
                let (nb, rb) = number_span(b);
                let (sa, sb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                a = ra;
                b = rb;
                sa.len()
                    .cmp(&sb.len())
                    .then_with(|| sa.cmp(sb))
                    .then_with(|| na.len().cmp(&nb.len()))
            } else {
                let (ha, ra) = a.split_at(ca.len_utf8());
                let (hb, rb) = b.split_at(cb.len_utf8());
                a = ra;
                b = rb;
                if ca.is_ascii() && cb.is_ascii() {
                    ca.to_ascii_uppercase().cmp(&cb.to_ascii_uppercase())
                } else {
                    insensitive(ha, hb)
                }
            };
            if !cmp.is_eq() {
                return cmp;
            }
        }
        a.len().cmp(&b.len())
    }

    pub fn current(&self) -> Option<SiblingNavInfo> {
        let index = self.current_index?;
        let total = self.files.len();
        (index < total).then(|| SiblingNavInfo {
            index,
            total,
            can_prev: index > 0,
            can_next: index + 1 < total,
            directory: self.current_dir.clone(),
        })
    }

    pub fn clear(&mut self) {
        *self = Self::new(Some(self.comparer));
    }

    pub fn is_custom_order(&self) -> bool {
        self.custom_order
    }

    pub fn sync_with_ordered_paths(
        &mut self,
        current: impl AsRef<Path>,
        directory: bool,
        ordered: &[&Path],
    ) -> Option<SiblingNavInfo> {
        self.clear();
        let full = normalize(current.as_ref(), directory)?;
        let selected = path_key(&full);
        let mut seen = HashSet::new();
        for path in ordered {
            if !path.has_root() {
                continue;
            }
            let Some(p) = normalize(path, directory) else {
                continue;
            };
            let key = path_key(&p);
            let active = key == selected;
            if !seen.insert(key) || !has_kind(&p, directory) {
                continue;
            }
            if active {
                self.current_index = Some(self.files.len());
            } else if !directory && file_name(&p).starts_with("~$") {
                continue;
            }
            self.files.push(p);
        }
        if self.current_index.is_none() {
            return self.sync(&full, directory);
        }
        self.directory_mode = directory;
        self.current_dir = full.parent().map(Path::to_owned);
        self.custom_order = true;
        self.current()
    }

    pub fn try_select_existing(
        &mut self,
        path: impl AsRef<Path>,
        directory: bool,
    ) -> Option<SiblingNavInfo> {
        if !self.custom_order || self.directory_mode != directory {
            return None;
        }
        let selected = path_key(&normalize(path.as_ref(), directory)?);
        let index = self.files.iter().position(|p| path_key(p) == selected)?;
        self.current_index = Some(index);
        self.current()
    }

    pub fn sync_to_file(&mut self, path: impl AsRef<Path>) -> Option<SiblingNavInfo> {
        self.sync(path.as_ref(), false)
    }

    pub fn sync_to_directory(&mut self, path: impl AsRef<Path>) -> Option<SiblingNavInfo> {
        self.sync(path.as_ref(), true)
    }

    fn sync(&mut self, path: &Path, directory: bool) -> Option<SiblingNavInfo> {
        self.clear();
        let full = normalize(path, directory)?;
        let parent = full.parent().filter(|p| p.is_dir())?;
        let selected = path_key(&full);
        let enumerate = || -> io::Result<Vec<PathBuf>> {
            let mut paths = Vec::new();
            for entry in fs::read_dir(parent)? {
                let entry = entry?;
                let meta = entry.metadata()?;
                if is_directory(&meta) != directory {
                    continue;
                }
                let p = entry.path();
                if path_key(&p) != selected {
                    if hidden_or_system(&meta) {
                        continue;
                    }
                    if !directory {
                        let name = file_name(&p);
                        if name.starts_with("~$")
                            || name.eq_ignore_ascii_case("desktop.ini")
                            || name.eq_ignore_ascii_case("thumbs.db")
                        {
                            continue;
                        }
                    }
                }
                paths.push(p);
            }
            Ok(paths)
        };
        self.files = enumerate().unwrap_or_else(|_| vec![full.clone()]);
        if !directory && !self.files.iter().any(|p| path_key(p) == selected) && full.is_file() {
            self.files.push(full.clone());
        }
        self.files.sort_by(|a, b| {
            (self.comparer)(&file_name(a), &file_name(b))
                .then_with(|| ordinal(&path_key(a), &path_key(b)))
        });
        self.current_dir = Some(parent.to_owned());
        self.directory_mode = directory;
        self.current_index = self.files.iter().position(|p| path_key(p) == selected);
        self.current()
    }

    pub fn step(&mut self, delta: i32) -> Option<PathBuf> {
        if delta == 0 || (!self.custom_order && self.files.len() <= 1) {
            return None;
        }
        let mut index = self.current_index?;
        // 删除已失效的邻项，反向删除时当前位置也需向前移动。
        while let Some(next) = index
            .checked_add_signed(delta.signum() as isize)
            .filter(|&i| i < self.files.len())
        {
            if has_kind(&self.files[next], self.directory_mode) {
                self.current_index = Some(next);
                return Some(self.files[next].clone());
            }
            self.files.remove(next);
            if next < index {
                index -= 1;
            }
        }
        self.current_index = Some(index);
        let current = self.files[index].clone();
        let exists = has_kind(&current, self.directory_mode);
        if self.custom_order {
            if !exists {
                self.files.remove(index);
                if self.files.is_empty() {
                    self.clear();
                } else {
                    self.current_index = Some(index.min(self.files.len() - 1));
                }
            }
        } else if exists {
            self.sync(&current, self.directory_mode);
        }
        None
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct FolderItemInfo {
    pub name: String,
    pub full_path: PathBuf,
    pub is_directory: bool,
    pub size: u64,
    pub modified_utc: DateTime<Utc>,
}

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct FolderListing {
    pub items: Vec<FolderItemInfo>,
    pub total_direct_items: usize,
    pub inaccessible_count: usize,
    pub truncated: bool,
}

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct FolderStats {
    pub total_files: usize,
    pub total_folders: usize,
    pub total_bytes: u64,
    pub inaccessible_count: usize,
    pub capped: bool,
}

pub struct FolderInspector;

fn visit(path: &Path, mut consume: impl FnMut(fs::DirEntry) -> io::Result<bool>) -> usize {
    // 不跟随目录连接、符号链接等重解析点，以免越过所选目录或循环遍历。
    match fs::symlink_metadata(path) {
        Ok(meta) if is_link(&meta) => return 0,
        Err(_) => return 1,
        _ => {}
    }
    let Ok(entries) = fs::read_dir(path) else {
        return 1;
    };
    let mut failed = 0;
    for entry in entries {
        match entry.and_then(&mut consume) {
            Ok(true) => {}
            Ok(false) => break,
            Err(_) => failed += 1,
        }
    }
    failed
}

impl FolderInspector {
    pub const DEFAULT_MAX_ITEMS: usize = 500;
    pub const DEFAULT_MAX_ENTRIES: usize = 50_000;

    pub fn inspect_direct(
        folder: impl AsRef<Path>,
        sort_by: &str,
        desc: bool,
        max_items: usize,
    ) -> FolderListing {
        let mut result = FolderListing::default();
        let sort = sort_by.to_ascii_lowercase();
        let compare = |x: &FolderItemInfo, y: &FolderItemInfo| {
            if x.is_directory != y.is_directory {
                return y.is_directory.cmp(&x.is_directory);
            }
            let order = match sort.as_str() {
                "size" => x.size.cmp(&y.size),
                "modified" => x.modified_utc.cmp(&y.modified_utc),
                _ => Ordering::Equal,
            }
            .then_with(|| insensitive(&x.name, &y.name))
            .then_with(|| ordinal(&x.name, &y.name));
            if desc {
                order.reverse()
            } else {
                order
            }
        };
        let Ok(root) = std::path::absolute(folder) else {
            result.inaccessible_count = 1;
            return result;
        };
        result.inaccessible_count = visit(&root, |entry| {
            result.total_direct_items += 1;
            if max_items == 0 {
                return Ok(true);
            }
            let meta = entry.metadata()?;
            let directory = is_directory(&meta);
            let item = FolderItemInfo {
                name: entry.file_name().to_string_lossy().into_owned(),
                full_path: entry.path(),
                is_directory: directory,
                size: if directory || is_link(&meta) {
                    0
                } else {
                    meta.len()
                },
                modified_utc: meta.modified()?.into(),
            };
            // 列表只保存排序最靠前的项目，仍统计所有可枚举项。
            if let Err(index) = result.items.binary_search_by(|x| compare(x, &item)) {
                if index < max_items {
                    if result.items.len() == max_items {
                        result.items.pop();
                    }
                    result.items.insert(index, item);
                }
            }
            Ok(true)
        });
        result.truncated = result.total_direct_items > max_items;
        result
    }

    pub fn compute_stats(
        folder: impl AsRef<Path>,
        mut cancelled: impl FnMut() -> bool,
        max_entries: usize,
    ) -> io::Result<FolderStats> {
        let mut result = FolderStats::default();
        let mut pending = vec![folder.as_ref().to_owned()];
        let mut visited = 0;
        let interrupted = || io::Error::new(io::ErrorKind::Interrupted, "目录统计已取消");
        if cancelled() {
            return Err(interrupted());
        }
        while let Some(path) = pending.pop() {
            if cancelled() {
                return Err(interrupted());
            }
            let mut stopped = false;
            result.inaccessible_count += visit(&path, |entry| {
                if cancelled() {
                    stopped = true;
                    return Ok(false);
                }
                if visited >= max_entries {
                    result.capped = true;
                    return Ok(false);
                }
                visited += 1;
                let meta = entry.metadata()?;
                if is_link(&meta) {
                    return Ok(true);
                }
                if is_directory(&meta) {
                    result.total_folders += 1;
                    pending.push(entry.path());
                } else {
                    result.total_files += 1;
                    result.total_bytes += meta.len();
                }
                Ok(true)
            });
            if stopped {
                return Err(interrupted());
            }
            if result.capped {
                break;
            }
        }
        Ok(result)
    }
}
