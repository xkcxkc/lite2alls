use crate::core::file_types::{FileTypeClassifier, PreviewKind};
use crate::core::paths::AppPaths;
use crate::core::text_reader::TextEncodingReader;
use crate::native::backdrop::BackdropCapture;
use crate::native::range_stream::{RangeFileStreamer, RANGE_LIMIT};
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const VIRTUAL_ORIGIN: &str = "https://lite2alls.local/";

pub struct ResourceResponse {
    pub status: i32,
    pub reason: &'static str,
    pub headers: String,
    pub body: Vec<u8>,
    pub file_stream_path: Option<PathBuf>,
}

impl ResourceResponse {
    fn bytes(data: Vec<u8>, content_type: &str) -> Self {
        let len = data.len();
        Self {
            status: 200,
            reason: "OK",
            headers: format!(
                "Content-Type: {content_type}\r\nContent-Length: {len}\r\nCache-Control: no-store\r\n"
            ),
            body: data,
            file_stream_path: None,
        }
    }

    pub fn not_found() -> Self {
        Self {
            status: 404,
            reason: "Not Found",
            headers: "Cache-Control: no-store\r\n".into(),
            body: Vec::new(),
            file_stream_path: None,
        }
    }
}

pub struct Lite2allsResources {
    pub files: RangeFileStreamer,
    pub capture: Arc<BackdropCapture>,
    pub web_root: PathBuf,
    pub icons_dir: PathBuf,
}

impl Lite2allsResources {
    pub fn new(paths: &AppPaths, capture: Arc<BackdropCapture>) -> Self {
        Self {
            files: RangeFileStreamer::new(),
            capture,
            web_root: resolve_web_root(),
            icons_dir: paths.icons_dir.clone(),
        }
    }

    pub fn trusted_page(url: &str, page_path: &str) -> bool {
        let origin_no_slash = VIRTUAL_ORIGIN.trim_end_matches('/');
        if !url.starts_with(origin_no_slash) {
            return false;
        }
        let rest = &url[origin_no_slash.len()..];
        let path = rest.split(['?', '#']).next().unwrap_or("");
        path == page_path || (page_path == "/index.html" && (path.is_empty() || path == "/"))
    }

