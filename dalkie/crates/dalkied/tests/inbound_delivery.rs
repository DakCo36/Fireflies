use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use dalkie_core::config::Config;
use dalkie_core::domain::{
    AgentEvent, AgentKind, InboundPrompt, SessionKey, SessionRecord, SessionState,
};
use dalkie_core::ports::{AdapterError, AgentAdapter, BoxFuture};
use dalkied::adapters::AdapterRegistry;
use dalkied::inbound::{
    InboundDecision, InboundDispatcher, MAX_INBOUND_PROMPT_BYTES, strip_reply_fallback,
};
use dalkied::matrix::fake::FakeMessenger;
use dalkied::store::{JsonSessionStore, SessionStore};
use tempfile::tempdir;

struct RecordingAdapter {
    delivered: Mutex<Vec<(String, String)>>,
    missing_sessions: HashSet<String>,
}

impl RecordingAdapter {
    fn new(missing_sessions: impl IntoIterator<Item = &'static str>) -> Self {
        Self {
            delivered: Mutex::new(Vec::new()),
            missing_sessions: missing_sessions
                .into_iter()
                .map(ToOwned::to_owned)
                .collect(),
        }
    }

    fn deliveries(&self) -> Vec<(String, String)> {
        self.delivered.lock().expect("lock deliveries").clone()
    }
}

impl AgentAdapter for RecordingAdapter {
    fn agent(&self) -> AgentKind {
        AgentKind::Codex
    }

    fn parse_hook(&self, _raw_payload: &str, _now_ms: u64) -> Result<AgentEvent, AdapterError> {
        Err(AdapterError::InvalidPayload {
            agent: AgentKind::Codex,
            reason: "unused in inbound delivery test".to_owned(),
        })
    }

    fn deliver_prompt<'a>(
        &'a self,
        session_id: &'a str,
        prompt: &'a str,
    ) -> BoxFuture<'a, Result<(), AdapterError>> {
        Box::pin(async move {
            if self.missing_sessions.contains(session_id) {
                return Err(AdapterError::SessionNotFound {
                    agent: AgentKind::Codex,
                    session_id: session_id.to_owned(),
                });
            }
            self.delivered
                .lock()
                .expect("lock deliveries")
                .push((session_id.to_owned(), prompt.to_owned()));
            Ok(())
        })
    }
}

fn valid_prompt(room_id: &str, event_id: &str, body: &str, ts_ms: u64) -> InboundPrompt {
    InboundPrompt {
        room_id: room_id.to_owned(),
        event_id: event_id.to_owned(),
        sender: "@wonjae:example.com".to_owned(),
        device_id: Some("PHONE_VERIFIED".to_owned()),
        body: body.to_owned(),
        origin_server_ts_ms: ts_ms,
        encrypted: true,
        sender_verified: true,
    }
}

fn seed_session(store: &dyn SessionStore, machine: &str, session_id: &str, room_id: &str) {
    store
        .upsert_session(SessionRecord {
            key: SessionKey::new(machine, AgentKind::Codex, session_id),
            cwd: "/Users/dev/payments".to_owned(),
            room_id: Some(room_id.to_owned()),
            space_linked: true,
            status: SessionState::Completed,
            active_turn_id: None,
            active_turn_explicit: None,
            active_turn_started_at_ms: 0,
            turn_generation: 1,
            event_revision: 1,
            progress_event_id: None,
            last_completed_turn_id: Some("turn-1".to_owned()),
            last_notified_turn_id: Some("turn-1".to_owned()),
            notified_turn_tokens: Vec::new(),
            pending_terminal_alerts: Vec::new(),
            updated_at_ms: 1_000,
        })
        .expect("seed session");
}

