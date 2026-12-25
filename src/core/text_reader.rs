use encoding_rs::{Encoding, GB18030, UTF_16BE, UTF_16LE, UTF_8};
use serde::Serialize;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

#[derive(Default, Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct TextPreviewResult {
    pub text: String,
    pub encoding_name: String,
    pub total_bytes: u64,
    pub next_offset: u64,
    pub read_bytes: usize,
    pub line_count: usize,
    pub has_more: bool,
    pub is_csv: bool,
    pub is_binary: bool,
}

pub const DEFAULT_CHUNK_SIZE: usize = 524_288;
const SAMPLE_SIZE: u64 = 8192;

pub struct TextEncodingReader;

impl TextEncodingReader {
    pub fn read(path: impl AsRef<Path>) -> io::Result<TextPreviewResult> {
        read(path)
    }

    pub fn read_chunk(
        path: impl AsRef<Path>,
        offset_bytes: u64,
        max_bytes: usize,
    ) -> io::Result<TextPreviewResult> {
        read_chunk(path, offset_bytes, max_bytes)
    }
}

// 开头全为 ASCII 的文件可能到后续分片才显露编码。只缓存文件身份，不持有文件句柄。
static LATE_GB: Mutex<Vec<(PathBuf, u64, Option<SystemTime>)>> = Mutex::new(Vec::new());

fn is_utf8(bytes: &[u8], eof: bool) -> bool {
    match std::str::from_utf8(bytes) {
        Ok(_) => true,
        Err(e) => !eof && e.error_len().is_none(),
    }
}

fn use_gb(path: &Path, file: &File, bytes: &[u8], eof: bool) -> io::Result<bool> {
    let meta = file.metadata()?;
    let key = (std::path::absolute(path)?, meta.len(), meta.modified().ok());
    let valid = is_utf8(bytes, eof);
    let mut known = LATE_GB.lock().unwrap_or_else(|e| e.into_inner());
    if known.iter().any(|(p, len, time)| {
        *len == key.1 && *time == key.2 && p.as_os_str().eq_ignore_ascii_case(key.0.as_os_str())
    }) {
        return Ok(true);
    }
    if valid {
        return Ok(false);
    }
    if known.len() >= 64 {
        known.clear();
    }
    known.push(key);
    Ok(true)
}

fn width(bytes: &[u8], enc: &'static Encoding) -> usize {
    let lead = bytes[0];
    if enc == UTF_16LE || enc == UTF_16BE {
        let high = usize::from(enc == UTF_16LE);
        return if bytes.get(high).is_some_and(|b| b & 0xfc == 0xd8) {
            4
        } else {
            2
        };
    }
    if lead < 128 {
        return 1;
    }
    if enc == GB18030 {
        if !(0x81..=0xfe).contains(&lead) {
            return 1;
        }
        return if bytes.get(1).is_some_and(u8::is_ascii_digit) {
            4
        } else {
            2
        };
    }
    match lead {
        0..=0xdf => 2,
        0xe0..=0xef => 3,
        _ => 4,
    }
}

pub fn read(path: impl AsRef<Path>) -> io::Result<TextPreviewResult> {
    read_chunk(path, 0, DEFAULT_CHUNK_SIZE)
}

/// 续读时使用上一片的 next_offset，首片 read_bytes 包含跳过的 BOM。
pub fn read_chunk(
    path: impl AsRef<Path>,
    offset_bytes: u64,
    max_bytes: usize,
) -> io::Result<TextPreviewResult> {
    if max_bytes == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "分片大小必须为正数",
        ));
    }
    let path = path.as_ref();
    let mut file = File::open(path)?;
    let mut result = TextPreviewResult {
        total_bytes: file.metadata()?.len(),
        is_csv: path
            .extension()
            .and_then(|x| x.to_str())
            .is_some_and(|x| x.eq_ignore_ascii_case("csv") || x.eq_ignore_ascii_case("tsv")),
        ..Default::default()
    };
    let mut sample = Vec::new();
    file.by_ref()
        .take(SAMPLE_SIZE.min(result.total_bytes))
        .read_to_end(&mut sample)?;
    let size = sample.len() as u64;
    let (mut encoding, bom) = match sample.as_slice() {
        [0xff, 0xfe, ..] => (UTF_16LE, 2),
        [0xfe, 0xff, ..] => (UTF_16BE, 2),
        _ if sample.contains(&0) => {
            result.is_binary = true;
            return Ok(result);
        }
        [0xef, 0xbb, 0xbf, ..] => (UTF_8, 3),
        _ if is_utf8(&sample, size == result.total_bytes) => (UTF_8, 0),
        _ => (GB18030, 0),
    };
    let offset = offset_bytes.min(result.total_bytes);
    let start = offset.max(bom);
    let skipped = (start - offset) as usize;
    let budget = max_bytes.saturating_sub(skipped);
    // 额外四字节用于识别跨界字符，极小分片也至少返回一个完整字符。
    let length = budget.saturating_add(4).min(i32::MAX as usize) as u64;
    let length = length.min(result.total_bytes - start);
    file.seek(SeekFrom::Start(start))?;
    let mut data = Vec::new();
    file.by_ref().take(length).read_to_end(&mut data)?;
    let end = start + data.len() as u64;
    if end < start + length {
        result.total_bytes = end;
    }
    if encoding == UTF_8
        && bom == 0
        && end > size
        && use_gb(path, &file, &data, end == result.total_bytes)?
    {
        encoding = GB18030;
    }
    let mut take = 0;
    while take < data.len() && (take == 0 || take < budget) {
        let n = width(&data[take..], encoding);
        if take != 0 && n > budget - take {
            break;
        }
        take += n.min(data.len() - take);
    }
    result.text = encoding
        .decode_without_bom_handling(&data[..take])
        .0
        .into_owned();
    result.encoding_name = if encoding == UTF_16LE {
        "UTF-16 LE"
    } else if encoding == UTF_16BE {
        "UTF-16 BE"
    } else if encoding == GB18030 {
        "GB18030"
    } else {
        "UTF-8"
    }
    .into();
    let bytes = result.text.as_bytes();
    result.line_count = usize::from(!bytes.is_empty())
        + bytes
            .iter()
            .enumerate()
            .filter(|&(i, b)| *b == b'\n' || (*b == b'\r' && bytes.get(i + 1) != Some(&b'\n')))
            .count();
    result.read_bytes = skipped + take;
    result.next_offset = start + take as u64;
    result.has_more = result.next_offset < result.total_bytes;
    Ok(result)
}
