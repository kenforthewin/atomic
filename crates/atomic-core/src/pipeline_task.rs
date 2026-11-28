//! Draft pipeline scheduled task.
//!
//! Picks up autosaved atoms whose content is durable but whose AI pipeline
//! has not been explicitly finalized by the foreground client.
//!
//! Dispatched through `scheduler::runner`, which owns the `task_runs`
//! ledger claim, `last_run` advance, and event emission — this type only
//! supplies the work and its due-ness predicate (see [`DraftPipelineTask::is_due`]).

use crate::scheduler::{state as task_state, ScheduledTask, TaskContext, TaskError};
use crate::AtomicCore;
use async_trait::async_trait;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use std::sync::Arc;
use std::time::Duration;

pub struct DraftPipelineTask;

const TASK_ID: &str = "draft_pipeline";
const DEFAULT_INTERVAL: Duration = Duration::from_secs(60);
const DEFAULT_QUIET_MINUTES: i64 = 1;

#[async_trait]
impl ScheduledTask for DraftPipelineTask {
    fn id(&self) -> &'static str {
        TASK_ID
    }

    fn display_name(&self) -> &'static str {
        "Draft pipeline"
    }

    fn default_interval(&self) -> Duration {
        DEFAULT_INTERVAL
    }

    /// Work-gated, not just interval-gated: due when enabled, the interval
    /// has elapsed, AND a run would find something — exactly the two things
    /// [`Self::run`] does. A draft past its quiet window needs enqueueing;
    /// queued jobs that are due need processing, but only when this core
    /// executes its own pipeline (a host that turned inline execution off
    /// drains the ledger itself, and `run`'s processing step is a no-op).
    ///
    /// The bare interval this replaces made every database due every
    /// minute whether or not it had drafts. Hosts that poll many databases
    /// read "due" as "has work": the cloud dispatcher's full scan found
    /// nearly every tenant busy on every pass and held all their
    /// connection pools open at once, exhausting the cluster. Storage
    /// errors read as "not due" — the next tick retries the check.
    async fn is_due(&self, core: &AtomicCore) -> bool {
        if !task_state::is_due(core, TASK_ID, DEFAULT_INTERVAL, true).await {
            return false;
        }
        let storage = core.storage();
        let cutoff = draft_cutoff(quiet_minutes(core).await).to_rfc3339();
        if storage.has_due_drafts_sync(&cutoff).await.unwrap_or(false) {
            return true;
        }
        core.inline_pipeline()
            && storage
                .count_due_pipeline_jobs_sync(&Utc::now().to_rfc3339())
                .await
                .is_ok_and(|due| due > 0)
    }

    async fn run(&self, core: &AtomicCore, ctx: &TaskContext) -> Result<(), TaskError> {
        let quiet_minutes = quiet_minutes(core).await;
        let cutoff = draft_cutoff(quiet_minutes);
        let on_event = {
            let cb = Arc::clone(&ctx.embedding_event_cb);
            move |event| cb(event)
        };

        let queued_count = core
            .process_pending_embeddings_due(cutoff, on_event)
            .await
            .map_err(TaskError::from)?;

        tracing::info!(
            quiet_minutes,
            queued_count,
            "[draft_pipeline] scheduler run complete"
        );

        Ok(())
    }
}

/// Drafts updated at or before this instant have been quiet long enough
/// for the scheduler to take them over from the foreground client.
fn draft_cutoff(quiet_minutes: i64) -> DateTime<Utc> {
    Utc::now() - ChronoDuration::minutes(quiet_minutes)
}

async fn quiet_minutes(core: &AtomicCore) -> i64 {
    let settings = match core.storage().get_all_settings_sync().await {
        Ok(s) => s,
        Err(_) => return DEFAULT_QUIET_MINUTES,
    };
    settings
        .get("task.draft_pipeline.quiet_minutes")
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|minutes| *minutes > 0)
        .unwrap_or(DEFAULT_QUIET_MINUTES)
}
