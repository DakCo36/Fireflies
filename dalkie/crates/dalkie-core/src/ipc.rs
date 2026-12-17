//! Local Unix domain socket IPC server and client for hooks and CLI status queries.

use std::fs;
use std::io;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::time::timeout;

use crate::domain::{AgentEvent, AgentKind, SessionStatusSummary};

/// Maximum raw hook stdin payload accepted by `dalkie hook` (262,143 bytes pre-newline).
pub const MAX_HOOK_PAYLOAD_BYTES: usize = 256 * 1024 - 1;
/// Upper bound on a single newline-delimited JSON IPC frame (2 MiB, accommodating
/// worst-case 6x JSON escaping of [`MAX_HOOK_PAYLOAD_BYTES`] plus envelope metadata and newline).
pub const MAX_IPC_FRAME_BYTES: usize = 2 * 1024 * 1024;
/// Default client timeout so hook invocations never stall an agent CLI.
pub const DEFAULT_IPC_TIMEOUT: Duration = Duration::from_millis(1_500);

/// Request envelopes sent over the local Unix domain socket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcRequest {
    /// Lightweight liveness probe.
    Ping,
    /// Query daemon status and currently tracked sessions.
    Status,
    /// Forward a raw agent hook stdin payload for daemon-side parsing and registration.
    HookEvent {
        agent: AgentKind,
        raw_payload: String,
        /// Optional hook-invocation timestamp in Unix epoch milliseconds captured by the CLI.
        #[serde(default)]
        occurred_at_ms: Option<u64>,
    },
    /// Forward an already-normalized lifecycle event.
    NormalizedEvent(AgentEvent),
}

/// Response envelopes returned by the local daemon over IPC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcResponse {
    /// Response to [`IpcRequest::Ping`].
    Pong { version: String, machine_id: String },
    /// Response to [`IpcRequest::Status`].
    Status {
        version: String,
        machine_id: String,
        session_count: usize,
        sessions: Vec<SessionStatusSummary>,
    },
    /// Event was accepted by the daemon.
    Accepted,
    /// Request was rejected or failed during processing.
    Error { message: String },
}

/// Errors returned by IPC server binding or client transport operations.
#[derive(Debug, Error)]
pub enum IpcError {
    /// Another Dalkie daemon instance is already listening on the target socket path.
    #[error("daemon is already running on socket `{0}`")]
    AlreadyRunning(PathBuf),

    /// Target socket path exists as a non-socket file and will not be removed automatically.
    #[error("refusing to overwrite non-socket path `{0}`")]
    NotASocket(PathBuf),

    /// Frame exceeded [`MAX_IPC_FRAME_BYTES`].
    #[error("IPC frame exceeded maximum size of {MAX_IPC_FRAME_BYTES} bytes")]
    FrameTooLarge,

    /// IPC operation timed out.
    #[error("IPC request timed out after {0:?}")]
    TimedOut(Duration),

    /// Serialization or deserialization error.
    #[error("IPC JSON codec error: {0}")]
    Codec(#[from] serde_json::Error),

    /// Underlying filesystem or socket I/O error.
    #[error("IPC I/O error at `{path}`: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

/// Bound Unix domain socket listener with automatic cleanup on drop.
pub struct LocalIpcServer {
    socket_path: PathBuf,
    listener: UnixListener,
}

impl LocalIpcServer {
    /// Binds a private (`0600`) Unix domain socket at `socket_path`.
    ///
    /// Probes an existing socket before unlinking so a running daemon is never hijacked.
    pub async fn bind(socket_path: impl Into<PathBuf>) -> Result<Self, IpcError> {
        let socket_path = socket_path.into();
        if let Some(parent) = socket_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(|source| IpcError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }

        if let Ok(meta) = fs::symlink_metadata(&socket_path) {
            if !meta.file_type().is_socket() {
                return Err(IpcError::NotASocket(socket_path));
            }
            if UnixStream::connect(&socket_path).await.is_ok() {
                return Err(IpcError::AlreadyRunning(socket_path));
            }
            fs::remove_file(&socket_path).map_err(|source| IpcError::Io {
                path: socket_path.clone(),
                source,
            })?;
        }

        let listener = UnixListener::bind(&socket_path).map_err(|source| IpcError::Io {
            path: socket_path.clone(),
            source,
        })?;
        fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o600)).map_err(|source| {
            let _ = fs::remove_file(&socket_path);
            IpcError::Io {
                path: socket_path.clone(),
                source,
            }
        })?;

        Ok(Self {
            socket_path,
            listener,
        })
    }

