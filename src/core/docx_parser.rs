use base64::{engine::general_purpose::STANDARD, Engine};
use quick_xml::{events::Event, name::ResolveResult, NsReader};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use zip::{result::ZipError, ZipArchive};

const MB: usize = 1024 * 1024;
const MAX_BYTES: usize = 8 * MB;
const MAX_IMAGES: usize = 20;
const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const WS: &str = "http://purl.oclc.org/ooxml/wordprocessingml/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const RS: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const AS: &str = "http://purl.oclc.org/ooxml/drawingml/main";
const REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

#[derive(Default, Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct DocxRenderResult {
    pub html: String,
    pub paragraph_count: usize,
    pub table_count: usize,
    pub image_count: usize,
    pub word_count: usize,
    pub warnings: Vec<String>,
}

pub struct DocxFastParser;

impl DocxFastParser {
    pub fn parse(path: impl AsRef<Path>) -> io::Result<DocxRenderResult> {
        parse(path)
    }
}

fn invalid(e: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e.to_string())
}

#[derive(Default)]
struct Node {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<Node>,
    text: String,
}

impl Node {
    fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
    fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|n| n.name == name)
    }
    fn val(&self, name: &str) -> Option<&str> {
        self.child(name)?.attr("val")
    }
    fn enabled(&self, name: &str) -> bool {
        self.child(name).is_some_and(|n| enabled(n.attr("val")))
    }
}

fn enabled(value: Option<&str>) -> bool {
    !matches!(value, Some("0" | "off" | "false" | "none"))
}

fn namespace(ns: ResolveResult<'_>) -> io::Result<&str> {
    match ns {
        ResolveResult::Bound(n) => std::str::from_utf8(n.into_inner()).map_err(invalid),
        ResolveResult::Unbound => Ok(""),
        ResolveResult::Unknown(_) => Err(invalid("DOCX 中存在未声明的命名空间。")),
    }
}

// 统一限制各部件的声明长度和实际解压字节数。仅解析包内 XML，禁用 DTD 和自定义实体。
fn part(zip: &mut ZipArchive<File>, name: &str, strict: &mut bool) -> io::Result<Option<Node>> {
    let main = name == "word/document.xml";
    let rels = name.ends_with(".rels");
    let limit = if main { 16 * MB } else { 4 * MB };
    let entry = match zip.by_name(name) {
        Ok(file) => file,
        Err(ZipError::FileNotFound) => return Ok(None),
        Err(e) => return Err(invalid(e)),
    };
    let size = entry.size();
    if size > limit as u64 {
        return Err(invalid("DOCX 中的 XML 文件过大，无法快速预览。"));
    }
    let mut data = Vec::with_capacity(size as usize);
    entry.take(size + 1).read_to_end(&mut data)?;
    if data.len() as u64 != size {
        return Err(invalid("DOCX 部件长度异常。"));
    }
    let (xml, _, errors) = encoding_rs::UTF_8.decode(&data);
    if errors || xml.contains('\0') {
        return Err(invalid("DOCX 中的 XML 编码异常。"));
    }
    let mut reader = NsReader::from_str(&xml);
    reader.config_mut().expand_empty_elements = true;
    let mut stack = vec![Node::default()];
    let mut count = 0;
    loop {
        match reader.read_event().map_err(invalid)? {
            Event::DocType(_) => return Err(invalid("DOCX 禁止 DTD 和外部实体。")),
            Event::Start(tag) => {
                count += 1;
                if stack.len() > 128 || count > 1_000_000 {
                    return Err(invalid("DOCX 内容嵌套过深或节点过多。"));
                }
                let (ns, local) = reader.resolve_element(tag.name());
                let ns = namespace(ns)?;
                if main && stack.len() == 1 {
                    if !matches!(ns, W | WS) {
                        return Err(invalid("DOCX 主文档命名空间异常。"));
                    }
                    *strict = ns == WS;
                }
                let (w, r, a) = if *strict { (WS, RS, AS) } else { (W, R, A) };
                let local = std::str::from_utf8(local.as_ref()).map_err(invalid)?;
                let mut node = Node::default();
                if ns == w || (rels && matches!(ns, REL | "")) {
                    node.name = local.into();
                } else if ns == a && local == "blip" {
                    node.name = "a:blip".into();
                }
                for attr in tag.attributes() {
                    let attr = attr.map_err(invalid)?;
                    if attr.key.as_ref().starts_with(b"xmlns:") || attr.key.as_ref() == b"xmlns" {
                        continue;
                    }
                    let (ns, key) = reader.resolve_attribute(attr.key);
                    let ns = namespace(ns)?;
                    let key = std::str::from_utf8(key.as_ref()).map_err(invalid)?;
                    let val = attr.unescape_value().map_err(invalid)?.into_owned();
                    if ns == w || (rels && ns.is_empty()) {
                        node.attrs.push((key.into(), val));
                    } else if ns == r {
                        node.attrs.push((format!("r:{key}"), val));
                    }
                }
                stack.push(node);
            }
            Event::End(_) => {
                if stack.len() < 2 {
                    return Err(invalid("DOCX XML 结构异常。"));
                }
                let child = stack.pop().unwrap();
                stack.last_mut().unwrap().children.push(child);
            }
            Event::Text(t) => {
                let value = t.unescape().map_err(invalid)?;
                if stack.len() == 1 && !value.trim().is_empty() {
                    return Err(invalid("DOCX XML 结构异常。"));
                }
                if let Some(n) = stack.last_mut().filter(|n| n.name == "t") {
                    n.text.push_str(&value);
                }
            }
            Event::CData(t) => {
                if let Some(n) = stack.last_mut().filter(|n| n.name == "t") {
                    n.text
                        .push_str(std::str::from_utf8(t.as_ref()).map_err(invalid)?);
                }
            }
            Event::Eof => break,
            _ => (),
        }
    }
    if stack.len() != 1 || stack[0].children.len() != 1 {
        return Err(invalid("DOCX XML 结构异常。"));
    }
    Ok(stack[0].children.pop())
}

