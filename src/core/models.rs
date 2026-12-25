use super::{hotkey::HotkeySpec, update_logic::UpdateLogic};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashSet;

// 核心逻辑使用 String，单独保留 C# 可空字段的原始 null 状态，避免和显式空串混淆。
macro_rules! nullable_strings {
    ($ty:ident,$($key:literal),+) => {
        impl<'de> Deserialize<'de> for $ty {
            fn deserialize<D:Deserializer<'de>>(d:D)->Result<Self,D::Error>{
                let value=serde_json::Value::deserialize(d)?;
                let mut mask=0u16;
                for (i,k) in [$($key),+].iter().enumerate(){
                    if value.get(*k).is_some_and(serde_json::Value::is_null){mask|=1<<i;}
                }
                let mut out=Self::deserialize(value).map_err(serde::de::Error::custom)?;
                out.null_fields=mask;
                Ok(out)
            }
        }
        impl Serialize for $ty{
            fn serialize<S:serde::Serializer>(&self,s:S)->Result<S::Ok,S::Error>{
                if self.null_fields==0{return Self::serialize(self,s)}
                let mut value=Self::serialize(self,serde_json::value::Serializer).map_err(serde::ser::Error::custom)?;
                for (i,k) in [$($key),+].iter().enumerate(){
                    if self.null_fields&(1<<i)!=0 && value[*k]==""{value[*k]=serde_json::Value::Null}
                }
                value.serialize(s)
            }
        }
    }
}
pub type RecentOpenedItem = String;
pub type LauncherState = LauncherSettings;
const ADDED: &[&str] = &[
    "site-packages",
    "Code Cache",
    "GPUCache",
    "Crashpad",
    "Service Worker",
    "CacheStorage",
    "Temp",
    "tmp",
    ".gradle",
    ".m2",
    ".cargo",
    "target",
    ".nuget",
];
fn exclusions() -> Vec<String> {
    ADDED
        .iter()
        .chain(
            [
                "Windows",
                "$Recycle.Bin",
                "System Volume Information",
                "WinSxS",
                "node_modules",
                ".git",
                ".hg",
                ".svn",
                "__pycache__",
                ".venv",
                "venv",
                ".conda",
                ".cache",
                ".npm",
                ".pnpm-store",
                "obj",
                "bin",
                "AppData",
                "ProgramData",
            ]
            .iter(),
        )
        .map(|s| s.to_string())
        .collect()
}
pub(crate) fn new_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let mut digest = sha2::Sha256::new();
    use sha2::Digest;
    digest.update(std::process::id().to_le_bytes());
    digest.update(
        Utc::now()
            .timestamp_nanos_opt()
            .unwrap_or_default()
            .to_le_bytes(),
    );
    digest.update(SEQ.fetch_add(1, Ordering::Relaxed).to_le_bytes());
    format!("{:x}", digest.finalize())[..32].into()
}
fn nullable<'de, T: Default + Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}
fn collection<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Vec<T>, D::Error> {
    Ok(Option::<Vec<Option<T>>>::deserialize(d)?
        .unwrap_or_default()
        .into_iter()
        .flatten()
        .collect())
}
fn exclude<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    Ok(Option::<Vec<Option<String>>>::deserialize(d)?
        .map(|v| v.into_iter().flatten().collect())
        .unwrap_or_else(exclusions))
}
fn process_list<'de, D: Deserializer<'de>>(d: D, fallback: &str) -> Result<Vec<String>, D::Error> {
    Ok(Option::<Vec<Option<String>>>::deserialize(d)?
        .map(|v| v.into_iter().flatten().collect())
        .unwrap_or_else(|| vec![fallback.into()]))
}
fn allow<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    process_list(d, "chrome.exe")
}
fn ignore<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    process_list(d, "Photoshop.exe")
}

