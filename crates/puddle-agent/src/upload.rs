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

use crate::account::Account;

/// How many bytes one read and write moves.
const PIECE: usize = 256 * 1024;

/// Serves one `upload` stream whose preamble [`crate::host_streams`] has read. The file goes to
/// `user`'s ownership (`None`: the agent's own user, root).
pub async fn serve<S>(mut stream: S, user: Option<&str>)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let line = tokio::time::timeout(READY_TIMEOUT, read_line_exact(&mut stream, MAX_LINE)).await;
    let Ok(Ok(line)) = line else {
        tracing::debug!("an upload stream sent no request in time and was dropped");
        return;
    };
    let reply = match UploadRequest::from_line(&line) {
        Ok(request) => match store(&mut stream, &request, user).await {
            Ok(path) => UploadReply::Stored { path },
            Err(reason) => UploadReply::refused(&reason),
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

/// Receives the file and returns the path it got, or the reason it was not stored.
async fn store<S>(
    stream: &mut S,
    request: &UploadRequest,
    user: Option<&str>,
) -> Result<String, String>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let request = request.checked().map_err(|r| r.0)?;
    let account = match user {
        None => None,
        Some(name) => {
            Some(Account::read(name).map_err(|e| format!("the session user is missing: {e}"))?)
        }
    };
    let folder = PathBuf::from(&request.folder);
    make_folders(&folder, account.as_ref())
        .await
        .map_err(|e| format!("the folder {} could not be made: {e}", request.folder))?;
    let temp = folder.join(format!(".puddle-upload-{}.part", random_hex()?));
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode_0644()
        .open(&temp)
        .await
        .map_err(|e| format!("the folder {} cannot be written: {e}", request.folder))?;
    let received = receive(stream, &mut file, request.size).await;
    drop(file);
    let linked = match received {
        Ok(()) => finish(&temp, &folder, &request.name, account.as_ref()).await,
        Err(reason) => Err(reason),
    };
    // The hidden file goes in every case; after a link it is the second name of the stored file.
    let _ = tokio::fs::remove_file(&temp).await;
    linked
}

async fn receive<S, F>(stream: &mut S, file: &mut F, size: u64) -> Result<(), String>
where
    S: AsyncRead + AsyncWrite + Unpin,
    F: AsyncWrite + Unpin,
{
    stream
        .write_all(&UploadReply::Ready.to_line())
        .await
        .map_err(|e| format!("the host went away: {e}"))?;
    stream
        .flush()
        .await
        .map_err(|e| format!("the host went away: {e}"))?;
    let mut left = size;
    let mut buffer = vec![0u8; PIECE];
    while left > 0 {
        let want = usize::try_from(left).map_or(PIECE, |l| l.min(PIECE));
        let Some(window) = buffer.get_mut(..want) else {
            return Err("internal buffer error".into());
        };
        let got = stream
            .read(window)
            .await
            .map_err(|e| format!("the upload broke off: {e}"))?;
        if got == 0 {
            return Err("the upload ended before the whole file arrived".into());
        }
        let Some(chunk) = buffer.get(..got) else {
            return Err("internal buffer error".into());
        };
        file.write_all(chunk)
            .await
            .map_err(|e| format!("the file could not be written: {e}"))?;
        left -= got as u64;
    }
    file.flush()
        .await
        .map_err(|e| format!("the file could not be written: {e}"))?;
    Ok(())
}

/// Gives the received file to its owner and links it under the first free name.
async fn finish(
    temp: &Path,
    folder: &Path,
    name: &str,
    account: Option<&Account>,
) -> Result<String, String> {
    if let Some(account) = account {
        account
            .own(temp)
            .map_err(|e| format!("the file could not be given to the session user: {e}"))?;
    }
    for n in 0..=MAX_CLASHES {
        let target = folder.join(unique_name(name, n));
        match tokio::fs::hard_link(temp, &target).await {
            Ok(()) => return Ok(target.to_string_lossy().into_owned()),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(format!("the file could not be put in place: {err}")),
        }
    }
    Err("the folder holds too many files with this name".into())
}

/// Makes `folder` and the parents it lacks, each given to `account`.
async fn make_folders(folder: &Path, account: Option<&Account>) -> io::Result<()> {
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
            Ok(()) => {
                if let Some(account) = account {
                    account.own(&path)?;
                }
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

fn random_hex() -> Result<String, String> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(|e| format!("no random bytes: {e}"))?;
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

#[cfg(test)]
mod tests;
