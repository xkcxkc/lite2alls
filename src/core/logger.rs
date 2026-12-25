use super::paths::AppPaths;
use std::{
    fs,
    io::{self, Write},
    path::PathBuf,
    sync::Mutex,
};
static GATE: Mutex<()> = Mutex::new(());
pub struct RollingLogger {
    path: PathBuf,
}
impl RollingLogger {
    pub fn new(paths: &AppPaths) -> Self {
        Self {
            path: paths.log_path.clone(),
        }
    }
    pub fn write(&self, message: &str) -> io::Result<()> {
        let _guard = GATE.lock().unwrap_or_else(|e| e.into_inner());
        let path = &self.path;
        fs::create_dir_all(path.parent().unwrap())?;
        let now = chrono::Utc::now();
        let line = format!(
            "{}.{:07}Z {message}\r\n",
            now.format("%Y-%m-%dT%H:%M:%S"),
            now.timestamp_subsec_nanos() / 100
        );
        if path.try_exists()? && path.metadata()?.len() + line.len() as u64 > 5 * 1024 * 1024 {
            let a = path.with_extension("log.1");
            let b = path.with_extension("log.2");
            if b.try_exists()? {
                fs::remove_file(&b)?;
            }
            if a.try_exists()? {
                fs::rename(&a, b)?;
            }
            fs::rename(path, a)?;
        }
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?
            .write_all(line.as_bytes())
    }
}
