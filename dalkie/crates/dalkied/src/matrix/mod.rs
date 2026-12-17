//! Matrix E2EE client integration, session credential persistence, Space/Room
//! provisioning, and deterministic naming helpers.

pub mod fake;

use std::collections::{HashMap, HashSet};
use std::env;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use dalkie_core::config::Config;
use dalkie_core::domain::{InboundPrompt, SessionKey, SessionRecord, SessionState};
use dalkie_core::ports::{BoxFuture, Messenger, MessengerError};
use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::config::SyncSettings;
use matrix_sdk::deserialized_responses::{TimelineEvent, TimelineEventKind, VerificationState};
use matrix_sdk::room::{MessagesOptions, Room};
use matrix_sdk::ruma::api::client::room::create_room::v3::{
    CreationContent, Request as CreateRoomRequest, RoomPreset,
};
use matrix_sdk::ruma::api::client::typing::create_typing_event::v3::{
    Request as CreateTypingEventRequest, Typing, TypingInfo,
};
use matrix_sdk::ruma::events::room::encrypted::OriginalSyncRoomEncryptedEvent;
use matrix_sdk::ruma::events::room::encryption::RoomEncryptionEventContent;
use matrix_sdk::ruma::events::room::message::{
    MessageType, Relation, ReplacementMetadata, RoomMessageEventContent,
};
use matrix_sdk::ruma::events::space::child::SpaceChildEventContent;
use matrix_sdk::ruma::events::{
    AnyMessageLikeEvent, AnyTimelineEvent, InitialStateEvent, MessageLikeEvent,
};
use matrix_sdk::ruma::room::RoomType;
use matrix_sdk::ruma::serde::Raw;
use matrix_sdk::ruma::{
    DeviceId, EventId, OwnedDeviceId, OwnedRoomId, OwnedTransactionId, OwnedUserId, RoomId, UserId,
    uint,
};
use matrix_sdk::store::RoomLoadSettings;
use matrix_sdk::sync::SyncResponse;
use matrix_sdk::{Client, RoomState, SessionMeta, SessionTokens};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::{Mutex, Semaphore, mpsc, watch};
use tokio::time::sleep;
use tracing::{info, warn};

use crate::daemon::now_unix_ms;
use crate::inbound::{InboundDecision, InboundDispatcher, strip_reply_fallback};
use crate::notifications::NotificationCoordinator;
use crate::store::{SessionStore, StoreError};

const ENV_MATRIX_PASSWORD: &str = "DALKIE_MATRIX_PASSWORD";
const ENV_MATRIX_ACCESS_TOKEN: &str = "DALKIE_MATRIX_ACCESS_TOKEN";
const ENV_MATRIX_DEVICE_ID: &str = "DALKIE_MATRIX_DEVICE_ID";
const ENV_MATRIX_STORE_PASSPHRASE: &str = "DALKIE_MATRIX_STORE_PASSPHRASE";
const SESSION_FILE_NAME: &str = "session.json";
const SHORT_SESSION_PREFIX_LEN: usize = 8;
const MATRIX_TYPING_TIMEOUT: Duration = Duration::from_secs(15);
const INITIAL_SYNC_BACKOFF: Duration = Duration::from_secs(2);
const MAX_SYNC_BACKOFF: Duration = Duration::from_secs(60);
const PENDING_UTD_SYNC_TIMEOUT: Duration = Duration::from_secs(3);
const DEVICE_VERIFY_RETRY_BASE: Duration = Duration::from_secs(1);
const DEVICE_VERIFY_MAX_RETRIES: u32 = 4;
const MAX_CONCURRENT_INBOUND_PROMPTS: usize = 32;
const PER_ROOM_INBOUND_QUEUE_CAPACITY: usize = 64;
const MAX_PENDING_UTD_EVENTS: usize = 128;
const MAX_GAP_RECOVERY_PAGES: usize = 10;

type RoomQueueMap = Arc<Mutex<HashMap<String, mpsc::Sender<(InboundPrompt, u64)>>>>;

struct PendingUtdEvent {
    room_id: OwnedRoomId,
    event_id: String,
    raw_encrypted: Raw<OriginalSyncRoomEncryptedEvent>,
    origin_server_ts_ms: u64,
    received_at_ms: u64,
}

