use std::path::PathBuf;

// Renaming it? Also change assetProtocol.scope in tauri.conf.json, or icons stop loading.
pub const APP_DIR: &str = "stride";

fn ensure(base_var: &str) -> PathBuf {
    let base = std::env::var_os(base_var).map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let dir = base.join(APP_DIR);
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// `%APPDATA%\stride`: config.toml and history.json.
pub fn config_dir() -> PathBuf {
    ensure("APPDATA")
}

/// `%LOCALAPPDATA%\stride`: the icon cache.
pub fn cache_dir() -> PathBuf {
    ensure("LOCALAPPDATA")
}
