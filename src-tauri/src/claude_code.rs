use atomic_core::providers::claude_code::{AuthAction, AuthStatus};

#[tauri::command]
pub(crate) async fn claude_code_auth(action: AuthAction) -> Result<AuthStatus, &'static str> {
    atomic_core::providers::claude_code::authenticate(action).await
}
