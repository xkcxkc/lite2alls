use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt::Write;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

const SENTINEL: [u8; 16] = [
    0x1f, 0x25, 0x6d, 0x07, 0xd4, 0x36, 0x28, 0x28, 0x9d, 0x57, 0xca, 0x3f, 0x9d, 0x44, 0x10, 0x2b,
];
const MAX_DXF_BYTES: u64 = 32 * 1024 * 1024;
const MAX_ENTITIES: usize = 150_000;
const MAX_IMAGE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Default, Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct CadPreviewResult {
    pub format: String,
    pub version: String,
    pub image_data_url: String,
    pub svg_markup: String,
    pub notice: String,
    pub width: u32,
    pub height: u32,
    pub entity_count: usize,
    pub layer_count: usize,
    pub layers: Vec<String>,
    pub has_preview: bool,
}

pub struct CadPreviewParser;

impl CadPreviewParser {
    pub fn parse(path: impl AsRef<Path>) -> CadPreviewResult {
        parse(path)
    }
    pub fn parse_dwg(path: impl AsRef<Path>) -> CadPreviewResult {
        parse_dwg(path)
    }
    pub fn parse_dxf(path: impl AsRef<Path>) -> CadPreviewResult {
        parse_dxf(path)
    }
    pub fn describe_dwg_version(code: &str) -> String {
        describe_dwg_version(code)
    }
}

pub fn parse(path: impl AsRef<Path>) -> CadPreviewResult {
    let path = path.as_ref();
    let ext = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_uppercase();
    match ext.as_str() {
        "DWG" => parse_dwg(path),
        "DXF" => parse_dxf(path),
        _ => CadPreviewResult {
            format: ext,
            notice: "不支持的 CAD 格式".into(),
            ..Default::default()
        },
    }
}

pub fn describe_dwg_version(code: &str) -> String {
    let years = match code {
        "AC1032" => "2018–2025",
        "AC1027" => "2013–2017",
        "AC1024" => "2010–2012",
        "AC1021" => "2007–2009",
        "AC1018" => "2004–2006",
        "AC1015" => "2000–2002",
        "AC1014" => "R14",
        "AC1012" => "R13",
        "AC1009" => "R11/R12",
        "" => return "未知版本".into(),
        _ => return code.into(),
    };
    format!("AutoCAD {years} ({code})")
}

fn le32(data: &[u8], pos: usize) -> u32 {
    u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap())
}

pub fn parse_dwg(path: impl AsRef<Path>) -> CadPreviewResult {
    let mut result = CadPreviewResult {
        format: "DWG".into(),
        ..Default::default()
    };
    result.notice = match read_dwg(path.as_ref(), &mut result) {
        Ok(notice) => notice.into(),
        Err(e) => format!("读取 DWG 失败：{e}"),
    };
    result
}

fn read_dwg(path: &Path, out: &mut CadPreviewResult) -> io::Result<&'static str> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let mut header = [0; 20];
    if length < 20 {
        return Ok("DWG 文件过小或已损坏");
    }
    if file.read_exact(&mut header).is_err() {
        return Ok("无法读取 DWG 文件头");
    }
    out.version = describe_dwg_version(&String::from_utf8_lossy(&header[..6]));
    let offset = le32(&header, 13) as u64;
    if offset == 0 || offset + 21 > length {
        return Ok("此 DWG 未内嵌缩略图（可能在保存时关闭了 THUMBSAVE）");
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut sentinel = [0; 16];
    if file.read_exact(&mut sentinel).is_err() || sentinel != SENTINEL {
        return Ok("此 DWG 未包含标准预览缩略图段");
    }
    let mut metadata = [0; 5];
    if file.read_exact(&mut metadata).is_err() {
        return Ok("DWG 预览段元数据不完整");
    }
    if !(1..=32).contains(&metadata[4]) {
        return Ok("此 DWG 未内嵌可用缩略图");
    }
    let mut images = [None, None];
    for _ in 0..metadata[4] {
        let mut rec = [0; 9];
        if file.read_exact(&mut rec).is_err() {
            break;
        }
        let start = le32(&rec, 1) as u64;
        let size = le32(&rec, 5) as usize;
        if size == 0 || size > MAX_IMAGE_BYTES || start + size as u64 > length {
            continue;
        }
        let idx = match rec[0] {
            6 => 0,
            2 => 1,
            _ => continue,
        };
        images[idx].get_or_insert((start, size));
    }
    // 优先内嵌 PNG，损坏或缺失时回退到 DIB。
    for (idx, entry) in images.into_iter().enumerate() {
        let Some((start, size)) = entry else { continue };
        file.seek(SeekFrom::Start(start))?;
        let mut data = vec![0; size];
        if file.read_exact(&mut data).is_err() {
            continue;
        }
        if idx == 1 {
            let Some(png) = dib_to_png(&data) else {
                continue;
            };
            data = png;
        }
        if data.len() < 24 || !data.starts_with(b"\x89PNG\r\n\x1a\n") {
            continue;
        }
        let width = u32::from_be_bytes(data[16..20].try_into().unwrap());
        let height = u32::from_be_bytes(data[20..24].try_into().unwrap());
        if width == 0 || height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32 {
            continue;
        }
        out.width = width;
        out.height = height;
        out.image_data_url = "data:image/png;base64,".into();
        STANDARD.encode_string(&data, &mut out.image_data_url);
        out.has_preview = true;
        return Ok("");
    }
    Ok("此 DWG 仅包含版本信息，未内嵌 PNG/BMP 缩略图")
}

