use super::local_cli::{atomic_turn_schema, decode_atomic_turn, system_prompt, CliExecutable};
pub use super::local_cli::{AuthAction, AuthStatus};
use super::types::{CompletionResponse, Message, MessageRole, ToolDefinition};
use super::{LlmConfig, ProviderError};
use serde_json::{json, Value};
use std::{process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command, time::timeout};

static LOGIN_IN_PROGRESS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn command(cli: &CliExecutable) -> Command {
    let mut command = cli.command();
    // Exec skips user configuration, so status and login must use the same store.
    command
        .args(["-c", "cli_auth_credentials_store=\"auto\""])
        .env_remove("OPENAI_API_KEY")
        .env_remove("CODEX_API_KEY")
        .env_remove("OPENAI_BASE_URL")
        .env_remove("CODEX_ACCESS_TOKEN");
    command
}

async fn status(cli: &CliExecutable) -> Result<AuthStatus, &'static str> {
    let exit = timeout(
        Duration::from_secs(10),
        command(cli)
            .args(["login", "status"])
            .stdout(Stdio::null())
            .status(),
    )
    .await
    .map_err(|_| "Codex CLI took too long to report its sign-in status.")?
    .map_err(|_| "Could not run the Codex CLI.")?;

    match exit.code() {
        Some(0) => Ok(AuthStatus::SignedIn),
        Some(1) => Ok(AuthStatus::SignedOut),
        _ => Err("Could not read the Codex CLI sign-in status."),
    }
}

pub async fn authenticate(action: AuthAction) -> Result<AuthStatus, &'static str> {
    let Some(cli) = CliExecutable::find("codex") else {
        return Ok(AuthStatus::NotInstalled);
    };
    if matches!(action, AuthAction::Status) {
        return status(&cli).await;
    }
    let _guard = LOGIN_IN_PROGRESS
        .try_lock()
        .map_err(|_| "Codex CLI sign-in is already running.")?;
    if status(&cli).await? == AuthStatus::SignedIn {
        return Ok(AuthStatus::SignedIn);
    }
    let exit = timeout(
        Duration::from_secs(300),
        command(&cli).arg("login").stdout(Stdio::null()).status(),
    )
    .await
    .map_err(|_| "Codex CLI sign-in timed out.")?
    .map_err(|_| "Could not start Codex CLI sign-in.")?;
    if !exit.success() {
        return Err("Codex CLI did not complete sign-in.");
    }
    status(&cli).await
}

pub(super) async fn complete(
    messages: &[Message],
    tools: &[ToolDefinition],
    config: &LlmConfig,
) -> Result<CompletionResponse, ProviderError> {
    let cli = CliExecutable::find("codex").ok_or_else(|| {
        ProviderError::Configuration(
            "Install the Codex CLI and sign in from Atomic Settings.".into(),
        )
    })?;
    let workdir = tempfile::tempdir().map_err(process_error)?;
    let instructions_file = workdir.path().join("instructions.txt");
    std::fs::write(&instructions_file, system_prompt(messages, tools)).map_err(process_error)?;
    let transcript: Vec<_> = messages
        .iter()
        .filter(|m| m.role != MessageRole::System)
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

    // Use a fresh text-only session. Atomic executes its own note tools after
    // validating the requested tool name, never through the Codex workspace.
    let mut command = command(&cli);
    command
        .current_dir(workdir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .args([
            "--ask-for-approval",
            "never",
            "exec",
            "--sandbox",
            "read-only",
            "--skip-git-repo-check",
            "--ephemeral",
            "--ignore-user-config",
            "--ignore-rules",
            "--disable",
            "shell_tool",
            "--disable",
            "unified_exec",
            "--disable",
            "hooks",
            "--disable",
            "apps",
            "--disable",
            "plugins",
            "--disable",
            "multi_agent",
            "--disable",
            "multi_agent_v2",
            "--disable",
            "in_app_browser",
            "--disable",
            "browser_use",
            "--disable",
            "computer_use",
            "--disable",
            "image_generation",
            "-c",
            "web_search=\"disabled\"",
            "-c",
            "project_doc_max_bytes=0",
            "--color",
            "never",
            "-c",
        ])
        .arg(format!(
            "model_instructions_file={}",
            json!(instructions_file)
        ));
    if let Some(schema) = schema {
        let schema_file = workdir.path().join("schema.json");
        std::fs::write(&schema_file, schema.to_string()).map_err(process_error)?;
        command.arg("--output-schema").arg(schema_file);
    }

    let mut child = command.arg("-").spawn().map_err(process_error)?;
    let mut stdin = child.stdin.take().expect("piped Codex CLI stdin");
    let send = async move {
        stdin.write_all(input.as_bytes()).await?;
        stdin.shutdown().await
    };
    let (output, sent) = timeout(Duration::from_secs(180), async {
        tokio::join!(child.wait_with_output(), send)
    })
    .await
    .map_err(|_| ProviderError::Network("Codex CLI did not respond within 180 seconds.".into()))?;
    let output = output.map_err(process_error)?;
    if !output.status.success() {
        return Err(ProviderError::Configuration(
            "Codex CLI could not complete the request. Check sign-in, CLI version, and account limits.".into(),
        ));
    }
    sent.map_err(process_error)?;
    let reply = String::from_utf8(output.stdout).map_err(|_| {
        ProviderError::ParseError("Codex CLI returned an unreadable response.".into())
    })?;
    let (content, tool_calls) = if tools.is_empty() {
        (reply.trim().to_string(), None)
    } else {
        let turn: Value = serde_json::from_str(&reply).map_err(|_| {
            ProviderError::ParseError("Codex CLI returned an invalid Atomic turn.".into())
        })?;
        decode_atomic_turn(Some(turn), tools)?
    };
    let finish_reason = if tool_calls.is_some() {
        "tool_calls"
    } else {
        "stop"
    };
    Ok(CompletionResponse {
        content,
        tool_calls,
        finish_reason: Some(finish_reason.into()),
        native_finish_reason: None,
        completion_tokens: None,
        upstream_provider: Some("OpenAI Codex CLI".into()),
        generation_id: None,
    })
}

fn process_error(_: std::io::Error) -> ProviderError {
    ProviderError::Configuration("Atomic could not run the installed Codex CLI.".into())
}
