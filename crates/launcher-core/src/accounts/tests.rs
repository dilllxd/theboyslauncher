use super::*;
use shared::MinecraftSession;
use uuid::Uuid;

#[test]
fn stored_minecraft_session_round_trips_to_json() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let path = root.path().join("minecraft-session.json");
    let session = StoredMinecraftSession {
        session: MinecraftSession {
            username: "Builder".to_owned(),
            uuid: Uuid::parse_str("12345678-1234-5678-9234-567812345678").expect("uuid fixture"),
            access_token: "token-123".to_owned(),
        },
        account_id: Some("account-1".to_owned()),
        expires_at_unix_seconds: Some(2_000),
        microsoft_refresh_token: Some("refresh-token-1".to_owned()),
        microsoft_client_id: Some("client-123".to_owned()),
        microsoft_user_id: Some("ms-user-1".to_owned()),
        microsoft_scopes: Some("XboxLive.signin offline_access".to_owned()),
        stored_at_unix_seconds: 1_000,
    };

    let saved =
        save_minecraft_session_to_path(&path, session.clone()).expect("session should save");
    let loaded = load_minecraft_session_from_path(&path)
        .expect("session should load")
        .expect("session should exist");

    assert_eq!(saved, session);
    assert_eq!(loaded, session);

    clear_minecraft_session_at_path(&path).expect("session should clear");
    assert!(load_minecraft_session_from_path(&path)
        .expect("session load should succeed")
        .is_none());
}

#[test]
fn stored_minecraft_accounts_can_save_list_and_switch_active_session() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let session_path = root.path().join("minecraft-session.json");
    let accounts_path = root.path().join("minecraft-accounts.json");
    let first = StoredMinecraftSession {
        session: MinecraftSession {
            username: "BuilderOne".to_owned(),
            uuid: Uuid::parse_str("12345678-1234-5678-9234-567812345678").expect("uuid fixture"),
            access_token: "token-1".to_owned(),
        },
        account_id: Some("account-1".to_owned()),
        expires_at_unix_seconds: Some(2_000),
        microsoft_refresh_token: Some("refresh-token-1".to_owned()),
        microsoft_client_id: Some("client-123".to_owned()),
        microsoft_user_id: Some("ms-user-1".to_owned()),
        microsoft_scopes: Some("XboxLive.signin offline_access".to_owned()),
        stored_at_unix_seconds: 1_000,
    };
    let second = StoredMinecraftSession {
        session: MinecraftSession {
            username: "BuilderTwo".to_owned(),
            uuid: Uuid::parse_str("22345678-1234-5678-9234-567812345678").expect("uuid fixture"),
            access_token: "token-2".to_owned(),
        },
        account_id: Some("account-2".to_owned()),
        expires_at_unix_seconds: Some(3_000),
        microsoft_refresh_token: Some("refresh-token-2".to_owned()),
        microsoft_client_id: Some("client-123".to_owned()),
        microsoft_user_id: Some("ms-user-2".to_owned()),
        microsoft_scopes: Some("XboxLive.signin offline_access".to_owned()),
        stored_at_unix_seconds: 1_000,
    };

    save_minecraft_session_to_paths(&session_path, &accounts_path, first.clone())
        .expect("first session should save");
    save_minecraft_session_to_paths(&session_path, &accounts_path, second.clone())
        .expect("second session should save");

    let accounts = list_minecraft_accounts_from_paths(&session_path, &accounts_path)
        .expect("accounts should list");
    assert_eq!(accounts.len(), 2);
    assert!(accounts
        .iter()
        .any(|account| account.account_id == "account-1" && !account.active));
    assert!(accounts
        .iter()
        .any(|account| account.account_id == "account-2" && account.active));
    assert_eq!(
        load_active_minecraft_session_from_paths(&session_path, &accounts_path)
            .expect("active should load")
            .expect("active should exist")
            .session
            .username,
        "BuilderTwo"
    );

    let selected = select_minecraft_account_at_paths(&session_path, &accounts_path, "account-1")
        .expect("account should select");
    assert_eq!(selected.session.username, "BuilderOne");
    assert_eq!(
        load_minecraft_session_from_path(&session_path)
            .expect("legacy active should load")
            .expect("legacy active should exist")
            .session
            .username,
        "BuilderOne"
    );
}

