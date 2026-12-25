pub struct AppVersion;
impl AppVersion {
    pub const CURRENT: &'static str = env!("CARGO_PKG_VERSION");
    pub const REPO_OWNER: &'static str = "xkcxkc";
    pub const REPO_NAME: &'static str = "lite2alls";
    pub const LATEST_RELEASE_API_URL: &'static str =
        "https://api.github.com/repos/xkcxkc/lite2alls/releases/latest";
    pub const RELEASES_PAGE_URL: &'static str =
        "https://github.com/xkcxkc/lite2alls/releases/latest";
}
