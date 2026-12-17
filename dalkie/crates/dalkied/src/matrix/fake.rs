//! In-memory fake [`Messenger`] implementation for deterministic tests and offline runs.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use dalkie_core::domain::SessionKey;
use dalkie_core::ports::{BoxFuture, Messenger, MessengerError};

use crate::matrix::{machine_space_name, session_room_name};

/// Recorded state of a simulated Matrix Room created by [`FakeMessenger`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeRoom {
    pub room_id: String,
    pub space_id: String,
    pub name: String,
    pub encrypted: bool,
    pub invited_users: Vec<String>,
}

/// Recorded outbound message or edit emitted through [`FakeMessenger`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeMessage {
    pub event_id: String,
    pub room_id: String,
    pub body: String,
    pub replaces_event_id: Option<String>,
}

#[derive(Debug, Default)]
struct FakeState {
    spaces: HashMap<String, String>,
    rooms: Vec<FakeRoom>,
    space_links: Vec<(String, String)>,
    typing_history: Vec<(String, bool)>,
    messages: Vec<FakeMessage>,
    sent_txns: HashMap<(String, String), String>,
    verified_devices: HashSet<(String, String)>,
    disconnected: bool,
    fail_space_link: bool,
    fail_typing: bool,
    fail_edit: bool,
    failing_rooms: HashSet<String>,
    permission_denied_rooms: HashSet<String>,
}

/// Thread-safe in-memory [`Messenger`] double for offline verification and tests.
pub struct FakeMessenger {
    allowed_users: Vec<String>,
    seq: AtomicU64,
    state: Mutex<FakeState>,
}

impl FakeMessenger {
    /// Creates a new [`FakeMessenger`] with the configured allowlisted invitees.
    pub fn new(allowed_users: Vec<String>) -> Self {
        Self {
            allowed_users,
            seq: AtomicU64::new(1),
            state: Mutex::new(FakeState::default()),
        }
    }

    /// Simulates a disconnected Matrix server so all calls return [`MessengerError::Disconnected`].
    pub fn set_disconnected(&self, disconnected: bool) {
        self.state.lock().expect("lock fake state").disconnected = disconnected;
    }

    /// Simulates failures when sending `m.space.child` room-to-space links.
    pub fn set_fail_space_link(&self, fail: bool) {
        self.state.lock().expect("lock fake state").fail_space_link = fail;
    }

    /// Simulates failures on [`Messenger::set_typing`].
    pub fn set_fail_typing(&self, fail: bool) {
        self.state.lock().expect("lock fake state").fail_typing = fail;
    }

    /// Simulates failures on [`Messenger::edit_message`].
    pub fn set_fail_edit(&self, fail: bool) {
        self.state.lock().expect("lock fake state").fail_edit = fail;
    }

    /// Marks `room_id` to fail typing/message operations (used to verify partial-failure resilience).
    pub fn set_room_failing(&self, room_id: impl Into<String>, failing: bool) {
        let mut guard = self.state.lock().expect("lock fake state");
        let id = room_id.into();
        if failing {
            guard.failing_rooms.insert(id);
        } else {
            guard.failing_rooms.remove(&id);
        }
    }

    /// Marks `room_id` to reject sends with [`MessengerError::PermissionDenied`] (`M_FORBIDDEN`).
    pub fn set_room_permission_denied(&self, room_id: impl Into<String>, denied: bool) {
        let mut guard = self.state.lock().expect("lock fake state");
        let id = room_id.into();
        if denied {
            guard.permission_denied_rooms.insert(id);
        } else {
            guard.permission_denied_rooms.remove(&id);
        }
    }

    /// Returns all recorded `(space_id, room_id)` links emitted via [`Messenger::link_room_to_space`].
    pub fn space_links(&self) -> Vec<(String, String)> {
        self.state
            .lock()
            .expect("lock fake state")
            .space_links
            .clone()
    }

    /// Marks `(user_id, device_id)` as verified in the simulated E2EE trust store.
    pub fn mark_device_verified(&self, user_id: impl Into<String>, device_id: impl Into<String>) {
        self.state
            .lock()
            .expect("lock fake state")
            .verified_devices
            .insert((user_id.into(), device_id.into()));
    }

