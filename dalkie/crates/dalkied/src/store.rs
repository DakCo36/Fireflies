//! Persistent session mapping and event-idempotency store for the Dalkie daemon.

use std::collections::{BTreeMap, VecDeque};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use dalkie_core::domain::{PendingTerminalAlert, SessionKey, SessionRecord, SessionState};

const STORE_SCHEMA_VERSION: u32 = 1;
const MAX_RETAINED_SESSIONS: usize = 256;
const MAX_DETACHED_PENDING_ALERTS: usize = 512;
static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

/// Errors returned by [`SessionStore`] operations.
#[derive(Debug, Error)]
pub enum StoreError {
    /// Filesystem I/O failure while loading or persisting store state.
    #[error("store I/O error at `{path}`: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    /// Store file exists but contains invalid JSON or an unsupported schema version.
    #[error("corrupted store at `{path}`: {reason}")]
    Corrupted { path: PathBuf, reason: String },

    /// Attempted to map a Matrix Room ID already bound to a different session.
    #[error("room `{room_id}` is already bound to session `{existing_key}`")]
    RoomConflict {
        room_id: String,
        existing_key: String,
    },

    /// Validation failed for a store input.
    #[error("invalid store input: {0}")]
    InvalidInput(&'static str),

    /// Another daemon process already holds an exclusive lock on this store file.
    #[error("session store `{0}` is already locked by another process")]
    AlreadyLocked(PathBuf),

    /// Store reached maximum retained sessions and all retained sessions are currently active.
    #[error("session store capacity ({0}) reached with all retained sessions active")]
    CapacityExceeded(usize),

    /// Internal store lock was poisoned by a panic.
    #[error("session store mutex poisoned")]
    LockPoisoned,
}

/// Canonical Matrix Room binding persisted per session key independently of the bounded
/// active-session table and detached-alert lifecycle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomBinding {
    /// Bound Matrix Room ID.
    pub room_id: String,
    /// Whether `room_id` has been linked to the machine's Matrix Space via `m.space.child`.
    #[serde(default)]
    pub space_linked: bool,
}

/// Undelivered terminal alert preserved independently when its unbound completed session record
/// is evicted to admit a newer local session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetachedPendingAlert {
    /// Original session identifier used to provision or look up the target Matrix Room.
    pub key: SessionKey,
    /// Pending terminal alert payload and stable idempotent Matrix transaction ID.
    pub alert: PendingTerminalAlert,
}

/// Abstract persistence boundary for session mappings, machine Spaces, and processed event IDs.
pub trait SessionStore: Send + Sync {
    /// Inserts or updates a session record while preserving one-to-one Room uniqueness.
    fn upsert_session(&self, record: SessionRecord) -> Result<(), StoreError>;

    /// Atomically loads (or creates from `default`), mutates, validates, and persists a session
    /// under a single store lock acquisition.
    fn update_session(
        &self,
        key: &SessionKey,
        default: SessionRecord,
        mutate: &mut dyn FnMut(&mut SessionRecord),
    ) -> Result<SessionRecord, StoreError>;

    /// Looks up a session record by its composite `(machine_id, agent, session_id)` key.
    fn get_session(&self, key: &SessionKey) -> Result<Option<SessionRecord>, StoreError>;

    /// Looks up the session bound to a specific Matrix Room ID.
    fn find_by_room(&self, room_id: &str) -> Result<Option<SessionRecord>, StoreError>;

    /// Returns all persisted session records ordered deterministically by key.
    fn list_sessions(&self) -> Result<Vec<SessionRecord>, StoreError>;

    /// Persists the Matrix Space ID associated with a machine identifier.
    fn set_machine_space(&self, machine_id: &str, space_id: &str) -> Result<(), StoreError>;

    /// Returns the Matrix Space ID associated with a machine identifier, if known.
    fn get_machine_space(&self, machine_id: &str) -> Result<Option<String>, StoreError>;

    /// Records a Matrix event ID as processed.
    ///
    /// Returns `Ok(true)` if the event ID was newly recorded, or `Ok(false)` if it was already
    /// recorded previously.
    fn record_processed_event(&self, event_id: &str, timestamp_ms: u64)
    -> Result<bool, StoreError>;

    /// Checks whether a Matrix event ID has already been processed.
    fn has_processed_event(&self, event_id: &str) -> Result<bool, StoreError>;

    /// Lists undelivered terminal alerts detached from evicted unbound sessions.
    fn list_detached_alerts(&self) -> Result<Vec<DetachedPendingAlert>, StoreError> {
        Ok(Vec::new())
    }

