use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::path::Path;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

/// Commands sent from the `waylens` CLI to the running daemon over Unix socket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum IpcCommand {
    Ping,
    Capture,
    Selection,
    Overlay,
    Watch,
    ToggleWatchPause,
    StopWatch,
    CloseOverlay,
    OpenSettings,
    OpenHistory,
    OpenGlossary,
    TranslateText {
        text: String,
        backend_id: Option<String>,
        source_lang: Option<String>,
        target_lang: Option<String>,
    },
    ReloadConfig,
    Shutdown,
}

/// Response returned by the daemon for each IPC command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum IpcResponse {
    Ok { message: Option<String> },
    Error { message: String },
}

/// Send a single command to the daemon socket and await its JSON line response.
pub async fn send_command(socket_path: &Path, cmd: &IpcCommand) -> Result<IpcResponse> {
    let stream = UnixStream::connect(socket_path)
        .await
        .with_context(|| format!("failed to connect to daemon socket at {}", socket_path.display()))?;
    let (reader, mut writer) = stream.into_split();

    let mut payload = serde_json::to_string(cmd)?;
    payload.push('\n');
    writer.write_all(payload.as_bytes()).await?;
    writer.flush().await?;

    let mut lines = BufReader::new(reader).lines();
    let line = lines
        .next_line()
        .await?
        .context("daemon closed IPC socket without a response")?;
    let resp: IpcResponse = serde_json::from_str(&line)?;
    Ok(resp)
}

/// Serve IPC commands on a Unix socket, cleaning up stale sockets first if safe.
pub async fn serve<F, Fut>(socket_path: &Path, handler: F) -> Result<()>
where
    F: Fn(IpcCommand) -> Fut + Send + Sync + Clone + 'static,
    Fut: Future<Output = IpcResponse> + Send,
{
    if let Some(parent) = socket_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    if socket_path.exists() {
        if send_command(socket_path, &IpcCommand::Ping).await.is_ok() {
            anyhow::bail!(
                "another waylens daemon is already listening on {}",
                socket_path.display()
            );
        }
        std::fs::remove_file(socket_path).with_context(|| {
            format!("failed to remove stale socket {}", socket_path.display())
        })?;
    }

    let listener = UnixListener::bind(socket_path)
        .with_context(|| format!("failed to bind IPC socket at {}", socket_path.display()))?;
    tracing::info!(path = %socket_path.display(), "IPC server listening");

    loop {
        let (stream, _) = listener.accept().await?;
        let h = handler.clone();
        tokio::spawn(async move {
            if let Err(err) = handle_connection(stream, h).await {
                tracing::warn!(error = %err, "IPC connection failed");
            }
        });
    }
}

async fn handle_connection<F, Fut>(stream: UnixStream, handler: F) -> Result<()>
where
    F: Fn(IpcCommand) -> Fut,
    Fut: Future<Output = IpcResponse>,
{
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();

    if let Some(line) = lines.next_line().await? {
        let response = match serde_json::from_str::<IpcCommand>(&line) {
            Ok(cmd) => handler(cmd).await,
            Err(err) => IpcResponse::Error {
                message: format!("invalid IPC command: {err}"),
            },
        };
        let mut encoded = serde_json::to_string(&response)?;
        encoded.push('\n');
        writer.write_all(encoded.as_bytes()).await?;
        writer.flush().await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[tokio::test]
    async fn roundtrip_ping_and_translate_text() {
        let dir = tempdir().unwrap();
        let sock = dir.path().join("waylens-test.sock");

        let sock_srv = sock.clone();
        let server_handle = tokio::spawn(async move {
            let _ = serve(&sock_srv, |cmd| async move {
                match cmd {
                    IpcCommand::Ping => IpcResponse::Ok {
                        message: Some("pong".into()),
                    },
                    IpcCommand::TranslateText { text, .. } => IpcResponse::Ok {
                        message: Some(format!("translated:{text}")),
                    },
                    _ => IpcResponse::Error {
                        message: "unsupported".into(),
                    },
                }
            })
            .await;
        });

        // Wait briefly for listener bind
        for _ in 0..30 {
            if sock.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        let ping = send_command(&sock, &IpcCommand::Ping).await.unwrap();
        assert_eq!(
            ping,
            IpcResponse::Ok {
                message: Some("pong".into())
            }
        );

        let tr = send_command(
            &sock,
            &IpcCommand::TranslateText {
                text: "hello".into(),
                backend_id: None,
                source_lang: None,
                target_lang: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(
            tr,
            IpcResponse::Ok {
                message: Some("translated:hello".into())
            }
        );

        server_handle.abort();
    }
}
