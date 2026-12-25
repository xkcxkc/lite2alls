//! 查询热路径直接比较索引中的 UTF-8 字节，只为最终候选构造完整路径和高亮范围。
pub use super::search_index::LocalDirEntry;
use super::{
    models::{AppEntry, LauncherState, SearchSettings},
    pinyin,
    search_index::{check_cancel, days, normalize, path_key, CompactFileIndex, Entry},
};
use chrono::Utc;
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    io,
    path::Path,
    sync::atomic::AtomicBool,
};

#[derive(Default, Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct SearchHit {
    pub kind: String,
    pub name: String,
    pub full_path: String,
    pub parent_path: String,
    pub extension: String,
    pub app_id: String,
    pub icon_hash: String,
    pub score: i32,
    pub in_current_folder: bool,
    /// 位置、长度都使用 UTF-16 码元，直接供 WebView 高亮。
    pub match_ranges: Vec<[usize; 2]>,
}

struct Term {
    text: String,
    pattern: Vec<u8>,
    fallback: Vec<usize>,
}
impl Term {
    fn new(word: &str) -> Self {
        let text = word.replace('/', "\\");
        let pattern = text.to_ascii_lowercase().into_bytes();
        let mut t = Self {
            text,
            pattern,
            fallback: vec![],
        };
        if t.text.contains('\\') {
            t.pattern.reverse();
            t.fallback.push(0);
            for i in 1..t.pattern.len() {
                t.fallback.push(t.advance(t.fallback[i - 1], t.pattern[i]));
            }
        }
        t
    }
    fn is_path(&self) -> bool {
        !self.fallback.is_empty()
    }
    fn advance(&self, mut matched: usize, b: u8) -> usize {
        while matched > 0 && self.pattern[matched] != b {
            matched = self.fallback[matched - 1];
        }
        if self.pattern[matched] == b {
            matched + 1
        } else {
            0
        }
    }
    // 从叶向根倒序执行 KMP，跨目录的匹配无需构造临时路径。
    fn in_path(&self, index: &CompactFileIndex, mut e: Entry) -> bool {
        let mut matched = 0;
        loop {
            for b in index.name_bytes(e).iter().rev() {
                matched = self.advance(matched, b.to_ascii_lowercase());
                if matched == self.pattern.len() {
                    return true;
                }
            }
            if e.parent < 0 {
                return false;
            }
            e = index.entry(e.parent);
            if !index.name_bytes(e).ends_with(b"\\") {
                matched = self.advance(matched, b'\\');
                if matched == self.pattern.len() {
                    return true;
                }
            }
        }
    }
    fn position(&self, name: &[u8]) -> Option<usize> {
        name.windows(self.pattern.len()).position(|w| {
            w[0].to_ascii_lowercase() == self.pattern[0] && w.eq_ignore_ascii_case(&self.pattern)
        })
    }
    fn quality(&self, name: &[u8], directory: bool) -> i32 {
        match self.position(name) {
            None => 0,
            Some(0) => {
                let rest = &name[self.pattern.len()..];
                if rest.is_empty() || (!directory && rest[0] == b'.' && !rest[1..].contains(&b'.'))
                {
                    1200
                } else {
                    1000
                }
            }
            Some(i) if name[i - 1].is_ascii_alphanumeric() || name[i - 1] >= 128 => 600,
            _ => 800,
        }
    }
    fn file_score(&self, index: &CompactFileIndex, e: Entry, multiple: bool) -> i32 {
        if self.is_path() {
            return if self.in_path(index, e) { 250 } else { 0 };
        }
        let value = self.quality(index.name_bytes(e), e.directory());
        if value > 0 {
            return value;
        }
        if self.position(index.py(e)).is_some() {
            return 400;
        }
        if multiple {
            let mut p = e.parent;
            while p >= 0 {
                let parent = index.entry(p);
                if self.position(index.name_bytes(parent)).is_some()
                    || self.position(index.py(parent)).is_some()
                {
                    return 200;
                }
                p = parent.parent;
            }
        }
        0
    }
    fn display_score(&self, name: &str, dir: bool, target: Option<&str>) -> i32 {
        if !self.is_path() {
            let quality = self.quality(name.as_bytes(), dir);
            if quality > 0 {
                return quality;
            }
            if pinyin::score(&self.text, name, "", "") > 0 {
                return 400;
            }
        }
        if target.is_some_and(|s| s.to_lowercase().contains(&self.text.to_lowercase())) {
            200
        } else {
            0
        }
    }
}

