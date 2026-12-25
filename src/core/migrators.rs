use super::{icon_cache::IconCacheStore, models::*};
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Read, Seek},
    path::{Path, PathBuf},
    rc::Rc,
};

fn bad() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "迁移数据无效或超出读取限制")
}
fn mark(state: &mut AppState, name: &str) {
    if !state.imported_sources.iter().any(|s| s == name) {
        state.imported_sources.push(name.to_string());
    }
}
fn json<T: serde::de::DeserializeOwned>(reader: impl Read, max: u64) -> io::Result<T> {
    let mut text = String::new();
    reader.take(max + 1).read_to_string(&mut text)?;
    if text.len() as u64 > max {
        return Err(bad());
    }
    Ok(serde_json::from_str(text.trim_start_matches('\u{feff}'))?)
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct OldRule {
    app: Option<String>,
    sign: Option<String>,
    name: Option<String>,
    action: Option<String>,
    action_value: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct OldInk {
    rules: Option<Vec<Option<OldRule>>>,
    templates: Option<Vec<Option<GestureTemplate>>>,
}

pub struct RightInkMigrator;
impl RightInkMigrator {
    pub fn import_into_state(
        path: impl AsRef<Path>,
        s: &mut AppState,
        overwrite: bool,
    ) -> io::Result<()> {
        let path = path.as_ref();
        let f = fs::File::open(path)?;
        if path
            .extension()
            .is_some_and(|v| v.eq_ignore_ascii_case("zip"))
        {
            Self::import_zip(f, s, overwrite)
        } else {
            Self::import_json(f, s, overwrite)
        }
    }
    pub fn import_zip(f: impl Read + Seek, s: &mut AppState, overwrite: bool) -> io::Result<()> {
        let mut zip = zip::ZipArchive::new(f)?;
        for i in 0..zip.len() {
            let entry = zip.by_index(i)?;
            if entry
                .name()
                .rsplit(['\\', '/'])
                .next()
                .unwrap_or("")
                .eq_ignore_ascii_case("RightInk.json")
            {
                if entry.size() > 67108864 {
                    return Err(bad());
                }
                return Self::import_json(entry, s, overwrite);
            }
        }
        Err(bad())
    }
    pub fn import_json(f: impl Read, s: &mut AppState, overwrite: bool) -> io::Result<()> {
        let old: OldInk = json(f, 67108864)?;
        if old.rules.is_none() && old.templates.is_none() {
            return Err(bad());
        }
        s.normalize();
        let g = &mut s.gesture;
        for t in old
            .templates
            .unwrap_or_default()
            .into_iter()
            .flatten()
            .filter(GestureTemplate::is_valid)
        {
            if let Some(item) = g.templates.iter_mut().find(|item| item.sign == t.sign) {
                if overwrite {
                    *item = t
                }
            } else {
                g.templates.push(t)
            }
        }
        for old in old.rules.unwrap_or_default().into_iter().flatten() {
            let sign = old.sign.unwrap_or_default();
            if sign.trim().is_empty() {
                continue;
            }
            let value = old
                .action
                .or(old.action_value)
                .unwrap_or_default()
                .trim()
                .to_string();
            let app = old.app.unwrap_or_default();
            let name = old.name.unwrap_or_default();
            let action_type = if value.eq_ignore_ascii_case("Settings") {
                "OpenSettings"
            } else if value.eq_ignore_ascii_case("ALT+Z") || name == "面板" {
                "ToggleLauncher"
            } else {
                "Shortcut"
            };
            let mut rule = GestureRule {
                sign,
                app: if app.trim().is_empty() {
                    "*"
                } else {
                    app.trim()
                }
                .into(),
                name,
                action_type: action_type.into(),
                action_value: value,
                ..Default::default()
            };
            if let Some(item) = g
                .rules
                .iter_mut()
                .find(|r| r.sign == rule.sign && r.app.eq_ignore_ascii_case(&rule.app))
            {
                if overwrite {
                    rule.id = item.id.clone();
                    *item = rule
                }
            } else {
                g.rules.push(rule)
            }
        }
        mark(s, "RightInk");
        Ok(())
    }
}

#[derive(Default, Debug, serde::Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct LegacyMigrationResult {
    pub source: String,
    pub categories_added: usize,
    pub apps_added: usize,
    pub rules_added: usize,
    pub icons_copied: usize,
    pub peek_settings_imported: bool,
    pub glass_settings_imported: bool,
    pub message: String,
}
fn legacy_root(p: &Path, source: &str) -> PathBuf {
    if p.as_os_str().is_empty() {
        PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join(source)
    } else {
        p.into()
    }
}
fn copy_glass(g: &mut GlassSettings, old: GlassSettings, peek: bool) {
    if peek {
        g.peek_width = old.window_width;
        g.peek_height = old.window_height
    }
    g.material_mode = old.material_mode;
    g.appearance = old.appearance;
    g.blur_radius = old.blur_radius;
    g.corner_radius = old.corner_radius;
    g.refraction_strength = old.refraction_strength;
    g.dispersion_strength = old.dispersion_strength;
    g.tint_opacity = old.tint_opacity;
}
pub struct LegacySuiteMigrator;
impl LegacySuiteMigrator {
    pub fn default_right_desk_root() -> PathBuf {
        legacy_root(Path::new(""), "RightDesk")
    }
    pub fn default_right_peek_root() -> PathBuf {
        legacy_root(Path::new(""), "RightPeek")
    }
    pub fn import_right_desk(
        root: impl AsRef<Path>,
        s: &mut AppState,
        cache: Option<&IconCacheStore>,
        overwrite: bool,
    ) -> io::Result<LegacyMigrationResult> {
        let root = legacy_root(root.as_ref(), "RightDesk");
        let mut old: AppState = json(fs::File::open(root.join("config.json"))?, 33554432)?;
        old.normalize();
        let mut r = LegacyMigrationResult {
            source: "RightDesk".into(),
            ..Default::default()
        };
        let cats = &mut s.launcher.categories;
        if overwrite {
            cats.clear();
            s.gesture.rules.clear();
            s.gesture.templates.clear();
        }
        for cat in old.launcher.categories {
            let i = cats
                .iter()
                .position(|c| c.name.to_lowercase() == cat.name.to_lowercase())
                .unwrap_or_else(|| {
                    cats.push(CategoryItem {
                        name: cat.name,
                        icon_key: cat.icon_key,
                        color: cat.color,
                        ..Default::default()
                    });
                    r.categories_added += 1;
                    cats.len() - 1
                });
            let items = &mut cats[i].items;
            for mut app in cat.items {
                if !overwrite
                    && items.iter().any(|a| {
                        a.target_path.to_lowercase() == app.target_path.to_lowercase()
                            && a.arguments.to_lowercase() == app.arguments.to_lowercase()
                    })
                {
                    continue;
                }
                if let Some(cache) = cache {
                    if !app.icon_hash.is_empty() && !app.icon_hash.contains(['/', '\\', ':']) {
                        let png = root.join("icons").join(format!("{}.png", app.icon_hash));
                        if let Ok(hash) = fs::read(png).and_then(|data| cache.save_png(&data)) {
                            app.icon_hash = hash;
                            r.icons_copied += 1
                        }
                    }
                }
                app.id = new_id();
                app.created_utc = Some(chrono::Utc::now());
                items.push(app);
                r.apps_added += 1
            }
        }
        for t in old.gesture.templates {
            if !s.gesture.templates.iter().any(|x| x.sign == t.sign) {
                s.gesture.templates.push(t)
            }
        }
        for rule in old.gesture.rules {
            let matches =
                |r: &GestureRule| r.sign == rule.sign && r.app.eq_ignore_ascii_case(&rule.app);
            if overwrite {
                s.gesture.rules.retain(|r| !matches(r))
            }
            if !s.gesture.rules.iter().any(matches) {
                s.gesture.rules.push(rule);
                r.rules_added += 1
            }
        }
        if overwrite {
            copy_glass(&mut s.glass, old.glass, false);
            r.glass_settings_imported = true
        }
        mark(s, &r.source);
        s.normalize();
        r.message = format!(
            "已从 RightDesk 导入 {} 个分类、{} 个应用、{} 条手势、{} 个图标。",
            r.categories_added, r.apps_added, r.rules_added, r.icons_copied
        );
        Ok(r)
    }
    pub fn import_right_peek(
        root: impl AsRef<Path>,
        s: &mut AppState,
        overwrite_glass: bool,
    ) -> io::Result<LegacyMigrationResult> {
        let root = legacy_root(root.as_ref(), "RightPeek");
        let mut value: serde_json::Value =
            json(fs::File::open(root.join("config.json"))?, 33554432)?;
        let obj = value.as_object_mut().ok_or_else(bad)?;
        obj.entry("CloseOnBlur").or_insert(true.into());
        let glass: Option<GlassSettings> =
            serde_json::from_value(obj.remove("Glass").unwrap_or_default())?;
        s.peek = serde_json::from_value(value)?;
        let mut r = LegacyMigrationResult {
            source: "RightPeek".into(),
            peek_settings_imported: true,
            ..Default::default()
        };
        if let Some(g) = glass.filter(|_| overwrite_glass) {
            copy_glass(&mut s.glass, g, true);
            r.glass_settings_imported = true
        }
        mark(s, &r.source);
        s.normalize();
        r.message = format!(
            "已从 RightPeek 导入快览偏好设置{}。",
            if r.glass_settings_imported {
                "及玻璃外观参数"
            } else {
                ""
            }
        );
        Ok(r)
    }
}

// NRBF 只读对象表。对象间只存编号，支持前向引用及环，不实例化类型。
enum Value {
    Null,
    Ref(i32),
    Text(String),
    Bytes(Vec<u8>),
    Int(i32),
    Array(Vec<Value>),
    Node(HashMap<String, Value>),
}
use Value::*;
type Schema = Vec<(String, Option<u8>)>;
struct Parser<'a> {
    input: &'a [u8],
    slots: usize,
    objects: HashMap<i32, Value>,
    schemas: HashMap<i32, Rc<Schema>>,
}
type Result<T> = io::Result<T>;
impl<'a> Parser<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (v, rest) = self.input.split_at_checked(n).ok_or_else(bad)?;
        self.input = rest;
        Ok(v)
    }
    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn int(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn count(&mut self) -> Result<usize> {
        usize::try_from(self.int()?).map_err(|_| bad())
    }
    fn string(&mut self) -> Result<String> {
        let mut n = 0;
        for shift in (0..=28).step_by(7) {
            let b = self.byte()?;
            if shift == 28 && b > 7 {
                return Err(bad());
            }
            n |= usize::from(b & 127) << shift;
            if b < 128 {
                return String::from_utf8(self.take(n)?.to_vec()).map_err(|_| bad());
            }
        }
        Err(bad())
    }
    fn reserve(&mut self, n: usize) -> Result<()> {
        self.slots = self.slots.checked_sub(n).ok_or_else(bad)?;
        Ok(())
    }
    fn next(&mut self) -> Result<u8> {
        loop {
            let t = self.byte()?;
            if t != 12 {
                return Ok(t);
            }
            self.int()?;
            self.string()?;
        }
    }
    fn read(&mut self) -> Result<Value> {
        if self.byte()? != 0 {
            return Err(bad());
        }
        let id = self.int()?;
        self.int()?;
        if self.int()? != 1 || self.int()? != 0 {
            return Err(bad());
        }
        loop {
            let t = self.next()?;
            if t == 11 {
                break;
            }
            self.record(t, 1)?;
        }
        if !self.objects.contains_key(&id) {
            return Err(bad());
        }
        Ok(Ref(id))
    }
    fn primitive(&mut self, t: u8) -> Result<Value> {
        macro_rules! num {
            ($ty:ty) => {
                Text(
                    <$ty>::from_le_bytes(
                        self.take(std::mem::size_of::<$ty>())?.try_into().unwrap(),
                    )
                    .to_string(),
                )
            };
        }
        Ok(match t {
            1 => Text(if self.byte()? != 0 { "True" } else { "False" }.into()),
            2 => num!(u8),
            3 => {
                let n = match self.input.first().ok_or_else(bad)? {
                    0..=127 => 1,
                    194..=223 => 2,
                    224..=239 => 3,
                    _ => return Err(bad()),
                };
                Text(
                    std::str::from_utf8(self.take(n)?)
                        .map_err(|_| bad())?
                        .into(),
                )
            }
            5 => {
                let v = self.string()?;
                v.parse::<f64>().map_err(|_| bad())?;
                Text(v)
            }
            6 => num!(f64),
            7 => num!(i16),
            8 => Int(self.int()?),
            9 | 12 => num!(i64),
            10 => num!(i8),
            11 => num!(f32),
            13 | 16 => num!(u64),
            14 => num!(u16),
            15 => num!(u32),
            17 => Null,
            18 => Text(self.string()?),
            _ => return Err(bad()),
        })
    }
    fn additional(&mut self, t: u8) -> Result<Option<u8>> {
        match t {
            0 => return self.byte().map(Some),
            1 | 2 | 5 | 6 => (),
            3 => {
                self.string()?;
            }
            4 => {
                self.string()?;
                self.int()?;
            }
            7 => {
                self.byte()?;
            }
            _ => return Err(bad()),
        }
        Ok(None)
    }
    fn record(&mut self, t: u8, depth: usize) -> Result<Value> {
        if depth > 128 {
            return Err(bad());
        }
        match t {
            8 => {
                let p = self.byte()?;
                return self.primitive(p);
            }
            9 => return self.int().map(Ref),
            10 => return Ok(Null),
            1 | 4..=7 | 15..=17 => (),
            _ => return Err(bad()),
        }
        let id = self.int()?;
        self.reserve(1)?;
        if id == 0 || self.objects.insert(id, Null).is_some() {
            return Err(bad());
        }
        let v = match t {
            6 => Text(self.string()?),
            1 | 4 | 5 => {
                let schema = if t == 1 {
                    let k = self.int()?;
                    self.schemas.get(&k).cloned().ok_or_else(bad)?
                } else {
                    self.string()?;
                    let n = self.count()?;
                    if n > 65536 {
                        return Err(bad());
                    }
                    self.reserve(n)?;
                    let mut fields = Vec::new();
                    for _ in 0..n {
                        fields.push((self.string()?.to_lowercase(), None));
                    }
                    for (field, &kind) in fields.iter_mut().zip(self.take(n)?) {
                        field.1 = self.additional(kind)?;
                    }
                    if t == 5 {
                        self.int()?;
                    }
                    let rc = Rc::new(fields);
                    self.schemas.insert(id, rc.clone());
                    rc
                };
                self.reserve(schema.len())?;
                let mut node = HashMap::new();
                for (name, p) in schema.iter() {
                    let field = if let Some(kind) = p {
                        self.primitive(*kind)?
                    } else {
                        let kind = self.next()?;
                        self.record(kind, depth + 1)?
                    };
                    node.insert(name.clone(), field);
                }
                Node(node)
            }
            _ => {
                let (n, p) = if t == 7 {
                    let shape = self.byte()?;
                    let rank = self.count()?;
                    if shape > 5 || !(1..=32).contains(&rank) {
                        return Err(bad());
                    }
                    let mut n = 1usize;
                    for _ in 0..rank {
                        n = n
                            .checked_mul(self.count()?)
                            .filter(|c| *c <= i32::MAX as usize)
                            .ok_or_else(bad)?;
                    }
                    if shape >= 3 {
                        self.take(4 * rank)?;
                    }
                    let k = self.byte()?;
                    (n, self.additional(k)?)
                } else {
                    (
                        self.count()?,
                        if t == 15 { Some(self.byte()?) } else { None },
                    )
                };
                if p == Some(2) {
                    Bytes(self.take(n)?.to_vec())
                } else {
                    self.reserve(n)?;
                    let mut a = Vec::new();
                    while a.len() < n {
                        if let Some(k) = p {
                            a.push(self.primitive(k)?);
                            continue;
                        }
                        let k = self.next()?;
                        if k == 13 || k == 14 {
                            let run = if k == 13 {
                                self.byte()? as usize
                            } else {
                                self.count()?
                            };
                            if run == 0 || run > n - a.len() {
                                return Err(bad());
                            }
                            a.resize_with(a.len() + run, || Null);
                        } else {
                            a.push(self.record(k, depth + 1)?)
                        }
                    }
                    Array(a)
                }
            }
        };
        self.objects.insert(id, v);
        Ok(Ref(id))
    }
    fn resolve<'b>(&'b self, v: &'b Value) -> Result<&'b Value> {
        if let Ref(id) = v {
            self.objects.get(id).ok_or_else(bad)
        } else {
            Ok(v)
        }
    }
    fn field<'b>(&'b self, v: &'b Value, name: &str) -> Result<&'b Value> {
        let Node(fields) = self.resolve(v)? else {
            return Ok(&Null);
        };
        let name = name.to_lowercase();
        self.resolve(
            fields
                .get(&name)
                .or_else(|| fields.get(&format!("<{name}>k__backingfield")))
                .unwrap_or(&Null),
        )
    }
    fn text(&self, v: &Value, name: &str) -> Result<String> {
        let mut value = self.field(v, name)?;
        if matches!(value, Node(_)) {
            value = self.field(value, "value__")?
        }
        Ok(match value {
            Text(s) => s.clone(),
            Int(n) => n.to_string(),
            _ => String::new(),
        })
    }
    fn flag(&self, v: &Value, name: &str) -> Result<bool> {
        match self.text(v, name)?.to_lowercase().as_str() {
            "" | "false" | "0" => Ok(false),
            "true" | "1" => Ok(true),
            _ => Err(bad()),
        }
    }
    fn items<'b>(&'b self, c: &'b Value) -> Result<Vec<&'b Value>> {
        if matches!(c, Null) {
            return Ok(vec![]);
        }
        let mut list = c;
        for key in ["Collection\x601+items", "items"] {
            let v = self.field(c, key)?;
            if !matches!(v, Null) {
                list = v;
                break;
            }
        }
        let (Array(a), Int(n)) = (self.field(list, "_items")?, self.field(list, "_size")?) else {
            return Err(bad());
        };
        let mut items = Vec::new();
        for v in a.get(..*n as usize).ok_or_else(bad)? {
            let item = self.resolve(v)?;
            if !matches!(item, Null) {
                items.push(item)
            }
        }
        Ok(items)
    }
}