mod dotnet_date {
    use super::*;
    use serde::{de::Error, Serializer};
    pub fn serialize<S: Serializer>(
        value: &Option<DateTime<Utc>>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(t) => s.serialize_str(&format!("/Date({})/", t.timestamp_millis())),
            None => s.serialize_none(),
        }
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<DateTime<Utc>>, D::Error> {
        let Some(s) = Option::<String>::deserialize(d)? else {
            return Ok(None);
        };
        let t = if let Some(v) = s.strip_prefix("/Date(").and_then(|s| s.strip_suffix(")/")) {
            // 偏移量只标识源时区，毫秒数本身已是 UTC。
            let ms = match v.as_bytes().len().checked_sub(5) {
                Some(i)
                    if matches!(v.as_bytes()[i], b'+' | b'-')
                        && i > 0
                        && v.as_bytes()[i + 1..].iter().all(u8::is_ascii_digit) =>
                {
                    &v[..i]
                }
                _ => v,
            };
            ms.parse().ok().and_then(DateTime::from_timestamp_millis)
        } else {
            s.parse::<DateTime<Utc>>()
                .ok()
                .or_else(|| s.parse::<chrono::NaiveDateTime>().ok().map(|d| d.and_utc()))
        };
        t.map(Some).ok_or_else(|| D::Error::custom("无效日期"))
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct AppState {
    #[serde(deserialize_with = "nullable")]
    pub schema_version: i32,
    #[serde(deserialize_with = "nullable")]
    pub launcher: LauncherSettings,
    #[serde(deserialize_with = "nullable")]
    pub glass: GlassSettings,
    #[serde(deserialize_with = "nullable")]
    pub gesture: GestureSettings,
    #[serde(deserialize_with = "nullable")]
    pub peek: PeekSettings,
    #[serde(deserialize_with = "nullable")]
    pub search: SearchSettings,
    #[serde(deserialize_with = "nullable")]
    pub update: UpdateSettings,
    #[serde(deserialize_with = "collection")]
    pub imported_sources: Vec<String>,
}
impl Default for AppState {
    fn default() -> Self {
        Self {
            schema_version: 3,
            launcher: Default::default(),
            glass: Default::default(),
            gesture: Default::default(),
            peek: Default::default(),
            search: Default::default(),
            update: Default::default(),
            imported_sources: Default::default(),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct SearchSettings {
    #[serde(deserialize_with = "nullable")]
    pub enabled: bool,
    #[serde(deserialize_with = "nullable")]
    pub include_apps: bool,
    #[serde(deserialize_with = "nullable")]
    pub include_folders: bool,
    #[serde(deserialize_with = "nullable")]
    pub show_hidden: bool,
    #[serde(deserialize_with = "nullable")]
    pub close_on_blur: bool,
    #[serde(deserialize_with = "nullable")]
    pub explorer_type_to_search: bool,
    #[serde(deserialize_with = "nullable")]
    pub file_dialog_dock: bool,
    #[serde(deserialize_with = "nullable")]
    pub quick_switch: bool,
    #[serde(deserialize_with = "nullable")]
    pub double_ctrl_interval_ms: i32,
    #[serde(deserialize_with = "nullable")]
    pub max_results: i32,
    #[serde(deserialize_with = "nullable")]
    pub max_indexed_files: i32,
    #[serde(deserialize_with = "collection")]
    pub custom_roots: Vec<String>,
    #[serde(deserialize_with = "collection")]
    pub recent_opened: Vec<RecentOpenedItem>,
    #[serde(deserialize_with = "exclude")]
    pub exclude_dir_names: Vec<String>,
}
impl Default for SearchSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            include_apps: true,
            include_folders: true,
            show_hidden: Default::default(),
            close_on_blur: true,
            explorer_type_to_search: true,
            file_dialog_dock: true,
            quick_switch: true,
            double_ctrl_interval_ms: 360,
            max_results: 40,
            max_indexed_files: 2000000,
            custom_roots: Default::default(),
            recent_opened: Default::default(),
            exclude_dir_names: exclusions(),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct UpdateSettings {
    #[serde(deserialize_with = "nullable")]
    pub auto_check: bool,
    #[serde(deserialize_with = "nullable")]
    pub mirror_prefix: String,
    #[serde(deserialize_with = "nullable")]
    pub last_checked_utc: String,
}
impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            auto_check: true,
            mirror_prefix: "".into(),
            last_checked_utc: "".into(),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase", remote = "Self")]
pub struct LauncherSettings {
    #[serde(skip)]
    pub null_fields: u16,
    #[serde(deserialize_with = "collection")]
    pub categories: Vec<CategoryItem>,
    #[serde(deserialize_with = "nullable")]
    pub sort_mode: String,
    #[serde(deserialize_with = "nullable")]
    pub last_category_id: String,
    #[serde(deserialize_with = "nullable")]
    pub columns: i32,
    #[serde(deserialize_with = "nullable")]
    pub icon_size: i32,
    #[serde(deserialize_with = "nullable")]
    pub hide_after_launch: bool,
    #[serde(deserialize_with = "nullable")]
    pub close_on_blur: bool,
}
nullable_strings!(LauncherSettings, "LastCategoryId");
impl Default for LauncherSettings {
    fn default() -> Self {
        Self {
            null_fields: 1,
            categories: Default::default(),
            sort_mode: "Manual".into(),
            last_category_id: Default::default(),
            columns: 5,
            icon_size: 52,
            hide_after_launch: true,
            close_on_blur: true,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase", remote = "Self")]
pub struct CategoryItem {
    #[serde(skip)]
    pub null_fields: u16,
    #[serde(deserialize_with = "nullable")]
    pub id: String,
    #[serde(deserialize_with = "nullable")]
    pub name: String,
    #[serde(deserialize_with = "nullable")]
    pub icon_key: String,
    #[serde(deserialize_with = "nullable")]
    pub color: String,
    #[serde(deserialize_with = "collection")]
    pub items: Vec<AppEntry>,
}
nullable_strings!(CategoryItem, "Name", "IconKey", "Color");
impl Default for CategoryItem {
    fn default() -> Self {
        Self {
            null_fields: 7,
            id: new_id(),
            name: Default::default(),
            icon_key: Default::default(),
            color: Default::default(),
            items: Default::default(),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase", remote = "Self")]
pub struct AppEntry {
    #[serde(skip)]
    pub null_fields: u16,
    #[serde(deserialize_with = "nullable")]
    pub id: String,
    #[serde(deserialize_with = "nullable")]
    pub name: String,
    #[serde(deserialize_with = "nullable")]
    pub target_path: String,
    #[serde(deserialize_with = "nullable")]
    pub lnk_path: String,
    #[serde(deserialize_with = "nullable")]
    pub arguments: String,
    #[serde(deserialize_with = "nullable")]
    pub working_directory: String,
    #[serde(deserialize_with = "nullable")]
    pub icon_hash: String,
    #[serde(deserialize_with = "nullable")]
    pub source_key: String,
    #[serde(deserialize_with = "nullable")]
    pub run_as_admin: bool,
    #[serde(deserialize_with = "nullable")]
    pub launch_count: i32,
    #[serde(with = "dotnet_date")]
    pub last_launched_utc: Option<DateTime<Utc>>,
    #[serde(with = "dotnet_date")]
    pub created_utc: Option<DateTime<Utc>>,
}
nullable_strings!(
    AppEntry,
    "Name",
    "TargetPath",
    "LnkPath",
    "Arguments",
    "WorkingDirectory",
    "IconHash",
    "SourceKey"
);
impl Default for AppEntry {
    fn default() -> Self {
        Self {
            null_fields: 127,
            id: new_id(),
            name: Default::default(),
            target_path: Default::default(),
            lnk_path: Default::default(),
            arguments: Default::default(),
            working_directory: Default::default(),
            icon_hash: Default::default(),
            source_key: Default::default(),
            run_as_admin: Default::default(),
            launch_count: Default::default(),
            last_launched_utc: Default::default(),
            created_utc: Some(Utc::now()),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct GlassSettings {
    #[serde(deserialize_with = "nullable")]
    pub material_mode: String,
    #[serde(deserialize_with = "nullable")]
    pub appearance: String,
    #[serde(deserialize_with = "nullable")]
    pub blur_radius: i32,
    #[serde(deserialize_with = "nullable")]
    pub corner_radius: i32,
    #[serde(deserialize_with = "nullable")]
    pub window_width: i32,
    #[serde(deserialize_with = "nullable")]
    pub window_height: i32,
    #[serde(deserialize_with = "nullable")]
    pub peek_width: i32,
    #[serde(deserialize_with = "nullable")]
    pub peek_height: i32,
    #[serde(deserialize_with = "nullable")]
    pub refraction_strength: f64,
    #[serde(deserialize_with = "nullable")]
    pub dispersion_strength: f64,
    #[serde(deserialize_with = "nullable")]
    pub tint_opacity: f64,
    #[serde(deserialize_with = "nullable")]
    pub low_memory_mode: bool,
    #[serde(deserialize_with = "nullable")]
    pub live_drag_refraction: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_x: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_y: Option<i32>,
}
impl Default for GlassSettings {
    fn default() -> Self {
        Self {
            material_mode: "liquid".into(),
            appearance: "auto".into(),
            blur_radius: 16,
            corner_radius: 24,
            window_width: 940,
            window_height: 620,
            peek_width: 960,
            peek_height: 680,
            refraction_strength: 0.55,
            dispersion_strength: 0.28,
            tint_opacity: 0.42,
            low_memory_mode: Default::default(),
            live_drag_refraction: true,
            window_x: None,
            window_y: None,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct PeekSettings {
    #[serde(deserialize_with = "nullable")]
    pub enabled: bool,
    #[serde(deserialize_with = "nullable")]
    pub trigger_hotkey: String,
    #[serde(deserialize_with = "nullable")]
    pub word_preview_mode: String,
    #[serde(deserialize_with = "nullable")]
    pub close_on_blur: bool,
    #[serde(deserialize_with = "nullable")]
    pub pin_by_default: bool,
    #[serde(deserialize_with = "nullable")]
    pub enable_arrow_navigation: bool,
    #[serde(deserialize_with = "nullable")]
    pub auto_size_by_content: bool,
    #[serde(deserialize_with = "nullable")]
    pub html_default_rendered: bool,
    #[serde(deserialize_with = "nullable")]
    pub max_text_preview_bytes: i32,
}
impl Default for PeekSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            trigger_hotkey: "Space".into(),
            word_preview_mode: "fast".into(),
            close_on_blur: false,
            pin_by_default: false,
            enable_arrow_navigation: true,
            auto_size_by_content: true,
            html_default_rendered: true,
            max_text_preview_bytes: 524288,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct GestureSettings {
    #[serde(deserialize_with = "nullable")]
    pub enabled: bool,
    #[serde(deserialize_with = "nullable")]
    pub ignore_full_screen: bool,
    #[serde(deserialize_with = "ignore")]
    pub exclude_processes: Vec<String>,
    #[serde(deserialize_with = "allow")]
    pub full_screen_allow_processes: Vec<String>,
    #[serde(deserialize_with = "nullable")]
    pub start_distance: i32,
    #[serde(deserialize_with = "nullable")]
    pub timeout_ms: i32,
    #[serde(deserialize_with = "nullable")]
    pub sensitive: i32,
    #[serde(deserialize_with = "nullable")]
    pub hud_font_size: i32,
    #[serde(deserialize_with = "nullable")]
    pub hud_offset: i32,
    #[serde(deserialize_with = "nullable")]
    pub trail_color: String,
    #[serde(deserialize_with = "nullable")]
    pub fail_color: String,
    #[serde(deserialize_with = "nullable")]
    pub trail_width: f64,
    #[serde(deserialize_with = "collection")]
    pub rules: Vec<GestureRule>,
    #[serde(deserialize_with = "collection")]
    pub templates: Vec<GestureTemplate>,
}
impl Default for GestureSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            ignore_full_screen: true,
            exclude_processes: vec!["Photoshop.exe".into()],
            full_screen_allow_processes: vec!["chrome.exe".into()],
            start_distance: 5,
            timeout_ms: 1000,
            sensitive: 50,
            hud_font_size: 18,
            hud_offset: 150,
            trail_color: "#F59E42".into(),
            fail_color: "#94A3B8".into(),
            trail_width: 3.5,
            rules: Default::default(),
            templates: Default::default(),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase", remote = "Self")]
pub struct GestureRule {
    #[serde(skip)]
    pub null_fields: u16,
    #[serde(deserialize_with = "nullable")]
    pub id: String,
    #[serde(deserialize_with = "nullable")]
    pub app: String,
    #[serde(deserialize_with = "nullable")]
    pub sign: String,
    #[serde(deserialize_with = "nullable")]
    pub name: String,
    #[serde(deserialize_with = "nullable")]
    pub action_type: String,
    #[serde(deserialize_with = "nullable")]
    pub action_value: String,
    #[serde(deserialize_with = "nullable")]
    pub app_entry_id: String,
}
nullable_strings!(
    GestureRule,
    "Id",
    "App",
    "Sign",
    "Name",
    "ActionType",
    "ActionValue",
    "AppEntryId"
);
impl Default for GestureRule {
    fn default() -> Self {
        Self {
            null_fields: 108,
            id: new_id(),
            app: "*".into(),
            sign: Default::default(),
            name: Default::default(),
            action_type: "Shortcut".into(),
            action_value: Default::default(),
            app_entry_id: Default::default(),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct GestureTemplate {
    #[serde(deserialize_with = "nullable")]
    pub sign: String,
    #[serde(deserialize_with = "nullable")]
    pub data: Vec<f64>,
}
impl Default for GestureTemplate {
    fn default() -> Self {
        Self {
            sign: Default::default(),
            data: Vec::new(),
        }
    }
}

pub struct GestureActionType;
impl GestureActionType {
    pub const TOGGLE_LAUNCHER: &'static str = "ToggleLauncher";
    pub const LAUNCH_APP: &'static str = "LaunchApp";
    pub const SHORTCUT: &'static str = "Shortcut";
    pub const OPEN_SETTINGS: &'static str = "OpenSettings";
    pub const QUICK_PEEK_SELECTED: &'static str = "QuickPeekSelected";
    pub const TOGGLE_QUICK_SEARCH: &'static str = "ToggleQuickSearch";
}
fn clean(v: &mut Vec<String>) {
    let mut seen = HashSet::new();
    v.retain_mut(|s| {
        *s = s.trim().to_string();
        !s.is_empty() && seen.insert(s.to_lowercase())
    });
}
fn range(v: &mut i32, min: i32, max: i32, fallback: i32) {
    if !(min..=max).contains(v) {
        *v = fallback;
    }
}
impl SearchSettings {
    pub fn is_excluded_directory(&self, name: &str) -> bool {
        self.exclude_dir_names.iter().any(|n| {
            n.eq_ignore_ascii_case(name)
                || (!name.is_ascii() && n.to_lowercase() == name.to_lowercase())
        })
    }
    pub fn normalize(&mut self) {
        self.double_ctrl_interval_ms = self.double_ctrl_interval_ms.clamp(150, 800);
        self.max_results = self.max_results.clamp(10, 100);
        if self.max_indexed_files != 0 {
            self.max_indexed_files = self.max_indexed_files.clamp(50000, 5000000)
        }
        clean(&mut self.custom_roots);
        clean(&mut self.exclude_dir_names);
        clean(&mut self.recent_opened);
        self.recent_opened.truncate(64);
    }
}
impl GlassSettings {
    pub fn saved_window_position(&self) -> Option<(i32, i32)> {
        match (self.window_x, self.window_y) {
            (Some(x), Some(y)) => Some((x, y)),
            _ => None,
        }
    }
    pub fn normalize(&mut self) {
        if self.material_mode != "frosted" {
            self.material_mode = "liquid".into()
        }
        if !matches!(self.appearance.as_str(), "dark" | "light") {
            self.appearance = "auto".into()
        }
        range(&mut self.blur_radius, 0, 256, 16);
        range(&mut self.corner_radius, 0, 256, 24);
        range(&mut self.window_width, 480, 16384, 940);
        range(&mut self.window_height, 360, 16384, 620);
        range(&mut self.peek_width, 480, 16384, 960);
        range(&mut self.peek_height, 360, 16384, 680);
        if self.window_x.is_none() || self.window_y.is_none() {
            self.window_x = None;
            self.window_y = None;
        }
        for (v, d) in [
            (&mut self.refraction_strength, 0.55),
            (&mut self.dispersion_strength, 0.28),
            (&mut self.tint_opacity, 0.42),
        ] {
            *v = if v.is_finite() { v.clamp(0., 1.) } else { d };
        }
    }
}
impl GestureTemplate {
    pub fn is_valid(&self) -> bool {
        !self.sign.trim().is_empty()
            && self.data.len() >= 4
            && self.data.len() % 2 == 0
            && self.data.iter().all(|v| v.abs() <= f32::MAX as f64)
    }
}
impl GestureSettings {
    pub fn should_ignore_full_screen(&self, name: &str) -> bool {
        self.ignore_full_screen
            && (name.trim().is_empty()
                || !self
                    .full_screen_allow_processes
                    .iter()
                    .any(|n| n.to_lowercase() == name.to_lowercase()))
    }
    pub fn normalize(&mut self) {
        clean(&mut self.full_screen_allow_processes);
        self.rules.retain(|r| !r.sign.trim().is_empty());
        self.templates.retain(GestureTemplate::is_valid);
        range(&mut self.start_distance, 1, 1000, 5);
        range(&mut self.timeout_ms, 1, 60000, 1000);
        self.sensitive = self.sensitive.clamp(0, 100);
        range(&mut self.hud_font_size, 1, 256, 18);
        range(&mut self.hud_offset, 0, 4096, 150);
        if !(self.trail_width > 0. && self.trail_width <= 128.) {
            self.trail_width = 3.5
        }
        if self.trail_color.trim().is_empty() {
            self.trail_color = "#F59E42".into()
        }
        if self.fail_color.trim().is_empty() {
            self.fail_color = "#94A3B8".into()
        }
    }
}
impl PeekSettings {
    pub fn normalize(&mut self) {
        if HotkeySpec::parse(&self.trigger_hotkey).is_err() {
            self.trigger_hotkey = "Space".into()
        }
        self.word_preview_mode = if self.word_preview_mode.eq_ignore_ascii_case("office") {
            "office"
        } else {
            "fast"
        }
        .into();
        range(&mut self.max_text_preview_bytes, 1, 4194304, 524288);
    }
}
impl UpdateSettings {
    pub fn normalize(&mut self) {
        self.mirror_prefix =
            UpdateLogic::normalize_mirror_prefix(&self.mirror_prefix, true).unwrap_or_default();
        self.last_checked_utc = self.last_checked_utc.trim().into();
    }
}
impl AppState {
    pub const CURRENT_SCHEMA_VERSION: i32 = 3;
    pub fn normalize(&mut self) {
        let l = &mut self.launcher;
        for cat in &mut l.categories {
            if cat.id.trim().is_empty() {
                cat.id = new_id()
            }
            for app in &mut cat.items {
                if app.id.trim().is_empty() {
                    app.id = new_id()
                }
                app.launch_count = app.launch_count.max(0);
            }
        }
        if !matches!(l.sort_mode.as_str(), "MostUsed" | "Name") {
            l.sort_mode = "Manual".into()
        }
        range(&mut l.columns, 1, 30, 5);
        range(&mut l.icon_size, 8, 512, 52);
        self.glass.normalize();
        self.gesture.normalize();
        if self.schema_version < 2 {
            self.peek.close_on_blur = false
        }
        self.peek.normalize();
        if self.schema_version < 3 {
            if self.search.max_indexed_files == 500000 {
                self.search.max_indexed_files = 2000000
            }
            self.search
                .exclude_dir_names
                .extend(ADDED.iter().map(|v| v.to_string()));
        }
        self.search.normalize();
        self.update.normalize();
        self.schema_version = Self::CURRENT_SCHEMA_VERSION;
    }
}
pub fn default_state() -> AppState {
    let mut s = AppState::default();
    s.launcher.categories = ["系统", "工具", "社交"]
        .into_iter()
        .map(|name| CategoryItem {
            name: name.into(),
            ..Default::default()
        })
        .collect();
    s.launcher.last_category_id = s.launcher.categories[0].id.clone();
    const STARTER: &str = r#"{"Rules":[{"App":"*","Sign":"UP","Name":"复制","Action":"Ctrl+C"},
            {"App":"*","Sign":"DOWN","Name":"粘贴","Action":"Ctrl+V"},
            {"App":"*","Sign":"RIGHT","Name":"微信","Action":"CTRL+ALT+W"},
            {"App":"*","Sign":"LEFT","Name":"面板","Action":"ALT+Z"},
            {"App":"*","Sign":"Z","Name":"任务管理器","Action":"CTRL+SHIFT+ESC"},
            {"App":"*","Sign":"M","Name":"手势设置","Action":"Settings"},
            {"App":"Chrome.exe","Sign":"P","Name":"隐私窗口","Action":"Ctrl+Shift+N"},
            {"App":"Chrome.exe","Sign":"R","Name":"扩展程序","Action":"274 40022"},
            {"App":"Firefox.exe","Sign":"P","Name":"隐私窗口","Action":"Ctrl+Shift+P"}],"Templates":[{"Data":[0,100,0,0],"Sign":"UP"},
            {"Data":[0,0,0,100],"Sign":"DOWN"},
            {"Data":[100,0,0,0],"Sign":"LEFT"},
            {"Data":[0,0,100,0],"Sign":"RIGHT"},
            {"Data":[0,100,25,0,50,100,75,0,100,105],"Sign":"M"},
            {"Data":[30,100,30,0,70,0,70,50,40,50],"Sign":"P"},
            {"Data":[30,100,30,0,70,0,70,50,40,50,70,105],"Sign":"R"},
            {"Data":[0,0,70,0,0,100,75,100],"Sign":"Z"}]}"#;
    super::migrators::RightInkMigrator::import_json(STARTER.as_bytes(), &mut s, false)
        .expect("内置手势配置");
    s
}
