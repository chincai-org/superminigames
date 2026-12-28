#!/usr/bin/env bash
# Deploy SuperMiniGames on a fresh Ubuntu 24.04 server (T8.8 deployment guide).
#
# Run from a checkout of this repository, as root, on the target server:
#
#   sudo ./ops/deploy.sh <yourdomain> [letsencrypt-email]
#
# The script is idempotent: rerun it after `git pull` to rebuild and restart
# with the new code. It never writes secrets; the env file it seeds under
# /etc/smg/smg.env must be filled in by the operator on the server (SEC-12).
#
# Resulting layout:
#   /opt/smg/bin/superminigames-server   release binary (systemd unit)
#   /opt/smg/web                         built web app (SMG_WEB_ROOT)
#   /opt/smg/migrations                  applied with sqlx migrate run
#   /etc/smg/smg.env                     secrets/config, 0640 root:smg_app
#   /etc/smg/tls/{fullchain,privkey}.pem certbot deploy-hook copies
#   /var/www/smg                         ACME HTTP-01 webroot (SMG_ACME_ROOT)
#   /var/backups/smg                     nightly pg_dump -Fc (14 days kept)
#
# Spec references: SEC-11 (least-privilege DB user), SEC-12 (secrets in env),
# SEC-14 (log retention), SEC-1/T-SEC-10 (TLS only, plaintext redirect),
# SRV-13 (web app served from the same host), PLAN 8.2/8.3.

set -euo pipefail

DOMAIN="${1:-}"
LE_EMAIL="${2:-}"
if [ -z "$DOMAIN" ]; then
  echo "usage: sudo $0 <domain> [letsencrypt-email]" >&2
  exit 2
fi
if [ "$(id -u)" -ne 0 ]; then
  echo "deploy.sh must run as root (use sudo)" >&2
  exit 2
fi

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
if [ ! -f "$ROOT/Cargo.toml" ] || [ ! -d "$ROOT/web" ] || [ ! -d "$ROOT/migrations" ]; then
  echo "deploy.sh must run from a superminigames checkout (missing Cargo.toml, web/ or migrations/ under $ROOT)" >&2
  exit 2
fi

SERVICE_USER="smg_app"
DB_NAME="superminigames"
DB_ROLE="smg_app"
# Unix-socket peer auth: the OS user smg_app maps to the DB role smg_app, so no
# database password exists on disk (SEC-11, SEC-12). sqlx parses the leading
# `/` of the `host` query parameter as a socket path.
DATABASE_URL="postgres://${DB_ROLE}@/${DB_NAME}?host=/var/run/postgresql"
APP_DIR="/opt/smg"
WEB_ROOT="$APP_DIR/web"
ETC_DIR="/etc/smg"
TLS_DIR="$ETC_DIR/tls"
ENV_FILE="$ETC_DIR/smg.env"
ACME_ROOT="/var/www/smg"
BACKUP_DIR="/var/backups/smg"
UNIT_NAME="superminigames.service"
CERT_HOOK="/usr/local/sbin/smg-install-certs.sh"
BACKUP_SCRIPT="/usr/local/sbin/smg-backup.sh"

export RUSTUP_HOME="/usr/local/rustup"
export CARGO_HOME="/usr/local/cargo"
export PATH="$CARGO_HOME/bin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"

log() { printf '==> %s\n' "$*"; }
die() { printf 'deploy.sh: %s\n' "$*" >&2; exit 1; }

# --------------------------------------------------------------------------
# 1. Packages
# --------------------------------------------------------------------------
log "installing system packages"
export DEBIAN_FRONTEND=noninteractive
apt-get update -y
apt-get install -y --no-install-recommends \
  ca-certificates curl gnupg build-essential pkg-config \
  postgresql postgresql-contrib certbot ufw \
  rsync openssl

