use std::{
    fs, io,
    path::{Path, PathBuf},
};
#[derive(Clone, Debug)]
pub struct AppPaths {
    pub root: PathBuf,
    pub config_path: PathBuf,
    pub search_index_path: PathBuf,
    pub icons_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub log_path: PathBuf,
    pub backups_dir: PathBuf,
    pub webview2_dir: PathBuf,
    pub updates_dir: PathBuf,
}
impl Default for AppPaths {
    fn default() -> Self {
        Self::new(
            PathBuf::from(std::env::var_os("LOCALAPPDATA").expect("缺少 LOCALAPPDATA"))
                .join("Lite2alls"),
        )
    }
}
impl AppPaths {
    pub fn new(path: impl AsRef<Path>) -> Self {
        let root = std::path::absolute(path).expect("无效根目录");
        Self {
            config_path: root.join("config.json"),
            search_index_path: root.join("search.idx"),
            icons_dir: root.join("icons"),
            logs_dir: root.join("logs"),
            log_path: root.join("logs/lite2alls.log"),
            backups_dir: root.join("backups"),
            updates_dir: root.join("updates"),
            webview2_dir: root.join("webview2"),
            root,
        }
    }
    pub fn ensure_directories(&self) -> io::Result<()> {
        for d in [
            &self.icons_dir,
            &self.logs_dir,
            &self.backups_dir,
            &self.webview2_dir,
            &self.updates_dir,
        ] {
            fs::create_dir_all(d)?;
        }
        Ok(())
    }
}
