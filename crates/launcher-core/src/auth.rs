#[cfg(test)]
use crate::accounts::save_minecraft_session_to_path;
use crate::{
    accounts::stored_session_account_id, current_unix_seconds, load_minecraft_session, receipt,
    save_minecraft_session, trimmed_optional, validate_http_download_url,
};
use anyhow::{anyhow, ensure, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared::{
    ActionReceipt, LauncherAction, MicrosoftAuthCallback, MicrosoftAuthStart, MicrosoftOAuthTokens,
    MicrosoftTokenExchangePlan, MicrosoftTokenFormField, MinecraftEntitlementItem,
    MinecraftEntitlements, MinecraftProfile, MinecraftServicesToken, MinecraftSession,
    StoredMinecraftSession, XboxLiveAuthToken,
};
#[cfg(test)]
use std::path::Path;
use std::{sync::OnceLock, time::Duration};
use uuid::Uuid;

const MICROSOFT_AUTHORIZE_URL: &str = "https://login.live.com/oauth20_authorize.srf";
const MICROSOFT_TOKEN_URL: &str = "https://login.live.com/oauth20_token.srf";
const MICROSOFT_REDIRECT_URI: &str = "http://localhost:53682/";
const MICROSOFT_AUTH_SCOPES: &[&str] = &["XboxLive.signin", "offline_access"];
const XBOX_LIVE_AUTH_URL: &str = "https://user.auth.xboxlive.com/user/authenticate";
const XBOX_XSTS_AUTH_URL: &str = "https://xsts.auth.xboxlive.com/xsts/authorize";
const MINECRAFT_LOGIN_WITH_XBOX_URL: &str =
    "https://api.minecraftservices.com/authentication/login_with_xbox";
const MINECRAFT_ENTITLEMENTS_URL: &str = "https://api.minecraftservices.com/entitlements/mcstore";
const MINECRAFT_PROFILE_URL: &str = "https://api.minecraftservices.com/minecraft/profile";

const AUTH_HTTP_TIMEOUT: Duration = Duration::from_secs(30);

static AUTH_HTTP_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

fn auth_http_client() -> &'static reqwest::Client {
    AUTH_HTTP_CLIENT.get_or_init(|| {
        auth_http_client_with_timeout(AUTH_HTTP_TIMEOUT)
            .expect("auth HTTP client configuration should be valid")
    })
}

fn auth_http_client_with_timeout(timeout: Duration) -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder().timeout(timeout).build()?)
}

pub fn start_microsoft_login() -> Result<ActionReceipt> {
    Ok(receipt(
        LauncherAction::MicrosoftLogin,
        None,
        "Microsoft login flow will open in the native shell.",
    ))
}

pub fn start_microsoft_auth_flow(client_id: &str) -> Result<MicrosoftAuthStart> {
    let client_id = client_id.trim();
    ensure!(
        !client_id.is_empty(),
        "Microsoft OAuth client id is required"
    );
    ensure!(
        client_id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-'),
        "Microsoft OAuth client id contains unsupported characters"
    );
    let state = Uuid::new_v4().simple().to_string();
    let code_verifier = new_pkce_code_verifier();
    Ok(build_microsoft_auth_start(
        client_id,
        MICROSOFT_REDIRECT_URI,
        MICROSOFT_AUTH_SCOPES,
        &state,
        &code_verifier,
    ))
}

fn build_microsoft_auth_start(
    client_id: &str,
    redirect_uri: &str,
    scopes: &[&str],
    state: &str,
    code_verifier: &str,
) -> MicrosoftAuthStart {
    let scope = scopes.join(" ");
    let code_challenge = pkce_code_challenge(code_verifier);
    let auth_url = format!(
        "{MICROSOFT_AUTHORIZE_URL}?client_id={}&response_type=code&redirect_uri={}&scope={}&state={}&code_challenge={}&code_challenge_method=S256",
        percent_encode_query_component(client_id),
        percent_encode_query_component(redirect_uri),
        percent_encode_query_component(&scope),
        percent_encode_query_component(state),
        percent_encode_query_component(&code_challenge),
    );
    MicrosoftAuthStart {
        auth_url,
        state: state.to_owned(),
        code_verifier: code_verifier.to_owned(),
        code_challenge,
        client_id: client_id.to_owned(),
        redirect_uri: redirect_uri.to_owned(),
        scopes: scopes.iter().map(|scope| (*scope).to_owned()).collect(),
    }
}

#[derive(Debug, thiserror::Error)]
#[error("Microsoft sign-in was cancelled.")]
pub struct MicrosoftSignInCancelled;