    /// Returns the filesystem path of the bound socket.
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Accepts the next inbound local IPC connection.
    pub async fn accept(&self) -> Result<UnixStream, IpcError> {
        let (stream, _) = self
            .listener
            .accept()
            .await
            .map_err(|source| IpcError::Io {
                path: self.socket_path.clone(),
                source,
            })?;
        Ok(stream)
    }
}

impl Drop for LocalIpcServer {
    fn drop(&mut self) {
        if let Ok(meta) = fs::symlink_metadata(&self.socket_path)
            && meta.file_type().is_socket()
        {
            let _ = fs::remove_file(&self.socket_path);
        }
    }
}

/// Reads one bounded newline-delimited JSON frame from an async stream.
pub async fn read_frame<R: AsyncReadExt + Unpin, T: for<'de> Deserialize<'de>>(
    reader: &mut R,
    socket_path: &Path,
) -> Result<T, IpcError> {
    let mut limited = BufReader::new(reader.take((MAX_IPC_FRAME_BYTES + 1) as u64));
    let mut line = String::new();
    let bytes_read = limited
        .read_line(&mut line)
        .await
        .map_err(|source| IpcError::Io {
            path: socket_path.to_path_buf(),
            source,
        })?;
    if bytes_read == 0 {
        return Err(IpcError::Io {
            path: socket_path.to_path_buf(),
            source: io::Error::new(io::ErrorKind::UnexpectedEof, "empty IPC frame"),
        });
    }
    if line.len() > MAX_IPC_FRAME_BYTES {
        return Err(IpcError::FrameTooLarge);
    }
    Ok(serde_json::from_str(line.trim_end())?)
}

/// Writes one newline-delimited JSON frame and flushes the stream.
pub async fn write_frame<W: AsyncWriteExt + Unpin, T: Serialize>(
    writer: &mut W,
    value: &T,
    socket_path: &Path,
) -> Result<(), IpcError> {
    let mut payload = serde_json::to_vec(value)?;
    if payload.len() >= MAX_IPC_FRAME_BYTES {
        return Err(IpcError::FrameTooLarge);
    }
    payload.push(b'\n');
    writer
        .write_all(&payload)
        .await
        .map_err(|source| IpcError::Io {
            path: socket_path.to_path_buf(),
            source,
        })?;
    writer.flush().await.map_err(|source| IpcError::Io {
        path: socket_path.to_path_buf(),
        source,
    })?;
    Ok(())
}

/// Short-lived client for sending a single IPC request to the local Dalkie daemon.
pub struct LocalIpcClient {
    socket_path: PathBuf,
    timeout: Duration,
}

impl LocalIpcClient {
    /// Creates an IPC client targeting `socket_path` with [`DEFAULT_IPC_TIMEOUT`].
    pub fn new(socket_path: impl Into<PathBuf>) -> Self {
        Self {
            socket_path: socket_path.into(),
            timeout: DEFAULT_IPC_TIMEOUT,
        }
    }

