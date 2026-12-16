use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use thiserror::Error;
use tokio::io::AsyncWriteExt;

pub const DEFAULT_SWF_URL: &str =
    "https://raw.githubusercontent.com/naptestdev/bleach-vs-naruto-3.3/master/game.swf";
pub const DEFAULT_SWF_SIZE: u64 = 69_431_196;
pub const DEFAULT_SWF_BLAKE3: &str =
    "58655d2b1adeb30ca53d36e8c3993e486a7944c8533d4952101d2b9d968f74a6";

#[derive(Debug, Error)]
pub enum AssetError {
    #[error("could not determine platform cache directory")]
    NoCacheDir,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("HTTP download error: {0}")]
    Http(String),
    #[error("SWF integrity check failed: {0}")]
    Integrity(String),
}

/// Returns the user cache path where local/downloaded `game.swf` is stored.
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

/// Validates downloaded SWF magic header (`FWS`/`CWS`/`ZWS`), byte length, and BLAKE3 digest.
pub fn validate_swf_download(
    size: u64,
    header: &[u8],
    blake3_hex: &str,
    expected_size: u64,
    expected_blake3: &str,
) -> Result<(), AssetError> {
    let valid_magic = header.starts_with(b"FWS")
        || header.starts_with(b"CWS")
        || header.starts_with(b"ZWS");
    if !valid_magic {
        return Err(AssetError::Integrity(
            "downloaded file is not a valid SWF (bad magic header)".into(),
        ));
    }
    if size != expected_size {
        return Err(AssetError::Integrity(format!(
            "unexpected SWF byte size {size} (expected {expected_size})"
        )));
    }
    if blake3_hex != expected_blake3 {
        return Err(AssetError::Integrity(format!(
            "BLAKE3 checksum mismatch: got {blake3_hex}, expected {expected_blake3}"
        )));
    }
    Ok(())
}

/// Streams canonical Bleach vs Naruto 3.3 `game.swf` into `dest_path`, verifies integrity,
/// and atomically renames from `<dest_path>.part` on success.
pub async fn download_default_swf<F>(
    dest_path: &Path,
    mut on_progress: F,
) -> Result<PathBuf, AssetError>
where
    F: FnMut(u64, u64),
{
    if let Some(parent) = dest_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    let mut part_os = OsString::from(dest_path.as_os_str());
    part_os.push(".part");
    let part_path = PathBuf::from(part_os);

    let result = async {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .user_agent(concat!("bvn-reborn/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| AssetError::Http(e.to_string()))?;

        let mut resp = client
            .get(DEFAULT_SWF_URL)
            .send()
            .await
            .map_err(|e| AssetError::Http(e.to_string()))?
            .error_for_status()
            .map_err(|e| AssetError::Http(e.to_string()))?;

        let total = resp.content_length().unwrap_or(DEFAULT_SWF_SIZE);
        let mut file = tokio::fs::File::create(&part_path).await?;
        let mut hasher = blake3::Hasher::new();
        let mut header = [0u8; 3];
        let mut header_len = 0usize;
        let mut downloaded = 0u64;
        let mut last_reported = 0u64;

        on_progress(0, total);

        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| AssetError::Http(e.to_string()))?
        {
            if header_len < 3 {
                let take = (3 - header_len).min(chunk.len());
                header[header_len..header_len + take].copy_from_slice(&chunk[..take]);
                header_len += take;
            }
            file.write_all(&chunk).await?;
            hasher.update(&chunk);
            downloaded += chunk.len() as u64;
            if downloaded.saturating_sub(last_reported) >= 131_072 || downloaded >= total {
                last_reported = downloaded;
                on_progress(downloaded, total);
            }
        }

        file.flush().await?;
        drop(file);

        let digest_hex = hasher.finalize().to_hex();
        validate_swf_download(
            downloaded,
            &header[..header_len],
            digest_hex.as_str(),
            DEFAULT_SWF_SIZE,
            DEFAULT_SWF_BLAKE3,
        )?;
        on_progress(downloaded, total);
        Ok::<(), AssetError>(())
    }
    .await;

    if let Err(err) = result {
        let _ = tokio::fs::remove_file(&part_path).await;
        return Err(err);
    }

    if let Err(err) = tokio::fs::rename(&part_path, dest_path).await {
        #[cfg(windows)]
        if dest_path.exists() {
            tokio::fs::remove_file(dest_path).await?;
            tokio::fs::rename(&part_path, dest_path).await?;
        } else {
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(err.into());
        }
        #[cfg(not(windows))]
        {
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(err.into());
        }
    }

    Ok(dest_path.to_path_buf())
}

/// Opens a native file dialog for the user to select `game.swf` manually.
pub fn pick_swf_dialog() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .add_filter("Flash SWF", &["swf"])
        .set_title("Select Bleach vs Naruto 3.3 (game.swf)")
        .pick_file()
}