fn media_path(target: &str) -> Option<String> {
    let mut bytes = Vec::new();
    let mut iter = target.bytes();
    while let Some(b) = iter.next() {
        if b == b'%' {
            let hi = (iter.next()? as char).to_digit(16)?;
            let lo = (iter.next()? as char).to_digit(16)?;
            bytes.push((hi * 16 + lo) as u8);
        } else {
            bytes.push(b);
        }
    }
    let path = std::str::from_utf8(&bytes).ok()?;
    if path.starts_with("//") || path.contains(['\\', ':', '?', '#', '\0']) {
        return None;
    }
    let mut parts = Vec::new();
    if !path.starts_with('/') {
        parts.push("word");
    }
    for p in path.split('/') {
        match p {
            "" | "." => (),
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(p),
        }
    }
    (parts.len() >= 3 && parts.starts_with(&["word", "media"])).then(|| parts.join("/"))
}

fn safe_link(s: &str) -> bool {
    if s.chars()
        .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return false;
    }
    let Some((scheme, rest)) = s.split_once(':') else {
        return false;
    };
    match scheme.to_ascii_lowercase().as_str() {
        "mailto" => !rest.is_empty(),
        "http" | "https" => rest.strip_prefix("//").is_some_and(|url| {
            let host = url
                .split(['/', '?', '#'])
                .next()
                .unwrap_or("")
                .rsplit('@')
                .next()
                .unwrap_or("");
            !host.is_empty() && !host.starts_with(':') && !host.contains(['"', '<', '>'])
        }),
        _ => false,
    }
}

fn image_type(name: &str, data: &[u8]) -> Option<&'static str> {
    match name.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
        "png" if data.starts_with(b"\x89PNG\r\n\x1a\n") => Some("image/png"),
        "jpeg" | "jpg" if data.starts_with(b"\xff\xd8\xff") => Some("image/jpeg"),
        "gif" if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") => Some("image/gif"),
        "bmp" if data.starts_with(b"BM") => Some("image/bmp"),
        "webp" if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") => {
            Some("image/webp")
        }
        _ => None,
    }
}

