//! Inbound Matrix Room reply security gate and targeted local session prompt delivery (`DAK-274`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use dalkie_core::config::Config;
use dalkie_core::domain::{AgentKind, InboundPrompt, SessionRecord};
use dalkie_core::ports::{AdapterError, Messenger};
use tokio::sync::Mutex;
use tracing::{info, warn};

use crate::adapters::AdapterRegistry;
use crate::store::SessionStore;

const MAX_FUTURE_CLOCK_SKEW_MS: u64 = 60_000;
/// Maximum UTF-8 byte length accepted for a single inbound Matrix reply prompt (64 KiB).
pub const MAX_INBOUND_PROMPT_BYTES: usize = 64 * 1024;

/// Outcome produced when evaluating and dispatching an inbound Matrix Room message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InboundDecision {
    /// Ignored because the message was sent by this daemon's own Matrix account.
    IgnoredSelf,
    /// Ignored because the message body was blank.
    IgnoredEmpty,
    /// Ignored because the Room is not bound to any local session.
    IgnoredUnmappedRoom,
    /// Ignored because the Room belongs to a different `machine_id`.
    IgnoredForeignMachine,
    /// Ignored because this Matrix `event_id` was already processed.
    IgnoredDuplicate,
    /// Rejected because the event was not decrypted from an E2EE room.
    RejectedUnencrypted,
    /// Rejected because the sender is not in `matrix.allowed_users`.
    RejectedUnauthorizedUser,
    /// Rejected because the sender's device is missing or definitively not verified.
    RejectedUnverifiedDevice,
    /// Transient error while querying the E2EE crypto store for sender device verification.
    /// Fail-closed (does not deliver or record `event_id`), eligible for bounded retry within TTL.
    TransientVerificationError { reason: String },
    /// Rejected because the message predates daemon startup, exceeded TTL, or skewed too far ahead.
    RejectedStale,
    /// Rejected because the trimmed prompt exceeded [`MAX_INBOUND_PROMPT_BYTES`].
    RejectedTooLarge { max_bytes: usize },
    /// Prompt was delivered once to the mapped local coding-agent session.
    Delivered {
        agent: AgentKind,
        session_id: String,
    },
    /// Mapped session was not found locally; user was notified in the Room.
    FailedSessionNotFound { session_id: String },
    /// Prompt delivery failed due to adapter or execution error; user was notified in the Room.
    FailedDelivery { reason: String },
}