#[tokio::test]
async fn routes_verified_reply_once_to_exact_session_and_isolates_siblings() {
    let dir = tempdir().expect("tempdir");
    let store = Arc::new(JsonSessionStore::open(dir.path().join("state.json"), 64).expect("store"));
    seed_session(store.as_ref(), "laptop", "sess-a", "!room-a:example.com");
    seed_session(store.as_ref(), "laptop", "sess-b", "!room-b:example.com");
    seed_session(
        store.as_ref(),
        "homeserver",
        "sess-c",
        "!room-c:example.com",
    );

    let messenger = Arc::new(FakeMessenger::new(vec!["@wonjae:example.com".to_owned()]));
    messenger.mark_device_verified("@wonjae:example.com", "PHONE_VERIFIED");

    let adapter = Arc::new(RecordingAdapter::new([]));
    let mut registry = AdapterRegistry::new();
    registry.register(Arc::clone(&adapter) as _);

    let mut config = Config::default_for_host();
    config.machine_id = "laptop".to_owned();
    config.stale_request_ttl_secs = 300;
    config.matrix.user_id = Some("@dalkie:example.com".to_owned());
    config.matrix.allowed_users = vec!["@wonjae:example.com".to_owned()];

    let dispatcher = InboundDispatcher::new(
        &config,
        10_000,
        store,
        Arc::clone(&messenger) as _,
        Arc::new(registry),
    );

    let prompt = valid_prompt(
        "!room-a:example.com",
        "$ev-1",
        "  re-run 2 failed tests  ",
        11_000,
    );
    assert_eq!(
        dispatcher.handle_inbound(prompt.clone(), 12_000).await,
        InboundDecision::Delivered {
            agent: AgentKind::Codex,
            session_id: "sess-a".to_owned(),
        }
    );
    assert_eq!(
        dispatcher.handle_inbound(prompt, 12_500).await,
        InboundDecision::IgnoredDuplicate,
        "duplicate Matrix event must never execute twice"
    );

    let foreign = valid_prompt("!room-c:example.com", "$ev-2", "touch server", 12_000);
    assert_eq!(
        dispatcher.handle_inbound(foreign, 12_500).await,
        InboundDecision::IgnoredForeignMachine
    );

    let unmapped = valid_prompt("!room-unknown:example.com", "$ev-3", "hello", 12_000);
    assert_eq!(
        dispatcher.handle_inbound(unmapped, 12_500).await,
        InboundDecision::IgnoredUnmappedRoom
    );

    assert_eq!(
        adapter.deliveries(),
        vec![("sess-a".to_owned(), "re-run 2 failed tests".to_owned())]
    );
}

#[tokio::test]
async fn blocks_self_unencrypted_unauthorized_unverified_and_stale_messages() {
    let dir = tempdir().expect("tempdir");
    let store = Arc::new(JsonSessionStore::open(dir.path().join("state.json"), 64).expect("store"));
    seed_session(store.as_ref(), "laptop", "sess-a", "!room-a:example.com");

    let messenger = Arc::new(FakeMessenger::new(vec!["@wonjae:example.com".to_owned()]));
    messenger.mark_device_verified("@wonjae:example.com", "PHONE_VERIFIED");

    let adapter = Arc::new(RecordingAdapter::new([]));
    let mut registry = AdapterRegistry::new();
    registry.register(Arc::clone(&adapter) as _);

    let mut config = Config::default_for_host();
    config.machine_id = "laptop".to_owned();
    config.stale_request_ttl_secs = 60;
    config.matrix.user_id = Some("@dalkie:example.com".to_owned());
    config.matrix.allowed_users = vec!["@wonjae:example.com".to_owned()];

    let dispatcher = InboundDispatcher::new(
        &config,
        10_000,
        store,
        Arc::clone(&messenger) as _,
        Arc::new(registry),
    );

    let mut self_msg = valid_prompt("!room-a:example.com", "$ev-self", "echo", 11_000);
    self_msg.sender = "@dalkie:example.com".to_owned();
    assert_eq!(
        dispatcher.handle_inbound(self_msg, 12_000).await,
        InboundDecision::IgnoredSelf
    );

    let mut unencrypted = valid_prompt("!room-a:example.com", "$ev-plain", "hi", 11_000);
    unencrypted.encrypted = false;
    assert_eq!(
        dispatcher.handle_inbound(unencrypted, 12_000).await,
        InboundDecision::RejectedUnencrypted
    );

    let mut intruder = valid_prompt("!room-a:example.com", "$ev-intruder", "rm -rf", 11_000);
    intruder.sender = "@stranger:example.com".to_owned();
    assert_eq!(
        dispatcher.handle_inbound(intruder, 12_000).await,
        InboundDecision::RejectedUnauthorizedUser
    );

    let mut unverified_dev = valid_prompt("!room-a:example.com", "$ev-unver", "hi", 11_000);
    unverified_dev.device_id = Some("UNTRUSTED_DEVICE".to_owned());
    assert_eq!(
        dispatcher.handle_inbound(unverified_dev, 12_000).await,
        InboundDecision::RejectedUnverifiedDevice
    );

    let mut unverified_crypto = valid_prompt("!room-a:example.com", "$ev-crypto", "hi", 11_000);
    unverified_crypto.sender_verified = false;
    assert_eq!(
        dispatcher.handle_inbound(unverified_crypto, 12_000).await,
        InboundDecision::RejectedUnverifiedDevice
    );

    let pre_startup = valid_prompt("!room-a:example.com", "$ev-old-boot", "old", 9_999);
    assert_eq!(
        dispatcher.handle_inbound(pre_startup, 12_000).await,
        InboundDecision::RejectedStale
    );

    let expired = valid_prompt("!room-a:example.com", "$ev-expired", "late", 10_000);
    assert_eq!(
        dispatcher.handle_inbound(expired, 80_000).await,
        InboundDecision::RejectedStale
    );

    let forged_future = valid_prompt("!room-a:example.com", "$ev-future", "future", 500_000);
    assert_eq!(
        dispatcher.handle_inbound(forged_future, 12_000).await,
        InboundDecision::RejectedStale
    );

    assert!(adapter.deliveries().is_empty());
}