pub fn plan_microsoft_token_exchange(
    callback: MicrosoftAuthCallback,
) -> Result<MicrosoftTokenExchangePlan> {
    let expected_state = callback.expected_state.trim();
    let client_id = callback.client_id.trim();
    let code_verifier = callback.code_verifier.trim();
    ensure!(
        !expected_state.is_empty(),
        "expected OAuth state is required"
    );
    ensure!(
        !callback.callback_url.trim().is_empty(),
        "Microsoft OAuth callback URL is required"
    );
    ensure!(
        !client_id.is_empty(),
        "Microsoft OAuth client id is required"
    );
    ensure_pkce_code_verifier(code_verifier)?;
    ensure!(
        client_id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-'),
        "Microsoft OAuth client id contains unsupported characters"
    );
    ensure_microsoft_callback_redirect_uri(&callback.callback_url)?;
    let params = parse_query_params(&callback.callback_url)?;
    let state = query_param_unique(&params, "state")?
        .ok_or_else(|| anyhow!("Microsoft OAuth callback is missing state"))?;
    let state = percent_decode_query_component(state)?;
    ensure!(state == expected_state, "Microsoft OAuth state mismatch");
    if let Some(error) = query_param_unique(&params, "error")? {
        let description = query_param_unique(&params, "error_description")?
            .map(percent_decode_query_component)
            .transpose()?
            .unwrap_or_default();
        let error = percent_decode_query_component(error)?;
        if error == "access_denied" {
            ensure!(
                query_param_unique(&params, "code")?.is_none(),
                "Conflicting OAuth callback fields"
            );
            return Err(MicrosoftSignInCancelled.into());
        }
        if description.is_empty() {
            return Err(anyhow!("Microsoft OAuth failed: {error}"));
        }
        return Err(anyhow!("Microsoft OAuth failed: {error}: {description}"));
    }
    let code = query_param_unique(&params, "code")?
        .ok_or_else(|| anyhow!("Microsoft OAuth callback is missing code"))?;
    let code = percent_decode_query_component(code)?;
    ensure!(!code.trim().is_empty(), "Microsoft OAuth code is required");
    ensure!(code.len() <= 4096, "Microsoft OAuth code is too large");
    ensure!(
        !code.chars().any(char::is_control),
        "Microsoft OAuth code cannot contain control characters"
    );
    let scopes = MICROSOFT_AUTH_SCOPES
        .iter()
        .map(|scope| (*scope).to_owned())
        .collect::<Vec<_>>();
    let form_fields = vec![
        MicrosoftTokenFormField {
            key: "client_id".to_owned(),
            value: client_id.to_owned(),
        },
        MicrosoftTokenFormField {
            key: "code".to_owned(),
            value: code.clone(),
        },
        MicrosoftTokenFormField {
            key: "grant_type".to_owned(),
            value: "authorization_code".to_owned(),
        },
        MicrosoftTokenFormField {
            key: "redirect_uri".to_owned(),
            value: MICROSOFT_REDIRECT_URI.to_owned(),
        },
        MicrosoftTokenFormField {
            key: "code_verifier".to_owned(),
            value: code_verifier.to_owned(),
        },
        MicrosoftTokenFormField {
            key: "scope".to_owned(),
            value: MICROSOFT_AUTH_SCOPES.join(" "),
        },
    ];

    Ok(MicrosoftTokenExchangePlan {
        token_url: MICROSOFT_TOKEN_URL.to_owned(),
        method: "POST".to_owned(),
        client_id: client_id.to_owned(),
        redirect_uri: MICROSOFT_REDIRECT_URI.to_owned(),
        code,
        code_verifier: code_verifier.to_owned(),
        scopes,
        form_fields,
        next_step: "Exchange the Microsoft authorization code for a Microsoft access token."
            .to_owned(),
    })
}

pub async fn exchange_microsoft_authorization_code(
    plan: MicrosoftTokenExchangePlan,
) -> Result<MicrosoftOAuthTokens> {
    validate_microsoft_token_exchange_plan(&plan)?;
    let form = microsoft_token_exchange_form(&plan);
    let response = auth_http_client()
        .post(plan.token_url.trim())
        .form(&form)
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    let mut tokens = parse_microsoft_token_response(status, &body)?;
    tokens.client_id = Some(plan.client_id.trim().to_owned());
    Ok(tokens)
}

