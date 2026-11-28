# PgBouncer in front of the tenant databases (DEPLOY.md §6).
#
# Transaction pooling for the data plane: the pod's tenant pools connect
# here (ATOMIC_CLOUD_TENANT_POOLER_URL), so Postgres server connections
# scale with concurrent transactions instead of with cached tenants.
# Operational paths (provisioning, migrations, backups, the reaper) keep
# connecting to Postgres directly — they hold session advisory locks.
#
# Alpine's package, not a third-party image: one small, auditable layer.
# ≥ 1.21 is required (prepared statements in transaction mode; sqlx caches
# named statements per connection). Alpine 3.22 ships 1.24.
FROM alpine:3.22

RUN apk add --no-cache pgbouncer \
 && adduser -D -H -s /sbin/nologin pgbouncer \
 && rm -f /etc/pgbouncer/pgbouncer.ini \
 && chown pgbouncer:pgbouncer /etc/pgbouncer

COPY --chmod=0755 pgbouncer/entrypoint.sh /usr/local/bin/pgbouncer-entrypoint

# PgBouncer refuses to run as root.
USER pgbouncer
EXPOSE 6432
ENTRYPOINT ["pgbouncer-entrypoint"]