    /// Lists `(key, txn_id)` pairs for queued detached terminal alerts without cloning alert bodies.
    fn list_detached_alert_keys(&self) -> Result<Vec<(SessionKey, String)>, StoreError> {
        Ok(self
            .list_detached_alerts()?
            .into_iter()
            .map(|entry| (entry.key, entry.alert.txn_id))
            .collect())
    }

    /// Looks up a single detached terminal alert by `(key, txn_id)` without cloning the full outbox.
    fn get_detached_alert(
        &self,
        key: &SessionKey,
        txn_id: &str,
    ) -> Result<Option<DetachedPendingAlert>, StoreError> {
        Ok(self
            .list_detached_alerts()?
            .into_iter()
            .find(|entry| entry.key == *key && entry.alert.txn_id == txn_id))
    }

    /// Updates or removes a detached terminal alert identified by `(key, txn_id)`.
    ///
    /// Returning `false` from `update` removes the alert from the detached outbox.
    fn update_detached_alert(
        &self,
        key: &SessionKey,
        txn_id: &str,
        update: &mut dyn FnMut(&mut DetachedPendingAlert) -> bool,
    ) -> Result<(), StoreError> {
        let _ = (key, txn_id, update);
        Ok(())
    }

    /// Looks up the canonical Matrix Room binding for `key`, whether or not the session is
    /// currently present in the bounded session table.
    fn get_room_binding(&self, key: &SessionKey) -> Result<Option<RoomBinding>, StoreError> {
        Ok(self.get_session(key)?.and_then(|rec| {
            rec.room_id.map(|room_id| RoomBinding {
                room_id,
                space_linked: rec.space_linked,
            })
        }))
    }

