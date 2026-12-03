// SPDX-License-Identifier: AGPL-3.0-or-later
//! A front with one workspace, `a`, whose editor is down until a line `up` arrives on stdin, for
//! the browser test `ui/e2e/editor-trouble-page.spec.ts`. Prints the front's port on its first
//! line and `up` once the editor answers. After `up` the editor serves a page that says so.
#![expect(
    clippy::expect_used,
    clippy::print_stdout,
    clippy::unwrap_used,
    reason = "a test driver: a failure panics, and the browser test reads stdout"
)]

use std::io::BufRead;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use puddle_front::{
    Editor, FileHalves, Flavour, Front, Guests, Io, ServerHalves, Target, Unreachable,
};
use puddle_netpolicy::PuddleEndpoints;
use puddle_types::WorkspaceId;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

struct Gate {
    up: Arc<AtomicBool>,
    server: SocketAddr,
}

impl Editor for Gate {
    fn connect(&self) -> puddle_front::editor::BoxFuture<'_, Result<Io, Unreachable>> {
        Box::pin(async move {
            if !self.up.load(Ordering::SeqCst) {
                return Err(Unreachable("nothing listens in the workspace".into()));
            }
            let io: Io = Box::new(TcpStream::connect(self.server).await.unwrap());
            Ok(io)
        })
    }

    fn connect_port(
        &self,
        port: u16,
    ) -> puddle_front::editor::BoxFuture<'_, Result<Io, Unreachable>> {
        Box::pin(async move { Err(Unreachable(format!("no port {port}"))) })
    }

    fn password(&self) -> puddle_front::editor::BoxFuture<'_, Result<String, Unreachable>> {
        Box::pin(async { Ok("sekrit".to_owned()) })
    }
}

struct One(Target);

impl Guests for One {
    fn target(&self, workspace: &WorkspaceId) -> Option<Target> {
        (workspace.as_str() == "a").then(|| self.0.clone())
    }

    fn serves_port(&self, _workspace: &WorkspaceId, _port: u16) -> bool {
        false
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                // Read the whole request head first: closing a socket with unread bytes makes
                // Windows reset the connection and drop the answer the client has not read yet.
                let mut seen = Vec::new();
                let mut chunk = [0u8; 1024];
                while !seen.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut chunk).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => seen.extend_from_slice(chunk.get(..n).unwrap_or_default()),
                    }
                }
                let body = "<!doctype html><title>editor</title><h1>The editor is up</h1>";
                let head = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });

    let up = Arc::new(AtomicBool::new(false));
    let target = Target {
        editor: Arc::new(Gate {
            up: Arc::clone(&up),
            server,
        }),
        flavour: Flavour::CodeServer,
    };
    let dir = tempfile::tempdir().expect("a temp folder");
    let halves: Arc<dyn ServerHalves> = Arc::new(FileHalves::new(dir.path().join("front")));
    let front = Front::bind(None, &PuddleEndpoints::new(), Arc::new(One(target)), halves)
        .expect("a loopback port");
    println!("{}", front.local_addr().port());

    let (line_tx, mut line_rx) = tokio::sync::mpsc::unbounded_channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            let _ = line_tx.send(line);
        }
    });
    while let Some(line) = line_rx.recv().await {
        if line.trim() == "up" {
            up.store(true, Ordering::SeqCst);
            println!("up");
        }
    }
    drop(dir);
}