# Node: Vite 7 needs ^20.19.0 || >=22.12.0; Ubuntu 24.04 ships 18, so install
# the NodeSource 22.x LTS line when the local node is missing or too old.
node_ok() {
  command -v node >/dev/null 2>&1 || return 1
  local v major minor
  v="$(node -v | sed 's/^v//')"
  major="${v%%.*}"
  minor="$(printf '%s' "$v" | cut -d. -f2)"
  [ "$major" -gt 22 ] && return 0
  [ "$major" -eq 22 ] && [ "$minor" -ge 12 ] && return 0
  [ "$major" -eq 20 ] && [ "$minor" -ge 19 ] && return 0
  return 1
}
if ! node_ok; then
  log "installing Node.js 22 LTS (NodeSource)"
  curl -fsSL https://deb.nodesource.com/setup_22.x | bash -
  apt-get install -y --no-install-recommends nodejs
fi
node_ok || die "node $(node -v 2>/dev/null) is too old for Vite 7 (need >=20.19 or >=22.12)"

# Rust: rust-toolchain.toml pins 1.100.0, so a distro rustc is not usable.
if [ ! -x "$CARGO_HOME/bin/cargo" ]; then
  log "installing rustup (system-wide, $CARGO_HOME)"
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
    | sh -s -- -y --no-modify-path --default-toolchain none
fi
TOOLCHAIN="$(sed -n 's/^channel *= *"\(.*\)"/\1/p' "$ROOT/rust-toolchain.toml" | head -n1)"
[ -n "$TOOLCHAIN" ] || die "cannot read the channel from rust-toolchain.toml"
log "rust toolchain $TOOLCHAIN + wasm32 target"
rustup toolchain install "$TOOLCHAIN" --profile minimal >/dev/null
rustup target add wasm32-unknown-unknown --toolchain "$TOOLCHAIN" >/dev/null

# wasm-bindgen CLI must match the wasm-bindgen crate version in Cargo.lock.
WB_VERSION="$(awk '/^name = "wasm-bindgen"$/{p=1;next} p&&/^version/{gsub(/version = "|"/,"");print;exit}' "$ROOT/Cargo.lock")"
[ -n "$WB_VERSION" ] || die "cannot read wasm-bindgen version from Cargo.lock"
if ! command -v wasm-bindgen >/dev/null 2>&1 \
  || [ "$(wasm-bindgen --version | awk '{print $2}')" != "$WB_VERSION" ]; then
  log "installing wasm-bindgen-cli $WB_VERSION"
  cargo install wasm-bindgen-cli --version "$WB_VERSION" --locked
fi
if ! command -v sqlx >/dev/null 2>&1; then
  # --no-default-features + postgres,rustls keeps OpenSSL and the sqlite/mysql
  # backends out of the tool (sqlx-cli 0.9.1, same sqlx version as Cargo.lock).
  log "installing sqlx-cli 0.9.1"
  cargo install sqlx-cli --version 0.9.1 --locked --no-default-features --features postgres,rustls
fi
for tool in cargo rustc wasm-bindgen sqlx; do
  if [ -x "$CARGO_HOME/bin/$tool" ] && [ ! -e "/usr/local/bin/$tool" ]; then
    ln -s "$CARGO_HOME/bin/$tool" "/usr/local/bin/$tool"
  fi
done
chmod -R a+rX "$RUSTUP_HOME" "$CARGO_HOME" 2>/dev/null || true

# --------------------------------------------------------------------------
# 2. Service account, directories, database (SEC-11)
# --------------------------------------------------------------------------
log "creating service account $SERVICE_USER and directories"
if ! id "$SERVICE_USER" >/dev/null 2>&1; then
  useradd --system --home-dir "$APP_DIR" --shell /usr/sbin/nologin "$SERVICE_USER"
fi
install -d -m 0755 "$APP_DIR" "$APP_DIR/bin" "$APP_DIR/migrations"
install -d -m 0750 -o root -g "$SERVICE_USER" "$ETC_DIR" "$TLS_DIR"
install -d -m 0700 -o root -g root "$BACKUP_DIR"
install -d -m 0755 -o root -g root "$ACME_ROOT"

log "creating database $DB_NAME and least-privilege role $DB_ROLE"
systemctl enable --now postgresql
as_postgres() { runuser -u postgres -- "$@"; }
if [ "$(as_postgres psql -tAc "SELECT 1 FROM pg_roles WHERE rolname='$DB_ROLE'")" != "1" ]; then
  as_postgres psql -v ON_ERROR_STOP=1 -c "CREATE ROLE $DB_ROLE LOGIN"
