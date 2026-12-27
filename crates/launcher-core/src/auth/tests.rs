use super::*;
use crate::accounts::{
    list_minecraft_accounts_from_paths, load_active_minecraft_session_from_paths,
    load_minecraft_session_from_path, save_minecraft_session_to_paths,
    select_minecraft_account_at_paths,
};
use std::thread;

#[test]
fn microsoft_auth_flow_builds_authorization_url() {
    let flow = build_microsoft_auth_start(
        "client-123",
        "http://localhost:53682/",
        &["XboxLive.signin", "offline_access"],
        "state-abc",
        "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_",
    );

    assert_eq!(flow.client_id, "client-123");
    assert_eq!(flow.state, "state-abc");
    assert_eq!(
        flow.code_verifier,
        "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_"
    );
    assert_eq!(
        flow.code_challenge,
        pkce_code_challenge(&flow.code_verifier)
    );
    assert_eq!(flow.scopes, vec!["XboxLive.signin", "offline_access"]);
    assert!(flow
        .auth_url
        .starts_with("https://login.live.com/oauth20_authorize.srf?"));
    assert!(flow.auth_url.contains("client_id=client-123"));
    assert!(flow.auth_url.contains("response_type=code"));
    assert!(flow
        .auth_url
        .contains("redirect_uri=http%3A%2F%2Flocalhost%3A53682%2F"));
    assert!(flow
        .auth_url
        .contains("scope=XboxLive.signin%20offline_access"));
    assert!(flow.auth_url.contains("state=state-abc"));
    assert!(flow.auth_url.contains("code_challenge="));
    assert!(flow.auth_url.contains("code_challenge_method=S256"));
}

#[test]
fn microsoft_auth_flow_rejects_missing_or_unsupported_client_ids() {
    assert!(start_microsoft_auth_flow(" ").is_err());
    assert!(start_microsoft_auth_flow("client id").is_err());
}

#[test]
fn microsoft_callback_builds_token_exchange_plan() {
    let plan = plan_microsoft_token_exchange(MicrosoftAuthCallback {
        callback_url: "http://localhost:53682/?code=abc%20123&state=state-abc".to_owned(),
        expected_state: "state-abc".to_owned(),
        code_verifier: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_"
            .to_owned(),
        client_id: "client-123".to_owned(),
    })
    .expect("callback should plan token exchange");

    assert_eq!(plan.token_url, "https://login.live.com/oauth20_token.srf");
    assert_eq!(plan.method, "POST");
    assert_eq!(plan.client_id, "client-123");
    assert_eq!(plan.redirect_uri, MICROSOFT_REDIRECT_URI);
    assert_eq!(plan.code, "abc 123");
    assert_eq!(
        plan.code_verifier,
        "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_"
    );
    assert_eq!(
        plan.form_fields
            .iter()
            .find(|field| field.key == "grant_type")
            .map(|field| field.value.as_str()),
        Some("authorization_code")
    );
    assert_eq!(
        plan.form_fields
            .iter()
            .find(|field| field.key == "code_verifier")
            .map(|field| field.value.as_str()),
        Some("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_")
    );
    assert_eq!(
        plan.form_fields
            .iter()
            .find(|field| field.key == "scope")
            .map(|field| field.value.as_str()),
        Some("XboxLive.signin offline_access")
    );
    assert!(
        plan.form_fields
            .iter()
            .all(|field| field.key != "client_secret"),
        "desktop PKCE token exchange must not require a client secret"
    );
}

#[test]
fn microsoft_callback_rejects_unconfigured_redirect_uri() {
    let code_verifier =
        "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_".to_owned();
    let cases = [
        "https://localhost:53682/auth/microsoft/callback?code=abc&state=state-abc",
        "http://127.0.0.1:53682/?code=abc&state=state-abc",
        "http://localhost:53683/?code=abc&state=state-abc",
        "http://localhost:53682/other?code=abc&state=state-abc",
    ];

    for callback_url in cases {
        let error = plan_microsoft_token_exchange(MicrosoftAuthCallback {
            callback_url: callback_url.to_owned(),
            expected_state: "state-abc".to_owned(),
            code_verifier: code_verifier.clone(),
            client_id: "client-123".to_owned(),
        })
        .expect_err("unconfigured redirect URI should be rejected");

        assert!(error.to_string().contains("configured redirect URI"));
    }
}