// 预先解析样式，段落共享继承链上的属性，避免反复扫描 styles.xml。
struct Style<'a> {
    heading: Option<usize>,
    outline: Option<usize>,
    number: Option<&'a str>,
    level: Option<&'a str>,
    base: Option<&'a str>,
}
fn outline(props: &Node) -> Option<usize> {
    props
        .val("outlineLvl")
        .and_then(|s| s.parse::<i32>().ok())
        .map(|v| {
            if (0..9).contains(&v) {
                (v as usize + 1).min(6)
            } else {
                0
            }
        })
}
#[derive(Default)]
struct Definitions<'a> {
    styles: HashMap<&'a str, Style<'a>>,
    tags: HashMap<(String, usize), &'static str>,
    default_style: Option<&'a str>,
    numbers: HashMap<&'a str, &'a Node>,
    abstracts: HashMap<&'a str, &'a Node>,
    pictures: HashMap<&'a str, String>,
    links: HashMap<&'a str, &'a str>,
}

pub fn parse(path: impl AsRef<Path>) -> io::Result<DocxRenderResult> {
    let mut zip = ZipArchive::new(File::open(path)?).map_err(invalid)?;
    let mut strict = false;
    let doc = part(&mut zip, "word/document.xml", &mut strict)?
        .ok_or_else(|| invalid("缺少 DOCX 主文档。"))?;
    let body = doc
        .child("body")
        .ok_or_else(|| invalid("缺少 DOCX 正文。"))?;
    let styles = part(&mut zip, "word/styles.xml", &mut strict)?.unwrap_or_default();
    let nums = part(&mut zip, "word/numbering.xml", &mut strict)?.unwrap_or_default();
    let rels = part(&mut zip, "word/_rels/document.xml.rels", &mut strict)?.unwrap_or_default();
    let mut defs = Definitions::default();
    for style in styles.children.iter().filter(|s| s.name == "style") {
        if let Some(id) = style.attr("styleId").filter(|id| !id.is_empty()) {
            let props = style.child("pPr");
            let list = props.and_then(|p| p.child("numPr"));
            defs.styles.insert(
                id,
                Style {
                    heading: style.val("name").and_then(heading).or_else(|| heading(id)),
                    outline: props.and_then(outline),
                    number: list.and_then(|l| l.val("numId")),
                    level: list.and_then(|l| l.val("ilvl")),
                    base: style.val("basedOn"),
                },
            );
            if style.attr("type") == Some("paragraph")
                && style.attr("default").is_some_and(|v| enabled(Some(v)))
            {
                defs.default_style = Some(id);
            }
        }
    }
    for n in &nums.children {
        if n.name == "num" {
            if let Some(id) = n.attr("numId") {
                defs.numbers.insert(id, n);
            }
        }
        if n.name == "abstractNum" {
            if let Some(id) = n.attr("abstractNumId") {
                defs.abstracts.insert(id, n);
            }
        }
    }
    let r = if strict { RS } else { R };
    for rel in rels.children.iter().filter(|n| n.name == "Relationship") {
        let (Some(id), Some(kind), Some(target)) =
            (rel.attr("Id"), rel.attr("Type"), rel.attr("Target"))
        else {
            continue;
        };
        if id.is_empty() || target.is_empty() || target.encode_utf16().count() > 4096 {
            continue;
        }
        match kind.strip_prefix(r) {
            Some("/image") if rel.attr("TargetMode").unwrap_or("Internal") == "Internal" => {
                if let Some(path) = media_path(target) {
                    defs.pictures.insert(id, path);
                }
            }
            Some("/hyperlink") if safe_link(target) => {
                defs.links.insert(id, target);
            }
            _ => (),
        }
    }
    let mut renderer = Renderer {
        zip,
        defs,
        out: Default::default(),
        bad: HashSet::new(),
        image_bytes: 0,
        in_word: false,
        checked_bytes: 0,
        html_units: 0,
    };
    renderer.blocks(body, 0)?;
    Ok(renderer.out)
}

