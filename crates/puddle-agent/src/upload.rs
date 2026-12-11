// SPDX-License-Identifier: AGPL-3.0-or-later
//! The agent's end of the host's file uploads ([`puddle_agent_proto::upload`]): checks the request,
//! receives the bytes into a hidden file beside the target, and links it under a name nobody uses.

use std::io;
use std::path::{Path, PathBuf};

use puddle_agent_proto::forward::read_line_exact;
use puddle_agent_proto::upload::{
    MAX_CLASHES, MAX_LINE, READY_TIMEOUT, UploadReply, UploadRequest, unique_name,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// How many bytes one read and write moves.
const PIECE: usize = 256 * 1024;

/// Serves one `upload` stream whose preamble [`crate::host_streams`] has read. The file belongs to
/// whoever owns the folder it lands in (the nearest one that existed), so what the user sends to
/// their own workspace is theirs, and what lands in a root-owned folder is root's.
pub async fn serve<S>(mut stream: S)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let line = tokio::time::timeout(READY_TIMEOUT, read_line_exact(&mut stream, MAX_LINE)).await;
    let Ok(Ok(line)) = line else {
        tracing::debug!("an upload stream sent no request in time and was dropped");
        return;
    };
    let reply = match UploadRequest::from_line(&line) {
        Ok(request) => match store(&mut stream, &request).await {
            Ok(path) => UploadReply::Stored { path },
            Err(reason) => UploadReply::refused(&reason.to_string()),
        },
        Err(err) => UploadReply::refused(&format!("not an upload request: {err}")),
    };
    // The reply is out; a close the host already made is not a problem.
    let _ = async {
        stream.write_all(&reply.to_line()).await?;
        stream.flush().await?;
        stream.shutdown().await
    }
    .await;
}

/// Why a file was not stored. The text goes to the host as the refusal, so each says what the user
/// can act on.
#[derive(Debug, thiserror::Error)]
enum StoreError {
    #[error("{0}")]
    Refused(#[from] puddle_agent_proto::upload::Refusal),
    #[error("the folder {folder} could not be made: {source}")]
    Folder { folder: String, source: io::Error },
    #[error("the folder {folder} cannot be written: {source}")]
    Write { folder: String, source: io::Error },
    #[error("no random bytes: {0}")]
    Random(getrandom::Error),
    #[error("the host went away: {0}")]
    Host(io::Error),
    #[error("the upload broke off: {0}")]
    Broke(io::Error),
    #[error("the upload ended before the whole file arrived")]
    Short,
    #[error("the file could not be written: {0}")]
    Disk(io::Error),
    #[error("the file could not be given to the folder's owner: {0}")]
    Own(io::Error),
    #[error("the file could not be put in place: {0}")]
    Link(io::Error),
    #[error("the folder holds too many files with this name")]
    TooMany,
}

/// Receives the file and returns the path it got, or the reason it was not stored.
async fn store<S>(stream: &mut S, request: &UploadRequest) -> Result<String, StoreError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let request = request.checked()?;
    let folder = PathBuf::from(&request.folder);
    let owner = folder_owner(&folder).await;
    make_folders(&folder, owner)
        .await
        .map_err(|source| StoreError::Folder {
            folder: request.folder.clone(),
            source,
        })?;
    let temp = folder.join(format!(".puddle-upload-{}.part", random_hex()?));
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode_0644()
        .open(&temp)
        .await
        .map_err(|source| StoreError::Write {
            folder: request.folder.clone(),
            source,
        })?;
    let received = receive(stream, &mut file, request.size).await;
    drop(file);
    let linked = match received {
        Ok(()) => finish(&temp, &folder, &request.name, owner).await,
        Err(reason) => Err(reason),
    };
    // The hidden file goes in every case; after a link it is the second name of the stored file.
    let _ = tokio::fs::remove_file(&temp).await;
    linked
}