fn validate_microsoft_token_exchange_plan(plan: &MicrosoftTokenExchangePlan) -> Result<()> {
    ensure!(
        plan.method == "POST",
        "Microsoft token exchange must use POST"
    );
    ensure!(
        plan.token_url.trim() == MICROSOFT_TOKEN_URL,
        "Microsoft token exchange URL is not supported"
    );
    validate_http_download_url(&plan.token_url)?;
    ensure!(
        !plan.client_id.trim().is_empty(),
        "Microsoft OAuth client id is required"
    );
    ensure!(
        plan.client_id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-'),
        "Microsoft OAuth client id contains unsupported characters"
    );
    ensure!(
        !plan.code.trim().is_empty(),
        "Microsoft OAuth code is required"
    );
    ensure!(plan.code.len() <= 4096, "Microsoft OAuth code is too large");
    ensure!(
        !plan.code.chars().any(char::is_control),
        "Microsoft OAuth code cannot contain control characters"
    );
    ensure_pkce_code_verifier(plan.code_verifier.trim())?;
    ensure!(
        plan.redirect_uri == MICROSOFT_REDIRECT_URI,
        "Microsoft OAuth redirect URI is not supported"
    );
    let expected_scopes = MICROSOFT_AUTH_SCOPES
        .iter()
        .map(|scope| (*scope).to_owned())
        .collect::<Vec<_>>();
    ensure!(
        plan.scopes == expected_scopes,
        "Microsoft OAuth scopes are not supported"
    );
    for field in &plan.form_fields {
        ensure!(
            [
                "client_id",
                "code",
                "grant_type",
                "redirect_uri",
                "code_verifier",
                "scope",
            ]
            .contains(&field.key.as_str()),
            "Microsoft token exchange form contains unsupported {} field",
            field.key
        );
    }
    for required_key in [
        "client_id",
        "code",
        "grant_type",
        "redirect_uri",
        "code_verifier",
        "scope",
    ] {
        let _ = microsoft_token_exchange_form_field(plan, required_key)?;
    }
    ensure!(
        microsoft_token_exchange_form_field(plan, "client_id")? == plan.client_id,
        "Microsoft token exchange form client_id does not match the planned client id"
    );
    ensure!(
        microsoft_token_exchange_form_field(plan, "code")? == plan.code,
        "Microsoft token exchange form code does not match the planned code"
    );
    ensure!(
        microsoft_token_exchange_form_field(plan, "grant_type")? == "authorization_code",
        "Microsoft token exchange form grant_type is not supported"
    );
    ensure!(
        microsoft_token_exchange_form_field(plan, "redirect_uri")? == MICROSOFT_REDIRECT_URI,
        "Microsoft token exchange form redirect_uri is not supported"
    );
    ensure!(
        microsoft_token_exchange_form_field(plan, "code_verifier")? == plan.code_verifier,
        "Microsoft token exchange form code_verifier does not match the planned verifier"
    );
    ensure!(
        microsoft_token_exchange_form_field(plan, "scope")? == MICROSOFT_AUTH_SCOPES.join(" "),
        "Microsoft token exchange form scope is not supported"
    );
    Ok(())
}

fn microsoft_token_exchange_form_field<'a>(
    plan: &'a MicrosoftTokenExchangePlan,
    key: &str,
) -> Result<&'a str> {
    let mut matches = plan
        .form_fields
        .iter()
        .filter(|field| field.key == key)
        .map(|field| field.value.as_str());
    let value = matches
        .next()
        .ok_or_else(|| anyhow!("Microsoft token exchange form is missing {key}"))?;
    ensure!(
        matches.next().is_none(),
        "Microsoft token exchange form contains duplicate {key} fields"
    );
    Ok(value)
}

fn microsoft_token_exchange_form(plan: &MicrosoftTokenExchangePlan) -> Vec<(String, String)> {
    plan.form_fields
        .iter()
        .map(|field| (field.key.clone(), field.value.clone()))
        .collect()
}

#[derive(Debug)]
struct MicrosoftTokenExchangeError {
    code: String,
    description: Option<String>,
}

impl std::fmt::Display for MicrosoftTokenExchangeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Microsoft token exchange failed: {}", self.code)?;
        if let Some(description) = &self.description {
            write!(f, ": {description}")?;
        }
        Ok(())
    }
}

impl std::error::Error for MicrosoftTokenExchangeError {}