#[tokio::test]
async fn notifies_room_when_target_session_is_missing() {
    let dir = tempdir().expect("tempdir");
    let store = Arc::new(JsonSessionStore::open(dir.path().join("state.json"), 64).expect("store"));
    seed_session(
        store.as_ref(),
        "laptop",
        "gone-session",
        "!room-gone:example.com",
    );

    let messenger = Arc::new(FakeMessenger::new(vec!["@wonjae:example.com".to_owned()]));
    messenger.mark_device_verified("@wonjae:example.com", "PHONE_VERIFIED");

    let adapter = Arc::new(RecordingAdapter::new(["gone-session"]));
    let mut registry = AdapterRegistry::new();
    registry.register(Arc::clone(&adapter) as _);

    let mut config = Config::default_for_host();
    config.machine_id = "laptop".to_owned();
    config.matrix.user_id = Some("@dalkie:example.com".to_owned());
    config.matrix.allowed_users = vec!["@wonjae:example.com".to_owned()];

    let dispatcher = InboundDispatcher::new(
        &config,
        10_000,
        store,
        Arc::clone(&messenger) as _,
        Arc::new(registry),
    );

    let prompt = valid_prompt("!room-gone:example.com", "$ev-missing", "continue", 11_000);
    assert_eq!(
        dispatcher.handle_inbound(prompt, 12_000).await,
        InboundDecision::FailedSessionNotFound {
            session_id: "gone-session".to_owned(),
        }
    );

    let notices = messenger.messages();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].room_id, "!room-gone:example.com");
    assert!(notices[0].body.contains("[전송 실패]"));
    assert!(notices[0].body.contains("gone-session"));
}

#[tokio::test]
async fn rejects_oversized_prompt_and_fails_closed_on_device_verification_error() {
    let dir = tempdir().expect("tempdir");
    let store = Arc::new(JsonSessionStore::open(dir.path().join("state.json"), 64).expect("store"));
    seed_session(store.as_ref(), "laptop", "sess-a", "!room-a:example.com");

    let messenger = Arc::new(FakeMessenger::new(vec!["@wonjae:example.com".to_owned()]));
    messenger.mark_device_verified("@wonjae:example.com", "PHONE_VERIFIED");

    let adapter = Arc::new(RecordingAdapter::new([]));
    let mut registry = AdapterRegistry::new();
    registry.register(Arc::clone(&adapter) as _);

    let mut config = Config::default_for_host();
    config.machine_id = "laptop".to_owned();
    config.matrix.allowed_users = vec!["@wonjae:example.com".to_owned()];

    let dispatcher = InboundDispatcher::new(
        &config,
        10_000,
        Arc::clone(&store) as _,
        Arc::clone(&messenger) as _,
        Arc::new(registry),
    )
    .with_own_user_id(Some("@dalkie-live:example.com".to_owned()));

    // Live-session own_user_id override suppresses self-echo even when config.matrix.user_id is None.
    let mut self_msg = valid_prompt("!room-a:example.com", "$ev-self-live", "hi", 11_000);
    self_msg.sender = "@dalkie-live:example.com".to_owned();
    assert_eq!(
        dispatcher.handle_inbound(self_msg, 12_000).await,
        InboundDecision::IgnoredSelf
    );

    // Device verification error fails closed as a distinct transient error without consuming the event ID.
    messenger.set_disconnected(true);
    let err_prompt = valid_prompt("!room-a:example.com", "$ev-retryable", "retry me", 11_000);
    assert!(matches!(
        dispatcher.handle_inbound(err_prompt.clone(), 12_000).await,
        InboundDecision::TransientVerificationError { .. }
    ));
    assert!(
        !store
            .has_processed_event("$ev-retryable")
            .expect("check processed")
    );
    messenger.set_disconnected(false);
    assert_eq!(
        dispatcher.handle_inbound(err_prompt, 12_500).await,
        InboundDecision::Delivered {
            agent: AgentKind::Codex,
            session_id: "sess-a".to_owned(),
        }
    );

    // Oversized body is rejected with a room notice and never invokes the adapter.
    let huge = "x".repeat(MAX_INBOUND_PROMPT_BYTES + 1);
    let oversized = valid_prompt("!room-a:example.com", "$ev-huge", &huge, 12_600);
    assert_eq!(
        dispatcher.handle_inbound(oversized, 12_700).await,
        InboundDecision::RejectedTooLarge {
            max_bytes: MAX_INBOUND_PROMPT_BYTES,
        }
    );
    assert_eq!(adapter.deliveries().len(), 1);
    assert!(
        messenger
            .messages()
            .iter()
            .any(|m| m.room_id == "!room-a:example.com" && m.body.contains("[전송 실패]"))
    );
}

