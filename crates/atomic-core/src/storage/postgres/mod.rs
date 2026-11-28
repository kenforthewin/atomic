//! Postgres + pgvector implementation of the Storage traits.
//!
//! This module provides a PostgresStorage backend using sqlx with pgvector
//! for vector similarity search and Postgres built-in tsvector for full-text search.
//! All methods are natively async (no spawn_blocking needed).

#[cfg(feature = "postgres")]
mod atoms;
#[cfg(feature = "postgres")]
#[cfg(feature = "postgres")]
mod chat;
#[cfg(feature = "postgres")]
mod chunks;
#[cfg(feature = "postgres")]
mod clusters;
#[cfg(feature = "postgres")]
mod feeds;
#[cfg(feature = "postgres")]
mod oauth;
#[cfg(feature = "postgres")]
mod reports;
#[cfg(feature = "postgres")]
mod retry;
#[cfg(feature = "postgres")]
mod search;
#[cfg(feature = "postgres")]
mod settings;
#[cfg(feature = "postgres")]
mod tags;
#[cfg(feature = "postgres")]
mod task_runs;
#[cfg(feature = "postgres")]
mod wiki;

#[cfg(feature = "postgres")]
use crate::error::AtomicCoreError;
#[cfg(feature = "postgres")]
use crate::storage::traits::*;
#[cfg(feature = "postgres")]
use async_trait::async_trait;
#[cfg(feature = "postgres")]
use sqlx::PgPool;
#[cfg(feature = "postgres")]
use std::time::Duration;

/// Tunables for the Postgres connection pool.
///
/// Defaults match the historical hard-coded values (50 connections, 10s
/// acquire timeout, no idle/lifetime caps) so existing deployments keep their
/// behavior. Override via the `ATOMIC_PG_*` environment variables or by
/// constructing this struct directly and calling
/// [`PostgresStorage::connect_with_config`].
///
/// Environment variables (all optional):
///   - `ATOMIC_PG_MAX_CONNECTIONS` — pool max size
///   - `ATOMIC_PG_ACQUIRE_TIMEOUT_SECS` — wait time before acquire fails
///   - `ATOMIC_PG_IDLE_TIMEOUT_SECS` — close idle connections after N seconds
///   - `ATOMIC_PG_MAX_LIFETIME_SECS` — recycle connections after N seconds
///   - `ATOMIC_PG_SLOW_QUERY_MS` — log queries slower than this at WARN
///     (set to 0 to disable; default 1000ms)
#[cfg(feature = "postgres")]
#[derive(Debug, Clone)]
pub struct PgPoolConfig {
    pub max_connections: u32,
    pub acquire_timeout: Duration,
    pub idle_timeout: Option<Duration>,
    pub max_lifetime: Option<Duration>,
    /// When set, sqlx logs any statement slower than this threshold at WARN
    /// via `tracing` (target = `sqlx::query`). Setting this to `None` (env
    /// value `0`) disables slow-query logging entirely.
    pub slow_query_threshold: Option<Duration>,
}

#[cfg(feature = "postgres")]
impl PgPoolConfig {
    /// Build a config from `ATOMIC_PG_*` environment variables, falling back
    /// to library defaults for anything unset.
    pub fn from_env() -> Self {
        fn parse_secs(name: &str) -> Option<Duration> {
            std::env::var(name)
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .map(Duration::from_secs)
        }
        let slow_query_threshold = std::env::var("ATOMIC_PG_SLOW_QUERY_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .map(|ms| {
                if ms == 0 {
                    None
                } else {
                    Some(Duration::from_millis(ms))
                }
            })
            .unwrap_or(Some(Duration::from_millis(1000)));
        Self {
            max_connections: std::env::var("ATOMIC_PG_MAX_CONNECTIONS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(50),
            acquire_timeout: parse_secs("ATOMIC_PG_ACQUIRE_TIMEOUT_SECS")
                .unwrap_or_else(|| Duration::from_secs(10)),
            idle_timeout: parse_secs("ATOMIC_PG_IDLE_TIMEOUT_SECS"),
            max_lifetime: parse_secs("ATOMIC_PG_MAX_LIFETIME_SECS"),
            slow_query_threshold,
        }
    }
}

#[cfg(feature = "postgres")]
impl Default for PgPoolConfig {
    fn default() -> Self {
        Self::from_env()
    }
}