#[derive(Default, Debug, serde::Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct GeekDeskCategoryPreview {
    pub menu_id: String,
    pub name: String,
    pub geometry: String,
    pub color: String,
    pub menu_type: String,
    pub link_path: String,
    pub app_count: usize,
    pub embedded_png_count: usize,
}
#[derive(Default, Debug, serde::Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct GeekDeskImportResult {
    pub categories: Vec<GeekDeskCategoryPreview>,
    pub warnings: Vec<String>,
    pub total_apps: usize,
    pub embedded_png_count: usize,
    pub skipped_encrypted_count: usize,
    pub duplicate_count: usize,
    pub imported_apps: usize,
    pub updated_apps: usize,
    pub imported_categories: usize,
}
pub type GeekDeskImportPreview = GeekDeskImportResult;
fn key(parts: &[&str]) -> String {
    let raw: String = parts
        .iter()
        .map(|v| format!("{}:{v}", v.encode_utf16().count()))
        .collect();
    format!("GeekDesk:{}", IconCacheStore::hash(raw.as_bytes()))
}
pub struct GeekDeskNrbfReader;
impl GeekDeskNrbfReader {
    pub fn preview(path: impl AsRef<Path>) -> Result<GeekDeskImportPreview> {
        Self::read(path.as_ref(), &mut AppState::default(), None, false)
    }
    pub fn import_into_state(
        path: impl AsRef<Path>,
        state: &mut AppState,
        cache: &IconCacheStore,
        overwrite: bool,
    ) -> Result<GeekDeskImportResult> {
        let mut staged = state.clone();
        let r = Self::read(path.as_ref(), &mut staged, Some(cache), overwrite)?;
        *state = staged;
        Ok(r)
    }
    fn read(
        path: &Path,
        s: &mut AppState,
        cache: Option<&IconCacheStore>,
        overwrite: bool,
    ) -> Result<GeekDeskImportResult> {
        let data = fs::read(path)?;
        let mut p = Parser {
            input: &data,
            slots: 8000000,
            objects: HashMap::new(),
            schemas: HashMap::new(),
        };
        let root = p.read()?;
        let menus = p.field(&root, "menuList")?;
        if matches!(menus, Null) {
            return Err(bad());
        }
        s.normalize();
        let mut r = GeekDeskImportResult::default();
        let mut seen = HashSet::new();
        let cats = &mut s.launcher.categories;
        let mut by_key = HashMap::new();
        for (i, c) in cats.iter().enumerate() {
            for (j, a) in c.items.iter().enumerate() {
                if !a.source_key.is_empty() {
                    by_key.insert(a.source_key.clone(), (i, j));
                }
            }
        }
        for menu in p.items(menus)? {
            if p.flag(menu, "isEncrypt")? {
                r.skipped_encrypted_count += 1;
                r.warnings.push("已跳过加密分类".into());
                continue;
            }
            let mut info = GeekDeskCategoryPreview {
                menu_id: p.text(menu, "menuId")?,
                name: p.text(menu, "menuName")?,
                geometry: p.text(menu, "menuGeometry")?,
                color: p.text(menu, "geometryColor")?,
                menu_type: p.text(menu, "menuType")?,
                link_path: p.text(menu, "linkPath")?,
                ..Default::default()
            };
            let id = key(&[
                "menu",
                if info.menu_id.is_empty() {
                    &info.name
                } else {
                    &info.menu_id
                },
            ]);
            let target = cats.iter().position(|c| c.id == id).unwrap_or_else(|| {
                cats.push(CategoryItem {
                    id: id.clone(),
                    name: info.name.clone(),
                    icon_key: info.geometry.clone(),
                    color: info.color.clone(),
                    ..Default::default()
                });
                if cache.is_some() {
                    r.imported_categories += 1
                }
                cats.len() - 1
            });
            if overwrite {
                let c = &mut cats[target];
                c.name = info.name.clone();
                c.icon_key = info.geometry.clone();
                c.color = info.color.clone();
            }
            for icon in p.items(p.field(menu, "iconList")?)? {
                info.app_count += 1;
                r.total_apps += 1;
                if r.total_apps > 8000000 {
                    return Err(bad());
                }
                let mut png = None;
                for field in ["imageByteArr", "defaultImage"] {
                    if let Bytes(data) = p.field(icon, field)? {
                        if IconCacheStore::is_png(data) {
                            png = Some(data);
                            info.embedded_png_count += 1;
                            r.embedded_png_count += 1;
                            break;
                        }
                    }
                }
                let name = p.text(icon, "name")?;
                let mut path = p.text(icon, "path")?;
                if path.is_empty() {
                    path = p.text(icon, "relativePath")?
                }
                let link = p.text(icon, "lnkPath")?;
                let args = p.text(icon, "startArg")?;
                let k = key(&[
                    &id,
                    &path.to_uppercase(),
                    &link.to_uppercase(),
                    &args,
                    if path.is_empty() && link.is_empty() {
                        &name
                    } else {
                        ""
                    },
                ]);
                if !seen.insert(k.clone()) {
                    r.duplicate_count += 1;
                    continue;
                }
                let Some(cache) = cache else { continue };
                let app = if let Some(&(i, j)) = by_key.get(&k) {
                    r.duplicate_count += 1;
                    if !overwrite {
                        continue;
                    }
                    r.updated_apps += 1;
                    &mut cats[i].items[j]
                } else {
                    r.imported_apps += 1;
                    cats[target].items.push(AppEntry {
                        source_key: k,
                        ..Default::default()
                    });
                    cats[target].items.last_mut().unwrap()
                };
                app.name = name;
                app.target_path = path;
                app.lnk_path = link;
                app.arguments = args;
                app.run_as_admin = p.flag(icon, "adminStartUp")?;
                app.launch_count = p.text(icon, "count")?.parse::<i32>().unwrap_or(0).max(0);
                app.icon_hash = if let Some(bytes) = png {
                    cache.save_png(bytes)?
                } else {
                    String::new()
                };
            }
            r.categories.push(info)
        }
        mark(s, "GeekDesk");
        Ok(r)
    }
}