#[test]
fn microsoft_callback_rejects_duplicate_sensitive_query_params() {
    let code_verifier =
        "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_".to_owned();
    let cases = [
            (
                "http://localhost:53682/?code=abc&code=def&state=state-abc",
                "duplicate code",
            ),
            (
                "http://localhost:53682/?code=abc&state=state-abc&state=other",
                "duplicate state",
            ),
            (
                "http://localhost:53682/?error=access_denied&error=server_error&state=state-abc",
                "duplicate error",
            ),
            (
                "http://localhost:53682/?error=access_denied&error_description=one&error_description=two&state=state-abc",
                "duplicate error_description",
            ),
        ];

    for (callback_url, expected_message) in cases {
        let error = plan_microsoft_token_exchange(MicrosoftAuthCallback {
            callback_url: callback_url.to_owned(),
            expected_state: "state-abc".to_owned(),
            code_verifier: code_verifier.clone(),
            client_id: "client-123".to_owned(),
        })
        .expect_err("duplicate sensitive OAuth params should be rejected");

        assert!(
            error.to_string().contains(expected_message),
            "{expected_message} should appear in {error}"
        );
    }
}

#[test]
fn microsoft_callback_rejects_control_character_codes() {
    let error = plan_microsoft_token_exchange(MicrosoftAuthCallback {
        callback_url: "http://localhost:53682/?code=abc%0Adef&state=state-abc".to_owned(),
        expected_state: "state-abc".to_owned(),
        code_verifier: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_"
            .to_owned(),
        client_id: "client-123".to_owned(),
    })
    .expect_err("control character OAuth code should be rejected");

    assert!(error.to_string().contains("control characters"));
}

#[test]
fn microsoft_token_exchange_form_preserves_planned_fields() {
    let plan = plan_microsoft_token_exchange(MicrosoftAuthCallback {
        callback_url: "http://localhost:53682/?code=abc&state=state-abc".to_owned(),
        expected_state: "state-abc".to_owned(),
        code_verifier: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_"
            .to_owned(),
        client_id: "client-123".to_owned(),
    })
    .expect("token exchange plan should build");

    validate_microsoft_token_exchange_plan(&plan).expect("plan should validate");
    let form = microsoft_token_exchange_form(&plan);

    assert!(form
        .iter()
        .any(|(key, value)| key == "grant_type" && value == "authorization_code"));
    assert!(form.iter().any(|(key, value)| key == "code_verifier"
        && value == "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_"));
}

#[test]
fn microsoft_token_exchange_plan_rejects_conflicting_renderer_form_fields() {
    let plan = plan_microsoft_token_exchange(MicrosoftAuthCallback {
        callback_url: "http://localhost:53682/?code=abc&state=state-abc".to_owned(),
        expected_state: "state-abc".to_owned(),
        code_verifier: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_"
            .to_owned(),
        client_id: "client-123".to_owned(),
    })
    .expect("token exchange plan should build");

    let mut duplicate_code = plan.clone();
    duplicate_code.form_fields.push(MicrosoftTokenFormField {
        key: "code".to_owned(),
        value: "attacker-code".to_owned(),
    });
    assert!(validate_microsoft_token_exchange_plan(&duplicate_code)
        .expect_err("duplicate code should be rejected")
        .to_string()
        .contains("duplicate code"));

    let mut mismatched_verifier = plan.clone();
    mismatched_verifier
        .form_fields
        .iter_mut()
        .find(|field| field.key == "code_verifier")
        .expect("code_verifier field should exist")
        .value = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-~".to_owned();
    assert!(validate_microsoft_token_exchange_plan(&mismatched_verifier)
        .expect_err("mismatched verifier should be rejected")
        .to_string()
        .contains("code_verifier does not match"));

    let mut unsupported_field = plan.clone();
    unsupported_field.form_fields.push(MicrosoftTokenFormField {
        key: "client_secret".to_owned(),
        value: "not-for-public-clients".to_owned(),
    });
    assert!(validate_microsoft_token_exchange_plan(&unsupported_field)
        .expect_err("unsupported form field should be rejected")
        .to_string()
        .contains("unsupported client_secret field"));

    let mut mismatched_scope = plan.clone();
    mismatched_scope.scopes = vec!["XboxLive.signin".to_owned()];
    assert!(validate_microsoft_token_exchange_plan(&mismatched_scope)
        .expect_err("mismatched top-level scopes should be rejected")
        .to_string()
        .contains("scopes are not supported"));
}

