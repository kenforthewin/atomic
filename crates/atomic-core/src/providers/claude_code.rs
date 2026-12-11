use super::local_cli::{atomic_turn_schema, decode_atomic_turn, system_prompt, CliExecutable};
pub use super::local_cli::{AuthAction, AuthStatus};
use super::types::{CompletionResponse, Message, MessageRole, ToolDefinition};
use super::{LlmConfig, ProviderError};
use serde::Deserialize;
use serde_json::{json, Value};
use std::process::Stdio;
use std::time::Duration;
use tokio::{io::AsyncWriteExt, time::timeout};

static LOGIN_IN_PROGRESS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CliAuthStatus {
    logged_in: bool,
}

struct ClaudeCode(CliExecutable);

impl ClaudeCode {
    async fn status(&self) -> Result<AuthStatus, &'static str> {
        let output = timeout(
            Duration::from_secs(10),
            self.0.command().args(["auth", "status", "--json"]).output(),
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
            self.0
                .command()
                .args(["auth", "login"])
                .stdout(Stdio::null())
                .status(),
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

pub async fn authenticate(action: AuthAction) -> Result<AuthStatus, &'static str> {
    let Some(cli) = CliExecutable::find("claude").map(ClaudeCode) else {
        return Ok(AuthStatus::NotInstalled);
    };
    match action {
        AuthAction::Status => cli.status().await,
        AuthAction::Login => cli.login().await,
    }
}

#[derive(Deserialize)]
struct CliResult {
    is_error: bool,
    result: Option<String>,
    structured_output: Option<Value>,
    stop_reason: Option<String>,
    usage: Option<CliUsage>,
}

#[derive(Deserialize)]
struct CliUsage {
    output_tokens: u32,
}

impl ClaudeCode {
    async fn complete(
        &self,
        messages: &[Message],
        tools: &[ToolDefinition],
        config: &LlmConfig,
    ) -> Result<CompletionResponse, ProviderError> {
        let workdir = tempfile::tempdir().map_err(process_error)?;
        let system_file = workdir.path().join("system.txt");
        let system = system_prompt(messages, tools);
        std::fs::write(&system_file, system).map_err(process_error)?;

        let transcript: Vec<_> = messages
            .iter()
            .filter(|message| message.role != MessageRole::System)
            .collect();
        let input = json!({ "conversation": transcript }).to_string();
        let turn_schema = (!tools.is_empty()).then(|| atomic_turn_schema(tools));
        let schema = turn_schema.as_ref().or_else(|| {
            config
                .params
                .structured_output
                .as_ref()
                .map(|schema| &schema.schema)
        });

        let mut command = self.0.command();
        command
            .current_dir(workdir.path())
            .env_remove("CLAUDECODE")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .args([
                "--safe-mode",
                "--print",
                "--no-session-persistence",
                "--no-chrome",
                "--tools",
                "",
                "--strict-mcp-config",
                "--mcp-config",
                r#"{"mcpServers":{}}"#,
                "--disable-slash-commands",
                "--permission-mode",
                "dontAsk",
                "--output-format",
                "json",
                "--system-prompt-file",
            ])
            .arg(system_file);
        if let Some(schema) = schema {
            command.arg("--json-schema").arg(schema.to_string());
        }

        let mut child = command.spawn().map_err(process_error)?;
        let mut stdin = child.stdin.take().expect("piped Claude Code stdin");
        let send = async move {
            stdin.write_all(input.as_bytes()).await?;
            stdin.shutdown().await
        };
        let (output, sent) = timeout(Duration::from_secs(180), async {
            tokio::join!(child.wait_with_output(), send)
        })
        .await
        .map_err(|_| {
            ProviderError::Network("Claude Code did not respond within 180 seconds.".into())
        })?;
        let output = output.map_err(process_error)?;
        sent.map_err(process_error)?;
        let result: CliResult = serde_json::from_slice(&output.stdout).map_err(|_| {
            ProviderError::Configuration(
                "Claude Code returned an unreadable response. Check its sign-in status and CLI version in Settings.".into(),
            )
        })?;
        if !output.status.success() || result.is_error {
            return Err(ProviderError::Configuration(
                "Claude Code could not complete the request. Check the CLI sign-in and account limits.".into(),
            ));
        }

        let (content, tool_calls) = if !tools.is_empty() {
            decode_atomic_turn(result.structured_output, tools)?
        } else if schema.is_some() {
            let structured = result.structured_output.ok_or_else(|| {
                ProviderError::ParseError("Claude Code did not return structured output.".into())
            })?;
            (structured.to_string(), None)
        } else {
            (result.result.unwrap_or_default(), None)
        };
        let finish_reason = if tool_calls.is_some() {
            "tool_calls"
        } else if result.stop_reason.as_deref() == Some("max_tokens") {
            "length"
        } else {
            "stop"
        };
        Ok(CompletionResponse {
            content,
            tool_calls,
            finish_reason: Some(finish_reason.into()),
            native_finish_reason: result.stop_reason,
            completion_tokens: result.usage.map(|usage| usage.output_tokens),
            upstream_provider: Some("Claude Code".into()),
            generation_id: None,
        })
    }
}

fn process_error(_: std::io::Error) -> ProviderError {
    ProviderError::Configuration("Atomic could not run the installed Claude Code CLI.".into())
}

pub(super) async fn complete(
    messages: &[Message],
    tools: &[ToolDefinition],
    config: &LlmConfig,
) -> Result<CompletionResponse, ProviderError> {
    let cli = CliExecutable::find("claude")
        .map(ClaudeCode)
        .ok_or_else(|| {
            ProviderError::Configuration(
                "Install Claude Code and sign in from Atomic Settings.".into(),
            )
        })?;
    cli.complete(messages, tools, config).await
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[test]
    fn decodes_only_atomic_tools_with_object_arguments() {
        let tools = [ToolDefinition::new("search", "Search notes", json!({}))];
        let output = json!({
            "answer": "",
            "tool_calls": [{"name": "search", "arguments": r#"{"query":"blue orchid"}"#}]
        });
        let (_, calls) = decode_atomic_turn(Some(output), &tools).unwrap();
        let calls = calls.unwrap();
        assert_eq!(calls[0].get_name(), Some("search"));
        assert_eq!(calls[0].get_arguments(), Some(r#"{"query":"blue orchid"}"#));
        for (name, arguments) in [("Bash", "{}"), ("search", "[]")] {
            let output = json!({
                "answer": "",
                "tool_calls": [{"name":name, "arguments":arguments}]
            });
            assert!(decode_atomic_turn(Some(output), &tools).is_err());
        }
    }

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

        let cli = ClaudeCode(CliExecutable {
            executable,
            path: "/usr/bin:/bin".into(),
        });
        tokio::runtime::Runtime::new().unwrap().block_on(async {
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