    fn mime_for(path: &Path) -> &'static str {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        match ext.as_str() {
            "woff2" => "font/woff2",
            "woff" => "font/woff",
            "ttf" => "font/ttf",
            "otf" => "font/otf",
            "wasm" => "application/wasm",
            "map" => "application/json",
            "webm" => "video/webm",
            "vtt" => "text/vtt",
            "js" | "mjs" => "text/javascript; charset=utf-8",
            "css" => "text/css; charset=utf-8",
            "json" => "application/json; charset=utf-8",
            "html" | "htm" => "text/html; charset=utf-8",
            _ => FileTypeClassifier::get_mime_type(path),
        }
    }

    fn is_reparse(path: &Path) -> bool {
        fs::symlink_metadata(path)
            .map(|m| (m.file_attributes() & 0x400) != 0)
            .unwrap_or(true)
    }

    pub fn safe_path(root: &Path, relative: &str) -> Option<PathBuf> {
        if !root.is_dir() || Self::is_reparse(root) {
            return None;
        }
        let mut cur = root.to_path_buf();
        for part in relative.split('/') {
            if part.is_empty()
                || part == "."
                || part == ".."
                || part.ends_with(['.', ' '])
                || part.chars().any(|c| c.is_control() || "<>:\"|?*\\".contains(c))
            {
                return None;
            }
            cur = cur.join(part);
            if !cur.exists() || Self::is_reparse(&cur) {
                return None;
            }
        }
        cur.is_file().then_some(cur)
    }

    fn extract_query_param(query: &str, key: &str) -> Option<String> {
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                if k == key {
                    return Some(percent_decode(v));
                }
            }
        }
        None
    }

    pub fn load(&self, url: &str, method: &str, range: Option<&str>) -> ResourceResponse {
        if method != "GET" && method != "HEAD" {
            return ResourceResponse::not_found();
        }
        let Some(rest) = url.strip_prefix(VIRTUAL_ORIGIN) else {
            return ResourceResponse::not_found();
        };
        let (raw_path, query) = match rest.split_once('#').map(|(a, _)| a).unwrap_or(rest).split_once('?') {
            Some((p, q)) => (p, q),
            None => (rest.split('#').next().unwrap_or(""), ""),
        };
        let path = percent_decode(raw_path);

        let mut resp = if path == "__file" || path == "__html" {
            let Some(token) = Self::extract_query_param(query, "token") else {
                return ResourceResponse::not_found();
            };
            if path == "__html" {
                let Some(resolved) = self.files.resolve(&token) else {
                    return ResourceResponse::not_found();
                };
                if FileTypeClassifier::classify(&resolved).kind != PreviewKind::HTML {
                    return ResourceResponse::not_found();
                }
                let Ok(decoded) = TextEncodingReader::read_chunk(&resolved, 0, RANGE_LIMIT as usize) else {
                    return ResourceResponse::not_found();
                };
                if decoded.is_binary {
                    return ResourceResponse::not_found();
                }
                let mut r = ResourceResponse::bytes(decoded.text.into_bytes(), "text/html; charset=utf-8");
                r.headers.push_str(
                    "Content-Security-Policy: sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:\r\n",
                );
                r
            } else {
                let Some(slice) = self.files.read(&token, range) else {
                    return ResourceResponse::not_found();
                };
                let (body, file_stream_path) = if slice.is_paged_full {
                    if method == "HEAD" {
                        (Vec::new(), None)
                    } else {
                        (Vec::new(), self.files.resolve(&token))
                    }
                } else {
                    (slice.data, None)
                };
                let status = slice.status as i32;
                let reason = match status {
                    200 => "OK",
                    206 => "Partial Content",
                    416 => "Range Not Satisfiable",
                    _ => "Not Found",
                };
                let mut headers = slice.headers;
                headers.push_str("Content-Security-Policy: sandbox; default-src 'none'; style-src 'unsafe-inline'\r\n");
                ResourceResponse {
                    status,
                    reason,
                    headers,
                    body,
                    file_stream_path,
                }
            }
        } else if path == "__backdrop" {
            match self.capture.latest() {
                Some(snap) => ResourceResponse::bytes(snap.bmp_bytes.clone(), "image/bmp"),
                None => return ResourceResponse::not_found(),
            }
        } else {
            let file_opt = if let Some(icon_rel) = path.strip_prefix("icons/") {
                if icon_rel.len() == 20
                    && icon_rel.ends_with(".png")
                    && icon_rel[..16].bytes().all(|b| b.is_ascii_hexdigit())
                {
                    Self::safe_path(&self.icons_dir, icon_rel)
                } else {
                    None
                }
            } else {
                let rel = if path.is_empty() { "index.html" } else { &path };
                Self::safe_path(&self.web_root, rel)
            };
            let Some(file) = file_opt else {
                return ResourceResponse::not_found();
            };
            let Ok(data) = fs::read(&file) else {
                return ResourceResponse::not_found();
            };
            let mime = Self::mime_for(&file);
            let mut r = ResourceResponse::bytes(data, mime);
            if mime.starts_with("text/html") {
                r.headers.push_str(
                    "Content-Security-Policy: default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; media-src 'self' blob:; font-src 'self' data:; worker-src 'self' blob:; frame-src 'self' about: blob: data:; object-src 'none'; base-uri 'none'; form-action 'none'\r\n",
                );
            }
            r
        };

        resp.headers.push_str("X-Content-Type-Options: nosniff\r\n");
        if method == "HEAD" {
            resp.body.clear();
            resp.file_stream_path = None;
        }
        resp
    }
}

pub fn resolve_web_root() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidates = [
                dir.join("web"),
                dir.join("dist").join("Lite2allsRust").join("web"),
                dir.parent().map(|p| p.join("web")).unwrap_or_default(),
                dir.parent()
                    .and_then(|p| p.parent())
                    .map(|p| p.join("web"))
                    .unwrap_or_default(),
            ];
            for c in candidates {
                if c.join("index.html").is_file() {
                    return c;
                }
            }
        }
    }
    PathBuf::from(r"F:\杂\Lite2allsRust\web")
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