// RLE 先还原调色板索引，所有运行长度和相对偏移均受画布边界限制。
fn rle_indices(src: &[u8], w: usize, h: usize, bits: usize) -> Option<Vec<u8>> {
    let mut result = vec![0; w * h];
    let (mut x, mut y, mut pos) = (0usize, 0usize, 0usize);
    loop {
        let n = *src.get(pos)? as usize;
        let value = *src.get(pos + 1)? as usize;
        pos += 2;
        match (n, value) {
            (0, 0) => {
                x = 0;
                y += 1;
            }
            (0, 1) => return Some(result),
            (0, 2) => {
                x += *src.get(pos)? as usize;
                y += *src.get(pos + 1)? as usize;
                pos += 2;
            }
            _ => {
                let count = if n == 0 { value } else { n };
                if x + count > w || y >= h {
                    return None;
                }
                for i in 0..count {
                    let byte = if n == 0 {
                        *src.get(pos + i * bits / 8)?
                    } else {
                        value as u8
                    };
                    result[y * w + x + i] = if bits == 8 {
                        byte
                    } else if i % 2 == 0 {
                        byte >> 4
                    } else {
                        byte & 15
                    };
                }
                x += count;
                if n == 0 {
                    pos += (count * bits).div_ceil(16) * 2;
                }
            }
        }
        if x > w || y > h {
            return None;
        }
    }
}

fn dib_to_png(dib: &[u8]) -> Option<Vec<u8>> {
    if dib.len() < 40 {
        return None;
    }
    let header = le32(dib, 0) as usize;
    let w = le32(dib, 4) as usize;
    let height = le32(dib, 8) as i32;
    let h = height.unsigned_abs() as usize;
    let bits = u16::from_le_bytes([dib[14], dib[15]]) as usize;
    let compression = le32(dib, 16);
    if !(40..=dib.len()).contains(&header)
        || !(1..=16384).contains(&w)
        || !(1..=16384).contains(&h)
        || !matches!(
            (compression, bits),
            (0, 1 | 4 | 8 | 16 | 24 | 32) | (1, 8) | (2, 4) | (3, 16 | 32)
        )
    {
        return None;
    }
    let mut colors = le32(dib, 32) as usize;
    if colors == 0 && bits <= 8 {
        colors = 1 << bits;
    }
    let palette_start = header
        + if compression == 3 && header == 40 {
            12
        } else {
            0
        };
    let pixel_offset = palette_start.checked_add(colors.checked_mul(4)?)?;
    let palette = dib.get(palette_start..pixel_offset)?;
    let pixels = dib.get(pixel_offset..)?;
    let masks = if compression == 3 {
        if palette_start < 52 {
            return None;
        }
        let values = [le32(dib, 40), le32(dib, 44), le32(dib, 48)];
        if values.contains(&0) {
            return None;
        }
        values
    } else if bits == 16 {
        [0x7c00, 0x03e0, 0x001f]
    } else {
        [0xff0000, 0xff00, 0xff]
    };
    let stride = (w * bits).div_ceil(32) * 4;
    let indices = if matches!(compression, 1 | 2) {
        if w * h > 4 * MAX_IMAGE_BYTES {
            return None;
        }
        Some(rle_indices(pixels, w, h, bits)?)
    } else {
        if pixels.len() < stride * h {
            return None;
        }
        None
    };
    // 逐行编码以避免低位深大图在内存中膨胀成完整 RGB 缓冲。
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, w as u32, h as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().ok()?;
        let mut stream = writer.stream_writer().ok()?;
        let mut row = Vec::with_capacity(3 * w);
        for y in 0..h {
            row.clear();
            let sy = if height > 0 { h - y - 1 } else { y };
            for x in 0..w {
                let pos = sy * stride + x * bits / 8;
                let rgb = match bits {
                    1 | 4 | 8 => {
                        let index = match &indices {
                            Some(v) => v[sy * w + x] as usize,
                            None => {
                                (pixels[pos] as usize >> (8 - bits - (x * bits) % 8))
                                    & ((1 << bits) - 1)
                            }
                        };
                        let bgr = palette.get(index * 4..index * 4 + 3)?;
                        [bgr[2], bgr[1], bgr[0]]
                    }
                    24 => [pixels[pos + 2], pixels[pos + 1], pixels[pos]],
                    _ => {
                        let value = if bits == 16 {
                            u16::from_le_bytes([pixels[pos], pixels[pos + 1]]) as u32
                        } else {
                            le32(pixels, pos)
                        };
                        masks.map(|mask| {
                            let shift = mask.trailing_zeros();
                            ((((value & mask) >> shift) as u64 * 255) / (mask >> shift) as u64)
                                as u8
                        })
                    }
                };
                row.extend_from_slice(&rgb);
            }
            io::Write::write_all(&mut stream, &row).ok()?;
        }
        stream.finish().ok()?;
        writer.finish().ok()?;
    }
    Some(png)
}

