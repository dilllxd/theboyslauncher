use crate::{
    auth::validate_stored_minecraft_session, current_unix_seconds, launcher_config_dir,
    write_private_file_atomic,
};
use anyhow::{anyhow, ensure, Result};
#[cfg(windows)]
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use shared::{StoredMinecraftAccountSummary, StoredMinecraftSession};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub fn load_minecraft_session() -> Result<Option<StoredMinecraftSession>> {
    load_active_minecraft_session_from_paths(
        &minecraft_session_path()?,
        &minecraft_accounts_path()?,
    )
}

pub fn save_minecraft_session(session: StoredMinecraftSession) -> Result<StoredMinecraftSession> {
    save_minecraft_session_to_paths(
        &minecraft_session_path()?,
        &minecraft_accounts_path()?,
        session,
    )
}

pub fn clear_minecraft_session() -> Result<()> {
    clear_active_minecraft_session_at_paths(&minecraft_session_path()?, &minecraft_accounts_path()?)
}

pub fn list_minecraft_accounts() -> Result<Vec<StoredMinecraftAccountSummary>> {
    list_minecraft_accounts_from_paths(&minecraft_session_path()?, &minecraft_accounts_path()?)
}

pub fn select_minecraft_account(account_id: &str) -> Result<StoredMinecraftSession> {
    select_minecraft_account_at_paths(
        &minecraft_session_path()?,
        &minecraft_accounts_path()?,
        account_id,
    )
}

pub fn remove_minecraft_account(account_id: &str) -> Result<Option<StoredMinecraftSession>> {
    remove_minecraft_account_at_paths(
        &minecraft_session_path()?,
        &minecraft_accounts_path()?,
        account_id,
    )
}

pub(super) fn minecraft_session_path() -> Result<PathBuf> {
    let config_dir = launcher_config_dir()?;
    fs::create_dir_all(&config_dir)?;
    Ok(config_dir.join("minecraft-session.json"))
}

fn minecraft_accounts_path() -> Result<PathBuf> {
    let config_dir = launcher_config_dir()?;
    fs::create_dir_all(&config_dir)?;
    Ok(config_dir.join("minecraft-accounts.json"))
}

pub(super) fn load_minecraft_session_from_path(
    path: &Path,
) -> Result<Option<StoredMinecraftSession>> {
    if !path.is_file() {
        return Ok(None);
    }

    let mut session = serde_json::from_slice::<StoredMinecraftSession>(&fs::read(path)?)?;
    unprotect_stored_minecraft_session_secrets(&mut session)?;
    validate_stored_minecraft_session(&session)?;
    Ok(Some(session))
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct StoredMinecraftAccountsDocument {
    #[serde(default)]
    active_account_id: Option<String>,
    #[serde(default)]
    accounts: Vec<StoredMinecraftSession>,
}

impl StoredMinecraftAccountsDocument {
    fn active_session(&self) -> Option<&StoredMinecraftSession> {
        self.active_account_id
            .as_deref()
            .and_then(|id| {
                self.accounts
                    .iter()
                    .find(|session| stored_session_account_id(session) == id)
            })
            .or_else(|| self.accounts.first())
    }
}

pub(super) fn stored_session_account_id(session: &StoredMinecraftSession) -> String {
    session
        .account_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| session.session.uuid.to_string())
}

fn load_minecraft_accounts_document_from_path(
    path: &Path,
) -> Result<Option<StoredMinecraftAccountsDocument>> {
    if !path.is_file() {
        return Ok(None);
    }

    let mut document = serde_json::from_slice::<StoredMinecraftAccountsDocument>(&fs::read(path)?)?;
    for session in &mut document.accounts {
        unprotect_stored_minecraft_session_secrets(session)?;
        validate_stored_minecraft_session(session)?;
    }
    Ok(Some(document))
}