#[derive(Debug, thiserror::Error)]
#[error("stored Minecraft session does not include a Microsoft {0}")]
struct MissingRefreshCredential(&'static str);

/// Retrying cannot restore missing credentials or a rejected grant. Network
/// failures and later Xbox/XSTS failures can still be retried.
pub fn microsoft_refresh_requires_sign_in(error: &anyhow::Error) -> bool {
    error.is::<MissingRefreshCredential>()
        || error
            .downcast_ref::<MicrosoftTokenExchangeError>()
            .is_some_and(|error| error.code == "invalid_grant")
}

fn parse_microsoft_token_response(status: u16, body: &str) -> Result<MicrosoftOAuthTokens> {
    if !(200..300).contains(&status) {
        let error = serde_json::from_str::<MicrosoftOAuthErrorResponse>(body).ok();
        if let Some(error) = error {
            return Err(MicrosoftTokenExchangeError {
                code: error.error,
                description: error.error_description.filter(|value| !value.is_empty()),
            }
            .into());
        }
        return Err(anyhow!(
            "Microsoft token exchange failed with HTTP status {status}"
        ));
    }

    let response = serde_json::from_str::<MicrosoftOAuthTokenResponse>(body)?;
    ensure!(
        response.token_type.eq_ignore_ascii_case("bearer"),
        "Microsoft token response token type is unsupported"
    );
    ensure!(
        !response.access_token.trim().is_empty(),
        "Microsoft token response is missing an access token"
    );
    ensure!(
        response.expires_in > 0,
        "Microsoft token response expiration is invalid"
    );

    Ok(MicrosoftOAuthTokens {
        token_type: response.token_type,
        expires_in: response.expires_in,
        scope: response.scope,
        access_token: response.access_token,
        refresh_token: response.refresh_token,
        client_id: None,
        user_id: response.user_id,
    })
}

pub async fn refresh_microsoft_oauth_tokens(
    client_id: &str,
    refresh_token: &str,
    scopes: Option<&str>,
) -> Result<MicrosoftOAuthTokens> {
    let form = microsoft_refresh_token_form(client_id, refresh_token, scopes)?;
    let response = auth_http_client()
        .post(MICROSOFT_TOKEN_URL)
        .form(&form)
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    let mut tokens = parse_microsoft_token_response(status, &body)?;
    tokens.client_id = Some(client_id.trim().to_owned());
    if tokens.refresh_token.is_none() {
        tokens.refresh_token = Some(refresh_token.trim().to_owned());
    }
    Ok(tokens)
}

fn microsoft_refresh_token_form(
    client_id: &str,
    refresh_token: &str,
    _granted_scopes: Option<&str>,
) -> Result<Vec<(String, String)>> {
    let client_id = client_id.trim();
    let refresh_token = refresh_token.trim();
    ensure!(
        !client_id.is_empty(),
        "Microsoft OAuth client id is required"
    );
    ensure!(
        client_id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-'),
        "Microsoft OAuth client id contains unsupported characters"
    );
    ensure!(
        !refresh_token.is_empty(),
        "Microsoft refresh token is required"
    );
    ensure!(
        !refresh_token.chars().any(char::is_whitespace),
        "Microsoft refresh token cannot contain whitespace"
    );

    // The response contains granted scopes, not the original authorization
    // request. Microsoft can omit offline_access (or change casing) here.
    // Omitting scope refreshes the original grant without requesting new rights.
    Ok(vec![
        ("client_id".to_owned(), client_id.to_owned()),
        ("grant_type".to_owned(), "refresh_token".to_owned()),
        ("refresh_token".to_owned(), refresh_token.to_owned()),
        ("redirect_uri".to_owned(), MICROSOFT_REDIRECT_URI.to_owned()),
    ])
}

#[derive(Debug, Deserialize)]
struct MicrosoftOAuthTokenResponse {
    token_type: String,
    expires_in: u64,
    #[serde(default)]
    scope: Option<String>,
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    user_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct MicrosoftOAuthErrorResponse {
    error: String,
    #[serde(default)]
    error_description: Option<String>,
}

pub async fn authenticate_with_xbox_live(
    tokens: &MicrosoftOAuthTokens,
) -> Result<XboxLiveAuthToken> {
    ensure!(
        !tokens.access_token.trim().is_empty(),
        "Microsoft access token is required"
    );
    let payload = xbox_live_auth_payload(&tokens.access_token);
    let response = auth_http_client()
        .post(XBOX_LIVE_AUTH_URL)
        .header("accept", "application/json")
        .json(&payload)
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    parse_xbox_live_token_response(status, &body)
}

pub async fn authorize_xsts_for_minecraft(
    xbox_token: &XboxLiveAuthToken,
) -> Result<XboxLiveAuthToken> {
    validate_xbox_live_token(xbox_token)?;
    let payload = xsts_authorize_payload(&xbox_token.token);
    let response = auth_http_client()
        .post(XBOX_XSTS_AUTH_URL)
        .header("accept", "application/json")
        .json(&payload)
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    parse_xbox_live_token_response(status, &body)
}

pub async fn login_minecraft_with_xbox(
    xsts_token: &XboxLiveAuthToken,
) -> Result<MinecraftServicesToken> {
    validate_xbox_live_token(xsts_token)?;
    let payload = minecraft_login_with_xbox_payload(xsts_token);
    let response = auth_http_client()
        .post(MINECRAFT_LOGIN_WITH_XBOX_URL)
        .header("accept", "application/json")
        .json(&payload)
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    parse_minecraft_services_token_response(status, &body)
}

pub async fn fetch_minecraft_entitlements(
    token: &MinecraftServicesToken,
) -> Result<MinecraftEntitlements> {
    validate_minecraft_services_token(token)?;
    let response = auth_http_client()
        .get(MINECRAFT_ENTITLEMENTS_URL)
        .bearer_auth(token.access_token.trim())
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    parse_minecraft_entitlements_response(status, &body)
}

pub async fn fetch_minecraft_profile(token: &MinecraftServicesToken) -> Result<MinecraftProfile> {
    validate_minecraft_services_token(token)?;
    let response = auth_http_client()
        .get(MINECRAFT_PROFILE_URL)
        .bearer_auth(token.access_token.trim())
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    parse_minecraft_profile_response(status, &body)
}

pub async fn authenticate_minecraft_session(
    tokens: &MicrosoftOAuthTokens,
) -> Result<StoredMinecraftSession> {
    let xbox_token = authenticate_with_xbox_live(tokens)
        .await
        .context("Xbox Live authentication")?;
    let xsts_token = authorize_xsts_for_minecraft(&xbox_token)
        .await
        .context("Xbox XSTS authorization")?;
    let minecraft_token = login_minecraft_with_xbox(&xsts_token)
        .await
        .context("Minecraft token exchange")?;
    let entitlements = fetch_minecraft_entitlements(&minecraft_token)
        .await
        .context("Minecraft entitlements")?;
    let profile = fetch_minecraft_profile(&minecraft_token)
        .await
        .context("Minecraft profile")?;
    build_stored_minecraft_session_from_auth(
        &minecraft_token,
        &entitlements,
        &profile,
        current_unix_seconds(),
    )
    .map(|session| stored_session_with_microsoft_refresh_metadata(session, tokens))
}

pub async fn authenticate_and_save_minecraft_session(
    tokens: &MicrosoftOAuthTokens,
) -> Result<StoredMinecraftSession> {
    let session = authenticate_minecraft_session(tokens).await?;
    save_minecraft_session(session)
}

async fn refresh_tokens_for_session(
    stored: &StoredMinecraftSession,
) -> Result<MicrosoftOAuthTokens> {
    let refresh_token = stored
        .microsoft_refresh_token
        .as_deref()
        .ok_or(MissingRefreshCredential("refresh token"))?;
    let client_id = stored
        .microsoft_client_id
        .as_deref()
        .ok_or(MissingRefreshCredential("OAuth client id"))?;
    refresh_microsoft_oauth_tokens(client_id, refresh_token, stored.microsoft_scopes.as_deref())
        .await
        .context("Microsoft OAuth refresh")
}

pub async fn refresh_saved_minecraft_session() -> Result<StoredMinecraftSession> {
    let stored = load_minecraft_session()?
        .ok_or_else(|| anyhow!("no stored Minecraft session is available to refresh"))?;
    let tokens = refresh_tokens_for_session(&stored).await?;
    finish_minecraft_session_refresh(
        stored,
        tokens,
        |tokens| async move { authenticate_minecraft_session(&tokens).await },
        save_minecraft_session,
    )
    .await
}

async fn finish_minecraft_session_refresh<F, Fut, S>(
    stored: StoredMinecraftSession,
    tokens: MicrosoftOAuthTokens,
    authenticate: F,
    mut save: S,
) -> Result<StoredMinecraftSession>
where
    F: FnOnce(MicrosoftOAuthTokens) -> Fut,
    Fut: std::future::Future<Output = Result<StoredMinecraftSession>>,
    S: FnMut(StoredMinecraftSession) -> Result<StoredMinecraftSession>,
{
    // Persist rotated Microsoft credentials before calling Xbox/XSTS/Minecraft.
    // A temporary failure there must not strand the next refresh on the old token.
    let mut checkpoint = stored_session_with_microsoft_refresh_metadata(stored.clone(), &tokens);
    checkpoint.account_id = Some(stored_session_account_id(&stored));
    let checkpoint = save(checkpoint).context("saving rotated Microsoft credentials")?;
    let mut refreshed = authenticate(tokens)
        .await
        .context("refreshing Xbox/Minecraft session")?;
    ensure!(
        refreshed.session.uuid == stored.session.uuid,
        "refreshed Minecraft profile does not match the saved account"
    );
    refreshed.microsoft_refresh_token = checkpoint.microsoft_refresh_token;
    refreshed.microsoft_client_id = checkpoint.microsoft_client_id;
    refreshed.microsoft_user_id = checkpoint.microsoft_user_id;
    refreshed.microsoft_scopes = checkpoint.microsoft_scopes;
    // Keep the stable per-account key even if the token response omits/changes it.
    refreshed.account_id = checkpoint.account_id;
    save(refreshed)
}

fn build_stored_minecraft_session_from_auth(
    token: &MinecraftServicesToken,
    entitlements: &MinecraftEntitlements,
    profile: &MinecraftProfile,
    stored_at_unix_seconds: u64,
) -> Result<StoredMinecraftSession> {
    validate_minecraft_services_token(token)?;
    ensure!(
        entitlements.owns_minecraft,
        "Minecraft account does not own Minecraft Java Edition"
    );
    ensure!(
        stored_at_unix_seconds > 0,
        "Minecraft session stored timestamp is required"
    );
    let session = StoredMinecraftSession {
        session: MinecraftSession {
            username: profile.name.clone(),
            uuid: profile.id,
            access_token: token.access_token.trim().to_owned(),
        },
        account_id: token.username.clone(),
        expires_at_unix_seconds: Some(stored_at_unix_seconds.saturating_add(token.expires_in)),
        microsoft_refresh_token: None,
        microsoft_client_id: None,
        microsoft_user_id: None,
        microsoft_scopes: None,
        stored_at_unix_seconds,
    };
    validate_stored_minecraft_session(&session)?;
    Ok(session)
}

fn stored_session_with_microsoft_refresh_metadata(
    mut session: StoredMinecraftSession,
    tokens: &MicrosoftOAuthTokens,
) -> StoredMinecraftSession {
    if let Some(refresh_token) = trimmed_optional(tokens.refresh_token.clone()) {
        session.microsoft_refresh_token = Some(refresh_token);
    }
    if let Some(client_id) = trimmed_optional(tokens.client_id.clone()) {
        session.microsoft_client_id = Some(client_id);
    }
    if let Some(user_id) = trimmed_optional(tokens.user_id.clone()) {
        session.microsoft_user_id = Some(user_id);
    }
    if let Some(scopes) = trimmed_optional(tokens.scope.clone()) {
        session.microsoft_scopes = Some(scopes);
    }
    session
}

#[cfg(test)]
fn save_authenticated_minecraft_session_to_path(
    path: &Path,
    token: &MinecraftServicesToken,
    entitlements: &MinecraftEntitlements,
    profile: &MinecraftProfile,
    stored_at_unix_seconds: u64,
) -> Result<StoredMinecraftSession> {
    let session = build_stored_minecraft_session_from_auth(
        token,
        entitlements,
        profile,
        stored_at_unix_seconds,
    )?;
    save_minecraft_session_to_path(path, session)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
struct XboxLiveAuthRequest<'a> {
    properties: XboxLiveAuthProperties<'a>,
    relying_party: &'a str,
    token_type: &'a str,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
struct XboxLiveAuthProperties<'a> {
    auth_method: &'a str,
    site_name: &'a str,
    rps_ticket: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
struct XstsAuthorizeRequest<'a> {
    properties: XstsAuthorizeProperties<'a>,
    relying_party: &'a str,
    token_type: &'a str,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
struct XstsAuthorizeProperties<'a> {
    sandbox_id: &'a str,
    user_tokens: Vec<&'a str>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct MinecraftLoginWithXboxRequest {
    identity_token: String,
}

fn xbox_live_auth_payload(access_token: &str) -> XboxLiveAuthRequest<'_> {
    XboxLiveAuthRequest {
        properties: XboxLiveAuthProperties {
            auth_method: "RPS",
            site_name: "user.auth.xboxlive.com",
            rps_ticket: format!("d={}", access_token.trim()),
        },
        relying_party: "http://auth.xboxlive.com",
        token_type: "JWT",
    }
}

fn xsts_authorize_payload(xbox_token: &str) -> XstsAuthorizeRequest<'_> {
    XstsAuthorizeRequest {
        properties: XstsAuthorizeProperties {
            sandbox_id: "RETAIL",
            user_tokens: vec![xbox_token.trim()],
        },
        relying_party: "rp://api.minecraftservices.com/",
        token_type: "JWT",
    }
}

