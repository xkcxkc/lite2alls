use super::{paths::AppPaths, store::publish};
use sha2::{Digest, Sha256};
use std::{fs, io, path::PathBuf, sync::Mutex};
static GATE: Mutex<()> = Mutex::new(());
pub struct IconCacheStore {
    directory: PathBuf,
}
impl IconCacheStore {
    pub fn new(paths: &AppPaths) -> Self {
        Self {
            directory: paths.icons_dir.clone(),
        }
    }
    pub fn is_png(data: &[u8]) -> bool {
        data.starts_with(b"\x89PNG\r\n\x1a\n")
    }
    pub fn hash(data: &[u8]) -> String {
        format!("{:x}", Sha256::digest(data))
    }
    pub fn save_png(&self, data: &[u8]) -> io::Result<String> {
        if !Self::is_png(data) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "无效的 PNG 数据",
            ));
        }
        let hash = Self::hash(data)[..16].to_owned();
        let path = self.directory.join(format!("{hash}.png"));
        let _guard = GATE.lock().unwrap_or_else(|e| e.into_inner());
        fs::create_dir_all(&self.directory)?;
        if !path.try_exists()?
            || path.metadata()?.len() != data.len() as u64
            || fs::read(&path)? != data
        {
            publish(&path, data)?;
        }
        Ok(hash)
    }
}