fn total(terms: &[Term], mut quality: impl FnMut(&Term) -> i32) -> Option<i32> {
    let mut score = 0;
    for term in terms {
        let v = quality(term);
        if v == 0 {
            return None;
        }
        score += v;
    }
    Some(score)
}
fn ranges(name: &str, terms: &[Term]) -> Vec<[usize; 2]> {
    let mut result = Vec::new();
    let lower = name.to_lowercase();
    for term in terms {
        let q = term.text.rsplit('\\').next().unwrap().to_lowercase();
        if q.is_empty() {
            continue;
        }
        if let Some(pos) = lower.find(&q) {
            result.push([
                lower[..pos].encode_utf16().count(),
                q.encode_utf16().count(),
            ]);
        } else if let Some(pos) = pinyin::initials(name).find(&q) {
            let (mut i, mut offset, mut start) = (0, 0, 0);
            for ch in name.chars() {
                if pinyin::initial(ch).is_some() {
                    if offset == pos {
                        start = i;
                    }
                    offset += 1;
                    if offset == pos + q.len() {
                        result.push([start, i + ch.len_utf16() - start]);
                        break;
                    }
                }
                i += ch.len_utf16();
            }
        }
    }
    result.sort_unstable();
    let mut merged: Vec<[usize; 2]> = Vec::new();
    for [pos, len] in result {
        if let Some(last) = merged.last_mut() {
            if last[0] + last[1] >= pos {
                last[1] = last[1].max(pos + len - last[0]);
                continue;
            }
        }
        merged.push([pos, len]);
    }
    merged
}

fn fresh(today: i16, modified: i16) -> i32 {
    (30 - (i32::from(today) - i32::from(modified)).max(0)).max(0)
}
fn app_target(app: &AppEntry) -> &str {
    if app.target_path.trim().is_empty() {
        &app.lnk_path
    } else {
        &app.target_path
    }
}
fn app_name(app: &AppEntry) -> &str {
    if app.name.is_empty() {
        app_target(app)
    } else {
        &app.name
    }
}
fn make_hit(name: &str, path: String, dir: bool, score: i32, terms: &[Term]) -> SearchHit {
    let parent_path = Path::new(&path)
        .parent()
        .and_then(Path::to_str)
        .unwrap_or("")
        .to_owned();
    let extension = if dir {
        String::new()
    } else {
        path.rsplit(['\\', '/'])
            .next()
            .and_then(|s| s.rsplit_once('.'))
            .filter(|(_, ext)| !ext.is_empty())
            .map(|(_, ext)| format!(".{}", ext.to_lowercase()))
            .unwrap_or_default()
    };
    SearchHit {
        name: name.to_string(),
        kind: if dir { "folder" } else { "file" }.into(),
        full_path: path,
        parent_path,
        extension,
        score,
        match_ranges: ranges(name, terms),
        ..Default::default()
    }
}

enum Candidate<'a> {
    App(&'a AppEntry),
    Indexed(i32),
}
impl Candidate<'_> {
    fn hit(self, index: &CompactFileIndex, score: i32, terms: &[Term]) -> SearchHit {
        match self {
            Self::App(app) => {
                let mut hit = make_hit(
                    app_name(app),
                    app_target(app).to_string(),
                    false,
                    score,
                    terms,
                );
                hit.kind = "app".into();
                hit.app_id = app.id.clone();
                hit.icon_hash = app.icon_hash.clone();
                hit
            }
            Self::Indexed(id) => {
                let e = index.entry(id);
                make_hit(
                    index.name(e),
                    index.get_full_path(id),
                    e.directory(),
                    score,
                    terms,
                )
            }
        }
    }
}
struct Top<'a> {
    items: Vec<(i32, Candidate<'a>)>,
    limit: usize,
}
impl<'a> Top<'a> {
    fn offer(&mut self, score: i32, item: Candidate<'a>) {
        if self.items.len() == self.limit {
            if score <= self.items[self.limit - 1].0 {
                return;
            }
            self.items.pop();
        }
        let i = self.items.partition_point(|v| v.0 >= score);
        self.items.insert(i, (score, item));
    }
}