/// What opening a Postgres-backed core does about the database's schema.
#[cfg(feature = "postgres")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PgSchemaPolicy {
    /// Bring the schema up to [`PostgresStorage::target_schema_version`],
    /// serializing concurrent openers on a **session** advisory lock. The
    /// right default wherever this process owns the database's schema.
    #[default]
    Migrate,
    /// Never write schema: require the database to be at (or past) the
    /// target already, failing with [`AtomicCoreError::SchemaBehind`]
    /// otherwise. For hosts that migrate databases out of band and may reach
    /// them through a transaction-pooling proxy (PgBouncer
    /// `pool_mode = transaction`), which hands each transaction whichever
    /// server connection is free — so a session-scoped lock taken through
    /// it can be stranded on a connection the opener never sees again.
    RequireCurrent,
}

/// Sentinel `db_id` for the global settings tier.
///
/// Postgres has no `registry.db`, so one settings table serves both roles
/// SQLite separates physically: registry-role rows (provider/model config,
/// setup claim) live under this sentinel, per-DB rows (task.{id}.*
/// scheduler state, seed flags) under their logical database id. Must stay
/// in sync with the literal in `migrations/021_settings_db_id.sql` and
/// `migrations/022_settings_db_id_backfill.sql`.
#[cfg(feature = "postgres")]
pub(crate) const GLOBAL_SETTINGS_DB_ID: &str = "_global";

/// Embedded migration registry: `(version, sql)`. Each migration's SQL
/// inserts its own `schema_version` row. The registry's maximum version is
/// the compiled schema target ([`PostgresStorage::target_schema_version`]).
#[cfg(feature = "postgres")]
const MIGRATIONS: &[(i32, &str)] = &[
    (1, include_str!("migrations/001_initial.sql")),
    (2, include_str!("migrations/002_add_db_id.sql")),
    (3, include_str!("migrations/003_add_error_columns.sql")),
    (4, include_str!("migrations/004_wiki_proposals.sql")),
    (5, include_str!("migrations/005_autotag_target.sql")),
    (6, include_str!("migrations/006_oauth.sql")),
    (7, include_str!("migrations/007_briefings.sql")),
    (8, include_str!("migrations/008_global_search_vectors.sql")),
    (9, include_str!("migrations/009_atom_links.sql")),
    (10, include_str!("migrations/010_pipeline_jobs.sql")),
    (11, include_str!("migrations/011_edges_status.sql")),
    (12, include_str!("migrations/012_autotag_description.sql")),
    (13, include_str!("migrations/013_atom_tags_source.sql")),
    (14, include_str!("migrations/014_atoms_kind.sql")),
    (15, include_str!("migrations/015_task_runs.sql")),
    (16, include_str!("migrations/016_reports.sql")),
    (
        17,
        include_str!("migrations/017_task_runs_active_unique.sql"),
    ),
    (18, include_str!("migrations/018_briefings_teardown.sql")),
    (
        19,
        include_str!("migrations/019_atom_chunks_hnsw_index.sql"),
    ),
    (20, include_str!("migrations/020_atom_positions_double.sql")),
    (21, include_str!("migrations/021_settings_db_id.sql")),
    (
        22,
        include_str!("migrations/022_settings_db_id_backfill.sql"),
    ),
    (
        23,
        include_str!("migrations/023_wiki_links_nullable_target.sql"),
    ),
    (
        24,
        include_str!("migrations/024_chat_citations_source_type.sql"),
    ),
    (
        25,
        include_str!("migrations/025_conversation_tags_mode.sql"),
    ),
    (26, include_str!("migrations/026_tag_wiki_prompts.sql")),
];

/// Postgres-backed storage implementation using sqlx + pgvector.
///
/// Each instance is scoped to a `db_id` for multi-database isolation.
/// Multiple `PostgresStorage` instances can share the same `PgPool`
/// with different `db_id` values for logical separation.
#[cfg(feature = "postgres")]
#[derive(Clone)]
pub struct PostgresStorage {
    pub(crate) pool: PgPool,
    /// Logical database ID — all queries are scoped to this value.
    pub(crate) db_id: String,
}