#[test]
fn stored_minecraft_account_removal_preserves_or_switches_active_account() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let session_path = root.path().join("minecraft-session.json");
    let accounts_path = root.path().join("minecraft-accounts.json");
    let first = StoredMinecraftSession {
        session: MinecraftSession {
            username: "BuilderOne".to_owned(),
            uuid: Uuid::parse_str("12345678-1234-5678-9234-567812345678").expect("uuid fixture"),
            access_token: "token-1".to_owned(),
        },
        account_id: Some("account-1".to_owned()),
        expires_at_unix_seconds: Some(2_000),
        microsoft_refresh_token: Some("refresh-token-1".to_owned()),
        microsoft_client_id: Some("client-123".to_owned()),
        microsoft_user_id: Some("ms-user-1".to_owned()),
        microsoft_scopes: Some("XboxLive.signin offline_access".to_owned()),
        stored_at_unix_seconds: 1_000,
    };
    let second = StoredMinecraftSession {
        session: MinecraftSession {
            username: "BuilderTwo".to_owned(),
            uuid: Uuid::parse_str("22345678-1234-5678-9234-567812345678").expect("uuid fixture"),
            access_token: "token-2".to_owned(),
        },
        account_id: Some("account-2".to_owned()),
        expires_at_unix_seconds: Some(3_000),
        microsoft_refresh_token: Some("refresh-token-2".to_owned()),
        microsoft_client_id: Some("client-123".to_owned()),
        microsoft_user_id: Some("ms-user-2".to_owned()),
        microsoft_scopes: Some("XboxLive.signin offline_access".to_owned()),
        stored_at_unix_seconds: 1_000,
    };

    save_minecraft_session_to_paths(&session_path, &accounts_path, first.clone())
        .expect("first session should save");
    save_minecraft_session_to_paths(&session_path, &accounts_path, second.clone())
        .expect("second session should save");

    let active_after_inactive_remove =
        remove_minecraft_account_at_paths(&session_path, &accounts_path, "account-1")
            .expect("inactive account should remove")
            .expect("active session should remain");
    assert_eq!(active_after_inactive_remove.session.username, "BuilderTwo");
    let accounts = list_minecraft_accounts_from_paths(&session_path, &accounts_path)
        .expect("accounts should list");
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].account_id, "account-2");
    assert!(accounts[0].active);

    let active_after_active_remove =
        remove_minecraft_account_at_paths(&session_path, &accounts_path, "account-2")
            .expect("active account should remove");
    assert!(active_after_active_remove.is_none());
    assert!(load_minecraft_session_from_path(&session_path)
        .expect("legacy active should load")
        .is_none());
    assert!(
        list_minecraft_accounts_from_paths(&session_path, &accounts_path)
            .expect("accounts should list")
            .is_empty()
    );
}