struct Context {
    id: Option<i32>,
    prefix: String,
    nested: HashMap<i32, bool>,
}
impl Context {
    fn boost(&mut self, index: &CompactFileIndex, e: Entry) -> i32 {
        let mut p = e.parent;
        if Some(p) == self.id {
            return 500;
        }
        while index.entry(p).parent >= 0 {
            p = index.entry(p).parent;
            if Some(p) == self.id {
                return 300;
            }
        }
        let nested = self
            .nested
            .entry(p)
            .or_insert_with(|| path_key(index.name(index.entry(p))).starts_with(&self.prefix));
        if *nested {
            300
        } else {
            0
        }
    }
}

struct Query<'a> {
    terms: Vec<Term>,
    today: i16,
    files: bool,
    folders: bool,
    recent: &'a [String],
    cancel: &'a AtomicBool,
}
impl Query<'_> {
    fn allowed(&self, directory: bool) -> bool {
        if directory {
            self.folders
        } else {
            self.files
        }
    }
    fn local(&self, entries: &[LocalDirEntry]) -> io::Result<Vec<SearchHit>> {
        let mut hits = vec![];
        if self.terms.is_empty() {
            return Ok(hits);
        }
        for (i, e) in entries.iter().enumerate() {
            if i % 256 == 0 {
                check_cancel(self.cancel)?;
            }
            if e.name.is_empty() || e.full_path.is_empty() || !self.allowed(e.is_directory) {
                continue;
            }
            if let Some(value) = total(&self.terms, |term| {
                term.display_score(&e.name, e.is_directory, None)
            }) {
                let score = 2000 + value + fresh(self.today, days(e.modified_utc));
                let mut hit = make_hit(
                    &e.name,
                    e.full_path.clone(),
                    e.is_directory,
                    score,
                    &self.terms,
                );
                hit.in_current_folder = true;
                hits.push(hit);
            }
        }
        hits.sort_by(|a, b| {
            b.score.cmp(&a.score).then_with(|| {
                a.name
                    .to_uppercase()
                    .encode_utf16()
                    .cmp(b.name.to_uppercase().encode_utf16())
            })
        });
        Ok(hits)
    }
    fn apps<'a>(&self, launcher: &'a LauncherState, top: &mut Top<'a>) -> io::Result<()> {
        for app in launcher.categories.iter().flat_map(|c| &c.items) {
            check_cancel(self.cancel)?;
            let target = app_target(app);
            let Some(value) = total(&self.terms, |t| {
                t.display_score(app_name(app), false, Some(target))
            }) else {
                continue;
            };
            let mut score =
                value + 140 + (20.0 * (1.0 + f64::from(app.launch_count.max(0))).ln()) as i32;
            if let Some(date) = app.last_launched_utc {
                score += fresh(self.today, days(date));
            }
            if let Some(i) = self
                .recent
                .iter()
                .position(|s| path_key(s) == path_key(target))
            {
                score += 180 - i as i32;
            }
            if score > 0 {
                top.offer(score, Candidate::App(app));
            }
        }
        Ok(())
    }
    fn rank(
        &self,
        index: &CompactFileIndex,
        top: &mut Top,
        context: Option<&str>,
    ) -> io::Result<()> {
        let mut context = context.and_then(|s| normalize(s).ok()).map(|path| Context {
            id: index.find(&path),
            prefix: format!("{}\\", path_key(path.trim_end_matches('\\'))),
            nested: HashMap::new(),
        });
        let mut boost = |e| context.as_mut().map_or(0, |c| c.boost(index, e));
        let allowed = |e: Entry| !e.deleted() && e.parent >= 0 && self.allowed(e.directory());
        let mut recent = HashMap::new();
        for (i, path) in self.recent.iter().enumerate() {
            let Some(id) = index.find(&path.replace('/', "\\")) else {
                continue;
            };
            let e = index.entry(id);
            if recent.contains_key(&id) || !allowed(e) {
                continue;
            }
            recent.insert(id, 180 - i as i32);
            if self.terms.is_empty() {
                top.offer(1000 - i as i32 + boost(e), Candidate::Indexed(id));
            }
        }
        if self.terms.is_empty() {
            return Ok(());
        }
        for (i, &e) in index.entries.iter().enumerate() {
            if i % 256 == 0 {
                check_cancel(self.cancel)?;
            }
            if !allowed(e) {
                continue;
            }
            let Some(value) = total(&self.terms, |t| {
                t.file_score(index, e, self.terms.len() > 1)
            }) else {
                continue;
            };
            let id = i as i32;
            let score = value
                + recent.get(&id).copied().unwrap_or(0)
                + fresh(self.today, e.modified)
                + (24 - i32::from(e.depth)).max(0)
                + boost(e);
            top.offer(score, Candidate::Indexed(id));
        }
        Ok(())
    }
}