fi
if [ "$(as_postgres psql -tAc "SELECT 1 FROM pg_database WHERE datname='$DB_NAME'")" != "1" ]; then
  as_postgres createdb -O "$DB_ROLE" "$DB_NAME"
fi
as_postgres psql -v ON_ERROR_STOP=1 -d "$DB_NAME" -c "ALTER DATABASE $DB_NAME OWNER TO $DB_ROLE" >/dev/null
# citext is a trusted extension, but creating it before the migrations run as
# the unprivileged role keeps migration 0001's CREATE EXTENSION a no-op.
as_postgres psql -v ON_ERROR_STOP=1 -d "$DB_NAME" -c "CREATE EXTENSION IF NOT EXISTS citext" >/dev/null

# --------------------------------------------------------------------------
# 3. Build server, wasm client and web app
# --------------------------------------------------------------------------
log "building release server and web app from $ROOT"
export SQLX_OFFLINE=true
export SQLX_OFFLINE_DIR="$ROOT/.sqlx"
[ -d "$SQLX_OFFLINE_DIR" ] || die "missing .sqlx/ offline query cache; run 'cargo sqlx prepare --workspace' on a dev machine and commit it"
if ! cargo build --release -p superminigames-server; then
  die "cargo build failed (if a sqlx query is new, run 'cargo sqlx prepare --workspace' on a dev machine and commit .sqlx/)"
fi
PROFILE=release bash "$ROOT/web/scripts/build-wasm.sh"
( cd "$ROOT/web" && npm ci --no-audit --no-fund && npm run build )

log "installing artifacts into $APP_DIR"
install -m 0755 "$ROOT/target/release/superminigames-server" "$APP_DIR/bin/superminigames-server"
rsync -a --delete "$ROOT/web/dist/" "$WEB_ROOT/"
chmod -R a+rX "$WEB_ROOT"
rsync -a --delete "$ROOT/migrations/" "$APP_DIR/migrations/"
chmod -R a+rX "$APP_DIR/migrations"

# --------------------------------------------------------------------------
# 4. TLS certificate (Let's Encrypt, HTTP-01)
# --------------------------------------------------------------------------
log "installing the certbot deploy hook"
cat > "$CERT_HOOK" <<'HOOK'
#!/usr/bin/env bash
# certbot deploy hook: copy the renewed cert and key where the server reads
# them. The server reloads the pair on the next handshake after the files
# change (PLAN 8.1), so no restart (and no lost live match, SRV-8) is needed.
set -euo pipefail
LINEAGE="${RENEWED_LINEAGE:?RENEWED_LINEAGE is not set}"
install -m 0644 -o root -g smg_app "$LINEAGE/fullchain.pem" /etc/smg/tls/fullchain.pem
install -m 0640 -o root -g smg_app "$LINEAGE/privkey.pem" /etc/smg/tls/privkey.pem
HOOK
chmod 0755 "$CERT_HOOK"
install -d -m 0755 /etc/letsencrypt/renewal-hooks/deploy
install -m 0755 "$CERT_HOOK" /etc/letsencrypt/renewal-hooks/deploy/smg-install-certs.sh

if [ ! -s "$TLS_DIR/fullchain.pem" ] || [ ! -s "$TLS_DIR/privkey.pem" ]; then
  log "issuing the first certificate for $DOMAIN (standalone: the server needs a cert to start)"
  # The first certificate cannot use the webroot listener, because the server
  # that answers :80 will not start until the cert files exist. standalone
  # binds :80 once; the reconfigure step below switches renewal to webroot
  # through the running server so renewals never need downtime.
  CERTBOT_ARGS=(certonly --non-interactive --agree-tos --standalone -d "$DOMAIN" --deploy-hook "$CERT_HOOK")
  if [ -n "$LE_EMAIL" ]; then
    CERTBOT_ARGS+=(-m "$LE_EMAIL")
  else
    CERTBOT_ARGS+=(--register-unsafely-without-email)
  fi
  certbot "${CERTBOT_ARGS[@]}"
  "$CERT_HOOK" || true
  if [ ! -s "$TLS_DIR/fullchain.pem" ]; then
    # certbot ran the hook with RENEWED_LINEAGE unset; copy the lineage now.
    RENEWED_LINEAGE="/etc/letsencrypt/live/$DOMAIN" "$CERT_HOOK"
  fi