fn heading(name: &str) -> Option<usize> {
    let name = name.to_ascii_lowercase();
    match name
        .strip_prefix("heading")
        .or_else(|| name.strip_prefix("标题"))?
        .trim()
        .as_bytes()
    {
        [] => Some(1),
        [n @ b'1'..=b'9'] => Some(((*n - b'0') as usize).min(6)),
        _ => None,
    }
}

impl Definitions<'_> {
    fn paragraph(&self, p: &Node) -> (usize, Option<String>, usize) {
        let props = p.child("pPr");
        let list = props.and_then(|p| p.child("numPr"));
        let mut h = props.and_then(outline);
        let mut num = list.and_then(|l| l.val("numId"));
        let mut indent = list.and_then(|l| l.val("ilvl"));
        let mut style_id = props.and_then(|n| n.val("pStyle")).or(self.default_style);
        let mut seen = [None; 32];
        for i in 0..32 {
            let Some(id) = style_id else { break };
            let Some(style) = self.styles.get(id) else {
                h = h.or_else(|| heading(id));
                break;
            };
            let ptr = std::ptr::from_ref(style);
            if seen[..i].contains(&Some(ptr)) {
                break;
            }
            seen[i] = Some(ptr);
            h = h.or(style.heading);
            if i < 31 {
                h = h.or(style.outline);
                num = num.or(style.number);
                indent = indent.or(style.level);
            }
            style_id = style.base;
        }
        let level = indent
            .and_then(|s| s.parse().ok())
            .filter(|n| *n <= 8)
            .unwrap_or(0);
        (
            h.unwrap_or(0),
            num.filter(|s| !matches!(*s, "" | "0")).map(String::from),
            level,
        )
    }

    fn list_tag(&mut self, id: &str, level: usize) -> &'static str {
        let key = (id.to_string(), level);
        if let Some(tag) = self.tags.get(&key) {
            return tag;
        }
        let Some(num) = self.numbers.get(id) else {
            return "ul";
        };
        let index = level.to_string();
        let format = num
            .children
            .iter()
            .filter(|n| n.name == "lvlOverride" && n.attr("ilvl") == Some(index.as_str()))
            .find_map(|n| n.child("lvl")?.val("numFmt"))
            .or_else(|| {
                let def = self.abstracts.get(num.val("abstractNumId")?)?;
                def.children
                    .iter()
                    .find(|n| n.name == "lvl" && n.attr("ilvl") == Some(index.as_str()))?
                    .val("numFmt")
            });
        let tag = if matches!(format, None | Some("none" | "bullet")) {
            "ul"
        } else {
            "ol"
        };
        self.tags.insert(key, tag);
        tag
    }
}

struct Renderer<'a> {
    zip: ZipArchive<File>,
    defs: Definitions<'a>,
    out: DocxRenderResult,
    bad: HashSet<String>,
    image_bytes: usize,
    in_word: bool,
    checked_bytes: usize,
    html_units: usize,
}

struct List {
    level: usize,
    id: String,
    tag: &'static str,
}

fn close_lists(html: &mut String, lists: &mut Vec<List>, level: usize) {
    while lists.last().is_some_and(|l| l.level >= level) {
        write!(html, "</li></{}>", lists.pop().unwrap().tag).unwrap();
    }
}

fn escape(html: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '&' => html.push_str("&amp;"),
            '<' => html.push_str("&lt;"),
            '>' => html.push_str("&gt;"),
            '"' => html.push_str("&quot;"),
            '\'' => html.push_str("&#39;"),
            '\u{a0}'..='\u{ff}' | '\u{10000}'..='\u{10ffff}' => {
                write!(html, "&#{};", c as u32).unwrap()
            }
            _ => html.push(c),
        }
    }
}