fn minecraft_login_with_xbox_payload(
    xsts_token: &XboxLiveAuthToken,
) -> MinecraftLoginWithXboxRequest {
    MinecraftLoginWithXboxRequest {
        identity_token: format!(
            "XBL3.0 x={};{}",
            xsts_token.user_hash.trim(),
            xsts_token.token.trim()
        ),
    }
}

fn parse_xbox_live_token_response(status: u16, body: &str) -> Result<XboxLiveAuthToken> {
    if !(200..300).contains(&status) {
        return Err(xbox_or_minecraft_error(
            "Xbox Live authentication",
            status,
            body,
        ));
    }
    let response = serde_json::from_str::<XboxLiveTokenResponse>(body)?;
    let user_hash = response
        .display_claims
        .xui
        .first()
        .map(|claim| claim.uhs.trim())
        .filter(|user_hash| !user_hash.is_empty())
        .ok_or_else(|| anyhow!("Xbox Live token response is missing user hash"))?;
    let token = XboxLiveAuthToken {
        token: response.token.trim().to_owned(),
        user_hash: user_hash.to_owned(),
        expires_at: response.not_after,
    };
    validate_xbox_live_token(&token)?;
    Ok(token)
}

fn parse_minecraft_services_token_response(
    status: u16,
    body: &str,
) -> Result<MinecraftServicesToken> {
    if !(200..300).contains(&status) {
        return Err(xbox_or_minecraft_error(
            "Minecraft Services login",
            status,
            body,
        ));
    }
    let response = serde_json::from_str::<MinecraftServicesTokenResponse>(body)?;
    let token = MinecraftServicesToken {
        token_type: response.token_type,
        expires_in: response.expires_in,
        access_token: response.access_token,
        username: response.username,
    };
    validate_minecraft_services_token(&token)?;
    Ok(token)
}