async fn receive<S, F>(stream: &mut S, file: &mut F, size: u64) -> Result<(), StoreError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    F: AsyncWrite + Unpin,
{
    stream
        .write_all(&UploadReply::Ready.to_line())
        .await
        .map_err(StoreError::Host)?;
    stream.flush().await.map_err(StoreError::Host)?;
    let mut left = size;
    let mut buffer = vec![0u8; PIECE];
    while left > 0 {
        let want = usize::try_from(left).map_or(PIECE, |l| l.min(PIECE));
        let window = buffer.get_mut(..want).ok_or(StoreError::Short)?;
        let got = stream.read(window).await.map_err(StoreError::Broke)?;
        if got == 0 {
            return Err(StoreError::Short);
        }
        let chunk = buffer.get(..got).ok_or(StoreError::Short)?;
        file.write_all(chunk).await.map_err(StoreError::Disk)?;
        left -= got as u64;
    }
    file.flush().await.map_err(StoreError::Disk)?;
    Ok(())
}

/// Gives the received file to its owner and links it under the first free name.
async fn finish(
    temp: &Path,
    folder: &Path,
    name: &str,
    owner: Owner,
) -> Result<String, StoreError> {
    give(temp, owner).map_err(StoreError::Own)?;
    for n in 0..=MAX_CLASHES {
        let target = folder.join(unique_name(name, n));
        match tokio::fs::hard_link(temp, &target).await {
            Ok(()) => return Ok(target.to_string_lossy().into_owned()),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(StoreError::Link(err)),
        }
    }
    Err(StoreError::TooMany)
}

/// Makes `folder` and the parents it lacks, each given to `owner`.
async fn make_folders(folder: &Path, owner: Owner) -> io::Result<()> {
    let mut missing = Vec::new();
    for ancestor in folder.ancestors() {
        match tokio::fs::symlink_metadata(ancestor).await {
            Ok(_) => break,
            Err(err) if err.kind() == io::ErrorKind::NotFound => missing.push(ancestor.to_owned()),
            Err(err) => return Err(err),
        }
    }
    for path in missing.into_iter().rev() {
        match tokio::fs::create_dir(&path).await {
            Ok(()) => give(&path, owner)?,
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

/// A user and group id.
#[cfg(unix)]
#[derive(Debug, Clone, Copy)]
struct Owner {
    uid: u32,
    gid: u32,
}

/// Windows has no user and group ids.
#[cfg(not(unix))]
#[derive(Debug, Clone, Copy)]
struct Owner;

/// The owner of the nearest part of `folder` that exists (the agent's own user when none does).
#[cfg(unix)]
async fn folder_owner(folder: &Path) -> Owner {
    use std::os::unix::fs::MetadataExt as _;
    for ancestor in folder.ancestors() {
        if let Ok(meta) = tokio::fs::metadata(ancestor).await {
            return Owner {
                uid: meta.uid(),
                gid: meta.gid(),
            };
        }
    }
    Owner { uid: 0, gid: 0 }
}

/// Windows has no user and group ids; the agent only runs in the Linux guest.
#[cfg(not(unix))]
#[expect(
    clippy::unused_async,
    reason = "the same signature as the unix version"
)]
async fn folder_owner(_: &Path) -> Owner {
    Owner
}

/// Gives `path` (not what a link at `path` points to) to `owner`.
#[cfg(unix)]
fn give(path: &Path, owner: Owner) -> io::Result<()> {
    std::os::unix::fs::lchown(path, Some(owner.uid), Some(owner.gid))
}

#[cfg(not(unix))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the same signature as the unix version"
)]
fn give(_: &Path, _: Owner) -> io::Result<()> {
    Ok(())
}

fn random_hex() -> Result<String, StoreError> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(StoreError::Random)?;
    Ok(puddle_types::hex_lower(&bytes))
}

trait Mode0644 {
    fn mode_0644(&mut self) -> &mut Self;
}

impl Mode0644 for tokio::fs::OpenOptions {
    fn mode_0644(&mut self) -> &mut Self {
        #[cfg(unix)]
        self.mode(0o644);
        self
    }
}

// The agent runs only in the Linux guest, and its requests carry guest paths (a folder starts with
// `/`): a Windows temp folder is not one, so the tests have nothing to say there.
#[cfg(all(test, unix))]
mod tests;