#[test]
fn microsoft_token_exchange_plan_rejects_malformed_renderer_codes() {
    let plan = plan_microsoft_token_exchange(MicrosoftAuthCallback {
        callback_url: "http://localhost:53682/?code=abc&state=state-abc".to_owned(),
        expected_state: "state-abc".to_owned(),
        code_verifier: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_"
            .to_owned(),
        client_id: "client-123".to_owned(),
    })
    .expect("token exchange plan should build");

    let mut control_code = plan.clone();
    control_code.code = "abc\n123".to_owned();
    assert!(validate_microsoft_token_exchange_plan(&control_code)
        .expect_err("control code should be rejected")
        .to_string()
        .contains("control characters"));

    let mut oversized_code = plan;
    oversized_code.code = "a".repeat(4097);
    assert!(validate_microsoft_token_exchange_plan(&oversized_code)
        .expect_err("oversized code should be rejected")
        .to_string()
        .contains("too large"));
}

#[test]
fn microsoft_token_response_parses_success() {
    let tokens = parse_microsoft_token_response(
        200,
        r#"{
              "token_type": "bearer",
              "expires_in": 3600,
              "scope": "XboxLive.signin offline_access",
              "access_token": "ms-access",
              "refresh_token": "ms-refresh",
              "user_id": "user-123"
            }"#,
    )
    .expect("token response should parse");

    assert_eq!(tokens.token_type, "bearer");
    assert_eq!(tokens.expires_in, 3600);
    assert_eq!(
        tokens.scope.as_deref(),
        Some("XboxLive.signin offline_access")
    );
    assert_eq!(tokens.access_token, "ms-access");
    assert_eq!(tokens.refresh_token.as_deref(), Some("ms-refresh"));
    assert_eq!(tokens.user_id.as_deref(), Some("user-123"));
    assert_eq!(tokens.client_id, None);
}

#[test]
fn microsoft_refresh_token_form_uses_stored_client_and_refresh_token() {
    let form = microsoft_refresh_token_form(
        "client-123",
        "refresh-token-123",
        Some("offline_access XboxLive.signin"),
    )
    .expect("refresh form should build");

    assert!(form
        .iter()
        .any(|(key, value)| key == "client_id" && value == "client-123"));
    assert!(form
        .iter()
        .any(|(key, value)| key == "grant_type" && value == "refresh_token"));
    assert!(form
        .iter()
        .any(|(key, value)| key == "refresh_token" && value == "refresh-token-123"));
    assert!(!form.iter().any(|(key, _)| key == "scope"));
}

#[test]
fn microsoft_refresh_token_form_accepts_granted_scope_variants() {
    for scope in [
        None,
        Some(""),
        Some("XboxLive.signin"),
        Some("XboxLive.signin offline_access"),
        Some("xboxlive.signin"),
        Some("XboxLive.signin XboxLive.offline_access"),
        Some("unexpected response scope"),
    ] {
        let form = microsoft_refresh_token_form("client-123", "refresh-token-123", scope)
            .expect("granted response scopes must not prevent refresh");
        assert!(!form.iter().any(|(key, _)| key == "scope"));
    }
}

fn refresh_test_session() -> StoredMinecraftSession {
    StoredMinecraftSession {
        session: MinecraftSession {
            username: "Builder".into(),
            uuid: Uuid::parse_str("12345678-1234-5678-9234-567812345678").unwrap(),
            access_token: "old-minecraft-token".into(),
        },
        account_id: Some("stable-account".into()),
        expires_at_unix_seconds: Some(2_000),
        microsoft_refresh_token: Some("old-refresh".into()),
        microsoft_client_id: Some("client-123".into()),
        microsoft_user_id: Some("ms-user".into()),
        microsoft_scopes: Some("XboxLive.signin XboxLive.offline_access".into()),
        stored_at_unix_seconds: 1_000,
    }
}

fn refresh_test_tokens() -> MicrosoftOAuthTokens {
    MicrosoftOAuthTokens {
        token_type: "bearer".into(),
        expires_in: 3600,
        scope: Some("XboxLive.signin".into()),
        access_token: "new-ms-token".into(),
        refresh_token: Some("rotated-refresh".into()),
        client_id: Some("client-123".into()),
        user_id: None,
    }
}

