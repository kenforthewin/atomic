#!/bin/sh
# Render pgbouncer.ini + the auth file from the environment, then exec
# PgBouncer. One script serves production (deploy/docker-compose.yml), the
# local test stack (docker-compose.test.yml), and CI, so all three run the
# same configuration. Every knob below is documented in DEPLOY.md §6.
set -eu

: "${PGBOUNCER_PASSWORD:?PGBOUNCER_PASSWORD is required}"
USER_NAME="${PGBOUNCER_USER:-atomic}"
UPSTREAM_HOST="${PGBOUNCER_UPSTREAM_HOST:-postgres}"
UPSTREAM_PORT="${PGBOUNCER_UPSTREAM_PORT:-5432}"
LISTEN_PORT="${PGBOUNCER_LISTEN_PORT:-6432}"

# THE cap: server connections across every tenant database combined. Size
# it so it plus the direct paths (control pool, fleet migration, backups,
# reaper, exporters, superuser reserve) stays under Postgres max_connections.
MAX_USER_CONNECTIONS="${PGBOUNCER_MAX_USER_CONNECTIONS:-120}"
# Server connections per tenant database — that tenant's concurrent
# transactions. Over-demand waits in PgBouncer's queue.
DEFAULT_POOL_SIZE="${PGBOUNCER_DEFAULT_POOL_SIZE:-3}"
# Client connections are cheap; size for cached tenants × tenant pool max.
MAX_CLIENT_CONN="${PGBOUNCER_MAX_CLIENT_CONN:-5000}"
# How long a query may wait for a server connection before the client is
# disconnected — the backpressure ceiling, kept above the app's own
# per-operation timeouts so the app's error surfaces first.
QUERY_WAIT_TIMEOUT="${PGBOUNCER_QUERY_WAIT_TIMEOUT:-15}"
SERVER_IDLE_TIMEOUT="${PGBOUNCER_SERVER_IDLE_TIMEOUT:-30}"

CONF_DIR=/etc/pgbouncer
umask 077

# Plaintext in the auth file lets PgBouncer answer the client's SCRAM
# exchange AND log in to Postgres with SCRAM on the client's behalf.
# Double quotes inside the password are escaped by doubling (auth_file
# format).
escaped_password=$(printf '%s' "$PGBOUNCER_PASSWORD" | sed 's/"/""/g')
printf '"%s" "%s"\n' "$USER_NAME" "$escaped_password" > "$CONF_DIR/userlist.txt"

cat > "$CONF_DIR/pgbouncer.ini" <<EOF
[databases]
; Fallback entry: any database name a client asks for (every tenant's
; acct_* database, including ones provisioned after boot) connects to the
; same cluster under the client's own credentials. No per-tenant config.
* = host=$UPSTREAM_HOST port=$UPSTREAM_PORT

[pgbouncer]
listen_addr = 0.0.0.0
listen_port = $LISTEN_PORT
unix_socket_dir =

auth_type = scram-sha-256
auth_file = $CONF_DIR/userlist.txt
; Read-only stats console (SHOW POOLS/STATS) for pgbouncer_exporter.
stats_users = $USER_NAME

; A server connection is held only for one transaction. Session state
; (session advisory locks, LISTEN, session SET) cannot be used through here.
pool_mode = transaction

max_client_conn = $MAX_CLIENT_CONN
default_pool_size = $DEFAULT_POOL_SIZE
max_user_connections = $MAX_USER_CONNECTIONS
query_wait_timeout = $QUERY_WAIT_TIMEOUT
server_idle_timeout = $SERVER_IDLE_TIMEOUT

; sqlx caches named prepared statements per client connection; PgBouncer
; tracks and re-prepares them on whichever server runs the transaction.
max_prepared_statements = 200
; sqlx sends extra_float_digits at startup; PgBouncer can't track it.
ignore_startup_parameters = extra_float_digits

; Hundreds of tenant pools churn client connections; per-connection logs
; would drown everything else. Errors and stats still log.
log_connections = 0
log_disconnections = 0
EOF

exec pgbouncer "$CONF_DIR/pgbouncer.ini"
