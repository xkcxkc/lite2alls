use super::{
    logger::RollingLogger,
    models::{default_state, new_id, AppState},
    paths::AppPaths,
};
use std::{
    fs,
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};
static GATE: Mutex<()> = Mutex::new(());
const MAX: usize = 67108864;

pub(crate) fn publish(path: &Path, data: &[u8]) -> io::Result<()> {
    replace(path, data, || Ok(()))
}
fn replace(path: &Path, data: &[u8], before: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    let tmp = path.with_file_name(format!("{}.tmp", new_id()));
    let mut f = fs::File::create_new(&tmp)?;
    let result = (|| {
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);
        if path.try_exists()? {
            before()?;
        }
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

fn encode(s: &AppState) -> io::Result<Vec<u8>> {
    // JavaScriptSerializer 以转义的斜线识别日期，仅处理两个日期字段。
    let text = serde_json::to_string_pretty(s)?;
    let mut buf = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        if ["\"CreatedUtc\": \"/Date(", "\"LastLaunchedUtc\": \"/Date("]
            .iter()
            .any(|key| line.trim_start().starts_with(key))
        {
            buf.push_str(&line.replace('/', "\\/"));
        } else {
            buf.push_str(line)
        }
    }
    if buf.encode_utf16().count() > MAX {
        return Err(io::Error::new(ErrorKind::InvalidData, "配置过大"));
    }
    Ok(buf.into_bytes())
}

pub struct AtomicConfigStore {
    pub paths: AppPaths,
    log: RollingLogger,
}
impl AtomicConfigStore {
    pub fn new(paths: AppPaths) -> Self {
        Self {
            log: RollingLogger::new(&paths),
            paths,
        }
    }
    fn backup(&self, n: usize) -> PathBuf {
        self.paths.backups_dir.join(format!("config.bak.{n}"))
    }
    pub fn save(&self, s: &mut AppState) -> io::Result<()> {
        let _guard = GATE.lock().unwrap_or_else(|e| e.into_inner());
        self.paths.ensure_directories()?;
        s.normalize();
        replace(&self.paths.config_path, &encode(s)?, || {
            let original = fs::read(&self.paths.config_path)?;
            for n in (1..5).rev() {
                let file = self.backup(n);
                if file.try_exists()? {
                    fs::copy(file, self.backup(n + 1))?;
                }
            }
            publish(&self.backup(1), &original)?;
            Ok(())
        })
    }
    pub fn load(&self) -> io::Result<AppState> {
        let _guard = GATE.lock().unwrap_or_else(|e| e.into_inner());
        for n in 0..=5 {
            let file = if n == 0 {
                self.paths.config_path.clone()
            } else {
                self.backup(n)
            };
            let data = match fs::read(file) {
                Ok(v) => v,
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            let state = std::str::from_utf8(&data)
                .ok()
                .map(|s| s.trim_start_matches('\u{feff}').trim())
                .filter(|s| {
                    s.starts_with('{') && s.ends_with('}') && s.encode_utf16().count() <= MAX
                })
                .and_then(|s| serde_json::from_str::<AppState>(s).ok());
            let Some(mut s) = state else {
                let _ = self.log.write(&format!("配置读取失败，序号 {n}"));
                continue;
            };
            let rewrite = n > 0 || s.schema_version < AppState::CURRENT_SCHEMA_VERSION;
            s.normalize();
            if rewrite {
                if n > 0 {
                    let _ = self.log.write(&format!("使用配置备份 {n}"));
                }
                if encode(&s)
                    .and_then(|data| publish(&self.paths.config_path, &data))
                    .is_err()
                {
                    let _ = self.log.write("配置恢复或迁移写入失败");
                }
            }
            return Ok(s);
        }
        Ok(default_state())
    }
}