#[tokio::test]
async fn minecraft_refresh_checkpoints_rotation_before_xsts_failure_and_switch() {
    let root = tempfile::tempdir().unwrap();
    let sp = root.path().join("session.json");
    let ap = root.path().join("accounts.json");
    let original = refresh_test_session();
    save_minecraft_session_to_paths(&sp, &ap, original.clone()).unwrap();
    let result = finish_minecraft_session_refresh(
        original.clone(),
        refresh_test_tokens(),
        |_| async { Err(anyhow!("XSTS unavailable: HTTP 503")) },
        |session| save_minecraft_session_to_paths(&sp, &ap, session),
    )
    .await;
    let error = result.unwrap_err();
    assert!(!microsoft_refresh_requires_sign_in(&error));
    assert!(format!("{error:#}").contains("XSTS unavailable"));
    let checkpoint = load_active_minecraft_session_from_paths(&sp, &ap)
        .unwrap()
        .unwrap();
    assert_eq!(
        checkpoint.microsoft_refresh_token.as_deref(),
        Some("rotated-refresh")
    );
    assert_eq!(
        checkpoint.session.access_token,
        original.session.access_token
    );
    assert_eq!(
        checkpoint.expires_at_unix_seconds,
        original.expires_at_unix_seconds
    );
    assert_eq!(
        load_minecraft_session_from_path(&sp).unwrap(),
        Some(checkpoint.clone())
    );

    let mut other = original;
    other.account_id = Some("other-account".into());
    other.session.uuid = Uuid::new_v4();
    other.session.username = "Other".into();
    save_minecraft_session_to_paths(&sp, &ap, other).unwrap();
    let selected = select_minecraft_account_at_paths(&sp, &ap, "stable-account").unwrap();
    assert_eq!(selected, checkpoint);
    assert_eq!(
        load_minecraft_session_from_path(&sp).unwrap(),
        Some(checkpoint)
    );
}

#[tokio::test]
async fn minecraft_refresh_success_updates_both_stores_and_keeps_stable_identity() {
    let root = tempfile::tempdir().unwrap();
    let sp = root.path().join("session.json");
    let ap = root.path().join("accounts.json");
    let original = refresh_test_session();
    save_minecraft_session_to_paths(&sp, &ap, original.clone()).unwrap();
    let mut renewed = original.clone();
    renewed.session.access_token = "new-minecraft-token".into();
    renewed.expires_at_unix_seconds = Some(99_000);
    renewed.account_id = None;
    renewed.microsoft_refresh_token = None;
    let saved = finish_minecraft_session_refresh(
        original,
        refresh_test_tokens(),
        |_| async { Ok(renewed) },
        |session| save_minecraft_session_to_paths(&sp, &ap, session),
    )
    .await
    .unwrap();
    assert_eq!(saved.session.access_token, "new-minecraft-token");
    assert_eq!(
        saved.microsoft_refresh_token.as_deref(),
        Some("rotated-refresh")
    );
    assert_eq!(saved.microsoft_user_id.as_deref(), Some("ms-user"));
    assert_eq!(saved.account_id.as_deref(), Some("stable-account"));
    assert_eq!(
        load_minecraft_session_from_path(&sp).unwrap(),
        Some(saved.clone())
    );
    assert_eq!(
        load_active_minecraft_session_from_paths(&sp, &ap).unwrap(),
        Some(saved)
    );
    assert_eq!(
        list_minecraft_accounts_from_paths(&sp, &ap).unwrap().len(),
        1
    );
}

#[tokio::test]
async fn minecraft_refresh_keeps_legacy_account_key_when_microsoft_user_id_appears() {
    let root = tempfile::tempdir().unwrap();
    let sp = root.path().join("session.json");
    let ap = root.path().join("accounts.json");
    let mut original = refresh_test_session();
    original.account_id = None;
    original.microsoft_user_id = None;
    save_minecraft_session_to_paths(&sp, &ap, original.clone()).unwrap();
    let old_key = stored_session_account_id(&original);
    let mut tokens = refresh_test_tokens();
    tokens.user_id = Some("newly-reported-ms-user".into());
    let renewed = original.clone();
    let saved = finish_minecraft_session_refresh(
        original,
        tokens,
        |_| async { Ok(renewed) },
        |session| save_minecraft_session_to_paths(&sp, &ap, session),
    )
    .await
    .unwrap();
    assert_eq!(stored_session_account_id(&saved), old_key);
    let accounts = list_minecraft_accounts_from_paths(&sp, &ap).unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].account_id, old_key);
    assert!(accounts[0].active);
}

#[tokio::test]
async fn minecraft_refresh_does_not_call_xbox_if_rotated_credentials_cannot_save() {
    let result = finish_minecraft_session_refresh(
        refresh_test_session(),
        refresh_test_tokens(),
        |_| async { panic!("must save rotated credentials before Xbox") },
        |_| Err(anyhow!("disk full")),
    )
    .await;
    assert!(format!("{:#}", result.unwrap_err()).contains("disk full"));
}