    /// Persists the canonical Matrix Room binding for `key` independently of session-table
    /// capacity and reconciles any currently attached session record atomically.
    fn set_room_binding(
        &self,
        key: &SessionKey,
        room_id: &str,
        space_linked: bool,
    ) -> Result<RoomBinding, StoreError> {
        let _ = key;
        Ok(RoomBinding {
            room_id: room_id.to_owned(),
            space_linked,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ProcessedEventEntry {
    event_id: String,
    timestamp_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedState {
    schema_version: u32,
    #[serde(default)]
    machine_spaces: BTreeMap<String, String>,
    #[serde(default)]
    session_rooms: BTreeMap<String, RoomBinding>,
    #[serde(default)]
    sessions: BTreeMap<String, SessionRecord>,
    #[serde(default)]
    detached_alerts: Vec<DetachedPendingAlert>,
    #[serde(default)]
    max_turn_generation: u64,
    #[serde(default)]
    processed_events: VecDeque<ProcessedEventEntry>,
}

impl Default for PersistedState {
    fn default() -> Self {
        Self {
            schema_version: STORE_SCHEMA_VERSION,
            machine_spaces: BTreeMap::new(),
            session_rooms: BTreeMap::new(),
            sessions: BTreeMap::new(),
            detached_alerts: Vec::new(),
            max_turn_generation: 0,
            processed_events: VecDeque::new(),
        }
    }
}

/// Single-writer JSON file implementation of [`SessionStore`] using atomic rename writes
/// and an exclusive advisory lockfile held for the lifetime of the store.
pub struct JsonSessionStore {
    path: PathBuf,
    max_processed_events: usize,
    _lock_file: File,
    state: Mutex<PersistedState>,
}

impl JsonSessionStore {
    /// Opens an existing JSON store file or initializes an empty in-memory store bound to `path`.
    ///
    /// Acquires an exclusive process-level lock on a sibling `.lock` file for the lifetime of the
    /// store and fails fast if another daemon already owns it or if `path` is corrupted.
    pub fn open(path: impl Into<PathBuf>, max_processed_events: usize) -> Result<Self, StoreError> {
        if max_processed_events == 0 {
            return Err(StoreError::InvalidInput(
                "max_processed_events must be greater than 0",
            ));
        }
        let path = path.into();
        let lock_file = acquire_store_lock(&path)?;
        let state = if path.exists() {
            let raw = fs::read_to_string(&path).map_err(|source| StoreError::Io {
                path: path.clone(),
                source,
            })?;
            let mut parsed: PersistedState =
                serde_json::from_str(&raw).map_err(|err| StoreError::Corrupted {
                    path: path.clone(),
                    reason: err.to_string(),
                })?;
            if parsed.schema_version != STORE_SCHEMA_VERSION {
                return Err(StoreError::Corrupted {
                    path: path.clone(),
                    reason: format!(
                        "unsupported schema_version {} (expected {})",
                        parsed.schema_version, STORE_SCHEMA_VERSION
                    ),
                });
            }
            let mut seen_rooms: BTreeMap<String, String> = BTreeMap::new();
            for (owner, binding) in &parsed.session_rooms {
                if let Some(prev) = seen_rooms.insert(binding.room_id.clone(), owner.clone())
                    && prev != *owner
                {
                    return Err(StoreError::Corrupted {
                        path: path.clone(),
                        reason: format!(
                            "duplicate room_id `{}` across room bindings",
                            binding.room_id
                        ),
                    });
                }
            }
            for record in parsed.sessions.values_mut() {
                let owner = record.key.storage_key();
                if let Some(room_id) = record.room_id.as_deref() {
                    if let Some(prev) = seen_rooms.insert(room_id.to_owned(), owner.clone())
                        && prev != owner
                    {
                        return Err(StoreError::Corrupted {
                            path: path.clone(),
                            reason: format!("duplicate room_id `{room_id}` across sessions"),
                        });
                    }
                    let binding = parsed
                        .session_rooms
                        .entry(owner)
                        .and_modify(|existing| {
                            if existing.room_id == room_id {
                                existing.space_linked |= record.space_linked;
                            }
                        })
                        .or_insert_with(|| RoomBinding {
                            room_id: room_id.to_owned(),
                            space_linked: record.space_linked,
                        });
                    if binding.room_id == room_id {
                        record.space_linked = binding.space_linked;
                    }
                }
            }
            parsed.max_turn_generation = compute_max_turn_generation(&parsed);
            parsed
        } else {
            PersistedState::default()
        };

        Ok(Self {
            path,
            max_processed_events,
            _lock_file: lock_file,
            state: Mutex::new(state),
        })
    }

    /// Returns the filesystem path backing this store.
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn persist(&self, state: &PersistedState) -> Result<(), StoreError> {
        let parent = self
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(|source| StoreError::Io {
            path: parent.to_path_buf(),
            source,
        })?;

        let serialized = serde_json::to_vec_pretty(state).map_err(|err| StoreError::Corrupted {
            path: self.path.clone(),
            reason: err.to_string(),
        })?;

        let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let file_name = self
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("state.json");
        let tmp_path = parent.join(format!(".{file_name}.{}.{}.tmp", std::process::id(), seq));

        let write_result = (|| -> io::Result<()> {
            let mut file = create_private_file(&tmp_path)?;
            file.write_all(&serialized)?;
            file.sync_all()?;
            fs::rename(&tmp_path, &self.path)?;
            if let Ok(dir) = File::open(parent) {
                let _ = dir.sync_all();
            }
            Ok(())
        })();

        if let Err(source) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(StoreError::Io {
                path: self.path.clone(),
                source,
            });
        }

        Ok(())
    }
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

impl SessionStore for JsonSessionStore {
    fn upsert_session(&self, record: SessionRecord) -> Result<(), StoreError> {
        let key = record.key.clone();
        self.update_session(&key, record.clone(), &mut |existing| {
            *existing = record.clone();
        })?;
        Ok(())
    }

    fn update_session(
        &self,
        key: &SessionKey,
        default: SessionRecord,
        mutate: &mut dyn FnMut(&mut SessionRecord),
    ) -> Result<SessionRecord, StoreError> {
        if key.machine_id.trim().is_empty() || key.session_id.trim().is_empty() {
            return Err(StoreError::InvalidInput(
                "session key machine_id and session_id must not be empty",
            ));
        }

        let mut guard = self.state.lock().map_err(|_| StoreError::LockPoisoned)?;
        let storage_key = key.storage_key();

        let mut candidate = match guard.sessions.get(&storage_key).cloned() {
            Some(existing) => existing,
            None => {
                let mut fresh = default;
                if fresh.turn_generation < guard.max_turn_generation {
                    fresh.turn_generation = guard.max_turn_generation;
                }
                if fresh.room_id.is_none()
                    && let Some(binding) = guard.session_rooms.get(&storage_key)
                {
                    fresh.room_id = Some(binding.room_id.clone());
                    fresh.space_linked = binding.space_linked;
                }
                fresh
            }
        };
        mutate(&mut candidate);

        if candidate.room_id.is_none()
            && let Some(binding) = guard.session_rooms.get(&storage_key)
        {
            candidate.room_id = Some(binding.room_id.clone());
            candidate.space_linked = binding.space_linked;
        }

        if candidate.key != *key {
            return Err(StoreError::InvalidInput(
                "mutated session record key must match target key",
            ));
        }
        if let Some(room_id) = candidate.room_id.as_deref() {
            if room_id.trim().is_empty() {
                return Err(StoreError::InvalidInput("room_id must not be empty"));
            }
            if let Some((existing_key, _)) = guard.sessions.iter().find(|(k, existing)| {
                *k != &storage_key && existing.room_id.as_deref() == Some(room_id)
            }) {
                return Err(StoreError::RoomConflict {
                    room_id: room_id.to_owned(),
                    existing_key: existing_key.clone(),
                });
            }
            if let Some((existing_key, _)) = guard
                .session_rooms
                .iter()
                .find(|(k, binding)| *k != &storage_key && binding.room_id == room_id)
            {
                return Err(StoreError::RoomConflict {
                    room_id: room_id.to_owned(),
                    existing_key: existing_key.clone(),
                });
            }
        }

        let backup_sessions = guard.sessions.clone();
        let backup_rooms = guard.session_rooms.clone();
        let backup_detached = guard.detached_alerts.clone();
        let backup_max_gen = guard.max_turn_generation;
        let is_new_session = !guard.sessions.contains_key(&storage_key);
        if is_new_session && guard.sessions.len() >= MAX_RETAINED_SESSIONS {
            let state = &mut *guard;
            if !evict_one_inactive_session(
                &mut state.sessions,
                &mut state.detached_alerts,
                &storage_key,
            ) {
                return Err(StoreError::CapacityExceeded(MAX_RETAINED_SESSIONS));
            }
        }
        let candidate_max_gen = candidate
            .pending_terminal_alerts
            .iter()
            .map(|alert| alert.turn_generation)
            .fold(candidate.turn_generation, u64::max);
        guard.max_turn_generation = guard.max_turn_generation.max(candidate_max_gen);
        if let Some(ref room_id) = candidate.room_id {
            let binding = guard
                .session_rooms
                .entry(storage_key.clone())
                .and_modify(|binding| {
                    if binding.room_id == *room_id {
                        binding.space_linked |= candidate.space_linked;
                    } else {
                        binding.room_id = room_id.clone();
                        binding.space_linked = candidate.space_linked;
                    }
                })
                .or_insert_with(|| RoomBinding {
                    room_id: room_id.clone(),
                    space_linked: candidate.space_linked,
                });
            candidate.space_linked = binding.space_linked;
        }
        guard.sessions.insert(storage_key, candidate.clone());

        if let Err(err) = self.persist(&guard) {
            guard.sessions = backup_sessions;
            guard.session_rooms = backup_rooms;
            guard.detached_alerts = backup_detached;
            guard.max_turn_generation = backup_max_gen;
            return Err(err);
        }
        Ok(candidate)
    }

    fn get_session(&self, key: &SessionKey) -> Result<Option<SessionRecord>, StoreError> {
        let guard = self.state.lock().map_err(|_| StoreError::LockPoisoned)?;
        Ok(guard.sessions.get(&key.storage_key()).cloned())
    }

    fn find_by_room(&self, room_id: &str) -> Result<Option<SessionRecord>, StoreError> {
        let guard = self.state.lock().map_err(|_| StoreError::LockPoisoned)?;
        Ok(guard
            .sessions
            .values()
            .find(|record| record.room_id.as_deref() == Some(room_id))
            .cloned())
    }

    fn list_sessions(&self) -> Result<Vec<SessionRecord>, StoreError> {
        let guard = self.state.lock().map_err(|_| StoreError::LockPoisoned)?;
        Ok(guard.sessions.values().cloned().collect())
    }

    fn set_machine_space(&self, machine_id: &str, space_id: &str) -> Result<(), StoreError> {
        if machine_id.trim().is_empty() || space_id.trim().is_empty() {
            return Err(StoreError::InvalidInput(
                "machine_id and space_id must not be empty",
            ));
        }
        let mut guard = self.state.lock().map_err(|_| StoreError::LockPoisoned)?;
        let previous = guard
            .machine_spaces
            .insert(machine_id.to_owned(), space_id.to_owned());
        if let Err(err) = self.persist(&guard) {
            match previous {
                Some(old) => {
                    guard.machine_spaces.insert(machine_id.to_owned(), old);
                }
                None => {
                    guard.machine_spaces.remove(machine_id);
                }
            }
            return Err(err);
        }
        Ok(())
    }

    fn get_machine_space(&self, machine_id: &str) -> Result<Option<String>, StoreError> {
        let guard = self.state.lock().map_err(|_| StoreError::LockPoisoned)?;
        Ok(guard.machine_spaces.get(machine_id).cloned())
    }

    fn record_processed_event(
        &self,
        event_id: &str,
        timestamp_ms: u64,
    ) -> Result<bool, StoreError> {
        if event_id.trim().is_empty() {
            return Err(StoreError::InvalidInput("event_id must not be empty"));
        }
        let mut guard = self.state.lock().map_err(|_| StoreError::LockPoisoned)?;
        if guard
            .processed_events
            .iter()
            .any(|entry| entry.event_id == event_id)
        {
            return Ok(false);
        }

        let backup = guard.processed_events.clone();
        guard.processed_events.push_back(ProcessedEventEntry {
            event_id: event_id.to_owned(),
            timestamp_ms,
        });
        while guard.processed_events.len() > self.max_processed_events {
            guard.processed_events.pop_front();
        }
        if let Err(err) = self.persist(&guard) {
            guard.processed_events = backup;
            return Err(err);
        }
        Ok(true)
    }

    fn has_processed_event(&self, event_id: &str) -> Result<bool, StoreError> {
        let guard = self.state.lock().map_err(|_| StoreError::LockPoisoned)?;
        Ok(guard
            .processed_events
            .iter()
            .any(|entry| entry.event_id == event_id))
    }

    fn list_detached_alerts(&self) -> Result<Vec<DetachedPendingAlert>, StoreError> {
        let guard = self.state.lock().map_err(|_| StoreError::LockPoisoned)?;
        Ok(guard.detached_alerts.clone())
    }

    fn list_detached_alert_keys(&self) -> Result<Vec<(SessionKey, String)>, StoreError> {
        let guard = self.state.lock().map_err(|_| StoreError::LockPoisoned)?;
        Ok(guard
            .detached_alerts
            .iter()
            .map(|entry| (entry.key.clone(), entry.alert.txn_id.clone()))
            .collect())
    }

    fn get_detached_alert(
        &self,
        key: &SessionKey,
        txn_id: &str,
    ) -> Result<Option<DetachedPendingAlert>, StoreError> {
        let guard = self.state.lock().map_err(|_| StoreError::LockPoisoned)?;
        Ok(guard
            .detached_alerts
            .iter()
            .find(|entry| entry.key == *key && entry.alert.txn_id == txn_id)
            .cloned())
    }

    fn update_detached_alert(
        &self,
        key: &SessionKey,
        txn_id: &str,
        update: &mut dyn FnMut(&mut DetachedPendingAlert) -> bool,
    ) -> Result<(), StoreError> {
        let mut guard = self.state.lock().map_err(|_| StoreError::LockPoisoned)?;
        let backup = guard.detached_alerts.clone();
        let mut changed = false;
        guard.detached_alerts.retain_mut(|entry| {
            if entry.key == *key && entry.alert.txn_id == txn_id {
                changed = true;
                update(entry)
            } else {
                true
            }
        });
        if changed && let Err(err) = self.persist(&guard) {
            guard.detached_alerts = backup;
            return Err(err);
        }
        Ok(())
    }

    fn get_room_binding(&self, key: &SessionKey) -> Result<Option<RoomBinding>, StoreError> {
        let guard = self.state.lock().map_err(|_| StoreError::LockPoisoned)?;
        let storage_key = key.storage_key();
        if let Some(binding) = guard.session_rooms.get(&storage_key) {
            return Ok(Some(binding.clone()));
        }
        Ok(guard.sessions.get(&storage_key).and_then(|rec| {
            rec.room_id.as_ref().map(|room_id| RoomBinding {
                room_id: room_id.clone(),
                space_linked: rec.space_linked,
            })
        }))
    }

    fn set_room_binding(
        &self,
        key: &SessionKey,
        room_id: &str,
        space_linked: bool,
    ) -> Result<RoomBinding, StoreError> {
        if key.machine_id.trim().is_empty() || key.session_id.trim().is_empty() {
            return Err(StoreError::InvalidInput(
                "session key machine_id and session_id must not be empty",
            ));
        }
        if room_id.trim().is_empty() {
            return Err(StoreError::InvalidInput("room_id must not be empty"));
        }
        let mut guard = self.state.lock().map_err(|_| StoreError::LockPoisoned)?;
        let storage_key = key.storage_key();
        if let Some((existing_key, _)) = guard.sessions.iter().find(|(k, existing)| {
            *k != &storage_key && existing.room_id.as_deref() == Some(room_id)
        }) {
            return Err(StoreError::RoomConflict {
                room_id: room_id.to_owned(),
                existing_key: existing_key.clone(),
            });
        }
        if let Some((existing_key, _)) = guard
            .session_rooms
            .iter()
            .find(|(k, binding)| *k != &storage_key && binding.room_id == room_id)
        {
            return Err(StoreError::RoomConflict {
                room_id: room_id.to_owned(),
                existing_key: existing_key.clone(),
            });
        }

        let backup_rooms = guard.session_rooms.clone();
        let backup_sessions = guard.sessions.clone();

        let effective = match guard.session_rooms.get(&storage_key).cloned() {
            Some(mut existing) => {
                if existing.room_id == room_id && space_linked {
                    existing.space_linked = true;
                }
                existing
            }
            None => RoomBinding {
                room_id: room_id.to_owned(),
                space_linked,
            },
        };
        guard
            .session_rooms
            .insert(storage_key.clone(), effective.clone());
        if let Some(session) = guard.sessions.get_mut(&storage_key) {
            if session.room_id.is_none() {
                session.room_id = Some(effective.room_id.clone());
            }
            if session.room_id.as_deref() == Some(effective.room_id.as_str()) {
                session.space_linked |= effective.space_linked;
            }
        }

        if let Err(err) = self.persist(&guard) {
            guard.session_rooms = backup_rooms;
            guard.sessions = backup_sessions;
            return Err(err);
        }
        Ok(effective)
    }
}

fn compute_max_turn_generation(state: &PersistedState) -> u64 {
    let mut max_gen = state.max_turn_generation;
    for record in state.sessions.values() {
        max_gen = max_gen.max(record.turn_generation);
        for alert in &record.pending_terminal_alerts {
            max_gen = max_gen.max(alert.turn_generation);
        }
    }
    for detached in &state.detached_alerts {
        max_gen = max_gen.max(detached.alert.turn_generation);
    }
    max_gen
}

fn acquire_store_lock(store_path: &Path) -> Result<File, StoreError> {
    let parent = store_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|source| StoreError::Io {
        path: parent.to_path_buf(),
        source,
    })?;

    let mut lock_name = store_path
        .file_name()
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| std::ffi::OsString::from("state.json"));
    lock_name.push(".lock");
    let lock_path = parent.join(lock_name);

    let file = open_lock_file(&lock_path).map_err(|source| StoreError::Io {
        path: lock_path.clone(),
        source,
    })?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(StoreError::AlreadyLocked(store_path.to_path_buf())),
        Err(TryLockError::Error(source)) => Err(StoreError::Io {
            path: lock_path,
            source,
        }),
    }
}

#[cfg(unix)]
fn open_lock_file(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;

    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn open_lock_file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
}

fn evict_one_inactive_session(
    sessions: &mut BTreeMap<String, SessionRecord>,
    detached_alerts: &mut Vec<DetachedPendingAlert>,
    protected_key: &str,
) -> bool {
    let victim = sessions
        .iter()
        .filter(|(k, record)| {
            if k.as_str() == protected_key
                || record.room_id.is_some()
                || matches!(
                    record.status,
                    SessionState::Running | SessionState::WaitingApproval
                )
            {
                return false;
            }
            let new_detached = record
                .pending_terminal_alerts
                .iter()
                .filter(|alert| {
                    !detached_alerts.iter().any(|existing| {
                        existing.key == record.key && existing.alert.txn_id == alert.txn_id
                    })
                })
                .count();
            detached_alerts.len().saturating_add(new_detached) <= MAX_DETACHED_PENDING_ALERTS
        })
        .min_by_key(|(k, record)| {
            (
                !record.pending_terminal_alerts.is_empty(),
                record.updated_at_ms,
                k.as_str(),
            )
        })
        .map(|(k, _)| k.clone());

    if let Some(key) = victim
        && let Some(evicted) = sessions.remove(&key)
    {
        for alert in evicted.pending_terminal_alerts {
            if !detached_alerts.iter().any(|existing| {
                existing.key == evicted.key && existing.alert.txn_id == alert.txn_id
            }) {
                detached_alerts.push(DetachedPendingAlert {
                    key: evicted.key.clone(),
                    alert,
                });
            }
        }
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;
    use dalkie_core::domain::{AgentKind, SessionState};

    fn sample_record(machine: &str, session: &str, room: Option<&str>) -> SessionRecord {
        SessionRecord {
            key: SessionKey::new(machine, AgentKind::Codex, session),
            cwd: "/Users/dev/app".to_owned(),
            room_id: room.map(ToOwned::to_owned),
            space_linked: room.is_some(),
            status: SessionState::Running,
            active_turn_id: Some("turn-1".to_owned()),
            active_turn_explicit: Some(true),
            active_turn_started_at_ms: 1_700_000_000_000,
            turn_generation: 1,
            event_revision: 1,
            progress_event_id: None,
            last_completed_turn_id: None,
            last_notified_turn_id: None,
            notified_turn_tokens: Vec::new(),
            pending_terminal_alerts: Vec::new(),
            updated_at_ms: 1_700_000_000_000,
        }
    }

    #[test]
    fn persists_and_restores_sessions_spaces_and_events_across_restart() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("state.json");

        {
            let store = JsonSessionStore::open(&path, 10).expect("open new store");
            store
                .set_machine_space("laptop", "!space-laptop:example.com")
                .expect("set space");
            store
                .upsert_session(sample_record(
                    "laptop",
                    "sess-1",
                    Some("!room-1:example.com"),
                ))
                .expect("upsert session");
            assert!(
                store
                    .record_processed_event("$ev1", 100)
                    .expect("record event")
            );
            assert!(
                !store
                    .record_processed_event("$ev1", 101)
                    .expect("duplicate event")
            );
        }

        let reopened = JsonSessionStore::open(&path, 10).expect("reopen store");
        assert_eq!(
            reopened
                .get_machine_space("laptop")
                .expect("get space")
                .as_deref(),
            Some("!space-laptop:example.com")
        );
        let key = SessionKey::new("laptop", AgentKind::Codex, "sess-1");
        let record = reopened
            .get_session(&key)
            .expect("get session")
            .expect("session exists");
        assert_eq!(record.room_id.as_deref(), Some("!room-1:example.com"));
        assert_eq!(
            reopened
                .find_by_room("!room-1:example.com")
                .expect("find by room"),
            Some(record)
        );
        assert!(reopened.has_processed_event("$ev1").expect("has event"));
    }

    #[test]
    fn rejects_room_conflict_between_different_sessions() {
        let dir = tempdir().expect("tempdir");
        let store = JsonSessionStore::open(dir.path().join("state.json"), 10).expect("open store");
        store
            .upsert_session(sample_record("laptop", "sess-1", Some("!room-shared:ex")))
            .expect("first session");
        let err = store
            .upsert_session(sample_record("laptop", "sess-2", Some("!room-shared:ex")))
            .expect_err("room conflict must fail");
        assert!(matches!(err, StoreError::RoomConflict { .. }));
    }

    #[test]
    fn evicts_oldest_processed_events_beyond_capacity() {
        let dir = tempdir().expect("tempdir");
        let store = JsonSessionStore::open(dir.path().join("state.json"), 2).expect("open store");
        assert!(store.record_processed_event("$ev1", 1).expect("ev1"));
        assert!(store.record_processed_event("$ev2", 2).expect("ev2"));
        assert!(store.record_processed_event("$ev3", 3).expect("ev3"));

        assert!(!store.has_processed_event("$ev1").expect("ev1 evicted"));
        assert!(store.has_processed_event("$ev2").expect("ev2 kept"));
        assert!(store.has_processed_event("$ev3").expect("ev3 kept"));
    }

    #[test]
    fn rejects_corrupted_store_file_instead_of_overwriting() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("state.json");
        fs::write(&path, "{not valid json").expect("write corrupt file");
        assert!(matches!(
            JsonSessionStore::open(&path, 10),
            Err(StoreError::Corrupted { .. })
        ));
    }

    #[test]
    fn update_session_serializes_concurrent_mutations_atomically() {
        let dir = tempdir().expect("tempdir");
        let store = std::sync::Arc::new(
            JsonSessionStore::open(dir.path().join("state.json"), 10).expect("open store"),
        );
        let key = SessionKey::new("laptop", AgentKind::Codex, "sess-concurrent");
        store
            .upsert_session(sample_record("laptop", "sess-concurrent", None))
            .expect("seed");

        let s1 = std::sync::Arc::clone(&store);
        let k1 = key.clone();
        let t1 = std::thread::spawn(move || {
            s1.update_session(
                &k1,
                sample_record("laptop", "sess-concurrent", None),
                &mut |rec| {
                    rec.room_id = Some("!room-atomic:example.com".to_owned());
                },
            )
            .expect("set room_id");
        });

        let s2 = std::sync::Arc::clone(&store);
        let k2 = key.clone();
        let t2 = std::thread::spawn(move || {
            s2.update_session(
                &k2,
                sample_record("laptop", "sess-concurrent", None),
                &mut |rec| {
                    rec.status = SessionState::Completed;
                    rec.last_completed_turn_id = Some("turn-1".to_owned());
                },
            )
            .expect("mark completed");
        });

        t1.join().expect("join t1");
        t2.join().expect("join t2");

        let final_rec = store.get_session(&key).expect("get final").expect("exists");
        assert_eq!(
            final_rec.room_id.as_deref(),
            Some("!room-atomic:example.com")
        );
        assert_eq!(final_rec.status, SessionState::Completed);
        assert_eq!(final_rec.last_completed_turn_id.as_deref(), Some("turn-1"));
    }

    #[test]
    fn rejects_second_open_while_store_lock_is_held() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("state.json");
        let _first = JsonSessionStore::open(&path, 10).expect("first open");
        assert!(matches!(
            JsonSessionStore::open(&path, 10),
            Err(StoreError::AlreadyLocked(_))
        ));
    }

