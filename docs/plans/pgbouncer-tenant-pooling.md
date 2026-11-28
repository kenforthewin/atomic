# PgBouncer for Tenant Connections

## Status

**Implemented, dark** (2026-11-28; branch `feat/pgbouncer-tenant-pooling`):
code, deploy stack, pooled CI job, and docs. Rollout steps 1–2 ship
together (PgBouncer runs; the data plane stays direct until
`ATOMIC_CLOUD_TENANT_POOLING` is set). Supersedes the hand-rolled "pod-wide tenant
connection budget in `AccountCache`" sketched during the 2026-11
connection-exhaustion incident (`atomic-cloud-scaling.md` §2). Realizes
the fleet-scale topology `crates/atomic-cloud/DEPLOY.md` §6 already
describes, for the data plane only.

## Problem

Every cached tenant holds its own sqlx pool against the shared cluster, so
Postgres connections scale with **how many tenants are resident**, not with
how much work is in flight. With `max_connections=200` that ceiling was hit
at ~100 tenants (incident 2026-11-11 → 11-28). #241 and #242 removed the
scan's waste, and pool tuning (max 2 / idle 15s) bought headroom, but the
shape is unchanged: any burst that makes many tenants resident at once (the
hourly `task_runs_gc` cohort did, on 2026-11-28 19:58) still exhausts the
cluster — and exhaustion fails everything sharing it: backups, the reaper,
the control plane, other tenants' requests.

Two facts make app-side fixes a dead end:

- **sqlx pools drift to their max.** `PoolConnection` returns to the pool on
  a spawned task, so back-to-back queries often find no idle connection and
  open another. A pool's max is effectively its footprint.
- **sqlx has no sanctioned cross-pool limit.** `PoolOptions::parent()` is
  `#[doc(hidden)]` and returns stolen permits only when the child pool
  drops — unusable for long-lived tenant pools. The pool rewrite that might
  enable one (`PoolConnector`, launchbadge/sqlx#3582) is unmerged.

## Approach

PgBouncer in **transaction mode** between the pod's tenant pools and
Postgres. A server connection is held only for the duration of a
transaction, so server connections scale with **concurrent transactions**.
Client connections from sqlx to PgBouncer are cheap (kilobytes each), so
tenant residency stops costing database connections. Over-demand queues in
PgBouncer (`query_wait_timeout`) instead of failing.

Why PgBouncer over newer poolers (PgDog, PgDoorman, Supavisor): our tenants
are databases on one cluster under one role, created at signup. PgBouncer's
`*` fallback database serves any tenant database with no per-tenant config,
and `max_user_connections` caps server connections across all of them —
the two requirements no alternative was confirmed to meet without
per-tenant registration. Revisit if tenants split across clusters
(`cluster_id`), where PgDog's sharding becomes relevant.

### Scope: data plane through the pooler, operational paths direct

| Path | Connects via | Why |
|---|---|---|
| `AccountCache` tenant pools (requests, WebSockets, dispatcher polls + workers, quota reads, trial sweep) | **PgBouncer** | The fan-out that scales with tenants |
| Control plane pool | direct | One pool; session advisory locks (control migrations) |
| Provisioning (`provision.rs`) | direct | Creates the DB, runs migrations under a session lock |
| Fleet migration (`fleet_migration.rs`) | direct | Session advisory lock; bounded (concurrency 16) |
| Backups / restore checks (`backup.rs`, `backups.rs`) | direct | `pg_dump`; session advisory locks |
| Reaper | direct | Maintenance DB + session advisory locks |

## Changes

### 1. atomic-core: open a Postgres tenant without migrating

The cache's tenant open runs `PostgresStorage::run_migrations`, which pins a
**session** advisory lock on a detached connection — the exact pattern that
hangs under transaction pooling (DEPLOY.md §6, reproduced on 1.24). In cloud
the open shouldn't migrate at all: the boot fleet runner and the reaper own
tenant schema, and CloudAuth plus the dispatcher's migration hold already
gate tenants whose `last_migrated_version` lags.

- Add an open mode that **verifies instead of migrating**: read
  `schema_version`, fail closed with a typed error if it is below
  `PostgresStorage::target_schema_version()`. A generality refactor (no
  cloud knowledge in core); the default stays "migrate on open" for
  self-hosted Postgres.
- The rest of the open (vector-index reconcile, default-tag/settings seeds)
  is plain statements and is fine through the pooler.
- Side benefit: a tenant open drops from two connections (lock + pool) to
  one, and from ~6 queries to ~2 — cheaper scans regardless of the pooler.

### 2. atomic-cloud: a pooled URL for the data plane

- `ClusterConfig` gains `pooler_url: Option<String>` and a
  `tenant_serving_url(db_name)` method: the pooler URL when set, else the
  direct URL. `tenant_db_url` stays the direct URL and keeps every
  operational caller.
- `AccountCache::build_entry` uses `tenant_serving_url` and the verify-only
  open from change 1.
- New flag/env `--tenant-pooler-url` / `ATOMIC_CLOUD_TENANT_POOLER_URL`.
  Unset = today's behavior, so the change ships dark.
- Audit the remaining `ClusterConfig` users (`deploy.rs`, `quota_usage.rs`,
  `account_plane.rs`, `tenant_plane.rs`, `dispatcher.rs`) and put each in a
  column of the table above.
- With the pooler on, tenant pools can grow again (client connections are
  cheap): restore `tenant_pool_max_connections` to 5 and the idle timeout
  to 5 min, and drop the 2026-11-28 box overrides.

### 3. sqlx compatibility (verify, then decide)

- **Prepared statements**: sqlx caches named statements per connection.
  PgBouncer ≥ 1.21 with `max_prepared_statements > 0` tracks and rewrites
  them across server connections. Fallback if anything misbehaves:
  `statement_cache_capacity(0)` on the tenant pool's connect options (sqlx
  then uses unnamed statements, which transaction mode handles natively).