#[tokio::test]
async fn minecraft_refresh_rejects_profile_change_but_keeps_rotated_credentials() {
    let mut writes = Vec::new();
    let mut wrong = refresh_test_session();
    wrong.session.uuid = Uuid::new_v4();
    let result = finish_minecraft_session_refresh(
        refresh_test_session(),
        refresh_test_tokens(),
        |_| async { Ok(wrong) },
        |session| {
            writes.push(session.clone());
            Ok(session)
        },
    )
    .await;
    assert!(result.unwrap_err().to_string().contains("does not match"));
    assert_eq!(writes.len(), 1);
    assert_eq!(
        writes[0].microsoft_refresh_token.as_deref(),
        Some("rotated-refresh")
    );
}

#[tokio::test]
async fn microsoft_refresh_legacy_session_without_credentials_requires_sign_in() {
    let mut stored = refresh_test_session();
    stored.microsoft_refresh_token = None;
    stored.microsoft_client_id = None;
    validate_stored_minecraft_session(&stored).unwrap();
    let error = refresh_tokens_for_session(&stored)
        .await
        .unwrap_err()
        .context("refreshing saved session");
    assert!(microsoft_refresh_requires_sign_in(&error));
}

#[test]
fn microsoft_refresh_only_rejected_grants_require_sign_in() {
    for (status, code, expected) in [
        (400, "invalid_grant", true),
        (400, "invalid_scope", false),
        (400, "invalid_client", false),
        (429, "slow_down", false),
        (503, "temporarily_unavailable", false),
    ] {
        let error = parse_microsoft_token_response(
            status,
            &serde_json::json!({"error": code, "error_description": "details"}).to_string(),
        )
        .unwrap_err()
        .context("refreshing saved session");
        assert_eq!(microsoft_refresh_requires_sign_in(&error), expected);
        assert!(format!("{error:#}").contains(code));
    }
    assert!(!microsoft_refresh_requires_sign_in(&anyhow!(
        "Xbox failed: invalid_grant"
    )));
    assert!(!microsoft_refresh_requires_sign_in(&anyhow!(
        "network timed out"
    )));
}

#[tokio::test]
async fn auth_http_client_times_out_slow_auth_endpoints() {
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").expect("test server should bind");
    let address = listener
        .local_addr()
        .expect("test server should expose local address");
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("test server should accept");
        let mut buffer = [0_u8; 1024];
        let _ = stream.read(&mut buffer);
        thread::sleep(Duration::from_millis(250));
        let _ = stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
    });

    let client =
        auth_http_client_with_timeout(Duration::from_millis(50)).expect("auth client should build");
    let error = client
        .get(format!("http://{address}/auth"))
        .send()
        .await
        .expect_err("slow auth endpoint should time out");
    server.join().expect("test server should finish");

    assert!(error.is_timeout(), "expected timeout error, got {error}");
}

#[test]
fn stored_session_preserves_microsoft_refresh_metadata() {
    let token = MinecraftServicesToken {
        token_type: "Bearer".to_owned(),
        expires_in: 86_400,
        access_token: "mc-access".to_owned(),
        username: Some("auth-uuid".to_owned()),
    };
    let entitlements = MinecraftEntitlements {
        owns_minecraft: true,
        items: vec![MinecraftEntitlementItem {
            name: "game_minecraft".to_owned(),
            signature: None,
        }],
    };
    let profile = MinecraftProfile {
        id: Uuid::parse_str("12345678-1234-5678-9234-567812345678").expect("uuid fixture"),
        name: "Builder".to_owned(),
    };
    let microsoft_tokens = MicrosoftOAuthTokens {
        token_type: "bearer".to_owned(),
        expires_in: 3600,
        scope: Some("XboxLive.signin offline_access".to_owned()),
        access_token: "ms-access".to_owned(),
        refresh_token: Some("ms-refresh".to_owned()),
        client_id: Some("client-123".to_owned()),
        user_id: Some("user-123".to_owned()),
    };

    let session = build_stored_minecraft_session_from_auth(&token, &entitlements, &profile, 1_000)
        .map(|session| stored_session_with_microsoft_refresh_metadata(session, &microsoft_tokens))
        .expect("session should build");

    assert_eq!(
        session.microsoft_refresh_token.as_deref(),
        Some("ms-refresh")
    );
    assert_eq!(session.microsoft_client_id.as_deref(), Some("client-123"));
    assert_eq!(session.microsoft_user_id.as_deref(), Some("user-123"));
    assert_eq!(
        session.microsoft_scopes.as_deref(),
        Some("XboxLive.signin offline_access")
    );
    validate_stored_minecraft_session(&session).expect("session should validate");
}