    #[test]
    fn capacity_never_prunes_new_or_active_sessions() {
        let dir = tempdir().expect("tempdir");
        let store = JsonSessionStore::open(dir.path().join("state.json"), 10).expect("open store");
        for idx in 0..MAX_RETAINED_SESSIONS {
            let mut rec = sample_record("laptop", &format!("active-{idx}"), None);
            rec.updated_at_ms = 200;
            store.upsert_session(rec).expect("seed active");
        }
        let mut overflow = sample_record("laptop", "overflow-new", None);
        overflow.status = SessionState::Idle;
        overflow.updated_at_ms = 50;
        assert!(matches!(
            store.upsert_session(overflow),
            Err(StoreError::CapacityExceeded(_))
        ));

        let mut room_bound_idle = sample_record("laptop", "active-1", Some("!room-keep:ex"));
        room_bound_idle.status = SessionState::Idle;
        room_bound_idle.updated_at_ms = 1;
        store
            .upsert_session(room_bound_idle)
            .expect("update room-bound idle session at capacity");

        let mut pending_alert_idle = sample_record("laptop", "active-2", None);
        pending_alert_idle.status = SessionState::Completed;
        pending_alert_idle.updated_at_ms = 2;
        pending_alert_idle.pending_terminal_alerts.push(
            dalkie_core::domain::PendingTerminalAlert {
                turn_token: "explicit:turn-1".to_owned(),
                explicit_turn_id: Some("turn-1".to_owned()),
                turn_generation: 1,
                txn_id: "txn-keep-me".to_owned(),
                state: SessionState::Completed,
                cwd: "/tmp/app".to_owned(),
                summary: Some("done".to_owned()),
                progress_event_id: None,
                tool_name: None,
                permanent_failures: 0,
                permission_blocked_attempts: 0,
                next_retry_at_ms: 0,
            },
        );
        store
            .upsert_session(pending_alert_idle)
            .expect("update idle session with pending alert at capacity");

        let mut make_idle = sample_record("laptop", "active-0", None);
        make_idle.status = SessionState::Idle;
        make_idle.updated_at_ms = 300;
        store
            .upsert_session(make_idle)
            .expect("update existing at capacity");

        let mut newer_accepted = sample_record("laptop", "accepted-low-ts", None);
        newer_accepted.status = SessionState::Idle;
        newer_accepted.updated_at_ms = 10;
        store.upsert_session(newer_accepted).expect(
            "evicts unbound inactive active-0 and preserves room-bound and pending-alert sessions",
        );
        assert!(
            store
                .get_session(&SessionKey::new("laptop", AgentKind::Codex, "active-1"))
                .expect("lookup room-bound")
                .is_some(),
            "room-bound idle session must never be evicted"
        );
        assert!(
            store
                .get_session(&SessionKey::new("laptop", AgentKind::Codex, "active-2"))
                .expect("lookup pending-alert")
                .is_some(),
            "alert-free unbound record is evicted before pending-alert record"
        );
        assert!(
            store
                .get_session(&SessionKey::new(
                    "laptop",
                    AgentKind::Codex,
                    "accepted-low-ts"
                ))
                .expect("lookup new")
                .is_some()
        );
        assert!(
            store
                .get_session(&SessionKey::new("laptop", AgentKind::Codex, "active-0"))
                .expect("lookup evicted")
                .is_none()
        );

        let mut second_new = sample_record("laptop", "admitted-evicting-idle", None);
        second_new.status = SessionState::Running;
        second_new.updated_at_ms = 20;
        store
            .upsert_session(second_new)
            .expect("evicts alert-free accepted-low-ts before pending-alert active-2");
        assert!(
            store
                .get_session(&SessionKey::new(
                    "laptop",
                    AgentKind::Codex,
                    "accepted-low-ts"
                ))
                .expect("lookup evicted idle")
                .is_none()
        );
        assert!(
            store
                .get_session(&SessionKey::new("laptop", AgentKind::Codex, "active-2"))
                .expect("lookup pending-alert still present")
                .is_some()
        );

        let mut third_new = sample_record("laptop", "admitted-evicting-pending", None);
        third_new.status = SessionState::Running;
        third_new.updated_at_ms = 30;
        store.upsert_session(third_new).expect(
            "unbound completed session with pending alert must remain evictable at capacity",
        );
        assert!(
            store
                .get_session(&SessionKey::new("laptop", AgentKind::Codex, "active-2"))
                .expect("lookup evicted pending session")
                .is_none()
        );
        let detached = store.list_detached_alerts().expect("list detached");
        assert_eq!(detached.len(), 1);
        assert_eq!(detached[0].alert.txn_id, "txn-keep-me");
    }
}