    /// Overrides the per-request timeout.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Sends one request and awaits one response within the configured timeout.
    pub async fn send(&self, request: &IpcRequest) -> Result<IpcResponse, IpcError> {
        let fut = async {
            let mut stream = UnixStream::connect(&self.socket_path)
                .await
                .map_err(|source| IpcError::Io {
                    path: self.socket_path.clone(),
                    source,
                })?;
            write_frame(&mut stream, request, &self.socket_path).await?;
            read_frame(&mut stream, &self.socket_path).await
        };
        timeout(self.timeout, fut)
            .await
            .map_err(|_| IpcError::TimedOut(self.timeout))?
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[tokio::test]
    async fn binds_socket_with_private_permissions_and_rejects_duplicate_daemon() {
        let dir = tempdir().expect("tempdir");
        let sock = dir.path().join("dalkie.sock");

        let server = LocalIpcServer::bind(&sock)
            .await
            .expect("bind first server");
        let mode = fs::metadata(&sock)
            .expect("stat socket")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);

        let err = LocalIpcServer::bind(&sock)
            .await
            .err()
            .expect("duplicate bind must fail");
        assert!(matches!(err, IpcError::AlreadyRunning(_)));

        drop(server);
        assert!(!sock.exists(), "socket file must be removed on drop");
    }

    #[tokio::test]
    async fn refuses_to_overwrite_regular_file() {
        let dir = tempdir().expect("tempdir");
        let regular_file = dir.path().join("not-a-socket");
        fs::write(&regular_file, b"keep me").expect("write file");

        let err = LocalIpcServer::bind(&regular_file)
            .await
            .err()
            .expect("must refuse regular file");
        assert!(matches!(err, IpcError::NotASocket(_)));
        assert_eq!(fs::read(&regular_file).expect("still exists"), b"keep me");
    }

    #[tokio::test]
    async fn hook_event_frame_accommodates_full_payload_budget_with_timestamp() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("frame-budget.sock");
        let prefix = "{\"session_id\":\"s1\",\"cwd\":\"/tmp\",\"hook_event_name\":\"Stop\",\"last_assistant_message\":\"";
        let suffix = "\"}";
        let filler_len = MAX_HOOK_PAYLOAD_BYTES - prefix.len() - suffix.len();
        let raw_payload = format!("{prefix}{}{suffix}", "a".repeat(filler_len));
        assert_eq!(raw_payload.len(), MAX_HOOK_PAYLOAD_BYTES);

        let request = IpcRequest::HookEvent {
            agent: AgentKind::Codex,
            raw_payload,
            occurred_at_ms: Some(u64::MAX),
        };

        let mut buf = Vec::new();
        write_frame(&mut buf, &request, &path)
            .await
            .expect("full hook payload with timestamp and newline must fit within IPC frame limit");
        assert!(buf.len() <= MAX_IPC_FRAME_BYTES);
        assert_eq!(buf.last(), Some(&b'\n'));

        let mut slice = buf.as_slice();
        let decoded: IpcRequest = read_frame(&mut slice, &path)
            .await
            .expect("round-trip decode");
        assert_eq!(decoded, request);
    }

    #[tokio::test]
    async fn hook_event_frame_accommodates_worst_case_json_escaping() {
        let path = PathBuf::from("/tmp/dalkie-test.sock");
        // Control characters expand up to 6 bytes each (`\u0001`) when JSON-escaped.
        let raw_payload = "\u{0001}".repeat(MAX_HOOK_PAYLOAD_BYTES);
        let request = IpcRequest::HookEvent {
            agent: AgentKind::Codex,
            raw_payload,
            occurred_at_ms: Some(u64::MAX),
        };

        let mut buf = Vec::new();
        write_frame(&mut buf, &request, &path)
            .await
            .expect("worst-case escaped hook payload must fit within IPC frame limit");
        assert!(buf.len() <= MAX_IPC_FRAME_BYTES);

        let mut slice = buf.as_slice();
        let decoded: IpcRequest = read_frame(&mut slice, &path)
            .await
            .expect("round-trip decode");
        assert_eq!(decoded, request);
    }
}
