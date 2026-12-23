use std::path::{Path, PathBuf};

const MAX_RECENT: usize = 12;

fn recent_file_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("gridlet").join("recent.json"))
}

pub fn load_recent_files() -> Vec<PathBuf> {
    let Some(p) = recent_file_path() else {
        return Vec::new();
    };
    let Ok(bytes) = std::fs::read(p) else {
        return Vec::new();
    };
    let Ok(list) = serde_json::from_slice::<Vec<String>>(&bytes) else {
        return Vec::new();
    };
    list.into_iter()
        .map(PathBuf::from)
        .filter(|path| path.exists())
        .take(MAX_RECENT)
        .collect()
}

pub fn record_recent_file(path: &Path) {
    let Some(cfg_path) = recent_file_path() else {
        return;
    };
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut list = load_recent_files();
    list.retain(|p| p != &canonical);
    list.insert(0, canonical);
    list.truncate(MAX_RECENT);

    if let Some(parent) = cfg_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let strings: Vec<String> = list
        .iter()
        .filter_map(|p| p.to_str().map(str::to_string))
        .collect();
    if let Ok(json) = serde_json::to_vec_pretty(&strings) {
        let _ = super::atomic_write(&cfg_path, &json);
    }
}