static SESSION_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Errors returned when initializing Matrix credentials or provisioning Spaces/Rooms.
#[derive(Debug, Error)]
pub enum MatrixError {
    /// Required Matrix configuration field or secret environment variable was missing.
    #[error("missing Matrix configuration: {0}")]
    MissingConfig(&'static str),

    /// Persisted Matrix session does not match the configured homeserver or account.
    #[error("persisted Matrix session mismatch: {0}")]
    SessionMismatch(String),

    /// Invalid Matrix identifier (user ID, room ID, or device ID).
    #[error("invalid Matrix identifier `{value}`: {reason}")]
    InvalidIdentifier { value: String, reason: String },

    /// Failed to persist or load the Matrix session file.
    #[error("Matrix session I/O error at `{path}`: {source}")]
    SessionIo {
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    /// Matrix SDK client error.
    #[error("Matrix SDK error: {0}")]
    Sdk(String),

    /// Local session store error during Room provisioning.
    #[error("session store error: {0}")]
    Store(#[from] StoreError),

    /// Messenger transport error during Room provisioning.
    #[error("messenger error: {0}")]
    Messenger(#[from] MessengerError),
}

/// Persisted Matrix login session restored across daemon restarts to preserve E2EE device identity.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedMatrixSession {
    pub homeserver_url: String,
    pub user_id: String,
    pub device_id: String,
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
}

impl fmt::Debug for PersistedMatrixSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PersistedMatrixSession")
            .field("homeserver_url", &self.homeserver_url)
            .field("user_id", &self.user_id)
            .field("device_id", &self.device_id)
            .field("access_token", &"[REDACTED]")
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

impl PersistedMatrixSession {
    /// Loads a previously persisted Matrix session JSON file from `path`.
    pub fn load(path: &Path) -> Result<Option<Self>, MatrixError> {
        let raw = match fs::read_to_string(path) {
            Ok(content) => content,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(source) => {
                return Err(MatrixError::SessionIo {
                    path: path.to_path_buf(),
                    source,
                });
            }
        };
        let session: Self = serde_json::from_str(&raw).map_err(|err| MatrixError::SessionIo {
            path: path.to_path_buf(),
            source: io::Error::new(io::ErrorKind::InvalidData, err),
        })?;
        Ok(Some(session))
    }

    /// Verifies that this persisted session matches the expected homeserver URL and Matrix user ID.
    pub fn validate_matches(
        &self,
        expected_homeserver: &str,
        expected_user_id: &str,
    ) -> Result<(), MatrixError> {
        if self.homeserver_url.trim_end_matches('/') != expected_homeserver.trim_end_matches('/') {
            return Err(MatrixError::SessionMismatch(format!(
                "persisted homeserver `{}` does not match configured `{expected_homeserver}`",
                self.homeserver_url
            )));
        }
        if self.user_id != expected_user_id {
            return Err(MatrixError::SessionMismatch(format!(
                "persisted user `{}` does not match configured `{expected_user_id}`",
                self.user_id
            )));
        }
        if self.device_id.trim().is_empty() {
            return Err(MatrixError::SessionMismatch(
                "persisted Matrix session has an empty device_id".to_owned(),
            ));
        }
        if self.access_token.trim().is_empty() {
            return Err(MatrixError::SessionMismatch(
                "persisted Matrix session has an empty access_token".to_owned(),
            ));
        }
        Ok(())
    }

    /// Atomically persists the session file with private (`0600`) permissions on Unix.
    pub fn save_atomic(&self, path: &Path) -> Result<(), MatrixError> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        ensure_private_dir(parent).map_err(|source| MatrixError::SessionIo {
            path: parent.to_path_buf(),
            source,
        })?;

        let payload = serde_json::to_vec_pretty(self).map_err(|err| MatrixError::SessionIo {
            path: path.to_path_buf(),
            source: io::Error::new(io::ErrorKind::InvalidData, err),
        })?;

        let seq = SESSION_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = parent.join(format!(".session.{}.{}.tmp", std::process::id(), seq));

        let res = (|| -> io::Result<()> {
            let mut file = create_private_file(&tmp_path)?;
            file.write_all(&payload)?;
            file.sync_all()?;
            fs::rename(&tmp_path, path)?;
            if let Ok(dir) = File::open(parent) {
                let _ = dir.sync_all();
            }
            Ok(())
        })();

        if let Err(source) = res {
            let _ = fs::remove_file(&tmp_path);
            return Err(MatrixError::SessionIo {
                path: path.to_path_buf(),
                source,
            });
        }

        Ok(())
    }

    /// Converts this persisted payload into a `matrix-sdk` [`MatrixSession`].
    pub fn to_sdk_session(&self) -> Result<MatrixSession, MatrixError> {
        let user_id: OwnedUserId =
            self.user_id
                .parse()
                .map_err(|err| MatrixError::InvalidIdentifier {
                    value: self.user_id.clone(),
                    reason: format!("{err}"),
                })?;
        let device_id: OwnedDeviceId = self.device_id.as_str().into();
        Ok(MatrixSession {
            meta: SessionMeta { user_id, device_id },
            tokens: SessionTokens {
                access_token: self.access_token.clone(),
                refresh_token: self.refresh_token.clone(),
            },
        })
    }
}

#[cfg(unix)]
fn ensure_private_dir(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    fs::create_dir_all(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn ensure_private_dir(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)
}

#[cfg(unix)]
fn create_private_file(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;

    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn create_private_file(path: &Path) -> io::Result<File> {
    OpenOptions::new().write(true).create_new(true).open(path)
}

/// Returns the deterministic Matrix Space display name for a host machine.
pub fn machine_space_name(machine_id: &str) -> String {
    format!("Dalkie · {machine_id}")
}

/// Returns a deterministic Matrix Room display name distinguishing same-named projects across sessions.
pub fn session_room_name(key: &SessionKey, cwd: &str) -> String {
    let project = Path::new(cwd)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or("session");
    let short_id: String = key
        .session_id
        .chars()
        .take(SHORT_SESSION_PREFIX_LEN)
        .collect();
    format!("{project} ({} · {short_id})", key.agent)
}

/// Coordinates idempotent, concurrency-safe Matrix Space and session Room provisioning.
pub struct RoomProvisioner {
    store: Arc<dyn SessionStore>,
    messenger: Arc<dyn Messenger>,
    provision_lock: Mutex<()>,
}

impl RoomProvisioner {
    /// Creates a new [`RoomProvisioner`] backed by `store` and `messenger`.
    pub fn new(store: Arc<dyn SessionStore>, messenger: Arc<dyn Messenger>) -> Self {
        Self {
            store,
            messenger,
            provision_lock: Mutex::new(()),
        }
    }

    /// Ensures the machine Matrix Space exists and is persisted, without requiring a session slot.
    pub async fn ensure_space_for_machine(&self, machine_id: &str) -> Result<String, MatrixError> {
        if let Some(existing) = self.lookup_machine_space(machine_id).await? {
            return Ok(existing);
        }
        let _guard = self.provision_lock.lock().await;
        self.ensure_space_locked(machine_id).await
    }

    async fn ensure_space_locked(&self, machine_id: &str) -> Result<String, MatrixError> {
        match self.lookup_machine_space(machine_id).await? {
            Some(existing_space) => Ok(existing_space),
            None => {
                let created_space = self.messenger.ensure_machine_space(machine_id).await?;
                let store = Arc::clone(&self.store);
                let machine_id = machine_id.to_owned();
                let space_clone = created_space.clone();
                tokio::task::spawn_blocking(move || {
                    store.set_machine_space(&machine_id, &space_clone)
                })
                .await
                .map_err(|err| MatrixError::Sdk(format!("store task join failed: {err}")))??;
                Ok(created_space)
            }
        }
    }

    /// Ensures the canonical Matrix Room binding and `m.space.child` link exist for `key`
    /// independently of bounded session-table capacity, reconciling any currently attached
    /// session record atomically.
    pub async fn ensure_room_binding(
        &self,
        key: &SessionKey,
        cwd: &str,
    ) -> Result<String, MatrixError> {
        if let Some(binding) = self.lookup_room_binding(key).await?
            && binding.space_linked
        {
            return Ok(binding.room_id);
        }

        let _guard = self.provision_lock.lock().await;
        self.ensure_room_binding_locked(key, cwd, None).await
    }

    async fn ensure_room_binding_locked(
        &self,
        key: &SessionKey,
        cwd: &str,
        persist_session_at: Option<u64>,
    ) -> Result<String, MatrixError> {
        let existing = self.lookup_room_binding(key).await?;
        if let Some(ref binding) = existing
            && binding.space_linked
        {
            if let Some(now_ms) = persist_session_at
                && self.lookup_existing_session(key).await?.is_none()
            {
                return self
                    .persist_room_binding(key, cwd, &binding.room_id, true, now_ms)
                    .await;
            }
            return Ok(binding.room_id.clone());
        }

        let space_id = self.ensure_space_locked(&key.machine_id).await?;

        let room_id = match existing {
            Some(binding) => binding.room_id,
            None => {
                let created_room = self
                    .messenger
                    .ensure_session_room(&space_id, key, cwd)
                    .await?;
                let canonical = self.save_room_binding(key, &created_room, false).await?;
                if let Some(now_ms) = persist_session_at
                    && self.lookup_existing_session(key).await?.is_none()
                {
                    let _ = self
                        .persist_room_binding(key, cwd, &canonical, false, now_ms)
                        .await?;
                }
                canonical
            }
        };

        self.messenger
            .link_room_to_space(&space_id, &room_id)
            .await?;

        let canonical = self.save_room_binding(key, &room_id, true).await?;
        if let Some(now_ms) = persist_session_at
            && self.lookup_existing_session(key).await?.is_none()
        {
            return self
                .persist_room_binding(key, cwd, &canonical, true, now_ms)
                .await;
        }
        Ok(canonical)
    }

    /// Ensures the machine Space, private session Room, `m.space.child` link, and session record
    /// binding all exist and are persisted atomically.
    ///
    /// Serializes concurrent calls so two rapid events for the same new session never create
    /// duplicate Matrix Rooms. If creating the Room succeeds but linking `m.space.child` fails,
    /// the Room ID stays persisted with `space_linked = false` so the next call retries linking
    /// the existing Room without creating a duplicate.
    pub async fn ensure_room_for_session(
        &self,
        key: &SessionKey,
        cwd: &str,
        now_ms: u64,
    ) -> Result<String, MatrixError> {
        if let Some(existing) = self.lookup_existing_session(key).await?
            && let Some(room_id) = existing.room_id
            && existing.space_linked
        {
            return Ok(room_id);
        }

        let _guard = self.provision_lock.lock().await;
        self.ensure_room_binding_locked(key, cwd, Some(now_ms))
            .await
    }

    async fn lookup_room_binding(
        &self,
        key: &SessionKey,
    ) -> Result<Option<crate::store::RoomBinding>, MatrixError> {
        let store = Arc::clone(&self.store);
        let key_clone = key.clone();
        tokio::task::spawn_blocking(move || store.get_room_binding(&key_clone))
            .await
            .map_err(|err| MatrixError::Sdk(format!("store task join failed: {err}")))?
            .map_err(MatrixError::from)
    }

    async fn save_room_binding(
        &self,
        key: &SessionKey,
        room_id: &str,
        space_linked: bool,
    ) -> Result<String, MatrixError> {
        let store = Arc::clone(&self.store);
        let key_clone = key.clone();
        let room_owned = room_id.to_owned();
        let binding = tokio::task::spawn_blocking(move || {
            store.set_room_binding(&key_clone, &room_owned, space_linked)
        })
        .await
        .map_err(|err| MatrixError::Sdk(format!("store task join failed: {err}")))??;
        Ok(binding.room_id)
    }

    async fn persist_room_binding(
        &self,
        key: &SessionKey,
        cwd: &str,
        room_id: &str,
        space_linked: bool,
        now_ms: u64,
    ) -> Result<String, MatrixError> {
        let store = Arc::clone(&self.store);
        let key_clone = key.clone();
        let cwd_owned = cwd.to_owned();
        let room_clone = room_id.to_owned();
        let persisted_room = tokio::task::spawn_blocking(move || {
            let default = SessionRecord {
                key: key_clone.clone(),
                cwd: cwd_owned.clone(),
                room_id: Some(room_clone.clone()),
                space_linked,
                status: SessionState::Idle,
                active_turn_id: None,
                active_turn_explicit: None,
                active_turn_started_at_ms: 0,
                turn_generation: 0,
                event_revision: 0,
                progress_event_id: None,
                last_completed_turn_id: None,
                last_notified_turn_id: None,
                notified_turn_tokens: Vec::new(),
                pending_terminal_alerts: Vec::new(),
                updated_at_ms: now_ms,
            };
            store.update_session(&key_clone, default, &mut |record| {
                if record.cwd.trim().is_empty() && !cwd_owned.trim().is_empty() {
                    record.cwd = cwd_owned.clone();
                }
                if record.room_id.is_none() {
                    record.room_id = Some(room_clone.clone());
                }
                if space_linked && record.room_id.as_deref() == Some(room_clone.as_str()) {
                    record.space_linked = true;
                }
            })
        })
        .await
        .map_err(|err| MatrixError::Sdk(format!("store task join failed: {err}")))??;

        Ok(persisted_room.room_id.unwrap_or_else(|| room_id.to_owned()))
    }

    async fn lookup_existing_session(
        &self,
        key: &SessionKey,
    ) -> Result<Option<SessionRecord>, MatrixError> {
        let store = Arc::clone(&self.store);
        let key = key.clone();
        tokio::task::spawn_blocking(move || store.get_session(&key))
            .await
            .map_err(|err| MatrixError::Sdk(format!("store task join failed: {err}")))?
            .map_err(MatrixError::from)
    }

    async fn lookup_machine_space(&self, machine_id: &str) -> Result<Option<String>, MatrixError> {
        let store = Arc::clone(&self.store);
        let machine_id = machine_id.to_owned();
        tokio::task::spawn_blocking(move || store.get_machine_space(&machine_id))
            .await
            .map_err(|err| MatrixError::Sdk(format!("store task join failed: {err}")))?
            .map_err(MatrixError::from)
    }
}

/// Production [`Messenger`] backed by `matrix-sdk` with persistent SQLite E2EE crypto store.
pub struct MatrixMessenger {
    client: Client,
    allowed_users: Vec<OwnedUserId>,
}

impl MatrixMessenger {
    /// Connects to the configured Matrix homeserver, restoring a persisted session when available
    /// or logging in via environment credentials and persisting the resulting session at `0600`.
    pub async fn connect(config: &Config) -> Result<Self, MatrixError> {
        let homeserver_url = config
            .matrix
            .homeserver_url
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or(MatrixError::MissingConfig("matrix.homeserver_url"))?;
        let user_id_str = config
            .matrix
            .user_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or(MatrixError::MissingConfig("matrix.user_id"))?;

        let allowed_users = parse_user_ids(&config.matrix.allowed_users)?;
        let crypto_dir = config.resolved_crypto_store_path();
        ensure_private_dir(&crypto_dir).map_err(|source| MatrixError::SessionIo {
            path: crypto_dir.clone(),
            source,
        })?;
        let session_path = crypto_dir.join(SESSION_FILE_NAME);
        let store_passphrase = env::var(ENV_MATRIX_STORE_PASSPHRASE)
            .ok()
            .filter(|s| !s.is_empty());

        let client = Client::builder()
            .homeserver_url(homeserver_url)
            .sqlite_store(&crypto_dir, store_passphrase.as_deref())
            .build()
            .await
            .map_err(|err| MatrixError::Sdk(err.to_string()))?;

        if let Some(persisted) = PersistedMatrixSession::load(&session_path)? {
            persisted.validate_matches(homeserver_url, user_id_str)?;
            let sdk_session = persisted.to_sdk_session()?;
            client
                .matrix_auth()
                .restore_session(sdk_session, RoomLoadSettings::default())
                .await
                .map_err(|err| MatrixError::Sdk(err.to_string()))?;
        } else if let (Ok(access_token), Ok(device_id)) = (
            env::var(ENV_MATRIX_ACCESS_TOKEN),
            env::var(ENV_MATRIX_DEVICE_ID),
        ) && !access_token.is_empty()
            && !device_id.is_empty()
        {
            let persisted = PersistedMatrixSession {
                homeserver_url: homeserver_url.to_owned(),
                user_id: user_id_str.to_owned(),
                device_id,
                access_token,
                refresh_token: None,
            };
            let sdk_session = persisted.to_sdk_session()?;
            client
                .matrix_auth()
                .restore_session(sdk_session, RoomLoadSettings::default())
                .await
                .map_err(|err| MatrixError::Sdk(err.to_string()))?;
            persisted.save_atomic(&session_path)?;
        } else {
            let password = env::var(ENV_MATRIX_PASSWORD)
                .ok()
                .filter(|s| !s.is_empty())
                .ok_or(MatrixError::MissingConfig(
                    "DALKIE_MATRIX_PASSWORD (or DALKIE_MATRIX_ACCESS_TOKEN + DALKIE_MATRIX_DEVICE_ID)",
                ))?;
            let device_display_name = config
                .matrix
                .device_name
                .clone()
                .unwrap_or_else(|| format!("Dalkie ({})", config.machine_id));
            let response = client
                .matrix_auth()
                .login_username(user_id_str, &password)
                .initial_device_display_name(&device_display_name)
                .send()
                .await
                .map_err(|err| MatrixError::Sdk(err.to_string()))?;

            let persisted = PersistedMatrixSession {
                homeserver_url: homeserver_url.to_owned(),
                user_id: response.user_id.to_string(),
                device_id: response.device_id.to_string(),
                access_token: response.access_token,
                refresh_token: response.refresh_token,
            };
            persisted.save_atomic(&session_path)?;
        }

        Ok(Self {
            client,
            allowed_users,
        })
    }

    /// Returns a clone of the underlying `matrix-sdk` [`Client`].
    pub fn client(&self) -> Client {
        self.client.clone()
    }

    /// Returns the authenticated Matrix user ID of this daemon's client, if logged in.
    pub fn own_user_id(&self) -> Option<String> {
        self.client.user_id().map(ToString::to_string)
    }

    /// Checks whether a sender's specific Matrix device is verified in the local E2EE crypto store.
    pub async fn verify_device(
        &self,
        user_id: &UserId,
        device_id: &DeviceId,
    ) -> Result<bool, MessengerError> {
        let device = self
            .client
            .encryption()
            .get_device(user_id, device_id)
            .await
            .map_err(|err| MessengerError::OperationFailed(err.to_string()))?;
        Ok(device.is_some_and(|dev| dev.is_verified()))
    }

    /// Continuously syncs joined E2EE Matrix Rooms using `sync_once`, applying startup-timestamp
    /// filtering even to the first sync batch, recovering limited-timeline gaps for mapped rooms
    /// before advancing `next_batch`, re-attempting decryption of events whose Megolm room key
    /// arrived after their initial sync, pre-validating events before queueing, and dispatching
    /// verified prompts through non-blocking per-room FIFO workers until `shutdown` signals `true`.
    pub async fn run_inbound_sync(
        &self,
        dispatcher: Arc<InboundDispatcher>,
        notifier: Option<Arc<NotificationCoordinator>>,
        mut shutdown: watch::Receiver<bool>,
    ) -> Result<(), MatrixError> {
        if *shutdown.borrow() {
            return Ok(());
        }

        let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_INBOUND_PROMPTS));
        let room_queues: RoomQueueMap = Arc::new(Mutex::new(HashMap::new()));
        let mut pending_utd: Vec<PendingUtdEvent> = Vec::new();
        let mut next_batch: Option<String> = None;
        let mut backoff = INITIAL_SYNC_BACKOFF;
        let mut was_disconnected = false;

        info!("starting Matrix E2EE inbound sync loop");

        loop {
            if *shutdown.borrow() {
                info!("stopping Matrix inbound sync loop");
                return Ok(());
            }

            let mut sync_settings = SyncSettings::default();
            if let Some(ref token) = next_batch {
                sync_settings = sync_settings.token(token.clone());
            }
            if !pending_utd.is_empty() {
                sync_settings = sync_settings.timeout(PENDING_UTD_SYNC_TIMEOUT);
            }

            let sync_step: BoxFuture<'_, _> = Box::pin(self.client.sync_once(sync_settings));
            let response = tokio::select! {
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        info!("stopping Matrix inbound sync loop");
                        return Ok(());
                    }
                    continue;
                }
                res = sync_step => match res {
                    Ok(response) => response,
                    Err(err) => {
                        was_disconnected = true;
                        warn!(
                            error = %err,
                            backoff_secs = backoff.as_secs(),
                            "Matrix sync iteration failed; retrying with backoff"
                        );
                        if sleep_until_shutdown(backoff, &mut shutdown).await {
                            info!("stopping Matrix inbound sync loop during reconnect backoff");
                            return Ok(());
                        }
                        backoff = (backoff * 2).min(MAX_SYNC_BACKOFF);
                        continue;
                    }
                }
            };

            let batch_received_at_ms = now_unix_ms();

            // Retry previously undecryptable events first now that `sync_once` has processed
            // incoming `to_device` room keys, preserving chronological order before newer events.
            self.retry_pending_utd_events(
                &mut pending_utd,
                batch_received_at_ms,
                &dispatcher,
                &room_queues,
                &permits,
                &shutdown,
            )
            .await;

            // Process joined room timelines (including limited-timeline gap recovery and room-
            // mapping lookups) against this RETAINED sync response BEFORE committing `next_batch`,
            // marking completed rooms so retries never re-enqueue already-processed rooms.
            let mut completed_rooms: HashSet<OwnedRoomId> = HashSet::new();
            let mut response_backoff = INITIAL_SYNC_BACKOFF;
            loop {
                if *shutdown.borrow() {
                    info!("stopping Matrix inbound sync loop");
                    return Ok(());
                }
                match self
                    .process_sync_response(
                        &response,
                        next_batch.as_deref(),
                        batch_received_at_ms,
                        &mut completed_rooms,
                        &mut pending_utd,
                        &dispatcher,
                        &room_queues,
                        &permits,
                        &mut shutdown,
                    )
                    .await
                {
                    Ok(()) => break,
                    Err(err) => {
                        if *shutdown.borrow() {
                            info!("stopping Matrix inbound sync loop during shutdown");
                            return Ok(());
                        }
                        was_disconnected = true;
                        warn!(
                            error = %err,
                            backoff_secs = response_backoff.as_secs(),
                            "failed to finish processing retained Matrix sync response; retrying unfinished rooms before advancing cursor"
                        );
                        if sleep_until_shutdown(response_backoff, &mut shutdown).await {
                            info!(
                                "stopping Matrix inbound sync loop during retained-response retry backoff"
                            );
                            return Ok(());
                        }
                        response_backoff = (response_backoff * 2).min(MAX_SYNC_BACKOFF);
                    }
                }
            }

            if *shutdown.borrow() {
                info!("stopping Matrix inbound sync loop");
                return Ok(());
            }

            next_batch = Some(response.next_batch);
            backoff = INITIAL_SYNC_BACKOFF;

            if was_disconnected {
                was_disconnected = false;
                if let Some(ref coord) = notifier {
                    let coord = Arc::clone(coord);
                    tokio::spawn(async move {
                        if let Err(err) = coord.sync_reconnected_sessions(now_unix_ms()).await {
                            warn!(error = %err, "post-reconnect Matrix notification sync failed");
                        }
                    });
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn process_sync_response(
        &self,
        response: &SyncResponse,
        since_token: Option<&str>,
        received_at_ms: u64,
        completed_rooms: &mut HashSet<OwnedRoomId>,
        pending_utd: &mut Vec<PendingUtdEvent>,
        dispatcher: &Arc<InboundDispatcher>,
        room_queues: &RoomQueueMap,
        permits: &Arc<Semaphore>,
        shutdown: &mut watch::Receiver<bool>,
    ) -> Result<(), MatrixError> {
        for (room_id, joined) in &response.rooms.joined {
            if *shutdown.borrow() {
                return Ok(());
            }
            if completed_rooms.contains(room_id) {
                continue;
            }
            let Some(room) = self.client.get_room(room_id) else {
                completed_rooms.insert(room_id.clone());
                continue;
            };
            if room.state() != RoomState::Joined {
                completed_rooms.insert(room_id.clone());
                continue;
            }
            let room_id_str = room_id.to_string();
            let mapped = tokio::select! {
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        return Ok(());
                    }
                    dispatcher.is_mapped_local_room(&room_id_str).await
                }
                res = dispatcher.is_mapped_local_room(&room_id_str) => res,
            };
            match mapped {
                Ok(true) => {}
                Ok(false) => {
                    completed_rooms.insert(room_id.clone());
                    continue;
                }
                Err(err) => {
                    return Err(MatrixError::Sdk(format!(
                        "failed to check local room mapping for `{room_id_str}`: {err}"
                    )));
                }
            }

            let mut recovered_events: Vec<TimelineEvent> = Vec::new();
            if joined.timeline.limited
                && let Some(since) = since_token
                && let Some(prev_batch) = joined.timeline.prev_batch.as_deref()
            {
                match recover_limited_timeline_gap(&room, prev_batch, since, shutdown).await? {
                    GapRecoveryOutcome::Recovered(events) => {
                        recovered_events = events;
                    }
                    GapRecoveryOutcome::Shutdown => {
                        return Ok(());
                    }
                    GapRecoveryOutcome::TerminalRoomAccess(reason) => {
                        warn!(
                            room_id = %room_id_str,
                            error = %reason,
                            "terminal room-access failure during limited-timeline recovery; finishing room without dispatching retained events"
                        );
                        completed_rooms.insert(room_id.clone());
                        continue;
                    }
                }
            }

            for timeline_event in recovered_events.iter().chain(joined.timeline.events.iter()) {
                if *shutdown.borrow() {
                    return Ok(());
                }
                self.handle_timeline_event(
                    room_id,
                    timeline_event,
                    received_at_ms,
                    pending_utd,
                    dispatcher,
                    room_queues,
                    permits,
                    shutdown,
                )
                .await;
            }
            completed_rooms.insert(room_id.clone());
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn retry_pending_utd_events(
        &self,
        pending_utd: &mut Vec<PendingUtdEvent>,
        now_ms: u64,
        dispatcher: &Arc<InboundDispatcher>,
        room_queues: &RoomQueueMap,
        permits: &Arc<Semaphore>,
        shutdown: &watch::Receiver<bool>,
    ) {
        if pending_utd.is_empty() {
            return;
        }
        let ttl_ms = dispatcher.stale_request_ttl_ms();
        let started_ms = dispatcher.daemon_started_at_ms();
        let previous = std::mem::take(pending_utd);
        let mut still_pending = Vec::with_capacity(previous.len());

        for entry in previous {
            if *shutdown.borrow() {
                return;
            }
            if entry.origin_server_ts_ms < started_ms
                || now_ms.saturating_sub(entry.origin_server_ts_ms) > ttl_ms
            {
                continue;
            }
            let Some(room) = self.client.get_room(&entry.room_id) else {
                continue;
            };
            if room.state() != RoomState::Joined {
                continue;
            }
            match room.decrypt_event(&entry.raw_encrypted, None).await {
                Ok(decrypted_event) => match decrypted_event.kind {
                    TimelineEventKind::Decrypted(_) => {
                        self.handle_timeline_event(
                            &entry.room_id,
                            &decrypted_event,
                            entry.received_at_ms,
                            &mut Vec::new(),
                            dispatcher,
                            room_queues,
                            permits,
                            shutdown,
                        )
                        .await;
                    }
                    TimelineEventKind::UnableToDecrypt { .. } => {
                        still_pending.push(entry);
                    }
                    TimelineEventKind::PlainText { .. } => {}
                },
                Err(err) => {
                    warn!(
                        room_id = %entry.room_id,
                        event_id = %entry.event_id,
                        error = %err,
                        "re-decryption attempt for pending UTD event failed"
                    );
                    still_pending.push(entry);
                }
            }
        }
        *pending_utd = still_pending;
    }

    #[allow(clippy::too_many_arguments)]
    async fn handle_timeline_event(
        &self,
        room_id: &RoomId,
        timeline_event: &TimelineEvent,
        received_at_ms: u64,
        pending_utd: &mut Vec<PendingUtdEvent>,
        dispatcher: &Arc<InboundDispatcher>,
        room_queues: &RoomQueueMap,
        permits: &Arc<Semaphore>,
        shutdown: &watch::Receiver<bool>,
    ) {
        match &timeline_event.kind {
            TimelineEventKind::Decrypted(decrypted) => {
                let Ok(AnyTimelineEvent::MessageLike(AnyMessageLikeEvent::RoomMessage(
                    MessageLikeEvent::Original(ev),
                ))) = decrypted.event.deserialize()
                else {
                    return;
                };
                if ev.room_id != room_id {
                    return;
                }
                if matches!(ev.content.relates_to, Some(Relation::Replacement(_))) {
                    return;
                }
                let MessageType::Text(text) = ev.content.msgtype else {
                    return;
                };
                let is_genuine_reply = match ev.content.relates_to {
                    Some(Relation::Reply { .. }) => true,
                    Some(Relation::Thread(ref thread)) => {
                        thread.in_reply_to.is_some() && !thread.is_falling_back
                    }
                    _ => false,
                };
                let body = if is_genuine_reply {
                    strip_reply_fallback(&text.body).to_owned()
                } else {
                    text.body
                };
                let info = &decrypted.encryption_info;
                let sender_verified = info.verification_state == VerificationState::Verified
                    && info.sender == ev.sender;
                let device_id = info.sender_device.as_ref().map(ToString::to_string);

                let room_id_str = room_id.to_string();
                let prompt = InboundPrompt {
                    room_id: room_id_str.clone(),
                    event_id: ev.event_id.to_string(),
                    sender: ev.sender.to_string(),
                    device_id,
                    body,
                    origin_server_ts_ms: u64::from(ev.origin_server_ts.get()),
                    encrypted: true,
                    sender_verified,
                };

                if dispatcher.pre_validate(&prompt, received_at_ms).is_some() {
                    return;
                }

                enqueue_room_prompt(
                    room_queues,
                    room_id_str,
                    prompt,
                    received_at_ms,
                    Arc::clone(dispatcher),
                    Arc::clone(permits),
                    shutdown.clone(),
                )
                .await;
            }
            TimelineEventKind::UnableToDecrypt { event, .. } => {
                let raw_encrypted = event
                    .clone()
                    .cast_unchecked::<OriginalSyncRoomEncryptedEvent>();
                let Ok(encrypted_ev) = raw_encrypted.deserialize() else {
                    return;
                };
                let origin_ts_ms = u64::from(encrypted_ev.origin_server_ts.get());
                let sender = encrypted_ev.sender.to_string();
                if !dispatcher.is_potential_sender(&sender) {
                    return;
                }
                if origin_ts_ms < dispatcher.daemon_started_at_ms()
                    || received_at_ms.saturating_sub(origin_ts_ms)
                        > dispatcher.stale_request_ttl_ms()
                {
                    return;
                }
                let event_id = encrypted_ev.event_id.to_string();
                if pending_utd
                    .iter()
                    .any(|existing| existing.event_id == event_id)
                {
                    return;
                }
                if pending_utd.len() >= MAX_PENDING_UTD_EVENTS {
                    pending_utd.remove(0);
                }
                pending_utd.push(PendingUtdEvent {
                    room_id: room_id.to_owned(),
                    event_id,
                    raw_encrypted,
                    origin_server_ts_ms: origin_ts_ms,
                    received_at_ms,
                });
            }
            TimelineEventKind::PlainText { .. } => {
                // Unencrypted events can never pass E2EE validation; ignore before queueing.
            }
        }
    }
}

enum GapRecoveryOutcome {
    Recovered(Vec<TimelineEvent>),
    Shutdown,
    TerminalRoomAccess(String),
}

fn is_terminal_room_access_error(err: &matrix_sdk::Error) -> bool {
    use matrix_sdk::ruma::api::error::ErrorKind;

    matches!(
        err.client_api_error_kind(),
        Some(ErrorKind::Forbidden | ErrorKind::NotFound | ErrorKind::GuestAccessForbidden)
    )
}

/// Paginates backward from `prev_batch` toward `since_token`. Returns
/// [`GapRecoveryOutcome::Shutdown`] if `shutdown` is signaled while a request is in flight, or
/// [`GapRecoveryOutcome::TerminalRoomAccess`] if the homeserver permanently denies room access
/// (e.g. HTTP 403 `M_FORBIDDEN` after removal), while bubbling transient errors for retry.
async fn recover_limited_timeline_gap(
    room: &Room,
    prev_batch: &str,
    since_token: &str,
    shutdown: &mut watch::Receiver<bool>,
) -> Result<GapRecoveryOutcome, MatrixError> {
    let mut cursor = prev_batch.to_owned();
    let mut pages_oldest_first: Vec<Vec<TimelineEvent>> = Vec::new();

    for _ in 0..MAX_GAP_RECOVERY_PAGES {
        if *shutdown.borrow() {
            return Ok(GapRecoveryOutcome::Shutdown);
        }
        let mut options = MessagesOptions::backward().from(cursor.as_str());
        options.to = Some(since_token.to_owned());
        options.limit = uint!(50);

        let page = tokio::select! {
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    return Ok(GapRecoveryOutcome::Shutdown);
                }
                continue;
            }
            res = room.messages(options) => match res {
                Ok(page) => page,
                Err(err) if is_terminal_room_access_error(&err) => {
                    return Ok(GapRecoveryOutcome::TerminalRoomAccess(err.to_string()));
                }
                Err(err) => {
                    return Err(MatrixError::Sdk(format!(
                        "limited-timeline pagination failed: {err}"
                    )));
                }
            },
        };

        if !page.chunk.is_empty() {
            let mut chronological = page.chunk;
            chronological.reverse();
            pages_oldest_first.push(chronological);
        }

        let Some(next_end) = page.end else {
            break;
        };
        if next_end == cursor || next_end == since_token {
            break;
        }
        cursor = next_end;
    }

    pages_oldest_first.reverse();
    Ok(GapRecoveryOutcome::Recovered(
        pages_oldest_first.into_iter().flatten().collect(),
    ))
}

async fn sleep_until_shutdown(duration: Duration, shutdown: &mut watch::Receiver<bool>) -> bool {
    tokio::select! {
        changed = shutdown.changed() => changed.is_err() || *shutdown.borrow(),
        _ = sleep(duration) => *shutdown.borrow(),
    }
}

async fn enqueue_room_prompt(
    room_queues: &RoomQueueMap,
    room_id: String,
    prompt: InboundPrompt,
    received_at_ms: u64,
    dispatcher: Arc<InboundDispatcher>,
    permits: Arc<Semaphore>,
    shutdown: watch::Receiver<bool>,
) {
    let mut map = room_queues.lock().await;
    if let Some(existing) = map.get(&room_id) {
        match existing.try_send((prompt, received_at_ms)) {
            Ok(()) => return,
            Err(mpsc::error::TrySendError::Full((dropped, _))) => {
                warn!(
                    room_id,
                    event_id = %dropped.event_id,
                    "per-room inbound prompt queue full; dropping prompt"
                );
                return;
            }
            Err(mpsc::error::TrySendError::Closed((returned_prompt, ts))) => {
                spawn_room_worker(
                    &mut map,
                    room_queues,
                    room_id,
                    returned_prompt,
                    ts,
                    dispatcher,
                    permits,
                    shutdown,
                );
                return;
            }
        }
    }
    spawn_room_worker(
        &mut map,
        room_queues,
        room_id,
        prompt,
        received_at_ms,
        dispatcher,
        permits,
        shutdown,
    );
}

#[allow(clippy::too_many_arguments)]
fn spawn_room_worker(
    map: &mut HashMap<String, mpsc::Sender<(InboundPrompt, u64)>>,
    room_queues: &RoomQueueMap,
    room_id: String,
    initial_prompt: InboundPrompt,
    initial_ts: u64,
    dispatcher: Arc<InboundDispatcher>,
    permits: Arc<Semaphore>,
    mut shutdown: watch::Receiver<bool>,
) {
    let (tx, mut rx) = mpsc::channel(PER_ROOM_INBOUND_QUEUE_CAPACITY);
    let _ = tx.try_send((initial_prompt, initial_ts));
    let worker_tx = tx.clone();
    map.insert(room_id.clone(), tx);

    let queues_ref = Arc::clone(room_queues);
    tokio::spawn(async move {
        loop {
            let next = {
                if *shutdown.borrow() {
                    break;
                }
                match rx.try_recv() {
                    Ok(item) => item,
                    Err(_) => {
                        let mut guard = queues_ref.lock().await;
                        match rx.try_recv() {
                            Ok(item) => item,
                            Err(_) => {
                                if guard
                                    .get(&room_id)
                                    .is_some_and(|cur| cur.same_channel(&worker_tx))
                                {
                                    guard.remove(&room_id);
                                }
                                break;
                            }
                        }
                    }
                }
            };
            let permit = loop {
                tokio::select! {
                    changed = shutdown.changed() => {
                        if changed.is_err() || *shutdown.borrow() {
                            break None;
                        }
                    }
                    acquired = permits.acquire() => match acquired {
                        Ok(permit) => break Some(permit),
                        Err(_) => break None,
                    }
                }
            };
            let Some(permit) = permit else {
                break;
            };
            if *shutdown.borrow() {
                drop(permit);
                break;
            }
            let (prompt, received_at_ms) = next;
            let mut verify_backoff = DEVICE_VERIFY_RETRY_BASE;
            let mut verify_attempts = 0u32;
            loop {
                let decision = dispatcher
                    .handle_inbound_with_clock(prompt.clone(), received_at_ms, now_unix_ms)
                    .await;
                match decision {
                    InboundDecision::TransientVerificationError { reason } => {
                        verify_attempts = verify_attempts.saturating_add(1);
                        let expired = now_unix_ms().saturating_sub(prompt.origin_server_ts_ms)
                            > dispatcher.stale_request_ttl_ms();
                        if verify_attempts > DEVICE_VERIFY_MAX_RETRIES || expired {
                            warn!(
                                room_id = %prompt.room_id,
                                event_id = %prompt.event_id,
                                attempts = verify_attempts,
                                error = %reason,
                                "exhausted transient device verification retries; surfacing failure notice"
                            );
                            dispatcher
                                .notify_verification_lookup_failure(
                                    &prompt.room_id,
                                    &prompt.event_id,
                                    &reason,
                                )
                                .await;
                            break;
                        }
                        if sleep_until_shutdown(verify_backoff, &mut shutdown).await {
                            break;
                        }
                        verify_backoff = (verify_backoff * 2).min(Duration::from_secs(8));
                    }
                    _ => break,
                }
            }
            drop(permit);
        }
        let mut guard = queues_ref.lock().await;
        if guard
            .get(&room_id)
            .is_some_and(|cur| cur.same_channel(&worker_tx))
        {
            guard.remove(&room_id);
        }
    });
}

fn parse_user_ids(raw: &[String]) -> Result<Vec<OwnedUserId>, MatrixError> {
    raw.iter()
        .map(|entry| {
            entry
                .parse::<OwnedUserId>()
                .map_err(|err| MatrixError::InvalidIdentifier {
                    value: entry.clone(),
                    reason: format!("{err}"),
                })
        })
        .collect()
}

impl Messenger for MatrixMessenger {
    fn ensure_machine_space<'a>(
        &'a self,
        machine_id: &'a str,
    ) -> BoxFuture<'a, Result<String, MessengerError>> {
        Box::pin(async move {
            let mut creation = CreationContent::new();
            creation.room_type = Some(RoomType::Space);

            let mut request = CreateRoomRequest::new();
            request.name = Some(machine_space_name(machine_id));
            request.preset = Some(RoomPreset::PrivateChat);
            request.invite = self.allowed_users.clone();
            request.creation_content = Some(
                matrix_sdk::ruma::serde::Raw::new(&creation)
                    .map_err(|err| MessengerError::OperationFailed(err.to_string()))?,
            );

            let room = self
                .client
                .create_room(request)
                .await
                .map_err(|err| MessengerError::OperationFailed(err.to_string()))?;
            Ok(room.room_id().to_string())
        })
    }

