//! OpenPrompt account commands (see [`crate::auth`]). Sign-in is `async`.

use serde_json::Value;

use crate::store::read_store;

/// Whether someone is signed in, plus their name/email/picture. Never a token.
#[tauri::command(async)]
pub fn auth_status() -> Value {
    crate::auth::status()
}

/// Open the Cognito hosted UI (federated to Google) and wait for the redirect.
#[tauri::command(async)]
pub async fn auth_sign_in() -> Result<Value, String> {
    let status = tauri::async_runtime::spawn_blocking(crate::auth::sign_in)
        .await
        .map_err(|e| e.to_string())??;
    // Startup may have reported while signed out; push the real count now.
    let n = read_store()["projects"]
        .as_array()
        .map(|p| p.len())
        .unwrap_or(0);
    let _ = tauri::async_runtime::spawn_blocking(move || {
        crate::account::report_projects(n);
    })
    .await;
    Ok(status)
}

/// Abandon a sign-in the user backed out of, freeing the loopback port.
#[tauri::command(async)]
pub fn auth_cancel_sign_in() {
    crate::auth::cancel();
}

#[tauri::command(async)]
pub fn auth_sign_out() -> Value {
    // Drop the cached plan so the next sign-in cannot inherit the last tier.
    crate::account::forget();
    crate::auth::sign_out()
}

/// Plan, quota and project allowance for the signed-in account.
#[tauri::command(async)]
pub async fn account_state(refresh: Option<bool>) -> Value {
    let refresh = refresh == Some(true);
    if refresh {
        // Push local project count before the snapshot so Settings is not "0 of 5".
        let n = read_store()["projects"]
            .as_array()
            .map(|p| p.len())
            .unwrap_or(0);
        let _ = tauri::async_runtime::spawn_blocking(move || {
            crate::account::report_projects(n);
        })
        .await;
    }
    crate::account::snapshot(refresh)
}

/// Debounced plan check for UI events (switch project, Agent Mode, …).
#[tauri::command(async)]
pub fn account_sync() -> Value {
    crate::account::sync()
}

/// Error string [`auth_sign_in`] uses when the user cancelled.
#[tauri::command]
pub fn auth_cancelled_message() -> &'static str {
    crate::auth::CANCELLED
}

/// The team rules this app enforces (none unless the account holds a team seat).
#[tauri::command(async)]
pub fn team_rules() -> Value {
    crate::policy::status()
}

/// Whether these folders may become project folders under the team's repository list -
/// the check `create_project` makes, asked early so a dialog can say so on Add.
#[tauri::command(async)]
pub fn team_check_folders(folders: Vec<String>) -> Result<(), String> {
    crate::policy::check_folders(&folders)
}