#[cfg(feature = "postgres")]
impl PostgresStorage {
    /// Connect to a Postgres database with a specific logical database ID,
    /// using pool tunables drawn from `ATOMIC_PG_*` environment variables.
    pub async fn connect(database_url: &str, db_id: &str) -> Result<Self, AtomicCoreError> {
        Self::connect_with_config(database_url, db_id, PgPoolConfig::from_env()).await
    }

    /// Connect with an explicit pool configuration. Bypasses the
    /// environment-variable fallback chain in `connect`.
    pub async fn connect_with_config(
        database_url: &str,
        db_id: &str,
        config: PgPoolConfig,
    ) -> Result<Self, AtomicCoreError> {
        use sqlx::postgres::PgPoolOptions;
        use sqlx::ConnectOptions;
        use std::str::FromStr;

        let mut connect_opts =
            sqlx::postgres::PgConnectOptions::from_str(database_url).map_err(|e| {
                AtomicCoreError::DatabaseOperation(format!(
                    "Invalid Postgres connection URL: {}",
                    e
                ))
            })?;

        // Quiet by default. Atomic emits its own structured logs at the call
        // sites that matter; sqlx's `Executed query` line is noisy and only
        // useful in debug. Slow-query logging stays on (configurable below).
        connect_opts = connect_opts.log_statements(log::LevelFilter::Off);
        if let Some(threshold) = config.slow_query_threshold {
            connect_opts = connect_opts.log_slow_statements(log::LevelFilter::Warn, threshold);
        } else {
            connect_opts =
                connect_opts.log_slow_statements(log::LevelFilter::Off, Duration::default());
        }

        let mut opts = PgPoolOptions::new()
            .max_connections(config.max_connections)
            .acquire_timeout(config.acquire_timeout);
        if let Some(idle) = config.idle_timeout {
            opts = opts.idle_timeout(idle);
        }
        if let Some(lifetime) = config.max_lifetime {
            opts = opts.max_lifetime(lifetime);
        }

        let pool = opts.connect_with(connect_opts).await.map_err(|e| {
            AtomicCoreError::DatabaseOperation(format!("Postgres connection failed: {}", e))
        })?;
        Ok(Self {
            pool,
            db_id: db_id.to_string(),
        })
    }

    /// Create a new PostgresStorage sharing the same pool but with a different db_id.
    /// Used by DatabaseManager to create lightweight cores for different databases.
    pub fn with_db_id(&self, db_id: &str) -> Self {
        Self {
            pool: self.pool.clone(),
            db_id: db_id.to_string(),
        }
    }

    /// Get a reference to the connection pool (for test cleanup, etc.)
    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Initialize the schema — runs migrations on the caller's runtime.
    pub async fn initialize(&self) -> Result<(), AtomicCoreError> {
        self.run_migrations().await
    }

    /// Make the schema satisfy `policy`: migrate it, or verify it is
    /// already current (see [`PgSchemaPolicy`]).
    pub async fn apply_schema_policy(&self, policy: PgSchemaPolicy) -> Result<(), AtomicCoreError> {
        match policy {
            PgSchemaPolicy::Migrate => self.run_migrations().await,
            PgSchemaPolicy::RequireCurrent => {
                let current = self.schema_version().await?;
                let target = Self::target_schema_version();
                if current < target {
                    return Err(AtomicCoreError::SchemaBehind { current, target });
                }
                Ok(())
            }
        }
    }