fn save_minecraft_accounts_document_to_path(
    path: &Path,
    document: &StoredMinecraftAccountsDocument,
) -> Result<()> {
    for session in &document.accounts {
        validate_stored_minecraft_session(session)?;
    }
    let mut persisted_document = document.clone();
    for session in &mut persisted_document.accounts {
        protect_stored_minecraft_session_secrets(session)?;
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    write_private_file_atomic(path, &serde_json::to_vec_pretty(&persisted_document)?)?;
    Ok(())
}

pub(super) fn load_active_minecraft_session_from_paths(
    session_path: &Path,
    accounts_path: &Path,
) -> Result<Option<StoredMinecraftSession>> {
    Ok(
        load_accounts_with_legacy_fallback(session_path, accounts_path)?
            .and_then(|document| document.active_session().cloned()),
    )
}

pub(super) fn save_minecraft_session_to_paths(
    session_path: &Path,
    accounts_path: &Path,
    session: StoredMinecraftSession,
) -> Result<StoredMinecraftSession> {
    // Keep a pre-multi-account session: the legacy file is about to be overwritten.
    migrate_legacy_minecraft_session(session_path, accounts_path)?;
    let saved = save_minecraft_session_to_path(session_path, session)?;
    let account_id = stored_session_account_id(&saved);
    let mut document = load_minecraft_accounts_document_from_path(accounts_path)?.unwrap_or(
        StoredMinecraftAccountsDocument {
            active_account_id: None,
            accounts: Vec::new(),
        },
    );
    document
        .accounts
        .retain(|existing| stored_session_account_id(existing) != account_id);
    document.accounts.push(saved.clone());
    document.accounts.sort_by(|left, right| {
        left.session
            .username
            .to_ascii_lowercase()
            .cmp(&right.session.username.to_ascii_lowercase())
            .then_with(|| stored_session_account_id(left).cmp(&stored_session_account_id(right)))
    });
    document.active_account_id = Some(account_id);
    save_minecraft_accounts_document_to_path(accounts_path, &document)?;
    Ok(saved)
}

fn clear_active_minecraft_session_at_paths(
    session_path: &Path,
    accounts_path: &Path,
) -> Result<()> {
    if let Some(session) = load_active_minecraft_session_from_paths(session_path, accounts_path)? {
        remove_minecraft_account_at_paths(
            session_path,
            accounts_path,
            &stored_session_account_id(&session),
        )?;
        return Ok(());
    }
    clear_minecraft_session_at_path(session_path)
}

fn migrate_legacy_minecraft_session(session_path: &Path, accounts_path: &Path) -> Result<()> {
    if load_minecraft_accounts_document_from_path(accounts_path)?
        .is_some_and(|doc| !doc.accounts.is_empty())
    {
        return Ok(());
    }
    if let Some(session) = load_minecraft_session_from_path(session_path)? {
        save_minecraft_accounts_document_to_path(
            accounts_path,
            &StoredMinecraftAccountsDocument {
                active_account_id: Some(stored_session_account_id(&session)),
                accounts: vec![session],
            },
        )?;
    }
    Ok(())
}

fn load_accounts_with_legacy_fallback(
    session_path: &Path,
    accounts_path: &Path,
) -> Result<Option<StoredMinecraftAccountsDocument>> {
    if let Some(document) = load_minecraft_accounts_document_from_path(accounts_path)?
        .filter(|doc| !doc.accounts.is_empty())
    {
        return Ok(Some(document));
    }
    Ok(
        load_minecraft_session_from_path(session_path)?.map(|session| {
            StoredMinecraftAccountsDocument {
                active_account_id: Some(stored_session_account_id(&session)),
                accounts: vec![session],
            }
        }),
    )
}

pub(super) fn list_minecraft_accounts_from_paths(
    session_path: &Path,
    accounts_path: &Path,
) -> Result<Vec<StoredMinecraftAccountSummary>> {
    let document = load_accounts_with_legacy_fallback(session_path, accounts_path)?;
    let Some(document) = document else {
        return Ok(Vec::new());
    };
    let active_account_id = document.active_session().map(stored_session_account_id);
    Ok(document
        .accounts
        .into_iter()
        .map(|session| {
            let account_id = stored_session_account_id(&session);
            StoredMinecraftAccountSummary {
                active: active_account_id.as_deref() == Some(account_id.as_str()),
                account_id,
                username: session.session.username,
                uuid: session.session.uuid,
                expires_at_unix_seconds: session.expires_at_unix_seconds,
            }
        })
        .collect())
}

pub(super) fn select_minecraft_account_at_paths(
    session_path: &Path,
    accounts_path: &Path,
    account_id: &str,
) -> Result<StoredMinecraftSession> {
    let account_id = account_id.trim();
    ensure!(!account_id.is_empty(), "Minecraft account id is required");
    migrate_legacy_minecraft_session(session_path, accounts_path)?;
    let mut document = load_minecraft_accounts_document_from_path(accounts_path)?
        .ok_or_else(|| anyhow!("no stored Minecraft accounts are available"))?;
    let session = document
        .accounts
        .iter()
        .find(|session| stored_session_account_id(session) == account_id)
        .cloned()
        .ok_or_else(|| anyhow!("Minecraft account '{account_id}' was not found"))?;
    document.active_account_id = Some(account_id.to_owned());
    // The account list is authoritative. Commit it last so a failed legacy
    // write cannot change the account used by the next launch.
    save_minecraft_session_to_path(session_path, session.clone())?;
    save_minecraft_accounts_document_to_path(accounts_path, &document)?;
    Ok(session)
}

fn remove_minecraft_account_at_paths(
    session_path: &Path,
    accounts_path: &Path,
    account_id: &str,
) -> Result<Option<StoredMinecraftSession>> {
    let account_id = account_id.trim();
    ensure!(!account_id.is_empty(), "Minecraft account id is required");
    let mut document = load_accounts_with_legacy_fallback(session_path, accounts_path)?
        .ok_or_else(|| anyhow!("no stored Minecraft accounts are available"))?;
    let original_len = document.accounts.len();
    document
        .accounts
        .retain(|session| stored_session_account_id(session) != account_id);
    ensure!(
        document.accounts.len() != original_len,
        "Minecraft account '{account_id}' was not found"
    );

    let Some(active_session) = document.active_session().cloned() else {
        // Clearing the list first would expose the legacy session on restart.
        clear_minecraft_session_at_path(session_path)?;
        if accounts_path.exists() {
            fs::remove_file(accounts_path)?;
        }
        return Ok(None);
    };
    document.active_account_id = Some(stored_session_account_id(&active_session));
    save_minecraft_session_to_path(session_path, active_session.clone())?;
    save_minecraft_accounts_document_to_path(accounts_path, &document)?;
    Ok(Some(active_session))
}

pub(super) fn save_minecraft_session_to_path(
    path: &Path,
    mut session: StoredMinecraftSession,
) -> Result<StoredMinecraftSession> {
    if session.stored_at_unix_seconds == 0 {
        session.stored_at_unix_seconds = current_unix_seconds();
    }
    validate_stored_minecraft_session(&session)?;
    let mut persisted_session = session.clone();
    protect_stored_minecraft_session_secrets(&mut persisted_session)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    write_private_file_atomic(path, &serde_json::to_vec_pretty(&persisted_session)?)?;
    Ok(session)
}

fn clear_minecraft_session_at_path(path: &Path) -> Result<()> {
    if path.exists() {
        fs::remove_file(path)?;
    }
    Ok(())
}

fn protect_stored_minecraft_session_secrets(session: &mut StoredMinecraftSession) -> Result<()> {
    if !stored_secret_is_protected(&session.session.access_token) {
        session.session.access_token = protect_stored_secret(&session.session.access_token)?;
    }
    if let Some(refresh_token) = session.microsoft_refresh_token.as_deref() {
        if !stored_secret_is_protected(refresh_token) {
            session.microsoft_refresh_token = Some(protect_stored_secret(refresh_token)?);
        }
    }
    Ok(())
}

fn unprotect_stored_minecraft_session_secrets(session: &mut StoredMinecraftSession) -> Result<()> {
    if let Some(protected) = stored_secret_protected_payload(&session.session.access_token) {
        session.session.access_token = unprotect_stored_secret(protected)?;
    }
    if let Some(refresh_token) = session.microsoft_refresh_token.as_deref() {
        if let Some(protected) = stored_secret_protected_payload(refresh_token) {
            session.microsoft_refresh_token = Some(unprotect_stored_secret(protected)?);
        }
    }
    Ok(())
}

fn stored_secret_is_protected(secret: &str) -> bool {
    stored_secret_protected_payload(secret).is_some()
}

fn stored_secret_protected_payload(secret: &str) -> Option<&str> {
    secret.strip_prefix("dpapi:v1:")
}

#[cfg(windows)]
fn protect_stored_secret(secret: &str) -> Result<String> {
    Ok(format!(
        "dpapi:v1:{}",
        URL_SAFE_NO_PAD.encode(dpapi_protect_bytes(secret.as_bytes())?)
    ))
}

#[cfg(not(windows))]
fn protect_stored_secret(secret: &str) -> Result<String> {
    Ok(secret.to_owned())
}

#[cfg(windows)]
fn unprotect_stored_secret(protected_payload: &str) -> Result<String> {
    let encrypted = URL_SAFE_NO_PAD.decode(protected_payload)?;
    let decrypted = dpapi_unprotect_bytes(&encrypted)?;
    String::from_utf8(decrypted).map_err(|_| anyhow!("DPAPI session secret is not valid UTF-8"))
}

#[cfg(not(windows))]
fn unprotect_stored_secret(protected_payload: &str) -> Result<String> {
    Err(anyhow!(
        "DPAPI-protected Minecraft session secrets can only be read on Windows: {}",
        protected_payload
    ))
}

#[cfg(windows)]
fn dpapi_protect_bytes(bytes: &[u8]) -> Result<Vec<u8>> {
    use std::ptr;
    use windows_sys::Win32::{
        Foundation::{GetLastError, LocalFree},
        Security::Cryptography::{CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB},
    };

    ensure!(!bytes.is_empty(), "refresh token cannot be empty");
    let mut input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    let result = unsafe {
        CryptProtectData(
            &mut input,
            ptr::null(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if result == 0 {
        return Err(anyhow!(
            "failed to protect Microsoft refresh token with Windows DPAPI: {}",
            unsafe { GetLastError() }
        ));
    }
    let protected =
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() };
    unsafe {
        LocalFree(output.pbData.cast());
    }
    Ok(protected)
}

#[cfg(windows)]
fn dpapi_unprotect_bytes(bytes: &[u8]) -> Result<Vec<u8>> {
    use std::ptr;
    use windows_sys::Win32::{
        Foundation::{GetLastError, LocalFree},
        Security::Cryptography::{
            CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
        },
    };

    ensure!(!bytes.is_empty(), "protected refresh token cannot be empty");
    let mut input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    let result = unsafe {
        CryptUnprotectData(
            &mut input,
            ptr::null_mut(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if result == 0 {
        return Err(anyhow!(
            "failed to unprotect Microsoft refresh token with Windows DPAPI: {}",
            unsafe { GetLastError() }
        ));
    }
    let unprotected =
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() };
    unsafe {
        LocalFree(output.pbData.cast());
    }
    Ok(unprotected)
}

#[cfg(test)]
mod tests;