impl Renderer<'_> {
    fn check(&mut self, depth: usize) -> io::Result<()> {
        if depth > 48 {
            return Err(invalid("DOCX 内容嵌套过深。"));
        }
        // 与原版 StringBuilder.Length 一致，按 UTF-16 码元计数，只扫描追加的内容。
        self.html_units += self.out.html[self.checked_bytes..].encode_utf16().count();
        self.checked_bytes = self.out.html.len();
        if self.html_units > 32 * MB {
            return Err(invalid("DOCX 预览内容过大。"));
        }
        Ok(())
    }

    fn blocks(&mut self, parent: &Node, depth: usize) -> io::Result<()> {
        self.check(depth)?;
        let mut lists = Vec::new();
        for block in &parent.children {
            if block.name == "p" {
                let (h, num, level) = self.defs.paragraph(block);
                let html = &mut self.out.html;
                if let Some(ref id) = num {
                    close_lists(html, &mut lists, level + 1);
                    if lists
                        .last()
                        .is_some_and(|l| l.level == level && l.id != *id)
                    {
                        close_lists(html, &mut lists, level);
                    }
                    if lists.last().is_some_and(|l| l.level == level) {
                        html.push_str("</li><li>");
                    } else {
                        let tag = self.defs.list_tag(id, level);
                        lists.push(List {
                            level,
                            id: id.clone(),
                            tag,
                        });
                        write!(html, "<{tag}><li>").unwrap();
                    }
                } else {
                    close_lists(html, &mut lists, 0);
                }
                self.out.paragraph_count += 1;
                self.in_word = false;
                let wrapper = if h > 0 {
                    Some(format!("h{h}"))
                } else if num.is_none() {
                    Some("p".into())
                } else {
                    None
                };
                if let Some(ref tag) = wrapper {
                    write!(html, "<{tag}>").unwrap();
                }
                self.inline(block, depth + 1)?;
                if let Some(tag) = wrapper {
                    write!(self.out.html, "</{tag}>").unwrap();
                }
            } else {
                close_lists(&mut self.out.html, &mut lists, 0);
                match block.name.as_str() {
                    "tbl" => self.table(block, depth + 1)?,
                    "sdt" | "sdtContent" | "customXml" | "ins" => self.blocks(block, depth + 1)?,
                    _ => (),
                }
            }
            self.check(depth)?;
        }
        close_lists(&mut self.out.html, &mut lists, 0);
        self.check(depth)
    }

    fn table(&mut self, node: &Node, depth: usize) -> io::Result<()> {
        self.check(depth)?;
        self.out.table_count += 1;
        self.out.html.push_str("<table>");
        for row in node.children.iter().filter(|n| n.name == "tr") {
            self.out.html.push_str("<tr>");
            for cell in row.children.iter().filter(|n| n.name == "tc") {
                let span = cell
                    .child("tcPr")
                    .and_then(|n| n.val("gridSpan"))
                    .and_then(|s| s.parse::<usize>().ok());
                if let Some(span @ 2..=1000) = span {
                    write!(self.out.html, "<td colspan=\"{span}\">").unwrap();
                } else {
                    self.out.html.push_str("<td>");
                }
                self.blocks(cell, depth + 1)?;
                self.out.html.push_str("</td>");
            }
            self.out.html.push_str("</tr>");
        }
        self.out.html.push_str("</table>");
        self.check(depth)
    }

    fn inline(&mut self, parent: &Node, depth: usize) -> io::Result<()> {
        self.check(depth)?;
        for item in &parent.children {
            match item.name.as_str() {
                "r" => {
                    let flag = |key| item.child("rPr").is_some_and(|n| n.enabled(key));
                    let tags = [
                        (flag("b"), "strong"),
                        (flag("i"), "em"),
                        (flag("u"), "u"),
                        (flag("strike") || flag("dstrike"), "s"),
                    ];
                    for (on, tag) in tags {
                        if on {
                            write!(self.out.html, "<{tag}>").unwrap();
                        }
                    }
                    self.inline(item, depth + 1)?;
                    for (on, tag) in tags.into_iter().rev() {
                        if on {
                            write!(self.out.html, "</{tag}>").unwrap();
                        }
                    }
                }
                "t" => {
                    for c in item.text.chars() {
                        let han = matches!(c,'\u{3400}'..='\u{9fff}'|'\u{f900}'..='\u{faff}');
                        let word = !han && c.is_alphanumeric();
                        if han || word && !self.in_word {
                            self.out.word_count += 1;
                        }
                        self.in_word = word;
                    }
                    escape(&mut self.out.html, &item.text);
                }
                "tab" | "br" | "cr" => {
                    self.in_word = false;
                    self.out.html.push_str(if item.name == "tab" {
                        "&#8195;"
                    } else {
                        "<br>"
                    });
                }
                "hyperlink" => {
                    let link = item
                        .attr("r:id")
                        .and_then(|id| self.defs.links.get(id))
                        .map(|s| s.to_string())
                        .or_else(|| {
                            item.attr("anchor")
                                .filter(|s| !s.is_empty())
                                .map(|s| format!("#docx-{s}"))
                        });
                    if let Some(ref href) = link {
                        self.out.html.push_str("<a href=\"");
                        escape(&mut self.out.html, href);
                        self.out.html.push_str("\" rel=\"noreferrer noopener\">");
                    }
                    self.inline(item, depth + 1)?;
                    if link.is_some() {
                        self.out.html.push_str("</a>");
                    }
                }
                "bookmarkStart" => {
                    if let Some(name) = item.attr("name").filter(|s| !s.is_empty()) {
                        self.out.html.push_str("<span id=\"docx-");
                        escape(&mut self.out.html, name);
                        self.out.html.push_str("\"></span>");
                    }
                }
                "drawing" => self.drawing(item)?,
                "sdt" | "sdtContent" | "ins" | "smartTag" | "customXml" | "fldSimple" => {
                    self.inline(item, depth + 1)?
                }
                _ => (),
            }
            self.check(depth)?;
        }
        Ok(())
    }

    fn drawing(&mut self, parent: &Node) -> io::Result<()> {
        for n in &parent.children {
            if n.name == "a:blip" {
                self.picture(n.attr("r:embed"))?;
            }
            self.drawing(n)?;
        }
        Ok(())
    }

    fn warn(&mut self, s: &str) {
        if !self.out.warnings.iter().any(|m| m == s) {
            self.out.warnings.push(s.into());
        }
    }

    fn picture(&mut self, id: Option<&str>) -> io::Result<()> {
        const MISSING: &str = "部分图片缺失或指向外部资源，已跳过。";
        if self.out.image_count >= MAX_IMAGES || self.image_bytes >= MAX_BYTES {
            self.warn("图片预览最多显示 20 张，累计大小不超过 8 MB。");
            return Ok(());
        }
        let Some(name) = id.and_then(|key| self.defs.pictures.get(key)) else {
            self.warn(MISSING);
            return Ok(());
        };
        if self.bad.contains(name) {
            return Ok(());
        }
        let mut data = Vec::new();
        let status = match self.zip.by_name(name) {
            Ok(file) if file.size() > 0 => {
                if file.size() > (MAX_BYTES - self.image_bytes) as u64 {
                    Some("部分图片超出 8 MB 预览总量，已跳过。")
                } else {
                    let size = file.size();
                    self.image_bytes += size as usize;
                    if file.take(size + 1).read_to_end(&mut data).is_err()
                        || data.len() as u64 != size
                    {
                        self.bad.insert(name.clone());
                        Some("图片长度异常，已跳过。")
                    } else {
                        None
                    }
                }
            }
            _ => Some(MISSING),
        };
        if let Some(msg) = status {
            self.warn(msg);
            return Ok(());
        }
        let Some(mime) = image_type(name, &data) else {
            self.bad.insert(name.clone());
            self.warn("部分图片格式不受支持或文件头异常，已跳过。");
            return Ok(());
        };
        write!(self.out.html, "<img alt=\"\" src=\"data:{mime};base64,").unwrap();
        STANDARD.encode_string(data, &mut self.out.html);
        self.out.html.push_str("\">");
        self.out.image_count += 1;
        self.check(0)
    }
}