#[test]
fn stored_minecraft_accounts_list_falls_back_when_active_id_is_stale() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let session_path = root.path().join("minecraft-session.json");
    let accounts_path = root.path().join("minecraft-accounts.json");
    let session = StoredMinecraftSession {
        session: MinecraftSession {
            username: "BuilderOne".to_owned(),
            uuid: Uuid::parse_str("12345678-1234-5678-9234-567812345678").expect("uuid fixture"),
            access_token: "token-1".to_owned(),
        },
        account_id: Some("account-1".to_owned()),
        expires_at_unix_seconds: Some(2_000),
        microsoft_refresh_token: Some("refresh-token-1".to_owned()),
        microsoft_client_id: Some("client-123".to_owned()),
        microsoft_user_id: Some("ms-user-1".to_owned()),
        microsoft_scopes: Some("XboxLive.signin offline_access".to_owned()),
        stored_at_unix_seconds: 1_000,
    };
    let document = StoredMinecraftAccountsDocument {
        active_account_id: Some("missing-account".to_owned()),
        accounts: vec![session.clone()],
    };

    save_minecraft_session_to_path(&session_path, session.clone())
        .expect("legacy active session should save");
    save_minecraft_accounts_document_to_path(&accounts_path, &document)
        .expect("accounts document should save");

    let accounts = list_minecraft_accounts_from_paths(&session_path, &accounts_path)
        .expect("accounts should list");
    let active = load_active_minecraft_session_from_paths(&session_path, &accounts_path)
        .expect("active should load")
        .expect("active should fall back");

    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].account_id, "account-1");
    assert!(accounts[0].active);
    assert_eq!(active.session.username, "BuilderOne");
}

#[test]
fn stored_minecraft_accounts_fall_back_to_legacy_session_file() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let session_path = root.path().join("minecraft-session.json");
    let accounts_path = root.path().join("minecraft-accounts.json");
    let session = StoredMinecraftSession {
        session: MinecraftSession {
            username: "Legacy".to_owned(),
            uuid: Uuid::parse_str("12345678-1234-5678-9234-567812345678").expect("uuid fixture"),
            access_token: "token-legacy".to_owned(),
        },
        account_id: Some("legacy-account".to_owned()),
        expires_at_unix_seconds: Some(2_000),
        microsoft_refresh_token: None,
        microsoft_client_id: Some("client-123".to_owned()),
        microsoft_user_id: Some("ms-user-legacy".to_owned()),
        microsoft_scopes: Some("XboxLive.signin offline_access".to_owned()),
        stored_at_unix_seconds: 1_000,
    };
    save_minecraft_session_to_path(&session_path, session.clone())
        .expect("legacy session should save");

    let active = load_active_minecraft_session_from_paths(&session_path, &accounts_path)
        .expect("active should load")
        .expect("legacy active should exist");
    let accounts = list_minecraft_accounts_from_paths(&session_path, &accounts_path)
        .expect("accounts should list");

    assert_eq!(active, session);
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].account_id, "legacy-account");
    assert!(accounts[0].active);

    fs::write(&accounts_path, "{}").unwrap();
    let fallback = list_minecraft_accounts_from_paths(&session_path, &accounts_path).unwrap();
    assert_eq!(fallback, accounts);
    clear_active_minecraft_session_at_paths(&session_path, &accounts_path).unwrap();
    assert!(!session_path.exists());
    assert!(!accounts_path.exists());
}

fn account(name: &str, id: &str, uuid: &str) -> StoredMinecraftSession {
    StoredMinecraftSession {
        session: MinecraftSession {
            username: name.to_owned(),
            uuid: Uuid::parse_str(uuid).expect("uuid"),
            access_token: format!("token-{id}"),
        },
        account_id: Some(id.to_owned()),
        expires_at_unix_seconds: Some(2_000),
        microsoft_refresh_token: Some(format!("refresh-{id}")),
        microsoft_client_id: Some("client-123".to_owned()),
        microsoft_user_id: Some(format!("ms-{id}")),
        microsoft_scopes: Some("XboxLive.signin offline_access".to_owned()),
        stored_at_unix_seconds: 1_000,
    }
}

#[test]
fn blocked_legacy_file_keeps_the_selected_account_and_list_unchanged() {
    let root = tempfile::tempdir().unwrap();
    let sp = root.path().join("minecraft-session.json");
    let ap = root.path().join("minecraft-accounts.json");
    let old = account("OldMain", "old", "12345678-1234-5678-9234-567812345678");
    let new = account("NewAlt", "new", "22345678-1234-5678-9234-567812345678");
    save_minecraft_session_to_paths(&sp, &ap, old).unwrap();
    save_minecraft_session_to_paths(&sp, &ap, new).unwrap();
    let before = fs::read(&ap).unwrap();
    fs::remove_file(&sp).unwrap();
    fs::create_dir(&sp).unwrap();
    assert!(select_minecraft_account_at_paths(&sp, &ap, "old").is_err());
    assert!(fs::read(&ap).unwrap() == before);
    assert!(remove_minecraft_account_at_paths(&sp, &ap, "new").is_err());
    assert!(fs::read(&ap).unwrap() == before);
    assert!(clear_active_minecraft_session_at_paths(&sp, &ap).is_err());
    assert!(fs::read(&ap).unwrap() == before);
}