    /// The database's recorded schema version: the highest applied
    /// migration, or `0` for a database with no `schema_version` table yet.
    ///
    /// Errors reading the version propagate — never read as `0`, which
    /// would make a populated database look fresh.
    pub async fn schema_version(&self) -> Result<i32, AtomicCoreError> {
        let table_exists: bool = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM information_schema.tables WHERE table_name = 'schema_version')"
        )
        .fetch_one(&self.pool)
        .await
        .map_err(|e| {
            AtomicCoreError::DatabaseOperation(format!("Schema version check failed: {e}"))
        })?;
        if !table_exists {
            return Ok(0);
        }
        // `schema_version.version` is INTEGER (int4); the decode type must
        // match exactly or sqlx's strict type check rejects the row.
        sqlx::query_scalar::<_, i32>("SELECT COALESCE(MAX(version), 0) FROM schema_version")
            .fetch_one(&self.pool)
            .await
            .map_err(|e| {
                AtomicCoreError::DatabaseOperation(format!("Reading schema_version failed: {e}"))
            })
    }

    /// The schema version this binary's compiled migration registry targets
    /// — the highest version in [`MIGRATIONS`], i.e. what
    /// [`initialize`](Self::initialize) brings a database to.
    ///
    /// A single-database deployment never needs this: it just calls
    /// `initialize` and is current. Hosts that run many databases on this
    /// storage backend need the compiled target to coordinate upgrades —
    /// recording which databases have been brought up to it and which still
    /// lag after a binary upgrade.
    pub const fn target_schema_version() -> i32 {
        let mut max = 0;
        let mut i = 0;
        while i < MIGRATIONS.len() {
            if MIGRATIONS[i].0 > max {
                max = MIGRATIONS[i].0;
            }
            i += 1;
        }
        max
    }

    /// Run migrations incrementally based on schema_version.
    /// Uses a Postgres advisory lock to serialize concurrent callers
    /// (e.g., parallel test threads).
    async fn run_migrations(&self) -> Result<(), AtomicCoreError> {
        let migrations = MIGRATIONS;

        // Advisory lock key — arbitrary fixed i64 to serialize migrations
        const MIGRATION_LOCK_KEY: i64 = 0x61746f6d69635f6d; // "atomic_m"

        // The advisory lock is session-level, so the lock and unlock must run
        // on the same connection. Taken through the pool, the unlock can land
        // on a different session than acquired the lock — silently failing
        // and leaving the lock held forever by an idle pooled connection,
        // deadlocking every later caller. Pin the lock to a connection
        // detached from the pool: detaching means a cancelled future drops
        // the owned connection, closing its session and releasing the lock,
        // instead of returning a lock-holding connection to the pool.
        //
        // The migration statements themselves still run through the pool —
        // the lock serializes callers; the statements don't need its session.
        let mut lock_conn = self
            .pool
            .acquire()
            .await
            .map_err(|e| {
                AtomicCoreError::DatabaseOperation(format!(
                    "Failed to acquire migration lock connection: {}",
                    e
                ))
            })?
            .detach();

        sqlx::query("SELECT pg_advisory_lock($1)")
            .bind(MIGRATION_LOCK_KEY)
            .execute(&mut lock_conn)
            .await
            .map_err(|e| {
                AtomicCoreError::DatabaseOperation(format!(
                    "Failed to acquire migration lock: {}",
                    e
                ))
            })?;

        let result = self.run_migrations_inner(migrations).await;

        // Closing the lock connection ends its session, which releases the
        // advisory lock even if an explicit unlock would have failed.
        use sqlx::Connection;
        let _ = lock_conn.close().await;

        result
    }

    async fn run_migrations_inner(
        &self,
        migrations: &[(i32, &str)],
    ) -> Result<(), AtomicCoreError> {
        // A failed read propagates (see `schema_version`): treating it as a
        // fresh database would re-run every migration against a populated
        // schema.
        let current_version = self.schema_version().await?;

        for &(version, sql) in migrations {
            if version > current_version {
                sqlx::raw_sql(sql).execute(&self.pool).await.map_err(|e| {
                    AtomicCoreError::DatabaseOperation(format!(
                        "Migration {} failed: {}",
                        version, e
                    ))
                })?;
            }
        }

        Ok(())
    }
}

#[cfg(feature = "postgres")]
#[async_trait]
impl Storage for PostgresStorage {
    async fn initialize(&self) -> StorageResult<()> {
        self.run_migrations().await
    }

    async fn shutdown(&self) -> StorageResult<()> {
        self.pool.close().await;
        Ok(())
    }

    fn storage_path(&self) -> &std::path::Path {
        // Postgres doesn't have a file path; return a placeholder
        std::path::Path::new("postgres")
    }
}

#[cfg(all(test, feature = "postgres"))]
mod tests {
    use super::*;

    #[test]
    fn target_schema_version_is_the_registry_max() {
        let max = MIGRATIONS.iter().map(|&(v, _)| v).max().unwrap();
        assert_eq!(PostgresStorage::target_schema_version(), max);
        // The registry is append-only and contiguous from 1; a gap or a
        // duplicate would skip or double-apply a migration.
        let versions: Vec<i32> = MIGRATIONS.iter().map(|&(v, _)| v).collect();
        assert_eq!(versions, (1..=max).collect::<Vec<_>>());
    }
}