fn parse_minecraft_entitlements_response(status: u16, body: &str) -> Result<MinecraftEntitlements> {
    if !(200..300).contains(&status) {
        return Err(xbox_or_minecraft_error(
            "Minecraft entitlements",
            status,
            body,
        ));
    }
    let response = serde_json::from_str::<MinecraftEntitlementsResponse>(body)?;
    let items = response
        .items
        .into_iter()
        .map(|item| MinecraftEntitlementItem {
            name: item.name,
            signature: item.signature,
        })
        .collect::<Vec<_>>();
    let owns_minecraft = items
        .iter()
        .any(|item| matches!(item.name.as_str(), "game_minecraft" | "product_minecraft"));
    Ok(MinecraftEntitlements {
        owns_minecraft,
        items,
    })
}

fn parse_minecraft_profile_response(status: u16, body: &str) -> Result<MinecraftProfile> {
    if !(200..300).contains(&status) {
        return Err(xbox_or_minecraft_error("Minecraft profile", status, body));
    }
    let response = serde_json::from_str::<MinecraftProfileResponse>(body)?;
    ensure!(
        !response.name.trim().is_empty(),
        "Minecraft profile response is missing profile name"
    );
    ensure!(
        response.name.len() <= 16
            && response
                .name
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '_'),
        "Minecraft profile response profile name is invalid"
    );
    let id = Uuid::parse_str(&response.id)
        .map_err(|error| anyhow!("Minecraft profile response has invalid UUID: {error}"))?;
    Ok(MinecraftProfile {
        id,
        name: response.name,
    })
}