fi
# Ensure the deploy hook's output is readable by the service account.
chown root:"$SERVICE_USER" "$TLS_DIR/fullchain.pem" "$TLS_DIR/privkey.pem"
chmod 0644 "$TLS_DIR/fullchain.pem"
chmod 0640 "$TLS_DIR/privkey.pem"
log "enabling the certbot renewal timer"
systemctl enable --now certbot.timer >/dev/null 2>&1 || true

# --------------------------------------------------------------------------
# 5. Environment file (SEC-12: filled in by the operator, never by this script)
# --------------------------------------------------------------------------
if [ ! -f "$ENV_FILE" ]; then
  log "seeding $ENV_FILE (operator must replace the REPLACE_ME values)"
  umask 027
  cat > "$ENV_FILE" <<ENV
# SuperMiniGames server environment (SEC-12). Mode 0640 root:${SERVICE_USER}.
# Replace every REPLACE_ME value, then re-run ops/deploy.sh.
DATABASE_URL=${DATABASE_URL}
SMG_EMAIL_DSN=REPLACE_ME
SMG_EMAIL_FROM=REPLACE_ME
SMG_PUBLIC_BASE_URL=https://${DOMAIN}
SMG_ALLOWED_ORIGINS=https://${DOMAIN}
SMG_TLS_CERT=${TLS_DIR}/fullchain.pem
SMG_TLS_KEY=${TLS_DIR}/privkey.pem
SMG_WEB_ROOT=${WEB_ROOT}
SMG_ACME_ROOT=${ACME_ROOT}
SMG_HTTP_REDIRECT_ADDR=0.0.0.0:80
# Optional (defaults shown where commented):
# SMG_BIND_ADDR=0.0.0.0:443
# SMG_METRICS_ADDR=127.0.0.1:9090
# SMG_LOG=info
# SMG_PEPPER_FILE=/etc/smg/pepper
# SMG_RECORD_REPLAYS=false
ENV
  umask 022
fi
chown root:"$SERVICE_USER" "$ENV_FILE"
chmod 0640 "$ENV_FILE"

# --------------------------------------------------------------------------
# 6. Migrations (run before the new binary starts, PLAN 8.2)
# --------------------------------------------------------------------------
log "running database migrations as $DB_ROLE"
runuser -u "$SERVICE_USER" -- env HOME="$APP_DIR" "$CARGO_HOME/bin/sqlx" migrate run \
  --source "$APP_DIR/migrations" \
  --database-url "$DATABASE_URL" \
  --no-dotenv

# --------------------------------------------------------------------------
# 7. systemd units: server, nightly backup
# --------------------------------------------------------------------------
log "writing $UNIT_NAME and the nightly backup timer"
cat > "/etc/systemd/system/$UNIT_NAME" <<UNIT
[Unit]
Description=SuperMiniGames server (API, WebSocket, web app, TLS)
After=network-online.target postgresql.service
Wants=network-online.target
Requires=postgresql.service

[Service]
User=$SERVICE_USER
Group=$SERVICE_USER
EnvironmentFile=$ENV_FILE
ExecStart=$APP_DIR/bin/superminigames-server
# Non-root process, allowed to bind :443 and :80.
AmbientCapabilities=CAP_NET_BIND_SERVICE
CapabilityBoundingSet=CAP_NET_BIND_SERVICE
NoNewPrivileges=true
ProtectSystem=full
ProtectHome=true
PrivateTmp=true
# One task per connection (PERF-3); the load target is 100k connections
# (T8.3), so the default 1024 fd limit is far too small.
LimitNOFILE=200000
# SIGTERM triggers the graceful shutdown path (PLAN 8.2).
KillSignal=SIGTERM
TimeoutStopSec=30
Restart=on-failure
RestartSec=5

[Install]
WantedBy=multi-user.target
UNIT

