use std::path::{Path, PathBuf};

use thiserror::Error;


#[derive(Debug, Error)]
pub enum AssetError {
    #[error("could not determine platform cache directory")]
    NoCacheDir,
}

/// Returns the user cache path that is also searched for `game.swf`.
pub fn cache_swf_path() -> Result<PathBuf, AssetError> {
    let base = dirs::cache_dir().ok_or(AssetError::NoCacheDir)?;
    Ok(base.join("bvn-reborn").join("game.swf"))
}

/// Returns the local directory for persistent Flash SharedObjects in Offline mode.
pub fn offline_storage_dir() -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join("bvn-reborn").join("flash_storage"))
}

/// Discovers `game.swf` using explicit roots for deterministic testing:
/// 1. `cli_override`
/// 2. `<cwd>/assets/game.swf`
/// 3. `saved_path`
/// 4. `cache_path`
pub fn discover_swf_with_roots(
    cli_override: Option<&Path>,
    cwd: &Path,
    saved_path: Option<&Path>,
    cache_path: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(cli) = cli_override
        && cli.is_file()
    {
        return Some(cli.to_path_buf());
    }

    let local_asset = cwd.join("assets").join("game.swf");
    if local_asset.is_file() {
        return Some(local_asset);
    }

    if let Some(saved) = saved_path
        && saved.is_file()
    {
        return Some(saved.to_path_buf());
    }

    if let Some(cache) = cache_path
        && cache.is_file()
    {
        return Some(cache.to_path_buf());
    }

    None
}

/// Discovers `game.swf` on the host machine:
/// `--swf` -> `./assets/game.swf` -> `<exe_dir>/assets/game.swf` -> `saved_path` -> user cache.
pub fn discover_swf(cli_override: Option<&Path>, saved_path: Option<&Path>) -> Option<PathBuf> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    if let Some(found) = discover_swf_with_roots(cli_override, &cwd, None, None) {
        return Some(found);
    }

    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        let beside_exe = exe_dir.join("assets").join("game.swf");
        if beside_exe.is_file() {
            return Some(beside_exe);
        }
    }

    if let Some(saved) = saved_path
        && saved.is_file()
    {
        return Some(saved.to_path_buf());
    }

    if let Ok(cache) = cache_swf_path()
        && cache.is_file()
    {
        return Some(cache);
    }

    None
}

/// Opens a native file dialog for the user to select `game.swf` manually.
pub fn pick_swf_dialog() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .add_filter("Flash SWF", &["swf"])
        .set_title("Select Bleach vs Naruto 3.3 (game.swf)")
        .pick_file()
}

/// Directory for replays of matches that lost sync.
pub fn desync_log_dir() -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join("bvn-reborn").join("desync"))
}
