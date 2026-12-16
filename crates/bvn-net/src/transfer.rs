use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use bvn_protocol::SWF_CHUNK_SIZE;
use iroh::endpoint::{RecvStream, SendStream};
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const PROGRESS_NOTIFY_STEP: u64 = 256 * 1024;

#[derive(Debug, Error)]
pub enum TransferError {
    #[error("I/O error during SWF transfer: {0}")]
    Io(#[from] std::io::Error),
    #[error("SWF stream ended early (expected {expected} bytes, received {received} bytes)")]
    Truncated { expected: u64, received: u64 },
    #[error("SWF size mismatch (expected {expected} bytes, stream header {actual} bytes)")]
    SizeMismatch { expected: u64, actual: u64 },
    #[error("SWF BLAKE3 checksum mismatch")]
    ChecksumMismatch,
}

/// Computes the BLAKE3 digest and byte size of a local file.
pub fn compute_file_blake3(path: &Path) -> Result<([u8; 32], u64), std::io::Error> {
    let file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut reader = BufReader::new(file);
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; SWF_CHUNK_SIZE];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok((*hasher.finalize().as_bytes(), size))
}

/// Streams a local SWF file in 64 KiB chunks directly from disk without
/// buffering the entire archive in memory.
pub async fn send_swf_stream(send: &mut SendStream, path: &Path) -> Result<(), TransferError> {
    let mut file = tokio::fs::File::open(path).await?;
    let total_size = file.metadata().await?.len();
    send.write_all(&total_size.to_le_bytes())
        .await
        .map_err(std::io::Error::other)?;

    let mut buf = vec![0u8; SWF_CHUNK_SIZE];
    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        send.write_all(&buf[..n])
            .await
            .map_err(std::io::Error::other)?;
    }
    send.finish().map_err(std::io::Error::other)?;
    Ok(())
}

/// Receives a streamed SWF into `<dest_path>.part`, verifies exact size and
/// BLAKE3 digest, and atomically renames to `dest_path` only upon verification.
pub async fn receive_swf_stream<F>(
    recv: &mut RecvStream,
    dest_path: &Path,
    expected_size: u64,
    expected_blake3: [u8; 32],
    mut on_progress: F,
) -> Result<[u8; 32], TransferError>
where
    F: FnMut(u64, u64),
{
    let mut len_buf = [0u8; 8];
    recv.read_exact(&mut len_buf)
        .await
        .map_err(std::io::Error::other)?;
    let header_size = u64::from_le_bytes(len_buf);
    if header_size != expected_size {
        return Err(TransferError::SizeMismatch {
            expected: expected_size,
            actual: header_size,
        });
    }

    if let Some(parent) = dest_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    let part_path = dest_path.with_extension("swf.part");
    let result = receive_to_part(recv, &part_path, expected_size, expected_blake3, &mut on_progress).await;

    match result {
        Ok(hash) => {
            tokio::fs::rename(&part_path, dest_path).await?;
            Ok(hash)
        }
        Err(err) => {
            let _ = tokio::fs::remove_file(&part_path).await;
            Err(err)
        }
    }
}

async fn receive_to_part<F>(
    recv: &mut RecvStream,
    part_path: &Path,
    expected_size: u64,
    expected_blake3: [u8; 32],
    on_progress: &mut F,
) -> Result<[u8; 32], TransferError>
where
    F: FnMut(u64, u64),
{
    let mut file = tokio::fs::File::create(part_path).await?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; SWF_CHUNK_SIZE];
    let mut received: u64 = 0;
    let mut next_report: u64 = PROGRESS_NOTIFY_STEP;

    while received < expected_size {
        let remaining = (expected_size - received) as usize;
        let to_read = remaining.min(buf.len());
        let n = recv
            .read(&mut buf[..to_read])
            .await
            .map_err(std::io::Error::other)?;
        let Some(n) = n else {
            return Err(TransferError::Truncated {
                expected: expected_size,
                received,
            });
        };
        file.write_all(&buf[..n]).await?;
        hasher.update(&buf[..n]);
        received += n as u64;
        if received >= next_report || received == expected_size {
            on_progress(received, expected_size);
            next_report = received.saturating_add(PROGRESS_NOTIFY_STEP);
        }
    }

    file.flush().await?;
    let actual_hash = *hasher.finalize().as_bytes();
    if actual_hash != expected_blake3 {
        return Err(TransferError::ChecksumMismatch);
    }
    Ok(actual_hash)
}