#[tokio::test]
async fn rechecks_ttl_at_delivery_time_after_queue_wait() {
    let dir = tempdir().expect("tempdir");
    let store = Arc::new(JsonSessionStore::open(dir.path().join("state.json"), 64).expect("store"));
    seed_session(store.as_ref(), "laptop", "sess-a", "!room-a:example.com");

    let messenger = Arc::new(FakeMessenger::new(vec!["@wonjae:example.com".to_owned()]));
    messenger.mark_device_verified("@wonjae:example.com", "PHONE_VERIFIED");

    let adapter = Arc::new(RecordingAdapter::new([]));
    let mut registry = AdapterRegistry::new();
    registry.register(Arc::clone(&adapter) as _);

    let mut config = Config::default_for_host();
    config.machine_id = "laptop".to_owned();
    config.stale_request_ttl_secs = 60;
    config.matrix.user_id = Some("@dalkie:example.com".to_owned());
    config.matrix.allowed_users = vec!["@wonjae:example.com".to_owned()];

    let dispatcher = InboundDispatcher::new(
        &config,
        10_000,
        Arc::clone(&store) as _,
        Arc::clone(&messenger) as _,
        Arc::new(registry),
    );

    // Reply was 1s old on receipt (11_000 vs 12_000), but waited 69s in queue -> 70s old at delivery (> 60s TTL).
    let expired_in_queue = valid_prompt("!room-a:example.com", "$ev-q-stale", "too late", 11_000);
    assert_eq!(
        dispatcher.pre_validate(&expired_in_queue, 12_000),
        None,
        "fresh at receipt passes pre_validate"
    );
    assert_eq!(
        dispatcher
            .handle_inbound_with_clock(expired_in_queue, 12_000, || 81_000)
            .await,
        InboundDecision::RejectedStale
    );
    assert!(adapter.deliveries().is_empty());
    assert!(
        !store
            .has_processed_event("$ev-q-stale")
            .expect("check processed")
    );

    // Reply still within 60s TTL at delivery time (55s old) continues to dispatch normally.
    let still_fresh = valid_prompt("!room-a:example.com", "$ev-q-fresh", "in time", 11_000);
    assert_eq!(
        dispatcher
            .handle_inbound_with_clock(still_fresh, 12_000, || 66_000)
            .await,
        InboundDecision::Delivered {
            agent: AgentKind::Codex,
            session_id: "sess-a".to_owned(),
        }
    );
    assert_eq!(adapter.deliveries().len(), 1);
}

#[test]
fn strips_matrix_rich_reply_fallback_without_altering_plain_text() {
    assert_eq!(
        strip_reply_fallback("> <@dalkie:example.com> [완료] payments\n> ok\n\nre-run tests"),
        "re-run tests"
    );
    assert_eq!(
        strip_reply_fallback("> * <@dalkie:example.com> finished\r\n\r\nnext step"),
        "next step"
    );
    assert_eq!(strip_reply_fallback("plain prompt"), "plain prompt");
    assert_eq!(
        strip_reply_fallback("> keep this\n\nThen summarize it"),
        "> keep this\n\nThen summarize it"
    );
    assert_eq!(
        strip_reply_fallback("> <@dalkie:example.com> no blank separator\nstill body"),
        "> <@dalkie:example.com> no blank separator\nstill body"
    );
    assert_eq!(
        strip_reply_fallback("> <@dalkie:example.com> Run the checks\n\n "),
        " "
    );
    assert_eq!(strip_reply_fallback("> only quote\n"), "> only quote\n");
}