fn validate_xbox_live_token(token: &XboxLiveAuthToken) -> Result<()> {
    ensure!(!token.token.trim().is_empty(), "Xbox token is required");
    ensure!(
        !token.user_hash.trim().is_empty(),
        "Xbox user hash is required"
    );
    ensure!(
        !token.user_hash.chars().any(char::is_whitespace),
        "Xbox user hash cannot contain whitespace"
    );
    Ok(())
}

fn validate_minecraft_services_token(token: &MinecraftServicesToken) -> Result<()> {
    ensure!(
        token.token_type.eq_ignore_ascii_case("bearer"),
        "Minecraft Services token type is unsupported"
    );
    ensure!(
        !token.access_token.trim().is_empty(),
        "Minecraft Services access token is required"
    );
    ensure!(
        token.expires_in > 0,
        "Minecraft Services token expiration is invalid"
    );
    Ok(())
}

fn xbox_or_minecraft_error(context: &str, status: u16, body: &str) -> anyhow::Error {
    if let Ok(error) = serde_json::from_str::<GenericServiceErrorResponse>(body) {
        if let Some(message) = error
            .error_description
            .or(error.error_message)
            .filter(|value| !value.is_empty())
        {
            return anyhow!("{context} failed: {}: {}", error.error, message);
        }
        if !error.error.is_empty() {
            return anyhow!("{context} failed: {}", error.error);
        }
    }
    anyhow!("{context} failed with HTTP status {status}")
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct XboxLiveTokenResponse {
    token: String,
    #[serde(default)]
    not_after: Option<String>,
    display_claims: XboxLiveDisplayClaims,
}

#[derive(Debug, Deserialize)]
struct XboxLiveDisplayClaims {
    xui: Vec<XboxLiveUserClaim>,
}

#[derive(Debug, Deserialize)]
struct XboxLiveUserClaim {
    uhs: String,
}

#[derive(Debug, Deserialize)]
struct MinecraftServicesTokenResponse {
    #[serde(default)]
    username: Option<String>,
    access_token: String,
    token_type: String,
    expires_in: u64,
}

#[derive(Debug, Deserialize)]
struct MinecraftEntitlementsResponse {
    #[serde(default)]
    items: Vec<MinecraftEntitlementResponseItem>,
}

#[derive(Debug, Deserialize)]
struct MinecraftEntitlementResponseItem {
    name: String,
    #[serde(default)]
    signature: Option<String>,
}

#[derive(Debug, Deserialize)]
struct MinecraftProfileResponse {
    id: String,
    name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GenericServiceErrorResponse {
    #[serde(default)]
    error: String,
    #[serde(default)]
    error_description: Option<String>,
    #[serde(default)]
    error_message: Option<String>,
}

fn new_pkce_code_verifier() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

fn ensure_pkce_code_verifier(code_verifier: &str) -> Result<()> {
    ensure!(
        (43..=128).contains(&code_verifier.len()),
        "Microsoft OAuth PKCE code verifier must be 43-128 characters"
    );
    ensure!(
        code_verifier
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '.' | '_' | '~')),
        "Microsoft OAuth PKCE code verifier contains unsupported characters"
    );
    Ok(())
}