type Point = (f64, f64);

#[derive(Default)]
struct Entity<'a> {
    kind: &'a str,
    color: i32,
    closed: bool,
    coords: [Point; 4],
    present: [bool; 4],
    points: Vec<Point>,
    radius_or_ratio: f64,
    start: f64,
    end: f64,
}

fn aci_color(code: i32) -> &'static str {
    match code {
        1 => "#ef4444",
        2 => "#eab308",
        3 => "#22c55e",
        4 => "#06b6d4",
        5 => "#3b82f6",
        6 => "#d946ef",
        7 => "currentColor",
        8 => "#94a3b8",
        9 => "#cbd5e1",
        30 => "#f97316",
        40 => "#f59e0b",
        140 => "#0ea5e9",
        150 => "#6366f1",
        210 => "#ec4899",
        1..=255 => "#60a5fa",
        _ => "currentColor",
    }
}

fn fmt(v: f64) -> String {
    if v.abs() < 0.0005 {
        return "0".into();
    }
    if v.abs() >= 1e18 {
        return format!("{v:e}");
    }
    let mut s = format!("{v:.3}");
    while s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    s
}

impl Entity<'_> {
    fn corners(&self) -> impl Iterator<Item = Point> + '_ {
        self.coords
            .iter()
            .enumerate()
            .filter(|(i, _)| *i < 2 || self.present[*i])
            .map(|(_, p)| *p)
    }

    fn bounds(&self, mut expand: impl FnMut(Point)) {
        let [(x, y), (u, v), ..] = self.coords;
        match self.kind {
            "LWPOLYLINE" | "POLYLINE" => self.points.iter().copied().for_each(expand),
            "CIRCLE" | "ARC" | "ELLIPSE" => {
                let r = if self.kind == "ELLIPSE" {
                    u.hypot(v) * self.radius_or_ratio.abs().max(1.0)
                } else {
                    self.radius_or_ratio
                };
                expand((x - r, y - r));
                expand((x + r, y + r));
            }
            "POINT" => expand((x, y)),
            "LINE" => {
                expand((x, y));
                expand((u, v));
            }
            _ => self.corners().for_each(expand),
        }
    }

    fn svg(&self, s: &mut String, stroke: f64) {
        let [(x, y), (u, v), ..] = self.coords;
        let color = aci_color(self.color);
        let attrs = format!("stroke=\"{color}\" stroke-width=\"{}\"", fmt(stroke));
        let r = self.radius_or_ratio;
        match self.kind {
            "LINE" => write!(
                s,
                "<line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\"",
                fmt(x),
                fmt(y),
                fmt(u),
                fmt(v)
            )
            .unwrap(),
            "POINT" => {
                write!(
                    s,
                    "<circle cx=\"{}\" cy=\"{}\" r=\"{}\" fill=\"{color}\" stroke=\"none\"/>",
                    fmt(x),
                    fmt(y),
                    fmt(stroke * 1.4)
                )
                .unwrap();
                return;
            }
            "SOLID" | "3DFACE" => {
                s.push_str("<polygon points=\"");
                write_points(s, self.corners());
                write!(s, "\" {attrs} fill=\"{color}\" fill-opacity=\"0.12\"/>").unwrap();
                return;
            }
            "POLYLINE" | "LWPOLYLINE" if self.points.len() >= 2 => {
                s.push_str(if self.closed {
                    "<polygon points=\""
                } else {
                    "<polyline points=\""
                });
                write_points(s, self.points.iter().copied());
                s.push('"');
            }
            "CIRCLE" if r > 0.0 => write!(
                s,
                "<circle cx=\"{}\" cy=\"{}\" r=\"{}\"",
                fmt(x),
                fmt(y),
                fmt(r)
            )
            .unwrap(),
            "ARC" if r > 0.0 => {
                let delta = (self.end - self.start).rem_euclid(360.0);
                let large = u8::from(delta == 0.0 || delta > 180.0);
                let (a, b) = (self.start.to_radians(), self.end.to_radians());
                write!(
                    s,
                    "<path d=\"M {} {} A {} {} 0 {large} 0 {} {}\"",
                    fmt(x + r * a.cos()),
                    fmt(y - r * a.sin()),
                    fmt(r),
                    fmt(r),
                    fmt(x + r * b.cos()),
                    fmt(y - r * b.sin())
                )
                .unwrap();
            }
            "ELLIPSE" => {
                let rx = u.hypot(v);
                if rx == 0.0 {
                    return;
                }
                let ry = rx * r.abs().max(0.01);
                let (x, y) = (fmt(x), fmt(y));
                write!(s,"<ellipse cx=\"{x}\" cy=\"{y}\" rx=\"{}\" ry=\"{}\" transform=\"rotate({} {x} {y})\"",fmt(rx),fmt(ry),fmt(v.atan2(u).to_degrees())).unwrap();
            }
            _ => return,
        }
        write!(s, " {attrs} fill=\"none\"/>").unwrap();
    }
}