    fn ensure_session_room<'a>(
        &'a self,
        _space_id: &'a str,
        key: &'a SessionKey,
        cwd: &'a str,
    ) -> BoxFuture<'a, Result<String, MessengerError>> {
        Box::pin(async move {
            let mut request = CreateRoomRequest::new();
            request.name = Some(session_room_name(key, cwd));
            request.topic = Some(format!(
                "machine={} agent={} session={}",
                key.machine_id, key.agent, key.session_id
            ));
            request.preset = Some(RoomPreset::TrustedPrivateChat);
            request.invite = self.allowed_users.clone();
            request.initial_state = vec![
                InitialStateEvent::with_empty_state_key(
                    RoomEncryptionEventContent::with_recommended_defaults(),
                )
                .to_raw_any(),
            ];

            let room = self
                .client
                .create_room(request)
                .await
                .map_err(|err| MessengerError::OperationFailed(err.to_string()))?;
            Ok(room.room_id().to_string())
        })
    }

    fn link_room_to_space<'a>(
        &'a self,
        space_id: &'a str,
        room_id: &'a str,
    ) -> BoxFuture<'a, Result<(), MessengerError>> {
        Box::pin(async move {
            let parsed_space_id = RoomId::parse(space_id)
                .map_err(|err| MessengerError::OperationFailed(err.to_string()))?;
            let parsed_room_id = RoomId::parse(room_id)
                .map_err(|err| MessengerError::OperationFailed(err.to_string()))?;
            let space_room = self.client.get_room(&parsed_space_id).ok_or_else(|| {
                MessengerError::OperationFailed(format!("space room not found locally: {space_id}"))
            })?;
            let server_name = self
                .client
                .user_id()
                .map(|uid| uid.server_name().to_owned())
                .ok_or_else(|| {
                    MessengerError::OperationFailed(
                        "Matrix client has no logged-in user_id for m.space.child".to_owned(),
                    )
                })?;
            let child_content = SpaceChildEventContent::new(vec![server_name]);
            space_room
                .send_state_event_for_key(&parsed_room_id, child_content)
                .await
                .map_err(|err| {
                    MessengerError::OperationFailed(format!(
                        "failed to send m.space.child for `{room_id}` in `{space_id}`: {err}"
                    ))
                })?;
            Ok(())
        })
    }

    fn set_typing<'a>(
        &'a self,
        room_id: &'a str,
        typing: bool,
    ) -> BoxFuture<'a, Result<(), MessengerError>> {
        Box::pin(async move {
            let parsed_id = RoomId::parse(room_id)
                .map_err(|err| MessengerError::OperationFailed(err.to_string()))?;
            let room = self.client.get_room(&parsed_id).ok_or_else(|| {
                MessengerError::OperationFailed(format!("room not found: {room_id}"))
            })?;
            let own_user_id = self
                .client
                .user_id()
                .ok_or_else(|| MessengerError::Disconnected("Matrix client not logged in".into()))?
                .to_owned();
            // Send the typing endpoint directly so the coordinator owns resend cadence without
            // `Room::typing_notice`'s internal 3-second silent debounce layer.
            let payload = if typing {
                Typing::Yes(TypingInfo::new(MATRIX_TYPING_TIMEOUT))
            } else {
                Typing::No
            };
            let request =
                CreateTypingEventRequest::new(own_user_id, room.room_id().to_owned(), payload);
            self.client
                .send(request)
                .await
                .map_err(|err| MessengerError::OperationFailed(err.to_string()))?;
            Ok(())
        })
    }

    fn send_message<'a>(
        &'a self,
        room_id: &'a str,
        body: &'a str,
    ) -> BoxFuture<'a, Result<String, MessengerError>> {
        Box::pin(async move {
            let parsed_id = RoomId::parse(room_id)
                .map_err(|err| MessengerError::OperationFailed(err.to_string()))?;
            let room = self.client.get_room(&parsed_id).ok_or_else(|| {
                MessengerError::OperationFailed(format!("room not found: {room_id}"))
            })?;
            let response = room
                .send(RoomMessageEventContent::text_plain(body))
                .await
                .map_err(|err| MessengerError::OperationFailed(err.to_string()))?;
            Ok(response.response.event_id.to_string())
        })
    }

    fn send_message_with_txn_id<'a>(
        &'a self,
        room_id: &'a str,
        body: &'a str,
        txn_id: &'a str,
    ) -> BoxFuture<'a, Result<String, MessengerError>> {
        Box::pin(async move {
            let parsed_id = RoomId::parse(room_id)
                .map_err(|err| MessengerError::PermanentFailure(err.to_string()))?;
            let room = self.client.get_room(&parsed_id).ok_or_else(|| {
                MessengerError::OperationFailed(format!("room not found locally: {room_id}"))
            })?;
            let response = room
                .send(RoomMessageEventContent::text_plain(body))
                .with_transaction_id(OwnedTransactionId::from(txn_id))
                .await
                .map_err(classify_matrix_send_error)?;
            Ok(response.response.event_id.to_string())
        })
    }

    fn edit_message<'a>(
        &'a self,
        room_id: &'a str,
        target_event_id: &'a str,
        new_body: &'a str,
    ) -> BoxFuture<'a, Result<(), MessengerError>> {
        Box::pin(async move {
            let parsed_room_id = RoomId::parse(room_id)
                .map_err(|err| MessengerError::OperationFailed(err.to_string()))?;
            let parsed_event_id = EventId::parse(target_event_id)
                .map_err(|err| MessengerError::OperationFailed(err.to_string()))?;
            let room = self.client.get_room(&parsed_room_id).ok_or_else(|| {
                MessengerError::OperationFailed(format!("room not found: {room_id}"))
            })?;
            let replacement = RoomMessageEventContent::text_plain(new_body)
                .make_replacement(ReplacementMetadata::new(parsed_event_id, None));
            room.send(replacement)
                .await
                .map_err(|err| MessengerError::OperationFailed(err.to_string()))?;
            Ok(())
        })
    }

    fn is_device_verified<'a>(
        &'a self,
        user_id: &'a str,
        device_id: &'a str,
    ) -> BoxFuture<'a, Result<bool, MessengerError>> {
        Box::pin(async move {
            let parsed_user = UserId::parse(user_id)
                .map_err(|err| MessengerError::OperationFailed(err.to_string()))?;
            let parsed_device: OwnedDeviceId = device_id.into();
            self.verify_device(&parsed_user, &parsed_device).await
        })
    }
}

fn classify_matrix_send_error(err: matrix_sdk::Error) -> MessengerError {
    use matrix_sdk::ruma::api::error::ErrorKind;

    match err.client_api_error_kind() {
        Some(ErrorKind::Forbidden) => MessengerError::PermissionDenied(err.to_string()),
        Some(
            ErrorKind::TooLarge
            | ErrorKind::BadJson
            | ErrorKind::NotJson
            | ErrorKind::InvalidParam
            | ErrorKind::Unrecognized
            | ErrorKind::UnsupportedRoomVersion,
        ) => MessengerError::PermanentFailure(err.to_string()),
        _ => MessengerError::OperationFailed(err.to_string()),
    }
}