#[test]
fn adding_account_keeps_legacy_session_and_removing_active_switches() {
    let root = tempfile::tempdir().expect("tempdir");
    let sp = root.path().join("minecraft-session.json");
    let ap = root.path().join("minecraft-accounts.json");
    let old = account("OldMain", "old", "12345678-1234-5678-9234-567812345678");
    let new = account("NewAlt", "new", "22345678-1234-5678-9234-567812345678");
    save_minecraft_session_to_path(&sp, old.clone()).expect("legacy");
    save_minecraft_session_to_paths(&sp, &ap, new.clone()).expect("add");
    let list = list_minecraft_accounts_from_paths(&sp, &ap).expect("list");
    assert_eq!(list.len(), 2);
    assert!(list.iter().any(|a| a.account_id == "old" && !a.active));
    assert!(list.iter().any(|a| a.account_id == "new" && a.active));
    // switching syncs the legacy file every launcher path reads
    select_minecraft_account_at_paths(&sp, &ap, "old").expect("switch");
    assert_eq!(
        load_minecraft_session_from_path(&sp).expect("load"),
        Some(old.clone())
    );
    // removing the active account activates the remaining one
    let next = remove_minecraft_account_at_paths(&sp, &ap, "old").expect("remove");
    assert_eq!(next, Some(new.clone()));
    assert_eq!(
        load_minecraft_session_from_path(&sp).expect("load"),
        Some(new)
    );
    let list = list_minecraft_accounts_from_paths(&sp, &ap).expect("list");
    assert_eq!(list.len(), 1);
    assert!(list[0].active);
}

#[test]
fn switching_from_legacy_only_storage_migrates_without_losing_it() {
    let root = tempfile::tempdir().expect("tempdir");
    let sp = root.path().join("minecraft-session.json");
    let ap = root.path().join("minecraft-accounts.json");
    let s = StoredMinecraftSession {
        session: MinecraftSession {
            username: "Solo".to_owned(),
            uuid: Uuid::parse_str("12345678-1234-5678-9234-567812345678").expect("uuid"),
            access_token: "t".to_owned(),
        },
        account_id: Some("solo".to_owned()),
        expires_at_unix_seconds: Some(2_000),
        microsoft_refresh_token: None,
        microsoft_client_id: Some("client-123".to_owned()),
        microsoft_user_id: Some("ms-solo".to_owned()),
        microsoft_scopes: Some("XboxLive.signin offline_access".to_owned()),
        stored_at_unix_seconds: 1_000,
    };
    save_minecraft_session_to_path(&sp, s.clone()).expect("legacy");
    assert_eq!(
        select_minecraft_account_at_paths(&sp, &ap, "solo").expect("select"),
        s
    );
    assert_eq!(
        list_minecraft_accounts_from_paths(&sp, &ap)
            .expect("list")
            .len(),
        1
    );
}

