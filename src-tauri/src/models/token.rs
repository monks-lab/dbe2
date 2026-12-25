//! The user's optional Hugging Face token: kept in the operating system's credential store (Windows Credential Manager,
//! macOS Keychain, the Secret Service on Linux), sent only to huggingface.co, and never logged or given to the
//! interface. Without a credential store it lasts until the app closes.

use serde::Serialize;
use std::sync::Mutex;

const SERVICE: &str = "com.miskatul.dbe2";
const ACCOUNT: &str = "huggingface-token";

static SESSION: Mutex<Option<String>> = Mutex::new(None);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    set: bool,
    /// `stored`, `session` (this run only) or `environment` (`HF_TOKEN`).
    source: Option<&'static str>,
}

fn stored() -> Option<String> {
    let entry = keyring::Entry::new(SERVICE, ACCOUNT).ok()?;
    entry.get_password().ok().filter(|t| !t.is_empty())
}

fn find() -> Option<(String, &'static str)> {
    if let Some(t) = SESSION.lock().ok().and_then(|s| s.clone()) {
        return Some((t, "session"));
    }
    if let Some(t) = stored() {
        return Some((t, "stored"));
    }
    let t = std::env::var("HF_TOKEN").ok()?.trim().to_string();
    (!t.is_empty()).then_some((t, "environment"))
}

pub fn get() -> Option<String> {
    find().map(|(t, _)| t)
}

pub fn status() -> Status {
    let source = find().map(|(_, s)| s);
    Status {
        set: source.is_some(),
        source,
    }
}

/// An empty value removes the token.
pub fn set(value: &str) -> Result<(), String> {
    let mut session = SESSION.lock().map_err(|e| e.to_string())?;
    *session = None;
    let entry = keyring::Entry::new(SERVICE, ACCOUNT);
    if value.is_empty() {
        return match entry.map(|e| e.delete_credential()) {
            Ok(Ok(()) | Err(keyring::Error::NoEntry)) | Err(_) => Ok(()),
            Ok(Err(e)) => Err(format!("the token could not be removed: {e}")),
        };
    }
    if !matches!(entry.map(|e| e.set_password(value)), Ok(Ok(()))) {
        *session = Some(value.to_string());
    }
    Ok(())
}