pub fn search(
    index: &CompactFileIndex,
    launcher: Option<&LauncherState>,
    settings: &SearchSettings,
    query: &str,
    mode: &str,
    context: Option<&str>,
    local: &[LocalDirEntry],
) -> Vec<SearchHit> {
    search_cancellable(
        index,
        launcher,
        settings,
        query,
        mode,
        context,
        local,
        &AtomicBool::new(false),
    )
    .expect("未启用取消")
}

#[allow(clippy::too_many_arguments)]
pub fn search_cancellable(
    index: &CompactFileIndex,
    launcher: Option<&LauncherState>,
    settings: &SearchSettings,
    query: &str,
    mode: &str,
    context: Option<&str>,
    local: &[LocalDirEntry],
    cancel: &AtomicBool,
) -> io::Result<Vec<SearchHit>> {
    check_cancel(cancel)?;
    let mode = mode.to_ascii_lowercase();
    let all = mode == "all" || mode.is_empty();
    let limit = settings.max_results.clamp(1, 100) as usize;
    let query = Query {
        terms: query.split_whitespace().map(Term::new).collect(),
        today: days(Utc::now()),
        files: all || mode == "file",
        folders: settings.include_folders && (all || mode == "folder"),
        recent: &settings.recent_opened,
        cancel,
    };
    let mut hits = query.local(local)?;
    if hits.len() >= limit {
        hits.truncate(limit);
        return Ok(hits);
    }
    let paths: HashSet<_> = hits.iter().map(|h| path_key(&h.full_path)).collect();
    let mut top = Top {
        items: Vec::with_capacity(limit),
        limit,
    };
    if settings.include_apps && (all || mode == "app") {
        if let Some(launcher) = launcher {
            query.apps(launcher, &mut top)?;
        }
    }
    if query.files || query.folders {
        query.rank(index, &mut top, context)?;
    }
    for (score, item) in top.items {
        check_cancel(cancel)?;
        let hit = item.hit(index, score, &query.terms);
        if paths.is_empty() || !paths.contains(&path_key(&hit.full_path)) {
            hits.push(hit);
        }
        if hits.len() == limit {
            break;
        }
    }
    Ok(hits)
}

pub struct SearchQueryEngine;
impl SearchQueryEngine {
    pub fn search(
        index: &CompactFileIndex,
        launcher: Option<&LauncherState>,
        settings: &SearchSettings,
        query: &str,
        mode: &str,
        context: Option<&str>,
        local: &[LocalDirEntry],
    ) -> Vec<SearchHit> {
        search(index, launcher, settings, query, mode, context, local)
    }
}