#[test]
fn stored_minecraft_session_loads_legacy_plaintext_refresh_token() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let path = root.path().join("minecraft-session.json");
    let session = StoredMinecraftSession {
        session: MinecraftSession {
            username: "Builder".to_owned(),
            uuid: Uuid::parse_str("12345678-1234-5678-9234-567812345678").expect("uuid fixture"),
            access_token: "token-123".to_owned(),
        },
        account_id: Some("account-1".to_owned()),
        expires_at_unix_seconds: Some(2_000),
        microsoft_refresh_token: Some("refresh-token-1".to_owned()),
        microsoft_client_id: Some("client-123".to_owned()),
        microsoft_user_id: Some("ms-user-1".to_owned()),
        microsoft_scopes: Some("XboxLive.signin offline_access".to_owned()),
        stored_at_unix_seconds: 1_000,
    };
    fs::write(
        &path,
        serde_json::to_vec_pretty(&session).expect("session should serialize"),
    )
    .expect("legacy session should write");

    let loaded = load_minecraft_session_from_path(&path)
        .expect("legacy session should load")
        .expect("legacy session should exist");

    assert_eq!(loaded, session);
}

#[cfg(windows)]
#[test]
fn dpapi_refresh_token_round_trips_on_windows() {
    let protected = protect_stored_secret("refresh-token-1")
        .expect("refresh token should be protected with DPAPI");
    assert!(protected.starts_with("dpapi:v1:"));
    assert_ne!(protected, "refresh-token-1");
    let payload =
        stored_secret_protected_payload(&protected).expect("protected token should have payload");

    assert_eq!(
        unprotect_stored_secret(payload).expect("refresh token should unprotect"),
        "refresh-token-1"
    );
}

#[cfg(windows)]
#[test]
fn stored_minecraft_session_refresh_token_is_dpapi_protected_on_windows() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let path = root.path().join("minecraft-session.json");
    let session = StoredMinecraftSession {
        session: MinecraftSession {
            username: "Builder".to_owned(),
            uuid: Uuid::parse_str("12345678-1234-5678-9234-567812345678").expect("uuid fixture"),
            access_token: "token-123".to_owned(),
        },
        account_id: Some("account-1".to_owned()),
        expires_at_unix_seconds: Some(2_000),
        microsoft_refresh_token: Some("refresh-token-1".to_owned()),
        microsoft_client_id: Some("client-123".to_owned()),
        microsoft_user_id: Some("ms-user-1".to_owned()),
        microsoft_scopes: Some("XboxLive.signin offline_access".to_owned()),
        stored_at_unix_seconds: 1_000,
    };

    let saved =
        save_minecraft_session_to_path(&path, session.clone()).expect("session should save");
    let raw = fs::read_to_string(&path).expect("session file should read");
    let persisted =
        serde_json::from_str::<StoredMinecraftSession>(&raw).expect("session should parse");
    let protected = persisted
        .microsoft_refresh_token
        .as_deref()
        .expect("refresh token should persist");
    let loaded = load_minecraft_session_from_path(&path)
        .expect("session should load")
        .expect("session should exist");

    assert_eq!(
        saved.microsoft_refresh_token.as_deref(),
        Some("refresh-token-1")
    );
    assert!(!raw.contains("refresh-token-1"));
    assert!(protected.starts_with("dpapi:v1:"));
    assert_ne!(protected, "refresh-token-1");
    assert_eq!(loaded, session);
}

#[cfg(windows)]
#[test]
fn stored_minecraft_session_access_token_is_dpapi_protected_on_windows() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let path = root.path().join("minecraft-session.json");
    let session = StoredMinecraftSession {
        session: MinecraftSession {
            username: "Builder".to_owned(),
            uuid: Uuid::parse_str("12345678-1234-5678-9234-567812345678").expect("uuid fixture"),
            access_token: "minecraft-access-token-1".to_owned(),
        },
        account_id: Some("account-1".to_owned()),
        expires_at_unix_seconds: Some(2_000),
        microsoft_refresh_token: None,
        microsoft_client_id: Some("client-123".to_owned()),
        microsoft_user_id: Some("ms-user-1".to_owned()),
        microsoft_scopes: Some("XboxLive.signin offline_access".to_owned()),
        stored_at_unix_seconds: 1_000,
    };

    save_minecraft_session_to_path(&path, session.clone()).expect("session should save");
    let raw = fs::read_to_string(&path).expect("session file should read");
    let persisted =
        serde_json::from_str::<StoredMinecraftSession>(&raw).expect("session should parse");
    let loaded = load_minecraft_session_from_path(&path)
        .expect("session should load")
        .expect("session should exist");

    assert!(!raw.contains("minecraft-access-token-1"));
    assert!(persisted.session.access_token.starts_with("dpapi:v1:"));
    assert_ne!(persisted.session.access_token, "minecraft-access-token-1");
    assert_eq!(loaded, session);
}

