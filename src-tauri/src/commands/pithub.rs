//! Settings → App: the connection to Pithub and the sync to it
//! (`pithub.rs`, `pithub_sync.rs`).

use serde_json::Value;

/// Where Pithub is, whether the app is connected, and how the last sync went.
#[tauri::command(async)]
pub fn pithub_status() -> Value {
    crate::pithub_sync::status()
}

/// Sign in to Pithub in the browser. Nothing is sent yet: a project goes to
/// Pithub when it is pushed (`pit push`).
#[tauri::command(async)]
pub async fn pithub_connect() -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(crate::pithub::connect)
        .await
        .map_err(|e| e.to_string())??;
    Ok(crate::pithub_sync::status())
}

/// Stop waiting for the browser.
#[tauri::command(async)]
pub fn pithub_cancel_connect() {
    crate::pithub::cancel();
}

/// Disconnect: a push no longer reaches Pithub. What it has stays there.
#[tauri::command(async)]
pub fn pithub_disconnect() -> Value {
    crate::pithub::disconnect();
    crate::pithub_sync::status()
}

/// The account's projects, against this device: which are here, and which
/// of their repositories are not.
#[tauri::command(async)]
pub fn pithub_account() -> Result<Value, String> {
    crate::pithub_sync::account()
}

/// Bring one of the account's projects here: clone what is missing from
/// GitHub into `dest_dir`, make the project, copy its earlier prompts.
#[tauri::command(async)]
pub fn pithub_restore(uid: String, dest_dir: String) -> Result<Value, String> {
    crate::pithub_sync::restore(&uid, &dest_dir)
}

/// A team action on the hub (`pithub::team`): `mine` reads the caller's teams
/// and invitations; the rest change them. `args` is what the action takes.
#[tauri::command(async)]
pub fn team_action(action: String, args: Option<Value>) -> Result<Value, String> {
    crate::pithub::team(&action, &args.unwrap_or_default())
}

/// Delete the Pithub account and everything of it, there and here, then
/// restart signed out (`uninstall::delete_account`).
#[tauri::command(async)]
pub fn pithub_delete_account(app: tauri::AppHandle) -> Result<Value, String> {
    crate::uninstall::delete_account(&app)
}