#[test]
fn stored_session_refresh_metadata_merge_keeps_existing_optional_fields() {
    let existing = StoredMinecraftSession {
        session: MinecraftSession {
            username: "Builder".to_owned(),
            uuid: Uuid::parse_str("12345678-1234-5678-9234-567812345678").expect("uuid fixture"),
            access_token: "mc-access".to_owned(),
        },
        account_id: Some("account-1".to_owned()),
        expires_at_unix_seconds: Some(2_000),
        microsoft_refresh_token: Some("old-refresh".to_owned()),
        microsoft_client_id: Some("client-123".to_owned()),
        microsoft_user_id: Some("user-123".to_owned()),
        microsoft_scopes: Some("XboxLive.signin offline_access".to_owned()),
        stored_at_unix_seconds: 1_000,
    };
    let tokens = MicrosoftOAuthTokens {
        token_type: "bearer".to_owned(),
        expires_in: 3600,
        scope: None,
        access_token: "ms-access".to_owned(),
        refresh_token: Some("new-refresh".to_owned()),
        client_id: Some("client-456".to_owned()),
        user_id: None,
    };

    let merged = stored_session_with_microsoft_refresh_metadata(existing, &tokens);

    assert_eq!(
        merged.microsoft_refresh_token.as_deref(),
        Some("new-refresh")
    );
    assert_eq!(merged.microsoft_client_id.as_deref(), Some("client-456"));
    assert_eq!(merged.microsoft_user_id.as_deref(), Some("user-123"));
    assert_eq!(
        merged.microsoft_scopes.as_deref(),
        Some("XboxLive.signin offline_access")
    );
}

#[test]
fn microsoft_token_response_rejects_error_body() {
    let error = parse_microsoft_token_response(
        400,
        r#"{
              "error": "invalid_grant",
              "error_description": "The provided authorization code is invalid."
            }"#,
    )
    .expect_err("error body should be rejected");

    assert!(error.to_string().contains("invalid_grant"));
}

#[test]
fn microsoft_token_response_rejects_missing_access_token() {
    assert!(parse_microsoft_token_response(
        200,
        r#"{
              "token_type": "bearer",
              "expires_in": 3600,
              "access_token": ""
            }"#,
    )
    .is_err());
}

#[test]
fn xbox_live_auth_payload_uses_rps_ticket() {
    let payload = serde_json::to_value(xbox_live_auth_payload("ms-access"))
        .expect("payload should serialize");

    assert_eq!(payload["Properties"]["AuthMethod"], "RPS");
    assert_eq!(payload["Properties"]["SiteName"], "user.auth.xboxlive.com");
    assert_eq!(payload["Properties"]["RpsTicket"], "d=ms-access");
    assert_eq!(payload["RelyingParty"], "http://auth.xboxlive.com");
    assert_eq!(payload["TokenType"], "JWT");
}

#[test]
fn xsts_authorize_payload_targets_minecraft_services() {
    let payload = serde_json::to_value(xsts_authorize_payload("xbl-token"))
        .expect("payload should serialize");

    assert_eq!(payload["Properties"]["SandboxId"], "RETAIL");
    assert_eq!(payload["Properties"]["UserTokens"][0], "xbl-token");
    assert_eq!(payload["RelyingParty"], "rp://api.minecraftservices.com/");
    assert_eq!(payload["TokenType"], "JWT");
}

#[test]
fn minecraft_login_payload_uses_xbl_identity_token_format() {
    let token = XboxLiveAuthToken {
        token: "xsts-token".to_owned(),
        user_hash: "userhash".to_owned(),
        expires_at: None,
    };
    let payload = serde_json::to_value(minecraft_login_with_xbox_payload(&token))
        .expect("payload should serialize");

    assert_eq!(payload["identityToken"], "XBL3.0 x=userhash;xsts-token");
}