fn pkce_code_challenge(code_verifier: &str) -> String {
    let digest = Sha256::digest(code_verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

fn percent_encode_query_component(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                encoded.push(byte as char)
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

fn ensure_microsoft_callback_redirect_uri(callback_url: &str) -> Result<()> {
    let callback_url = callback_url.trim();
    let Some(query_start) = callback_url.find('?') else {
        return Err(anyhow!(
            "Microsoft OAuth callback URL is missing query parameters"
        ));
    };
    let origin_path = &callback_url[..query_start];
    ensure!(
        origin_path == MICROSOFT_REDIRECT_URI,
        "Microsoft OAuth callback URL does not match the configured redirect URI"
    );
    Ok(())
}

fn parse_query_params(url: &str) -> Result<Vec<(String, String)>> {
    let query_start = url
        .find('?')
        .ok_or_else(|| anyhow!("Microsoft OAuth callback URL is missing query parameters"))?;
    let query = &url[query_start + 1..];
    let query = query.split('#').next().unwrap_or(query);
    ensure!(
        !query.trim().is_empty(),
        "Microsoft OAuth callback URL is missing query parameters"
    );
    Ok(query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (key.to_owned(), value.to_owned())
        })
        .collect())
}

fn query_param_unique<'a>(params: &'a [(String, String)], key: &str) -> Result<Option<&'a str>> {
    let mut matches = params
        .iter()
        .filter(|(candidate, _)| candidate == key)
        .map(|(_, value)| value.as_str());
    let first = matches.next();
    ensure!(
        matches.next().is_none(),
        "Microsoft OAuth callback contains duplicate {key} parameters"
    );
    Ok(first)
}

fn percent_decode_query_component(value: &str) -> Result<String> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                decoded.push(b' ');
                index += 1;
            }
            b'%' => {
                ensure!(
                    index + 2 < bytes.len(),
                    "OAuth callback contains invalid percent encoding"
                );
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3])
                    .map_err(|_| anyhow!("OAuth callback contains invalid percent encoding"))?;
                let byte = u8::from_str_radix(hex, 16)
                    .map_err(|_| anyhow!("OAuth callback contains invalid percent encoding"))?;
                decoded.push(byte);
                index += 3;
            }
            byte => {
                decoded.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(decoded).map_err(|_| anyhow!("OAuth callback contains invalid UTF-8"))
}

pub(super) fn validate_minecraft_session(session: &MinecraftSession) -> Result<()> {
    let username = session.username.trim();
    ensure!(
        !username.is_empty(),
        "Minecraft session username is required"
    );
    ensure!(
        username.len() <= 16
            && username
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '_'),
        "Minecraft session username is invalid"
    );
    ensure!(
        !session.access_token.trim().is_empty(),
        "Minecraft access token is required"
    );
    ensure!(
        session.uuid != Uuid::nil(),
        "Minecraft session UUID is required"
    );
    Ok(())
}

pub(super) fn validate_stored_minecraft_session(session: &StoredMinecraftSession) -> Result<()> {
    validate_minecraft_session(&session.session)?;
    ensure!(
        session.stored_at_unix_seconds > 0,
        "Minecraft session stored timestamp is required"
    );
    if let Some(account_id) = session.account_id.as_deref() {
        ensure!(
            !account_id.trim().is_empty(),
            "Minecraft session account id cannot be blank"
        );
        ensure!(
            !account_id.chars().any(char::is_whitespace),
            "Minecraft session account id cannot contain whitespace"
        );
    }
    if let Some(expires_at) = session.expires_at_unix_seconds {
        ensure!(
            expires_at > session.stored_at_unix_seconds,
            "Minecraft session expiration must be after it was stored"
        );
    }
    if let Some(refresh_token) = session.microsoft_refresh_token.as_deref() {
        ensure!(
            !refresh_token.trim().is_empty(),
            "Microsoft refresh token cannot be blank"
        );
        ensure!(
            !refresh_token.chars().any(char::is_whitespace),
            "Microsoft refresh token cannot contain whitespace"
        );
    }
    if let Some(client_id) = session.microsoft_client_id.as_deref() {
        ensure!(
            !client_id.trim().is_empty(),
            "Microsoft OAuth client id cannot be blank"
        );
        ensure!(
            client_id
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '-'),
            "Microsoft OAuth client id contains unsupported characters"
        );
    }
    if session.microsoft_refresh_token.is_some() {
        ensure!(
            session.microsoft_client_id.is_some(),
            "Microsoft OAuth client id is required when storing a refresh token"
        );
    }
    if let Some(user_id) = session.microsoft_user_id.as_deref() {
        ensure!(
            !user_id.trim().is_empty(),
            "Microsoft user id cannot be blank"
        );
        ensure!(
            !user_id.chars().any(char::is_whitespace),
            "Microsoft user id cannot contain whitespace"
        );
    }
    if let Some(scopes) = session.microsoft_scopes.as_deref() {
        ensure!(
            !scopes.trim().is_empty(),
            "Microsoft OAuth scopes cannot be blank"
        );
    }
    Ok(())
}

pub(super) fn validate_usable_stored_minecraft_session(
    session: &StoredMinecraftSession,
    now_unix_seconds: u64,
) -> Result<()> {
    validate_stored_minecraft_session(session)?;
    if let Some(expires_at) = session.expires_at_unix_seconds {
        ensure!(
            expires_at > now_unix_seconds,
            "stored Minecraft session has expired"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests;