/// Validates inbound E2EE Matrix replies and delivers accepted prompts to the exact target session.
pub struct InboundDispatcher {
    machine_id: String,
    own_user_id: Option<String>,
    allowed_users: HashSet<String>,
    stale_request_ttl_ms: u64,
    daemon_started_at_ms: u64,
    store: Arc<dyn SessionStore>,
    messenger: Arc<dyn Messenger>,
    adapters: Arc<AdapterRegistry>,
    room_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl InboundDispatcher {
    /// Builds an [`InboundDispatcher`] from daemon configuration and runtime dependencies.
    pub fn new(
        config: &Config,
        daemon_started_at_ms: u64,
        store: Arc<dyn SessionStore>,
        messenger: Arc<dyn Messenger>,
        adapters: Arc<AdapterRegistry>,
    ) -> Self {
        Self {
            machine_id: config.machine_id.clone(),
            own_user_id: config.matrix.user_id.clone(),
            allowed_users: config.matrix.allowed_users.iter().cloned().collect(),
            stale_request_ttl_ms: config.stale_request_ttl_secs.saturating_mul(1_000),
            daemon_started_at_ms,
            store,
            messenger,
            adapters,
            room_locks: Mutex::new(HashMap::new()),
        }
    }

    /// Overrides the daemon's own Matrix user ID used for self-echo suppression (e.g., from a
    /// live Matrix session when `matrix.user_id` was not set explicitly in config).
    pub fn with_own_user_id(mut self, own_user_id: Option<String>) -> Self {
        if own_user_id
            .as_deref()
            .is_some_and(|uid| !uid.trim().is_empty())
        {
            self.own_user_id = own_user_id;
        }
        self
    }

    /// Returns the daemon startup epoch (ms) used to reject pre-startup messages.
    pub fn daemon_started_at_ms(&self) -> u64 {
        self.daemon_started_at_ms
    }

    /// Returns the configured maximum age (ms) for accepting inbound replies.
    pub fn stale_request_ttl_ms(&self) -> u64 {
        self.stale_request_ttl_ms
    }

    /// Returns whether `sender` is an allowlisted external user (not this daemon's own account).
    pub fn is_potential_sender(&self, sender: &str) -> bool {
        self.own_user_id.as_deref() != Some(sender) && self.allowed_users.contains(sender)
    }

    /// Checks whether `room_id` is currently mapped to a local session owned by this `machine_id`.
    pub async fn is_mapped_local_room(&self, room_id: &str) -> Result<bool, String> {
        Ok(self
            .find_session_by_room(room_id)
            .await?
            .is_some_and(|rec| rec.key.machine_id == self.machine_id))
    }

    /// Runs pure event- and configuration-dependent validation gates synchronously before reserving
    /// a per-room queue slot. Returns `Some(decision)` if the event must be ignored or rejected,
    /// or `None` if it is eligible for queued room dispatch (where live device trust and delivery-
    /// time TTL are still re-checked).
    pub fn pre_validate(
        &self,
        prompt: &InboundPrompt,
        received_at_ms: u64,
    ) -> Option<InboundDecision> {
        if self.own_user_id.as_deref() == Some(prompt.sender.as_str()) {
            return Some(InboundDecision::IgnoredSelf);
        }
        if prompt.event_id.trim().is_empty() || prompt.body.trim().is_empty() {
            return Some(InboundDecision::IgnoredEmpty);
        }
        if !prompt.encrypted {
            warn!(event_id = %prompt.event_id, room_id = %prompt.room_id, "rejected unencrypted inbound message");
            return Some(InboundDecision::RejectedUnencrypted);
        }
        if !self.allowed_users.contains(&prompt.sender) {
            warn!(event_id = %prompt.event_id, sender = %prompt.sender, "rejected unauthorized sender");
            return Some(InboundDecision::RejectedUnauthorizedUser);
        }
        if !prompt.sender_verified {
            warn!(event_id = %prompt.event_id, sender = %prompt.sender, "rejected message without verified crypto state");
            return Some(InboundDecision::RejectedUnverifiedDevice);
        }
        if prompt
            .device_id
            .as_deref()
            .is_none_or(|d| d.trim().is_empty())
        {
            warn!(event_id = %prompt.event_id, sender = %prompt.sender, "rejected message without sender device_id");
            return Some(InboundDecision::RejectedUnverifiedDevice);
        }
        if is_stale_or_future(
            prompt.origin_server_ts_ms,
            self.daemon_started_at_ms,
            received_at_ms,
            self.stale_request_ttl_ms,
        ) {
            warn!(
                event_id = %prompt.event_id,
                origin_ts = prompt.origin_server_ts_ms,
                received_at_ms,
                "rejected stale or clock-skewed inbound message"
            );
            return Some(InboundDecision::RejectedStale);
        }
        None
    }

    async fn lock_for_room(&self, room_id: &str) -> Arc<Mutex<()>> {
        let mut map = self.room_locks.lock().await;
        map.retain(|_, lock| Arc::strong_count(lock) > 1);
        Arc::clone(
            map.entry(room_id.to_owned())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    /// Evaluates security/freshness/idempotency gates and delivers valid prompts to the mapped
    /// local session while preserving local permission policies.
    pub async fn handle_inbound(&self, prompt: InboundPrompt, now_ms: u64) -> InboundDecision {
        self.handle_inbound_with_clock(prompt, now_ms, || now_ms)
            .await
    }

    /// Evaluates receipt-time gates (`received_at_ms`), acquires the per-room lock, verifies live
    /// device trust, and re-checks TTL expiry against `current_time_ms()` right before recording
    /// the event ID and delivering the prompt.
    pub async fn handle_inbound_with_clock<F>(
        &self,
        prompt: InboundPrompt,
        received_at_ms: u64,
        current_time_ms: F,
    ) -> InboundDecision
    where
        F: Fn() -> u64,
    {
        if let Some(decision) = self.pre_validate(&prompt, received_at_ms) {
            return decision;
        }
        let body = prompt.body.trim();
        let Some(device_id) = prompt.device_id.as_deref().filter(|d| !d.trim().is_empty()) else {
            return InboundDecision::RejectedUnverifiedDevice;
        };

        let room_mutex = self.lock_for_room(&prompt.room_id).await;
        let _guard = room_mutex.lock().await;

        let record = match self.find_session_by_room(&prompt.room_id).await {
            Ok(Some(rec)) => rec,
            Ok(None) => return InboundDecision::IgnoredUnmappedRoom,
            Err(err) => {
                let reason = format!("store lookup failed: {err}");
                warn!(event_id = %prompt.event_id, room_id = %prompt.room_id, %reason);
                return InboundDecision::FailedDelivery { reason };
            }
        };

        if record.key.machine_id != self.machine_id {
            return InboundDecision::IgnoredForeignMachine;
        }

        match self
            .messenger
            .is_device_verified(&prompt.sender, device_id)
            .await
        {
            Ok(true) => {}
            Ok(false) => {
                warn!(event_id = %prompt.event_id, sender = %prompt.sender, device_id, "rejected unverified sender device");
                return InboundDecision::RejectedUnverifiedDevice;
            }
            Err(err) => {
                let reason = err.to_string();
                warn!(event_id = %prompt.event_id, error = %reason, "transient error verifying sender device; failing closed for retry");
                return InboundDecision::TransientVerificationError { reason };
            }
        }

        let delivery_now_ms = current_time_ms();
        if prompt.origin_server_ts_ms < self.daemon_started_at_ms
            || delivery_now_ms.saturating_sub(prompt.origin_server_ts_ms)
                > self.stale_request_ttl_ms
        {
            warn!(
                event_id = %prompt.event_id,
                origin_ts = prompt.origin_server_ts_ms,
                delivery_now_ms,
                "rejected inbound message whose TTL expired while queued"
            );
            return InboundDecision::RejectedStale;
        }

        match self
            .record_processed_event(&prompt.event_id, prompt.origin_server_ts_ms)
            .await
        {
            Ok(true) => {}
            Ok(false) => return InboundDecision::IgnoredDuplicate,
            Err(err) => {
                let reason = format!("failed to persist event deduplication record: {err}");
                let notice =
                    format!("[전송 실패] 이벤트 중복 방지 상태 저장에 실패했습니다: {err}");
                self.notify_delivery_failure(&prompt.room_id, &prompt.event_id, &notice)
                    .await;
                return InboundDecision::FailedDelivery { reason };
            }
        }

        if body.len() > MAX_INBOUND_PROMPT_BYTES {
            let notice = format!(
                "[전송 실패] 요청 본문이 최대 허용 크기({MAX_INBOUND_PROMPT_BYTES} bytes)를 초과했습니다."
            );
            self.notify_delivery_failure(&prompt.room_id, &prompt.event_id, &notice)
                .await;
            return InboundDecision::RejectedTooLarge {
                max_bytes: MAX_INBOUND_PROMPT_BYTES,
            };
        }

        let Some(adapter) = self.adapters.get(record.key.agent) else {
            let reason = format!("no adapter registered for `{}`", record.key.agent);
            let notice = format!(
                "[전송 실패] `{}` 어댑터가 등록되어 있지 않습니다.",
                record.key.agent
            );
            self.notify_delivery_failure(&prompt.room_id, &prompt.event_id, &notice)
                .await;
            return InboundDecision::FailedDelivery { reason };
        };

        match adapter.deliver_prompt(&record.key.session_id, body).await {
            Ok(()) => {
                info!(
                    event_id = %prompt.event_id,
                    room_id = %prompt.room_id,
                    session = %record.key.storage_key(),
                    "delivered remote prompt to local agent session"
                );
                InboundDecision::Delivered {
                    agent: record.key.agent,
                    session_id: record.key.session_id,
                }
            }
            Err(AdapterError::SessionNotFound { session_id, .. }) => {
                let notice = format!(
                    "[전송 실패] 대상 세션을 찾을 수 없습니다 (session: `{session_id}`, cwd: `{}`). \
                     로컬 터미널에서 세션이 열려 있는지 확인해 주세요.",
                    record.cwd
                );
                self.notify_delivery_failure(&prompt.room_id, &prompt.event_id, &notice)
                    .await;
                InboundDecision::FailedSessionNotFound { session_id }
            }
            Err(err) => {
                let reason = err.to_string();
                let notice = format!("[전송 실패] 후속 요청 전달에 실패했습니다: {reason}");
                self.notify_delivery_failure(&prompt.room_id, &prompt.event_id, &notice)
                    .await;
                InboundDecision::FailedDelivery { reason }
            }
        }
    }

    async fn find_session_by_room(&self, room_id: &str) -> Result<Option<SessionRecord>, String> {
        let store = Arc::clone(&self.store);
        let room_id = room_id.to_owned();
        tokio::task::spawn_blocking(move || store.find_by_room(&room_id))
            .await
            .map_err(|err| format!("store task join failed: {err}"))?
            .map_err(|err| err.to_string())
    }

    async fn record_processed_event(
        &self,
        event_id: &str,
        processed_at_ms: u64,
    ) -> Result<bool, String> {
        let store = Arc::clone(&self.store);
        let event_id = event_id.to_owned();
        tokio::task::spawn_blocking(move || {
            store.record_processed_event(&event_id, processed_at_ms)
        })
        .await
        .map_err(|err| format!("store task join failed: {err}"))?
        .map_err(|err| err.to_string())
    }

    /// Posts an idempotent delivery-failure notice to `room_id` when live device verification
    /// could not be confirmed before retries or TTL were exhausted.
    pub async fn notify_verification_lookup_failure(
        &self,
        room_id: &str,
        source_event_id: &str,
        reason: &str,
    ) {
        let notice = format!(
            "[전송 실패] 발신자 기기 검증 상태를 확인할 수 없어 요청을 실행하지 않았습니다: {reason}"
        );
        self.notify_delivery_failure(room_id, source_event_id, &notice)
            .await;
    }

    async fn notify_delivery_failure(&self, room_id: &str, source_event_id: &str, message: &str) {
        let txn_id = inbound_notice_txn_id(room_id, source_event_id);
        if let Err(err) = self
            .messenger
            .send_message_with_txn_id(room_id, message, &txn_id)
            .await
        {
            warn!(room_id, error = %err, "failed to post delivery failure notice to Matrix room");
        }
    }
}

/// Strips a recognizable Matrix legacy rich-reply quote fallback (`> <@user:server> ...\n\n` or
/// `> * <@user:server> ...\n\n`) from a reply text body when `m.relates_to.m.in_reply_to` is
/// present. Preserves authored blockquotes and quote-only replies unchanged when no legacy
/// sender-attributed fallback header is present.
pub fn strip_reply_fallback(body: &str) -> &str {
    let mut lines = body.split_inclusive('\n');
    let Some(first_line) = lines.next() else {
        return body;
    };
    let first_trimmed = first_line.trim_end_matches(['\r', '\n']);
    if !has_legacy_reply_fallback_header(first_trimmed) {
        return body;
    }

    let mut offset = first_line.len();
    for line in lines {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.starts_with('>') {
            offset += line.len();
        } else if trimmed.is_empty() {
            offset += line.len();
            return &body[offset..];
        } else {
            return body;
        }
    }
    body
}

fn has_legacy_reply_fallback_header(line: &str) -> bool {
    let rest = line
        .strip_prefix("> <@")
        .or_else(|| line.strip_prefix("> * <@"));
    let Some(rest) = rest else {
        return false;
    };
    let Some((mxid, _)) = rest.split_once('>') else {
        return false;
    };
    !mxid.is_empty() && mxid.contains(':') && !mxid.chars().any(char::is_whitespace)
}

fn inbound_notice_txn_id(room_id: &str, event_id: &str) -> String {
    let mut hash: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
    for part in [room_id.as_bytes(), event_id.as_bytes()] {
        for &byte in part {
            hash ^= u128::from(byte);
            hash = hash.wrapping_mul(PRIME);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(PRIME);
    }
    format!("dalkie-inbound-err-{hash:032x}")
}

fn is_stale_or_future(
    origin_server_ts_ms: u64,
    daemon_started_at_ms: u64,
    now_ms: u64,
    stale_ttl_ms: u64,
) -> bool {
    if origin_server_ts_ms < daemon_started_at_ms {
        return true;
    }
    if origin_server_ts_ms > now_ms.saturating_add(MAX_FUTURE_CLOCK_SKEW_MS) {
        return true;
    }
    now_ms.saturating_sub(origin_server_ts_ms) > stale_ttl_ms
}