#[test]
fn xbox_live_token_response_parses_user_hash() {
    let token = parse_xbox_live_token_response(
        200,
        r#"{
              "IssueInstant": "2026-06-25T12:00:00Z",
              "NotAfter": "2026-06-26T12:00:00Z",
              "Token": "xbl-token",
              "DisplayClaims": {
                "xui": [{ "uhs": "userhash" }]
              }
            }"#,
    )
    .expect("Xbox token response should parse");

    assert_eq!(token.token, "xbl-token");
    assert_eq!(token.user_hash, "userhash");
    assert_eq!(token.expires_at.as_deref(), Some("2026-06-26T12:00:00Z"));
}

#[test]
fn xbox_live_token_response_rejects_missing_user_hash() {
    assert!(parse_xbox_live_token_response(
        200,
        r#"{
              "Token": "xbl-token",
              "DisplayClaims": { "xui": [] }
            }"#,
    )
    .is_err());
}

#[test]
fn minecraft_services_token_response_parses_success() {
    let token = parse_minecraft_services_token_response(
        200,
        r#"{
              "username": "auth-uuid",
              "roles": [],
              "access_token": "mc-access",
              "token_type": "Bearer",
              "expires_in": 86400
            }"#,
    )
    .expect("Minecraft Services token should parse");

    assert_eq!(token.token_type, "Bearer");
    assert_eq!(token.access_token, "mc-access");
    assert_eq!(token.expires_in, 86400);
    assert_eq!(token.username.as_deref(), Some("auth-uuid"));
}

#[test]
fn minecraft_entitlements_response_detects_ownership() {
    let entitlements = parse_minecraft_entitlements_response(
        200,
        r#"{
              "items": [
                { "name": "product_minecraft", "signature": "abc" },
                { "name": "game_minecraft", "signature": "def" }
              ],
              "signature": "root",
              "keyId": "1"
            }"#,
    )
    .expect("entitlements should parse");

    assert!(entitlements.owns_minecraft);
    assert_eq!(entitlements.items.len(), 2);
}

#[test]
fn minecraft_profile_response_parses_simple_uuid() {
    let profile = parse_minecraft_profile_response(
        200,
        r#"{
              "id": "12345678123456789234567812345678",
              "name": "Builder"
            }"#,
    )
    .expect("profile should parse");

    assert_eq!(profile.name, "Builder");
    assert_eq!(
        profile.id,
        Uuid::parse_str("12345678-1234-5678-9234-567812345678").expect("uuid fixture")
    );
}

#[test]
fn minecraft_profile_response_rejects_invalid_names() {
    assert!(parse_minecraft_profile_response(
        200,
        r#"{
              "id": "12345678123456789234567812345678",
              "name": "bad name"
            }"#,
    )
    .is_err());
}

#[test]
fn stored_minecraft_session_builds_from_authenticated_profile() {
    let token = MinecraftServicesToken {
        token_type: "Bearer".to_owned(),
        expires_in: 86_400,
        access_token: "mc-access".to_owned(),
        username: Some("auth-account-id".to_owned()),
    };
    let entitlements = MinecraftEntitlements {
        owns_minecraft: true,
        items: vec![MinecraftEntitlementItem {
            name: "game_minecraft".to_owned(),
            signature: Some("sig".to_owned()),
        }],
    };
    let profile = MinecraftProfile {
        id: Uuid::parse_str("12345678-1234-5678-9234-567812345678").expect("uuid fixture"),
        name: "Builder".to_owned(),
    };

    let session = build_stored_minecraft_session_from_auth(&token, &entitlements, &profile, 1_000)
        .expect("session should build");

    assert_eq!(session.session.username, "Builder");
    assert_eq!(session.session.uuid, profile.id);
    assert_eq!(session.session.access_token, "mc-access");
    assert_eq!(session.account_id.as_deref(), Some("auth-account-id"));
    assert_eq!(session.stored_at_unix_seconds, 1_000);
    assert_eq!(session.expires_at_unix_seconds, Some(87_400));
}

#[test]
fn authenticated_minecraft_session_persists_to_json() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let path = root.path().join("minecraft-session.json");
    let token = MinecraftServicesToken {
        token_type: "Bearer".to_owned(),
        expires_in: 86_400,
        access_token: "mc-access".to_owned(),
        username: Some("auth-account-id".to_owned()),
    };
    let entitlements = MinecraftEntitlements {
        owns_minecraft: true,
        items: vec![MinecraftEntitlementItem {
            name: "game_minecraft".to_owned(),
            signature: Some("sig".to_owned()),
        }],
    };
    let profile = MinecraftProfile {
        id: Uuid::parse_str("12345678-1234-5678-9234-567812345678").expect("uuid fixture"),
        name: "Builder".to_owned(),
    };

    let saved =
        save_authenticated_minecraft_session_to_path(&path, &token, &entitlements, &profile, 1_000)
            .expect("session should persist");
    let loaded = load_minecraft_session_from_path(&path)
        .expect("session should load")
        .expect("session should exist");

    assert_eq!(saved, loaded);
    assert_eq!(loaded.session.username, "Builder");
    assert_eq!(loaded.session.uuid, profile.id);
    assert_eq!(loaded.session.access_token, "mc-access");
    assert_eq!(loaded.account_id.as_deref(), Some("auth-account-id"));
    assert_eq!(loaded.stored_at_unix_seconds, 1_000);
    assert_eq!(loaded.expires_at_unix_seconds, Some(87_400));
}