cat > "$BACKUP_SCRIPT" <<BACKUP
#!/usr/bin/env bash
# Nightly logical backup of the SuperMiniGames database (PLAN 8.2).
set -euo pipefail
ts="\$(date -u +%Y%m%dT%H%M%SZ)"
out="$BACKUP_DIR/${DB_NAME}-\$ts.dump"
runuser -u postgres -- pg_dump -Fc -d "$DB_NAME" -f "\$out"
chmod 0600 "\$out"
# Keep 14 days; copy off-host if you have a target (see ops/RUNBOOK.md).
find "$BACKUP_DIR" -maxdepth 1 -name '*.dump' -type f -mtime +14 -delete
BACKUP
chmod 0750 "$BACKUP_SCRIPT"

cat > /etc/systemd/system/smg-backup.service <<'UNIT'
[Unit]
Description=SuperMiniGames nightly database backup
Requires=postgresql.service
After=postgresql.service

[Service]
Type=oneshot
ExecStart=/usr/local/sbin/smg-backup.sh
UNIT

cat > /etc/systemd/system/smg-backup.timer <<'UNIT'
[Unit]
Description=SuperMiniGames nightly database backup

[Timer]
OnCalendar=*-*-* 03:30:00 UTC
RandomizedDelaySec=600
Persistent=true

[Install]
WantedBy=timers.target
UNIT

systemctl daemon-reload
systemctl enable smg-backup.timer >/dev/null
systemctl start smg-backup.timer
systemctl enable "$UNIT_NAME" >/dev/null

# --------------------------------------------------------------------------
# 8. Firewall: SSH and 443, plus 80 only for the HTTPS redirect / ACME
# --------------------------------------------------------------------------
log "configuring ufw (SSH, 443, 80)"
ufw default deny incoming >/dev/null
ufw default allow outgoing >/dev/null
ufw allow OpenSSH >/dev/null
ufw allow 443/tcp >/dev/null
ufw allow 80/tcp >/dev/null
ufw --force enable >/dev/null

# --------------------------------------------------------------------------
# 9. Start (or restart) the service once the operator has filled the env file
# --------------------------------------------------------------------------
if grep -Eq '^[A-Za-z_][A-Za-z0-9_]*=.*REPLACE_ME' "$ENV_FILE"; then
  cat <<DONE

Setup is complete except for the secrets the operator must supply.
Fill in $ENV_FILE (SMG_EMAIL_DSN, SMG_EMAIL_FROM), then re-run:

  sudo $0 $DOMAIN${LE_EMAIL:+ $LE_EMAIL}

DONE
  exit 0
fi

log "starting $UNIT_NAME"
systemctl restart "$UNIT_NAME"
sleep 2
if ! systemctl is-active --quiet "$UNIT_NAME"; then
  journalctl -u "$UNIT_NAME" -n 40 --no-pager >&2 || true
  die "$UNIT_NAME failed to start"
fi

# Switch renewal from standalone to the webroot so future renewals are served
# by the running server on :80 (SMG_ACME_ROOT) with zero downtime.
RENEWAL_CONF="/etc/letsencrypt/renewal/$DOMAIN.conf"
if ! grep -q '^authenticator *= *webroot$' "$RENEWAL_CONF" 2>/dev/null; then
  log "switching certbot renewal to webroot $ACME_ROOT"
  certbot reconfigure --non-interactive --cert-name "$DOMAIN" \
    --authenticator webroot --webroot-path "$ACME_ROOT" \
    --deploy-hook "$CERT_HOOK"
fi

log "health check"
# /healthz and /readyz live on the loopback listener (PLAN 8.3); the public
# listener only answers the app, its API and /ws.
curl -fsS --max-time 5 http://127.0.0.1:9090/healthz >/dev/null \
  || log "warning: 127.0.0.1:9090/healthz did not answer 200 (see journalctl -u $UNIT_NAME)"
curl -fsS --max-time 5 http://127.0.0.1:9090/readyz >/dev/null \
  || log "warning: 127.0.0.1:9090/readyz did not answer 200 (see journalctl -u $UNIT_NAME)"
curl -fsS --max-time 5 https://"$DOMAIN"/ >/dev/null \
  || log "warning: https://$DOMAIN/ did not answer 200 yet (DNS not pointing here?)"

log "deployed https://$DOMAIN (see ops/RUNBOOK.md for operations)"