    /// Checks whether `(user_id, device_id)` is marked verified in test state.
    pub fn has_verified_device(&self, user_id: &str, device_id: &str) -> bool {
        self.state
            .lock()
            .expect("lock fake state")
            .verified_devices
            .contains(&(user_id.to_owned(), device_id.to_owned()))
    }

    /// Returns a snapshot of all simulated Matrix Spaces (`space_name -> space_id`).
    pub fn spaces(&self) -> HashMap<String, String> {
        self.state.lock().expect("lock fake state").spaces.clone()
    }

    /// Returns a snapshot of all simulated Matrix Rooms.
    pub fn rooms(&self) -> Vec<FakeRoom> {
        self.state.lock().expect("lock fake state").rooms.clone()
    }

    /// Returns the chronological typing indicator transitions `(room_id, typing)`.
    pub fn typing_history(&self) -> Vec<(String, bool)> {
        self.state
            .lock()
            .expect("lock fake state")
            .typing_history
            .clone()
    }

    /// Returns all sent and edited messages in chronological order.
    pub fn messages(&self) -> Vec<FakeMessage> {
        self.state.lock().expect("lock fake state").messages.clone()
    }
}

impl Messenger for FakeMessenger {
    fn ensure_machine_space<'a>(
        &'a self,
        machine_id: &'a str,
    ) -> BoxFuture<'a, Result<String, MessengerError>> {
        Box::pin(async move {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| MessengerError::OperationFailed("fake state lock poisoned".into()))?;
            if guard.disconnected {
                return Err(MessengerError::Disconnected("simulated offline".into()));
            }
            let space_name = machine_space_name(machine_id);
            if let Some(existing) = guard.spaces.get(&space_name) {
                return Ok(existing.clone());
            }
            let id = format!(
                "!space-{}:fake.local",
                self.seq.fetch_add(1, Ordering::Relaxed)
            );
            guard.spaces.insert(space_name, id.clone());
            Ok(id)
        })
    }

    fn ensure_session_room<'a>(
        &'a self,
        space_id: &'a str,
        key: &'a SessionKey,
        cwd: &'a str,
    ) -> BoxFuture<'a, Result<String, MessengerError>> {
        Box::pin(async move {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| MessengerError::OperationFailed("fake state lock poisoned".into()))?;
            if guard.disconnected {
                return Err(MessengerError::Disconnected("simulated offline".into()));
            }
            let room_id = format!(
                "!room-{}:fake.local",
                self.seq.fetch_add(1, Ordering::Relaxed)
            );
            guard.rooms.push(FakeRoom {
                room_id: room_id.clone(),
                space_id: space_id.to_owned(),
                name: session_room_name(key, cwd),
                encrypted: true,
                invited_users: self.allowed_users.clone(),
            });
            Ok(room_id)
        })
    }

    fn link_room_to_space<'a>(
        &'a self,
        space_id: &'a str,
        room_id: &'a str,
    ) -> BoxFuture<'a, Result<(), MessengerError>> {
        Box::pin(async move {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| MessengerError::OperationFailed("fake state lock poisoned".into()))?;
            if guard.disconnected {
                return Err(MessengerError::Disconnected("simulated offline".into()));
            }
            if guard.fail_space_link {
                return Err(MessengerError::OperationFailed(
                    "simulated m.space.child failure".into(),
                ));
            }
            guard
                .space_links
                .push((space_id.to_owned(), room_id.to_owned()));
            Ok(())
        })
    }

    fn set_typing<'a>(
        &'a self,
        room_id: &'a str,
        typing: bool,
    ) -> BoxFuture<'a, Result<(), MessengerError>> {
        Box::pin(async move {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| MessengerError::OperationFailed("fake state lock poisoned".into()))?;
            if guard.disconnected {
                return Err(MessengerError::Disconnected("simulated offline".into()));
            }
            if guard.fail_typing || guard.failing_rooms.contains(room_id) {
                return Err(MessengerError::OperationFailed(
                    "simulated typing failure".into(),
                ));
            }
            guard.typing_history.push((room_id.to_owned(), typing));
            Ok(())
        })
    }

    fn send_message<'a>(
        &'a self,
        room_id: &'a str,
        body: &'a str,
    ) -> BoxFuture<'a, Result<String, MessengerError>> {
        Box::pin(async move {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| MessengerError::OperationFailed("fake state lock poisoned".into()))?;
            if guard.disconnected {
                return Err(MessengerError::Disconnected("simulated offline".into()));
            }
            if guard.permission_denied_rooms.contains(room_id) {
                return Err(MessengerError::PermissionDenied(
                    "simulated M_FORBIDDEN".into(),
                ));
            }
            if guard.failing_rooms.contains(room_id) {
                return Err(MessengerError::OperationFailed(
                    "simulated room send failure".into(),
                ));
            }
            let event_id = format!("$ev-{}", self.seq.fetch_add(1, Ordering::Relaxed));
            guard.messages.push(FakeMessage {
                event_id: event_id.clone(),
                room_id: room_id.to_owned(),
                body: body.to_owned(),
                replaces_event_id: None,
            });
            Ok(event_id)
        })
    }

    fn send_message_with_txn_id<'a>(
        &'a self,
        room_id: &'a str,
        body: &'a str,
        txn_id: &'a str,
    ) -> BoxFuture<'a, Result<String, MessengerError>> {
        Box::pin(async move {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| MessengerError::OperationFailed("fake state lock poisoned".into()))?;
            if guard.disconnected {
                return Err(MessengerError::Disconnected("simulated offline".into()));
            }
            if guard.permission_denied_rooms.contains(room_id) {
                return Err(MessengerError::PermissionDenied(
                    "simulated M_FORBIDDEN".into(),
                ));
            }
            if guard.failing_rooms.contains(room_id) {
                return Err(MessengerError::OperationFailed(
                    "simulated room send failure".into(),
                ));
            }
            let key = (room_id.to_owned(), txn_id.to_owned());
            if let Some(existing) = guard.sent_txns.get(&key) {
                return Ok(existing.clone());
            }
            let event_id = format!("$ev-{}", self.seq.fetch_add(1, Ordering::Relaxed));
            guard.sent_txns.insert(key, event_id.clone());
            guard.messages.push(FakeMessage {
                event_id: event_id.clone(),
                room_id: room_id.to_owned(),
                body: body.to_owned(),
                replaces_event_id: None,
            });
            Ok(event_id)
        })
    }

    fn edit_message<'a>(
        &'a self,
        room_id: &'a str,
        target_event_id: &'a str,
        new_body: &'a str,
    ) -> BoxFuture<'a, Result<(), MessengerError>> {
        Box::pin(async move {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| MessengerError::OperationFailed("fake state lock poisoned".into()))?;
            if guard.disconnected {
                return Err(MessengerError::Disconnected("simulated offline".into()));
            }
            if guard.fail_edit || guard.failing_rooms.contains(room_id) {
                return Err(MessengerError::OperationFailed(
                    "simulated edit failure".into(),
                ));
            }
            let event_id = format!("$ev-{}", self.seq.fetch_add(1, Ordering::Relaxed));
            guard.messages.push(FakeMessage {
                event_id,
                room_id: room_id.to_owned(),
                body: new_body.to_owned(),
                replaces_event_id: Some(target_event_id.to_owned()),
            });
            Ok(())
        })
    }

    fn is_device_verified<'a>(
        &'a self,
        user_id: &'a str,
        device_id: &'a str,
    ) -> BoxFuture<'a, Result<bool, MessengerError>> {
        Box::pin(async move {
            let guard = self
                .state
                .lock()
                .map_err(|_| MessengerError::OperationFailed("fake state lock poisoned".into()))?;
            if guard.disconnected {
                return Err(MessengerError::Disconnected("simulated offline".into()));
            }
            Ok(guard
                .verified_devices
                .contains(&(user_id.to_owned(), device_id.to_owned())))
        })
    }
}
