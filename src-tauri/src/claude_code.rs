use serde::{Deserialize, Serialize};
use std::env;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::{process::Command, time::timeout};

static LOGIN_IN_PROGRESS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AuthAction {
    Status,
    Login,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AuthStatus {
    NotInstalled,
    SignedOut,
    SignedIn,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CliAuthStatus {
    logged_in: bool,
}

struct ClaudeCode {
    executable: PathBuf,
    path: std::ffi::OsString,
}

impl ClaudeCode {
    fn find() -> Option<Self> {
        let mut dirs: Vec<_> = env::var_os("PATH")
            .iter()
            .flat_map(env::split_paths)
            .filter(|dir| dir.is_absolute())
            .collect();

        // Finder-launched apps do not inherit the user's shell PATH.
        if let Some(home) = env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }) {
            dirs.push(PathBuf::from(home).join(".local").join("bin"));
        }
        #[cfg(unix)]
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));

        let name = if cfg!(windows) {
            "claude.exe"
        } else {
            "claude"
        };
        let executable = dirs.iter().map(|dir| dir.join(name)).find(|file| {
            let Ok(metadata) = file.metadata() else {
                return false;
            };
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if metadata.permissions().mode() & 0o111 == 0 {
                    return false;
                }
            }
            metadata.is_file()
        })?;

        Some(Self {
            executable,
            path: env::join_paths(dirs).ok()?,
        })
    }

    fn command(&self, action: &str) -> Command {
        let mut command = Command::new(&self.executable);
        command
            .args(["auth", action])
            .env("PATH", &self.path)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        command
    }

    async fn status(&self) -> Result<AuthStatus, &'static str> {
        let output = timeout(
            Duration::from_secs(10),
            self.command("status").arg("--json").output(),
        )
        .await
        .map_err(|_| "Claude Code took too long to report its login status.")?
        .map_err(|_| "Could not run the Claude Code CLI.")?;

        // The CLI may exit nonzero when signed out and still provide valid JSON.
        let status: CliAuthStatus = serde_json::from_slice(&output.stdout).map_err(|_| {
            "Could not read the Claude Code login status. Update the CLI and try again."
        })?;
        Ok(if status.logged_in {
            AuthStatus::SignedIn
        } else {
            AuthStatus::SignedOut
        })
    }

    async fn login(&self) -> Result<AuthStatus, &'static str> {
        let _guard = LOGIN_IN_PROGRESS
            .try_lock()
            .map_err(|_| "Claude Code sign-in is already running.")?;
        let status = self.status().await?;
        if status == AuthStatus::SignedIn {
            return Ok(status);
        }

        let result = timeout(
            Duration::from_secs(300),
            self.command("login").stdout(Stdio::null()).status(),
        )
        .await
        .map_err(|_| "Claude Code sign-in timed out.")?
        .map_err(|_| "Could not start Claude Code sign-in.")?;
        if !result.success() {
            return Err("Claude Code did not complete sign-in.");
        }
        self.status().await
    }
}

#[tauri::command]
pub(crate) async fn claude_code_auth(action: AuthAction) -> Result<AuthStatus, &'static str> {
    let Some(cli) = ClaudeCode::find() else {
        return Ok(AuthStatus::NotInstalled);
    };
    match action {
        AuthAction::Status => cli.status().await,
        AuthAction::Login => cli.login().await,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[test]
    fn recognizes_a_signed_out_cli_and_rechecks_after_login() {
        let dir = tempfile::tempdir().unwrap();
        let executable = dir.path().join("claude");
        fs::write(
            &executable,
            r#"#!/bin/sh
marker="${0}.signed-in"
case "$*" in
    "auth status --json")
        if [ -f "$marker" ]; then
            printf '{"loggedIn":true,"email":"person@example.test"}'
        else
            printf '{"loggedIn":false}'
            exit 1
        fi
        ;;
    "auth login")
        if [ -f "$marker" ]; then exit 2; fi
        touch "$marker"
        ;;
    *) exit 2 ;;
esac
"#,
        )
        .unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();

        let cli = ClaudeCode {
            executable,
            path: "/usr/bin:/bin".into(),
        };
        tauri::async_runtime::block_on(async {
            assert_eq!(cli.status().await.unwrap(), AuthStatus::SignedOut);
            assert_eq!(cli.login().await.unwrap(), AuthStatus::SignedIn);
            assert_eq!(cli.login().await.unwrap(), AuthStatus::SignedIn);
        });
        assert_eq!(
            serde_json::to_string(&AuthStatus::SignedIn).unwrap(),
            r#""signed_in""#,
        );
    }
}