#[test]
fn authenticated_minecraft_session_does_not_persist_without_entitlement() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let path = root.path().join("minecraft-session.json");
    let token = MinecraftServicesToken {
        token_type: "Bearer".to_owned(),
        expires_in: 86_400,
        access_token: "mc-access".to_owned(),
        username: Some("auth-account-id".to_owned()),
    };
    let entitlements = MinecraftEntitlements {
        owns_minecraft: false,
        items: Vec::new(),
    };
    let profile = MinecraftProfile {
        id: Uuid::parse_str("12345678-1234-5678-9234-567812345678").expect("uuid fixture"),
        name: "Builder".to_owned(),
    };

    assert!(save_authenticated_minecraft_session_to_path(
        &path,
        &token,
        &entitlements,
        &profile,
        1_000,
    )
    .is_err());
    assert!(!path.exists());
}

#[test]
fn stored_minecraft_session_rejects_missing_entitlement() {
    let token = MinecraftServicesToken {
        token_type: "Bearer".to_owned(),
        expires_in: 86_400,
        access_token: "mc-access".to_owned(),
        username: Some("auth-account-id".to_owned()),
    };
    let entitlements = MinecraftEntitlements {
        owns_minecraft: false,
        items: Vec::new(),
    };
    let profile = MinecraftProfile {
        id: Uuid::parse_str("12345678-1234-5678-9234-567812345678").expect("uuid fixture"),
        name: "Builder".to_owned(),
    };

    assert!(
        build_stored_minecraft_session_from_auth(&token, &entitlements, &profile, 1_000).is_err()
    );
}

#[test]
fn stored_minecraft_session_rejects_invalid_minecraft_token() {
    let token = MinecraftServicesToken {
        token_type: "Bearer".to_owned(),
        expires_in: 0,
        access_token: "mc-access".to_owned(),
        username: Some("auth-account-id".to_owned()),
    };
    let entitlements = MinecraftEntitlements {
        owns_minecraft: true,
        items: Vec::new(),
    };
    let profile = MinecraftProfile {
        id: Uuid::parse_str("12345678-1234-5678-9234-567812345678").expect("uuid fixture"),
        name: "Builder".to_owned(),
    };

    assert!(
        build_stored_minecraft_session_from_auth(&token, &entitlements, &profile, 1_000).is_err()
    );
}

#[test]
fn microsoft_callback_rejects_state_mismatch_and_oauth_errors() {
    assert!(plan_microsoft_token_exchange(MicrosoftAuthCallback {
        callback_url: "http://localhost:53682/?code=abc&state=wrong".to_owned(),
        expected_state: "state-abc".to_owned(),
        code_verifier: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_"
            .to_owned(),
        client_id: "client-123".to_owned(),
    })
    .is_err());
    assert!(plan_microsoft_token_exchange(MicrosoftAuthCallback {
            callback_url: "http://localhost:53682/?error=access_denied&error_description=User+cancelled&state=state-abc".to_owned(),
            expected_state: "state-abc".to_owned(),
            code_verifier: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_".to_owned(),
            client_id: "client-123".to_owned(),
        })
        .is_err());
    assert!(plan_microsoft_token_exchange(MicrosoftAuthCallback {
        callback_url: "http://localhost:53682/?state=state-abc".to_owned(),
        expected_state: "state-abc".to_owned(),
        code_verifier: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_"
            .to_owned(),
        client_id: "client-123".to_owned(),
    })
    .is_err());
    assert!(plan_microsoft_token_exchange(MicrosoftAuthCallback {
        callback_url: "http://localhost:53682/?code=abc&state=state-abc".to_owned(),
        expected_state: "state-abc".to_owned(),
        code_verifier: "short".to_owned(),
        client_id: "client-123".to_owned(),
    })
    .is_err());
}
