use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

use dalkie_core::domain::{AgentKind, SessionKey};
use dalkied::matrix::fake::FakeMessenger;
use dalkied::matrix::{
    MatrixError, PersistedMatrixSession, RoomProvisioner, machine_space_name, session_room_name,
};
use dalkied::store::{JsonSessionStore, SessionStore};
use tempfile::tempdir;

#[test]
fn persists_matrix_session_with_private_permissions_and_validates_target_match() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("matrix/session.json");

    let session = PersistedMatrixSession {
        homeserver_url: "https://matrix.example.com".to_owned(),
        user_id: "@dalkie:example.com".to_owned(),
        device_id: "DEV12345".to_owned(),
        access_token: "syt_super_secret_token".to_owned(),
        refresh_token: Some("syr_super_secret_refresh".to_owned()),
    };

    let debug_output = format!("{session:?}");
    assert!(!debug_output.contains("syt_super_secret_token"));
    assert!(!debug_output.contains("syr_super_secret_refresh"));
    assert!(debug_output.contains("DEV12345"));

    session.save_atomic(&path).expect("save session");
    let mode = fs::metadata(&path).expect("stat").permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    let loaded = PersistedMatrixSession::load(&path)
        .expect("load session")
        .expect("session exists");
    assert_eq!(loaded, session);
    assert!(
        loaded
            .validate_matches("https://matrix.example.com/", "@dalkie:example.com")
            .is_ok()
    );
    assert!(matches!(
        loaded.validate_matches("https://other.example.com", "@dalkie:example.com"),
        Err(MatrixError::SessionMismatch(_))
    ));
    assert!(loaded.to_sdk_session().is_ok());
}

#[tokio::test]
async fn provisions_one_space_per_machine_and_reuses_room_across_restart() {
    let dir = tempdir().expect("tempdir");
    let store_path = dir.path().join("state.json");
    let messenger = Arc::new(FakeMessenger::new(vec!["@wonjae:example.com".to_owned()]));

    let key_a = SessionKey::new("laptop", AgentKind::Codex, "019e348f-aaaa");
    let key_b = SessionKey::new("laptop", AgentKind::Codex, "019e348f-bbbb");

    let room_a_first = {
        let store = Arc::new(JsonSessionStore::open(&store_path, 64).expect("open store"));
        let provisioner = RoomProvisioner::new(store, Arc::clone(&messenger) as _);

        let room_a = provisioner
            .ensure_room_for_session(&key_a, "/Users/dev/payments", 100)
            .await
            .expect("provision room A");
        let room_a_again = provisioner
            .ensure_room_for_session(&key_a, "/Users/dev/payments", 101)
            .await
            .expect("reuse room A");
        assert_eq!(room_a, room_a_again);

        let room_b = provisioner
            .ensure_room_for_session(&key_b, "/Users/dev/payments", 102)
            .await
            .expect("provision room B");
        assert_ne!(room_a, room_b);
        room_a
    };

    assert_eq!(messenger.spaces().len(), 1);
    assert!(
        messenger
            .spaces()
            .contains_key(&machine_space_name("laptop"))
    );
    let rooms = messenger.rooms();
    assert_eq!(rooms.len(), 2);
    assert!(rooms.iter().all(|r| r.encrypted));
    assert!(
        rooms
            .iter()
            .all(|r| r.invited_users == vec!["@wonjae:example.com".to_owned()])
    );
    assert_eq!(
        rooms[0].name,
        session_room_name(&key_a, "/Users/dev/payments")
    );

    let reopened_store = Arc::new(JsonSessionStore::open(&store_path, 64).expect("reopen"));
    let provisioner_after_restart = RoomProvisioner::new(
        Arc::clone(&reopened_store) as _,
        Arc::clone(&messenger) as _,
    );
    let room_a_restored = provisioner_after_restart
        .ensure_room_for_session(&key_a, "/Users/dev/payments", 200)
        .await
        .expect("restore room A");
    assert_eq!(room_a_restored, room_a_first);
    assert_eq!(messenger.rooms().len(), 2);
    assert_eq!(
        reopened_store
            .find_by_room(&room_a_first)
            .expect("find by room")
            .expect("record exists")
            .key,
        key_a
    );
}

#[tokio::test]
async fn serializes_concurrent_room_provisioning_for_same_session() {
    let dir = tempdir().expect("tempdir");
    let store = Arc::new(JsonSessionStore::open(dir.path().join("state.json"), 64).expect("store"));
    let messenger = Arc::new(FakeMessenger::new(vec!["@wonjae:example.com".to_owned()]));
    let provisioner = Arc::new(RoomProvisioner::new(store, Arc::clone(&messenger) as _));
    let key = SessionKey::new("laptop", AgentKind::Codex, "concurrent-sess-1");

    let (r1, r2, r3) = tokio::join!(
        provisioner.ensure_room_for_session(&key, "/tmp/repo", 1),
        provisioner.ensure_room_for_session(&key, "/tmp/repo", 2),
        provisioner.ensure_room_for_session(&key, "/tmp/repo", 3),
    );
    let r1 = r1.expect("r1");
    let r2 = r2.expect("r2");
    let r3 = r3.expect("r3");
    assert_eq!(r1, r2);
    assert_eq!(r2, r3);
    assert_eq!(messenger.spaces().len(), 1);
    assert_eq!(messenger.rooms().len(), 1);
}

#[tokio::test]
async fn retries_space_link_without_creating_duplicate_room_after_link_failure() {
    let dir = tempdir().expect("tempdir");
    let store = Arc::new(JsonSessionStore::open(dir.path().join("state.json"), 64).expect("store"));
    let messenger = Arc::new(FakeMessenger::new(vec!["@wonjae:example.com".to_owned()]));
    let provisioner = RoomProvisioner::new(Arc::clone(&store) as _, Arc::clone(&messenger) as _);
    let key = SessionKey::new("laptop", AgentKind::Codex, "retry-link-sess");

    messenger.set_fail_space_link(true);
    assert!(
        provisioner
            .ensure_room_for_session(&key, "/tmp/repo", 10)
            .await
            .is_err(),
        "provisioning must fail when m.space.child link fails"
    );
    assert_eq!(messenger.rooms().len(), 1);
    let pending = store
        .get_session(&key)
        .expect("get pending")
        .expect("session persisted");
    assert!(pending.room_id.is_some());
    assert!(!pending.space_linked);

    messenger.set_fail_space_link(false);
    let room_id = provisioner
        .ensure_room_for_session(&key, "/tmp/repo", 20)
        .await
        .expect("retry links existing room");
    assert_eq!(Some(room_id.as_str()), pending.room_id.as_deref());
    assert_eq!(
        messenger.rooms().len(),
        1,
        "retry must reuse the existing Room instead of creating a duplicate"
    );
    assert_eq!(messenger.space_links().len(), 1);

    let cached_room = provisioner
        .ensure_room_for_session(&key, "/tmp/repo", 30)
        .await
        .expect("subsequent call uses cached linked room");
    assert_eq!(cached_room, room_id);
    assert_eq!(messenger.space_links().len(), 1);
}