fn write_points(s: &mut String, points: impl Iterator<Item = Point>) {
    for (i, (x, y)) in points.enumerate() {
        if i > 0 {
            s.push(' ');
        }
        write!(s, "{},{}", fmt(x), fmt(y)).unwrap();
    }
}

pub fn parse_dxf(path: impl AsRef<Path>) -> CadPreviewResult {
    let mut out = CadPreviewResult {
        format: "DXF".into(),
        version: "ASCII DXF".into(),
        ..Default::default()
    };
    out.notice = match read_dxf(path.as_ref(), &mut out) {
        Ok(notice) => notice.into(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => "DXF 文件不存在".into(),
        Err(e) => format!("读取 DXF 失败：{e}"),
    };
    out
}

fn read_dxf(path: &Path, out: &mut CadPreviewResult) -> io::Result<&'static str> {
    const TOO_LARGE: &str = "DXF 文件超过 32 MB，已跳过矢量解析（可切换源码查看）";
    let f = File::open(path)?;
    if f.metadata()?.len() > MAX_DXF_BYTES {
        return Ok(TOO_LARGE);
    }
    let mut bytes = Vec::new();
    f.take(MAX_DXF_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_DXF_BYTES {
        return Ok(TOO_LARGE);
    }
    if bytes.starts_with(b"AutoCAD Binary DXF") {
        out.version = "Binary DXF".into();
        return Ok("暂不支持二进制 DXF 矢量解析");
    }
    let (text, _, _) = encoding_rs::UTF_8.decode(&bytes);
    let text = if text.contains('\r') {
        std::borrow::Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        text
    };
    let mut layers = BTreeMap::new();
    let entities = parse_entities(&text, &mut layers);
    out.layers = layers.into_values().collect();
    out.layer_count = out.layers.len();
    out.entity_count = entities.len();
    if entities.is_empty() {
        return Ok("未在 DXF 的 ENTITIES 段中发现可绘制的 2D 图元");
    }
    let (mut x0, mut y0, mut x1, mut y1) = (
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    );
    for e in &entities {
        e.bounds(|(x, y)| {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        });
    }
    if !x0.is_finite() {
        return Ok("未在 DXF 的 ENTITIES 段中发现可绘制的 2D 图元");
    }
    let (w, h) = ((x1 - x0).max(0.001), (y1 - y0).max(0.001));
    let pad = w.max(h) * 0.05;
    let (vw, vh) = (w + pad * 2.0, h + pad * 2.0);
    let stroke = (vw.max(vh) / 550.0).max(0.001);
    let mut svg=format!("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{} {} {} {}\" preserveAspectRatio=\"xMidYMid meet\" stroke-linecap=\"round\" stroke-linejoin=\"round\">",fmt(x0-pad),fmt(y0-pad),fmt(vw),fmt(vh));
    for e in entities {
        e.svg(&mut svg, stroke);
    }
    svg.push_str("</svg>");
    out.svg_markup = svg;
    out.width = 1200;
    out.height = (1200.0 * vh / vw).round_ties_even().clamp(400.0, 1200.0) as u32;
    out.has_preview = true;
    Ok("")
}

fn parse_entities<'a>(text: &'a str, layers: &mut BTreeMap<String, String>) -> Vec<Entity<'a>> {
    let mut entities = Vec::new();
    let mut lines = text.lines().map(str::trim);
    let mut current: Option<Entity> = None;
    let (mut section, mut inside, mut vertex) = (false, false, false);
    let mut pending_x = None;
    while let (Some(code), Some(value)) = (lines.next(), lines.next()) {
        let code = code.parse::<i32>().unwrap_or(0);
        if code == 0 {
            if value == "VERTEX" && current.as_ref().is_some_and(|e| e.kind == "POLYLINE") {
                vertex = true;
                pending_x = None;
                continue;
            }
            if let Some(mut e) = current.take() {
                if e.kind == "LWPOLYLINE" {
                    if let Some(x) = pending_x {
                        e.points.push((x, 0.0));
                    }
                }
                entities.push(e);
                if entities.len() >= MAX_ENTITIES {
                    break;
                }
            }
            pending_x = None;
            vertex = false;
            if value == "SECTION" {
                section = true;
                continue;
            }
            if value == "ENDSEC" {
                if inside {
                    break;
                }
                section = false;
                continue;
            }
            if inside
                && matches!(
                    value,
                    "LINE"
                        | "LWPOLYLINE"
                        | "POLYLINE"
                        | "CIRCLE"
                        | "ARC"
                        | "POINT"
                        | "ELLIPSE"
                        | "SOLID"
                        | "3DFACE"
                )
            {
                current = Some(Entity {
                    kind: value,
                    color: 7,
                    ..Default::default()
                });
            }
            continue;
        }
        if section && code == 2 {
            section = false;
            inside = value.eq_ignore_ascii_case("ENTITIES");
            continue;
        }
        let Some(e) = current.as_mut() else { continue };
        // 输入坐标翻转 Y 轴后直接用于 SVG，限制异常数值以免后续运算溢出。
        let number = || {
            value
                .parse::<f64>()
                .ok()
                .filter(|n| n.abs() <= 1e100)
                .unwrap_or(0.0)
        };
        let integer = || value.parse::<i32>().unwrap_or(0);
        if vertex || e.kind == "LWPOLYLINE" {
            if code == 10 {
                pending_x = Some(number());
                continue;
            }
            if code == 20 {
                if vertex || pending_x.is_some() {
                    e.points.push((pending_x.take().unwrap_or(0.0), -number()));
                }
                continue;
            }
            if vertex {
                continue;
            }
        }
        match code {
            8 if !value.is_empty() => {
                layers
                    .entry(value.to_uppercase())
                    .or_insert_with(|| value.into());
            }
            62 => e.color = integer(),
            70 => e.closed |= integer() & 1 != 0,
            10..=13 | 20..=23 => {
                let i = (code % 10) as usize;
                e.present[i] = true;
                if code < 20 {
                    e.coords[i].0 = number();
                } else {
                    e.coords[i].1 = -number();
                }
            }
            40 => e.radius_or_ratio = number(),
            50 => e.start = number(),
            51 => e.end = number(),
            _ => (),
        }
    }
    if let Some(e) = current {
        entities.push(e);
    }
    entities
}