#[test]
fn stored_minecraft_session_save_replaces_existing_file_without_temp_artifacts() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let path = root.path().join("minecraft-session.json");
    let first = StoredMinecraftSession {
        session: MinecraftSession {
            username: "Builder".to_owned(),
            uuid: Uuid::parse_str("12345678-1234-5678-9234-567812345678").expect("uuid fixture"),
            access_token: "token-123".to_owned(),
        },
        account_id: Some("account-1".to_owned()),
        expires_at_unix_seconds: Some(2_000),
        microsoft_refresh_token: Some("refresh-token-1".to_owned()),
        microsoft_client_id: Some("client-123".to_owned()),
        microsoft_user_id: Some("ms-user-1".to_owned()),
        microsoft_scopes: Some("XboxLive.signin offline_access".to_owned()),
        stored_at_unix_seconds: 1_000,
    };
    let mut second = first.clone();
    second.session.access_token = "token-456".to_owned();
    second.microsoft_refresh_token = Some("refresh-token-2".to_owned());
    second.stored_at_unix_seconds = 1_100;

    save_minecraft_session_to_path(&path, first).expect("first session should save");
    save_minecraft_session_to_path(&path, second.clone()).expect("second session should save");

    let loaded = load_minecraft_session_from_path(&path)
        .expect("session should load")
        .expect("session should exist");
    assert_eq!(loaded, second);
    let temp_artifacts = fs::read_dir(root.path())
        .expect("temp dir should read")
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .map(|name| name.ends_with(".tmp"))
                .unwrap_or(false)
        })
        .collect::<Vec<_>>();
    assert!(
        temp_artifacts.is_empty(),
        "session temp files should be cleaned up"
    );
}

#[cfg(unix)]
#[test]
fn stored_minecraft_session_file_is_private_on_unix() {
    use std::os::unix::fs::PermissionsExt;

    let root = tempfile::tempdir().expect("tempdir should be available");
    let path = root.path().join("minecraft-session.json");
    let session = StoredMinecraftSession {
        session: MinecraftSession {
            username: "Builder".to_owned(),
            uuid: Uuid::parse_str("12345678-1234-5678-9234-567812345678").expect("uuid fixture"),
            access_token: "token-123".to_owned(),
        },
        account_id: Some("account-1".to_owned()),
        expires_at_unix_seconds: Some(2_000),
        microsoft_refresh_token: Some("refresh-token-1".to_owned()),
        microsoft_client_id: Some("client-123".to_owned()),
        microsoft_user_id: Some("ms-user-1".to_owned()),
        microsoft_scopes: Some("XboxLive.signin offline_access".to_owned()),
        stored_at_unix_seconds: 1_000,
    };

    save_minecraft_session_to_path(&path, session).expect("session should save");

    let mode = fs::metadata(&path)
        .expect("session metadata should read")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
}

#[test]
fn stored_minecraft_session_validation_rejects_bad_sessions() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let path = root.path().join("minecraft-session.json");
    let session = StoredMinecraftSession {
        session: MinecraftSession {
            username: "bad name".to_owned(),
            uuid: Uuid::nil(),
            access_token: String::new(),
        },
        account_id: Some("bad account".to_owned()),
        expires_at_unix_seconds: Some(900),
        microsoft_refresh_token: None,
        microsoft_client_id: None,
        microsoft_user_id: None,
        microsoft_scopes: None,
        stored_at_unix_seconds: 1_000,
    };

    assert!(save_minecraft_session_to_path(&path, session).is_err());
}