- **Startup parameters**: sqlx sends `extra_float_digits`, which PgBouncer
  rejects unless listed in `ignore_startup_parameters`. `DateStyle`,
  `client_encoding`, and `TimeZone` are tracked natively.
- **Transactions**: atomic-core's Postgres storage opens 16 transactions;
  confirm none spans an external call (provider HTTP, LLM), or it would
  pin a server connection for the call's duration.
- **Session state**: no `SET`, `LISTEN`, or session advisory locks on tenant
  databases after change 1 (audited 2026-11-28). The planned cross-pod
  event relay (LISTEN/NOTIFY) must use a direct connection.

### 4. Deploy: the PgBouncer service

- `deploy/pgbouncer.dockerfile`: Alpine + the distro `pgbouncer` package,
  pinned to ≥ 1.21 (built like `caddy.dockerfile`, no third-party image).
- Config (generated at container start from `.env`):
  ```ini
  [databases]
  * = host=postgres port=5432          ; any tenant DB, no per-tenant config
  [pgbouncer]
  pool_mode = transaction
  auth_type = scram-sha-256
  max_client_conn = 5000                ; ≥ cache max_entries × tenant pool max
  default_pool_size = 3                 ; server conns per tenant DB
  max_user_connections = 120            ; THE cap: all tenant DBs combined
  max_prepared_statements = 200
  ignore_startup_parameters = extra_float_digits
  server_idle_timeout = 30
  query_wait_timeout = 15
  ```
- Connection budget against `max_connections=200`: PgBouncer 120 + control
  pool 25 + fleet migration ≤ 32 (deploy-time only) + backups/reaper/
  exporter ~10 + superuser reserve 3 ≈ 190.
- `expose:` only (never published); `nofile` raised like the pod's.

### 5. Observability

- `prometheus-community/pgbouncer_exporter`, scraped by grafana-alloy.
- Alerts: clients waiting > 0 sustained 1 min (queueing; the new "first
  signal"), max wait > 5s, server connections ≥ 90% of
  `max_user_connections`. Keep the existing Postgres connection alert.
- Dashboard: server connections in use vs cap, client waits, per-DB pool
  counts.

## Testing

- `docker-compose.test.yml`: add a PgBouncer service (same config, port
  6433) and `ATOMIC_TEST_POOLER_URL`. The cloud test support sets
  `pooler_url` from it.
- CI: run the atomic-cloud integration suites both ways (direct and
  pooled). Pooled is the sqlx-compatibility proof: prepared statements,
  transactions, `FOR UPDATE SKIP LOCKED` claims, pgvector types.
- New tests: many tenants opened concurrently through a pooler with a tiny
  server cap never hang (regression for the session lock); a schema-lagging
  tenant fails the verify-only open with the typed error; the same prepared
  query across more client connections than server connections.

## Rollout

1. **Code, dark**: changes 1–2, pooled CI job green. Merge; deploy with
   `ATOMIC_CLOUD_TENANT_POOLING` unset (no behavior change).
2. **Pooler, idle**: the same deploy starts PgBouncer; verify `psql`
   through it to a tenant DB and the exporter's metrics.
3. **Cut over**: set `ATOMIC_CLOUD_TENANT_POOLING=on` in `.env` (compose
   then fills `ATOMIC_CLOUD_TENANT_POOLER_URL`), restart the pod.
   Watch a full scan and the hourly gc cohort. **Rollback**: unset and
   restart; the direct path is unchanged.
4. **Retune**: restore tenant pool defaults (change 2), drop the box
   overrides, watch a day of scans.
5. **Docs**: DEPLOY.md §6 (topology, budget, the verify-only open),
   `atomic-cloud-scaling.md` #1/#2 (the cap now lives in PgBouncer),
   MONITORING.md (new alerts), `.env.example`.

## Open questions

- ~~**PgBouncer version on Alpine**~~: Alpine 3.22 ships 1.24.0.
- ~~**Verify-only open vs a transaction-scoped migration lock**~~:
  verify-only (`PgSchemaPolicy::RequireCurrent`); self-hosted opens keep
  `Migrate`.
- **Numbers**: `max_user_connections = 120` and `default_pool_size = 3` are
  starting points; tune from the waiting-clients metric.
