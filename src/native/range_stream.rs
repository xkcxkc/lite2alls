use crate::core::file_types::FileTypeClassifier;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

pub const RANGE_LIMIT: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct RangeResponse {
    pub status: u16,
    pub headers: String,
    pub content_type: String,
    pub data: Vec<u8>,
    pub total_length: u64,
    pub is_paged_full: bool,
    pub paged_ticket: Option<String>,
}

#[derive(Debug, Clone)]
struct Ticket {
    token: String,
    path: PathBuf,
}

#[derive(Clone, Default)]
pub struct RangeFileStreamer {
    current: Arc<RwLock<Option<Ticket>>>,
}

static TOKEN_SEQ: AtomicU64 = AtomicU64::new(0);

impl RangeFileStreamer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn revoke(&self) {
        if let Ok(mut guard) = self.current.write() {
            *guard = None;
        }
    }

    pub fn issue(&self, path: impl AsRef<Path>) -> io::Result<String> {
        let full = std::fs::canonicalize(path.as_ref())
            .or_else(|_| -> io::Result<PathBuf> {
                let p = path.as_ref();
                if p.is_absolute() {
                    Ok(p.to_path_buf())
                } else {
                    std::env::current_dir().map(|cwd| cwd.join(p))
                }
            })?;
        // Strip Windows verbatim prefix \\?\ for friendlier paths if normal ASCII/Unicode drive path
        let clean = {
            let s = full.to_string_lossy();
            if let Some(rest) = s.strip_prefix(r"\\?\") {
                if rest.len() >= 3 && rest.as_bytes()[1] == b':' {
                    PathBuf::from(rest)
                } else {
                    full
                }
            } else {
                full
            }
        };
        if !clean.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("预览文件不存在: {}", clean.display()),
            ));
        }
        let mut hasher = Sha256::new();
        hasher.update(std::process::id().to_le_bytes());
        hasher.update(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
                .to_le_bytes(),
        );
        hasher.update(TOKEN_SEQ.fetch_add(1, Ordering::Relaxed).to_le_bytes());
        hasher.update(clean.to_string_lossy().as_bytes());
        let token = format!("{:X}", hasher.finalize())[..48].to_string();
        if let Ok(mut guard) = self.current.write() {
            *guard = Some(Ticket {
                token: token.clone(),
                path: clean,
            });
        }
        Ok(token)
    }

    pub fn resolve(&self, token: &str) -> Option<PathBuf> {
        let guard = self.current.read().ok()?;
        let t = guard.as_ref()?;
        if t.token == token && t.path.is_file() {
            Some(t.path.clone())
        } else {
            None
        }
    }

    pub fn read(&self, token: &str, range: Option<&str>) -> Option<RangeResponse> {
        let ticket = {
            let guard = self.current.read().ok()?;
            guard.clone()?
        };
        if ticket.token != token || !ticket.path.is_file() {
            return None;
        }
        let mut file = File::open(&ticket.path).ok()?;
        let length = file.metadata().ok()?.len();
        let mime = FileTypeClassifier::get_mime_type(&ticket.path).to_string();
        if range.is_none_or(|r| r.trim().is_empty()) && length > RANGE_LIMIT {
            let headers = format!(
                "Content-Type: {mime}\r\nAccept-Ranges: bytes\r\nCache-Control: no-store\r\nContent-Length: {length}\r\n"
            );
            return Some(RangeResponse {
                status: 200,
                headers,
                content_type: mime,
                data: Vec::new(),
                total_length: length,
                is_paged_full: true,
                paged_ticket: Some(ticket.token),
            });
        }
        let resp = Self::slice_reader(&mut file, length, &mime, range).ok()?;
        let still_valid = self
            .current
            .read()
            .ok()
            .and_then(|g| g.as_ref().map(|t| t.token == ticket.token))
            .unwrap_or(false);
        if still_valid {
            Some(resp)
        } else {
            None
        }
    }

    pub fn read_page(&self, token: &str, offset: u64, max_bytes: usize) -> Option<Vec<u8>> {
        let ticket = {
            let guard = self.current.read().ok()?;
            guard.clone()?
        };
        if ticket.token != token || !ticket.path.is_file() {
            return None;
        }
        let mut file = File::open(&ticket.path).ok()?;
        let length = file.metadata().ok()?.len();
        if offset >= length {
            return Some(Vec::new());
        }
        let count = (length - offset).min(max_bytes as u64).min(RANGE_LIMIT) as usize;
        file.seek(SeekFrom::Start(offset)).ok()?;
        let mut buf = vec![0u8; count];
        let mut used = 0usize;
        while used < count {
            let n = file.read(&mut buf[used..]).ok()?;
            if n == 0 {
                break;
            }
            used += n;
        }
        buf.truncate(used);
        let still_valid = self
            .current
            .read()
            .ok()
            .and_then(|g| g.as_ref().map(|t| t.token == ticket.token))
            .unwrap_or(false);
        if still_valid {
            Some(buf)
        } else {
            None
        }
    }

    pub fn read_all_for_token(&self, token: &str, hard_cap: u64) -> Option<(String, Vec<u8>)> {
        let path = self.resolve(token)?;
        let mut file = File::open(&path).ok()?;
        let len = file.metadata().ok()?.len();
        if len > hard_cap {
            return None;
        }
        let mime = FileTypeClassifier::get_mime_type(&path).to_string();
        let mut data = Vec::with_capacity(len as usize);
        file.read_to_end(&mut data).ok()?;
        Some((mime, data))
    }

    fn parse_range(range: &str, length: u64) -> Option<(u64, u64)> {
        let value = range.trim();
        if length == 0 {
            return None;
        }
        let rest = value
            .strip_prefix("bytes=")
            .or_else(|| value.strip_prefix("BYTES="))?;
        let trimmed = rest.trim();
        let (start_s, end_s) = trimmed.split_once('-')?;
        if end_s.contains('-') {
            return None;
        }
        if start_s.is_empty() {
            let count: u64 = end_s.parse().ok()?;
            if count == 0 {
                return None;
            }
            let first = length.saturating_sub(count);
            return Some((first, length - 1));
        }
        let first: u64 = start_s.parse().ok()?;
        if first >= length {
            return None;
        }
        let mut last = length - 1;
        if !end_s.is_empty() {
            let end: u64 = end_s.parse().ok()?;
            if end < first {
                return None;
            }
            last = last.min(end);
        }
        Some((first, last))
    }

    pub fn slice_reader<R: Read + Seek>(
        source: &mut R,
        length: u64,
        mime: &str,
        range: Option<&str>,
    ) -> io::Result<RangeResponse> {
        let base_headers = format!(
            "Content-Type: {mime}\r\nAccept-Ranges: bytes\r\nCache-Control: no-store\r\n"
        );
        let range_trimmed = range.map(str::trim).filter(|s| !s.is_empty());
        let mut partial = range_trimmed.is_some();
        let (first, last) = if let Some(r) = range_trimmed {
            match Self::parse_range(r, length) {
                Some(pair) => pair,
                None => {
                    let headers = format!(
                        "{base_headers}Content-Range: bytes */{length}\r\nContent-Length: 0\r\n"
                    );
                    return Ok(RangeResponse {
                        status: 416,
                        headers,
                        content_type: mime.to_string(),
                        data: Vec::new(),
                        total_length: length,
                        is_paged_full: false,
                        paged_ticket: None,
                    });
                }
            }
        } else {
            (0, length.saturating_sub(1))
        };

        let size = if length == 0 {
            0usize
        } else {
            (last - first + 1).min(RANGE_LIMIT) as usize
        };
        let mut data = vec![0u8; size];
        if size > 0 {
            source.seek(SeekFrom::Start(first))?;
            source.read_exact(&mut data)?;
        }
        partial |= (size as u64) < length;
        let mut headers = base_headers;
        if partial {
            let end = if size == 0 {
                first
            } else {
                first + size as u64 - 1
            };
            headers.push_str(&format!("Content-Range: bytes {first}-{end}/{length}\r\n"));
        }
        headers.push_str(&format!("Content-Length: {size}\r\n"));
        Ok(RangeResponse {
            status: if partial { 206 } else { 200 },
            headers,
            content_type: mime.to_string(),
            data,
            total_length: length,
            is_paged_full: false,
            paged_ticket: None,
        })
    }
}
