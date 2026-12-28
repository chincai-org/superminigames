# SuperMiniGames deployment runbook

How to deploy SuperMiniGames to a **fresh Ubuntu 24.04 server**, one host, one
process. Replace `<yourdomain>` with your real domain everywhere.

`ops/deploy.sh` automates every step below; this file is the reference for what
it does, how to fill the secrets it leaves to you, and how to operate the
service afterwards.

Spec notes: deployment tooling is out of scope in `spec/SPEC.md` (`SCP-2`), so
nothing in `ops/` is traceability-tracked. The deployment choices here exist to
satisfy `SEC-1`/`T-SEC-10` (TLS 1.3 only, plain HTTP redirects only),
`SEC-11` (least-privilege database user), `SEC-12` (secrets only in env),
`SEC-14` (log retention ≤ 30 days), `SRV-13` (web app served from the same
host) and `PLAN` 8.2/8.3 (backups, health probes).

## 1. Topology

```
client ── TLS 1.3 :443 ──▶ superminigames-server (user smg_app)
                             ├─ /            built web app from /opt/smg/web   (SMG_WEB_ROOT)
                             ├─ /api/* /ws   API and WebSocket
                             └─ everything else 404
client ── HTTP :80 ──────▶ same process
                             ├─ /.well-known/acme-challenge/*  from /var/www/smg (SMG_ACME_ROOT)
                             └─ 301/308 redirect to https://<yourdomain>...
client ── 127.0.0.1:9090 ▶ /healthz /readyz /metrics  (loopback only)
```

- **No reverse proxy and no Docker.** The server terminates TLS itself and is
  the only listener, because the per-IP limits (`SEC-5`, `SEC-9`, `SEC-21`,
  `SRV-4`) key off the TLS peer address. A proxy in front would make every
  caller look like `127.0.0.1`.
- **One non-root systemd service**, `superminigames.service`, user `smg_app`,
  with `CAP_NET_BIND_SERVICE` for ports 443 and 80.
- **TLS certificate reload is live.** The server re-checks the cert/key file
  stamps at most every 10 s and swaps them per handshake, so renewals do not
  restart the process (a restart drops every match in progress, `SRV-8`).

## 2. Prerequisites

- Ubuntu 24.04 with root/sudo access.
- DNS `A` (and `AAAA` if you have IPv6) for `<yourdomain>` pointing at the
  server's public IP. Certbot HTTP-01 will fail until this resolves.
- Ports 22 (SSH), 80 and 443 reachable from the internet.
- The repository checked out on the server, e.g. `/srv/superminigames`.
- An SMTP account for transactional mail (verification and password-reset
  links). `mail` must be able to deliver from `SMG_EMAIL_FROM`.
- **Commit your working tree before deploying.** `cargo sqlx prepare
  --workspace` offline metadata under `.sqlx/` and the newer
  `migrations/0003_matches.sql`, `migrations/0004_replays.sql` must be present
  in the checkout: the server build uses `SQLX_OFFLINE=true` and applies
  everything under `migrations/`. A fresh clone that lacks either will fail to
  compile or will miss tables.

## 3. First deploy

```bash
git clone <repo-url> /srv/superminigames    # or rsync an existing checkout
cd /srv/superminigames
sudo ./ops/deploy.sh <yourdomain> admin@example.com
```

The optional second argument is the Let's Encrypt account email; without it the
account is registered without one.

On the first run the script:

1. Installs packages: PostgreSQL, certbot, ufw, build tools, Node 22 LTS
   (Vite 7 needs `^20.19.0 || >=22.12.0`; Ubuntu 24.04's `nodejs` is 18), and a
   system-wide rustup toolchain matching `rust-toolchain.toml` (`1.100.0`),
   plus the `wasm32-unknown-unknown` target, `wasm-bindgen-cli` (version read
   from `Cargo.lock`) and `sqlx-cli` 0.9.1 (`postgres,rustls` features only).
2. Creates the system user `smg_app` and the directories in section 4.
3. Creates PostgreSQL database `superminigames` owned by the login role
   `smg_app` (**not** a superuser, `SEC-11`), and pre-creates the `citext`
   extension.
4. Builds the release server, the wasm client (`PROFILE=release
   web/scripts/build-wasm.sh`) and the web app (`npm ci && npm run build`),
   then installs them into `/opt/smg`.
5. Installs the certbot deploy hook and issues the first certificate with
   `certbot certonly --standalone` (the server cannot start without the cert
   files, so the first HTTP-01 challenge is answered by certbot itself, not
   by the server).
6. Writes `/etc/smg/smg.env` from a template with `REPLACE_ME` placeholders
   for the secrets. **The script never invents or stores secrets** (`SEC-12`).
7. Runs `sqlx migrate run` as `smg_app` against `/opt/smg/migrations`.
8. Writes `superminigames.service` and the nightly backup timer, enables both,
   and configures `ufw` (SSH, 443, 80).
9. Stops with instructions because the env file still contains `REPLACE_ME`.

Fill in the env file (section 5), then re-run the same command. It skips the
completed steps, starts the service, and switches certbot renewal from
`standalone` to `webroot` via `certbot reconfigure` so future renewals are
answered by the running server on port 80 with zero downtime.

### Upgrades

```bash
cd /srv/superminigames && git pull
sudo ./ops/deploy.sh <yourdomain> admin@example.com
```

Rebuilds, installs artifacts, runs any new migrations, then restarts the
service. **A restart drops every match in progress** (`SRV-8`, `DEC-29`);
schedule upgrades when the server is quiet. Keep the previous release binary
(`/opt/smg/bin/superminigames-server`) if you want a fast rollback; there are
no down-migrations, so rolling back across a schema change means restoring the
nightly dump (section 8).

## 4. Layout on the server

| Path | Owner / mode | Purpose |
| --- | --- | --- |
| `/opt/smg/bin/superminigames-server` | root 0755 | release binary |
| `/opt/smg/web/` | root 0755 | built web app (`SMG_WEB_ROOT`) |
| `/opt/smg/migrations/` | root 0755 | migrations applied by `sqlx migrate run` |
| `/etc/smg/smg.env` | root:smg_app 0640 | all configuration and secrets |
| `/etc/smg/tls/fullchain.pem` | root:smg_app 0644 | cert from certbot |
| `/etc/smg/tls/privkey.pem` | root:smg_app 0640 | key from certbot |
| `/var/www/smg/` | root 0755 | ACME HTTP-01 webroot (`SMG_ACME_ROOT`) |
| `/var/backups/smg/` | root 0700 | nightly `pg_dump -Fc` files |
| `/usr/local/sbin/smg-install-certs.sh` | root 0755 | certbot deploy hook |
| `/usr/local/sbin/smg-backup.sh` | root 0750 | backup script |

The deploy hook copies `$RENEWED_LINEAGE/{fullchain,privkey}.pem` into
`/etc/smg/tls/`. Because the server reloads changed files within ~10 s, the
hook does not restart the service.

## 5. Environment file (`/etc/smg/smg.env`)

`superminigames.service` loads this file with `EnvironmentFile=`. The server
reads only the process environment; it never reads `.env` itself.

The template the script writes:

```bash
DATABASE_URL=postgres://smg_app@/superminigames?host=/var/run/postgresql
SMG_EMAIL_DSN=REPLACE_ME
SMG_EMAIL_FROM=REPLACE_ME
SMG_PUBLIC_BASE_URL=https://<yourdomain>
SMG_ALLOWED_ORIGINS=https://<yourdomain>
SMG_TLS_CERT=/etc/smg/tls/fullchain.pem
SMG_TLS_KEY=/etc/smg/tls/privkey.pem
SMG_WEB_ROOT=/opt/smg/web
SMG_ACME_ROOT=/var/www/smg
SMG_HTTP_REDIRECT_ADDR=0.0.0.0:80
# SMG_BIND_ADDR=0.0.0.0:443
# SMG_METRICS_ADDR=127.0.0.1:9090
# SMG_LOG=info
# SMG_PEPPER_FILE=/etc/smg/pepper
# SMG_RECORD_REPLAYS=false
```

Required values you must fill in:

- **`SMG_EMAIL_DSN`** — SMTP connection URL in lettre's form:
  - TLS on connect (port 465, recommended): `smtps://user:password@smtp.example.com:465`
  - STARTTLS (port 587): `smtp://user:password@smtp.example.com:587?tls=required`
  - An unusable URL or an unparsable `SMG_EMAIL_FROM` stops the server at
    startup (`SEC-19`), rather than at the first mail.
- **`SMG_EMAIL_FROM`** — a bare mailbox, e.g. `no-reply@<yourdomain>`.

Values the script already sets, and why they matter:

- **`SMG_ALLOWED_ORIGINS`** — comma-separated exact origins. Cookie-authenticated
  state-changing requests must carry an `Origin` header in this list
  (`SEC-6`, `require_same_origin`); otherwise they get
  `"the Origin header is not allowed"` (`401 unauthorized`). Bearer-token
  native clients are exempt. Keep this exactly `https://<yourdomain>` (plus any
  other origin you actually serve from).
- **`SMG_PUBLIC_BASE_URL`** — used for links in mail and as the trusted
  authority for the plaintext-to-HTTPS redirect. The redirect never trusts the
  caller's `Host` header when this URL has a host, so do not leave it pointing
  at localhost.
- **`SMG_WEB_ROOT`** — serves the built web app on the public listener. Unset
  keeps unmatched paths a bare 404.
- **`SMG_ACME_ROOT`** and **`SMG_HTTP_REDIRECT_ADDR`** — the optional plaintext
  listener on port 80. It answers only `/.well-known/acme-challenge/*` from the
  webroot and redirects everything else (301 for GET/HEAD, 308 otherwise) to
  `https://<yourdomain>...`. Unset `SMG_HTTP_REDIRECT_ADDR` and the process
  opens no plaintext socket at all.
- **`DATABASE_URL`** — Unix-socket peer authentication: OS user `smg_app` maps
  to PostgreSQL role `smg_app`, so no database password is stored anywhere.
  If you switch to TCP, add a password or `?sslmode=` parameters and grant
  `CONNECT` accordingly.

Optional values:

| Variable | Default | Meaning |
| --- | --- | --- |
| `SMG_BIND_ADDR` | `0.0.0.0:443` | public TLS listener |
| `SMG_METRICS_ADDR` | `127.0.0.1:9090` | loopback health/metrics listener — keep on loopback |
| `SMG_LOG` | `info` | `tracing` `EnvFilter` directive |
| `SMG_MAX_LIVE_MATCHES` | `50000` | admission cap (`PERF-7`) |
| `SMG_HASH_POOL_SIZE` | `8` | concurrent Argon2id hashes (`SEC-3`) |
| `SMG_ARGON2_M_KIB` / `_T` / `_P` | `19456` / `2` / `1` | Argon2id cost; may be raised, never lowered below the OWASP floor |
| `SMG_PEPPER_FILE` | unset | path to an optional pepper secret read at startup; unreadable path = startup error. If used: `sudo install -m 0440 -o root -g smg_app /dev/null /etc/smg/pepper`, then write ≥32 random bytes with `sudo sh -c 'openssl rand -hex 32 > /etc/smg/pepper'`. Losing it invalidates every existing password hash. |
| `SMG_RECORD_REPLAYS` | `false` | persist replay logs (`STO-3`); purged after 30 days (`STO-7`) |
| `SMG_MAX_CONNECTIONS_PER_IP` | `64` | concurrent `/ws` connections per peer address (`SEC-9`) |
| `SMG_MAX_CONNECTIONS_PER_ACCOUNT` | `4` | concurrent `/ws` connections per account (`SEC-9`) |
| `SMG_DEBUG_SEED` | unset | fixed match seed; tests only, never set in production (`SRV-10`) |

After editing the env file:

```bash
sudo systemctl restart superminigames   # required for env changes
sudo systemctl status superminigames
sudo journalctl -u superminigames -n 50 --no-pager
```

## 6. Certificates (Let's Encrypt)

What the script does:

1. First issuance: `certbot certonly --non-interactive --agree-tos --standalone
   -d <yourdomain>` (plus `-m <email>` or `--register-unsafely-without-email`).
   This works only while port 80 is free, i.e. before the service starts.
2. Deploy hook `/etc/letsencrypt/renewal-hooks/deploy/smg-install-certs.sh` copies
   the new `fullchain.pem` and `privkey.pem` to `/etc/smg/tls/` with the modes
   shown in section 4.
3. After the service is running, `certbot reconfigure --cert-name <yourdomain>
   --authenticator webroot --webroot-path /var/www/smg --deploy-hook ...`
   changes the stored renewal options to webroot. Certbot proves the change
   with a staging renewal through the running server's port-80 ACME handler
   (`SMG_ACME_ROOT`, `SMG_HTTP_REDIRECT_ADDR`). Renewals then need no downtime
   and no restart; the server picks up the new files within ~10 s.

Checks:

```bash
sudo certbot certificates                 # expiry and cert name (<yourdomain>)
cat /etc/letsencrypt/renewal/<yourdomain>.conf   # authenticator = webroot
sudo certbot renew --dry-run              # staging test through the running server
systemctl list-timers 'certbot*'          # renewal timer is enabled
```

Notes:

- Cert files must exist before the service can start: the server reads
  `SMG_TLS_CERT`/`SMG_TLS_KEY` during startup and exits with a TLS error
  otherwise.
- If you tested issuance with `--staging`, pass the same flag to `revoke`.
- Revoke/delete (only on key compromise or decommission):
  `certbot revoke --cert-name <yourdomain> --reason keycompromise`, then
  `certbot delete --cert-name <yourdomain>`.
- Renewal failures are almost always DNS (records moved or port 80 blocked).
  Check `journalctl -u certbot.service`, then test with
  `certbot renew --dry-run` (it uses the stored webroot settings and does not
  replace the live certificate).

## 7. Service operations

```bash
sudo systemctl start|stop|restart|status superminigames
sudo journalctl -u superminigames -f            # structured JSON logs
sudo systemctl is-active superminigames
```

Health endpoints (loopback listener; never exposed publicly):

```bash
curl -sS http://127.0.0.1:9090/healthz          # "ok" while the process runs
curl -sS -i http://127.0.0.1:9090/readyz        # 200 ready; 503 {"status":"not_ready"}
curl -sS http://127.0.0.1:9090/metrics | head   # Prometheus scrape for ops/grafana
```

`/readyz` answers 200 only when the database probe (`SELECT 1`, 2 s timeout)
succeeds, the server is past startup, it is below `SMG_MAX_LIVE_MATCHES`, and
the match-report storage queue is not backed up. A 503 usually means: database
down, `DATABASE_URL` wrong, or the storage writer is saturated (known at the
50k-match target, see the `T8.3` addendum in `spec/TASK.md`).

Public smoke test:

```bash
curl -sS -o /dev/null -w '%{http_code}\n' https://<yourdomain>/            # 200 web app
curl -sS -o /dev/null -w '%{http_code}\n' http://<yourdomain>/             # 301/308 -> https
curl -sS --tls-max 1.2 https://<yourdomain>/            # must fail: TLS 1.3 only (T-SEC-10)
```

Dashboards: `ops/grafana/README.md` describes importing
`ops/grafana/dashboards/smg-server.json` against `/metrics`.

Stopping the server sends `SIGTERM` and drains connections gracefully, but any
match in progress is lost (`SRV-8`).

### Log retention (`SEC-14`)

The server writes JSON logs to journald and performs no log-file rotation of
its own. To keep retention at the 30-day maximum required by `SEC-14`, cap
journald for this host in `/etc/systemd/journald.conf`:

```ini
[Journal]
SystemMaxUse=2G
MaxRetentionSec=30day
```

then `sudo systemctl restart systemd-journald`. Application-level retention
(dead sessions, expired tokens, unverified accounts after 24 h, replays after
30 days) is handled in-process by the daily retention job — no cron entry is
needed.

## 8. Backups and restore

A systemd timer (`smg-backup.timer`, daily 03:30 UTC) runs
`/usr/local/sbin/smg-backup.sh`:

- `pg_dump -Fc -d superminigames` into `/var/backups/smg/superminigames-<UTC>.dump`
  (mode 0600).
- Deletes dumps older than 14 days.
- Runs as the `postgres` OS user over peer auth, so no password is stored.

These are logical (full) dumps, not the point-in-time recovery the plan's
aspirational notes mention; copy them off-host for disaster recovery (add an
`rsync`/`rclone` line to the backup script, or use your provider's snapshot).

Manual backup and restore:

```bash
sudo systemctl start smg-backup.service             # backup now
ls -l /var/backups/smg/

# Restore (stop the service first — it must not hold connections to the DB):
sudo systemctl stop superminigames
sudo -u postgres dropdb --if-exists superminigames
sudo -u postgres createdb -O smg_app superminigames
sudo -u postgres psql -d superminigames -c 'CREATE EXTENSION IF NOT EXISTS citext'
sudo -u postgres pg_restore -d superminigames --no-owner --role=smg_app \
  /var/backups/smg/superminigames-<UTC>.dump
sudo systemctl start superminigames
```

Migrations are applied forward-only by `deploy.sh` (`sqlx migrate run`). There
is no down-migration path; to undo a bad release that changed the schema,
restore the most recent dump instead.

## 9. Firewall and ports

`deploy.sh` configures `ufw`:

- default deny incoming, allow outgoing;
- allow `OpenSSH` (22/tcp) — **if your SSH port is not 22, add it before
  enabling ufw or you will lock yourself out**;
- allow 443/tcp (public API, WebSocket, web app);
- allow 80/tcp (plaintext→HTTPS redirect and ACME HTTP-01; `SEC-1` allows this
  listener because it serves no application content in plaintext).

No other port is exposed. PostgreSQL listens on localhost only (Ubuntu
default) and port 9090 is bound to `127.0.0.1`.

## 10. Troubleshooting

| Symptom | Likely cause | Fix |
| --- | --- | --- |
| `superminigames` exits immediately at start | missing/unreadable `SMG_TLS_CERT` or `SMG_TLS_KEY`; unreadable `SMG_PEPPER_FILE`; bad `SMG_EMAIL_DSN`/`SMG_EMAIL_FROM`; invalid variable | `journalctl -u superminigames -n 40`; run `ops/deploy.sh` again or check `smg.env` syntax (`KEY=value`, no quotes needed) |
| `readyz` returns 503 `{"status":"not_ready"}` | DB unreachable, storage queue backed up, or at match capacity | check `systemctl status postgresql`; `sudo -u smg_app psql 'postgres://smg_app@/superminigames?host=/var/run/postgresql' -c 'SELECT 1'`; check logs |
| Cookie login returns `the Origin header is required` / `not allowed` | `SMG_ALLOWED_ORIGINS` missing the browser origin, or a proxy rewriting `Origin` | set `SMG_ALLOWED_ORIGINS=https://<yourdomain>` and restart |
| Certbot HTTP-01 fails | DNS not pointing here; port 80 blocked; ACME dir unreadable | `dig +short <yourdomain>`; `ufw status`; `curl http://<yourdomain>/.well-known/acme-challenge/test` should reach the server; `ls -ld /var/www/smg` |
| Renewal fails after switching to webroot | service down, or `SMG_HTTP_REDIRECT_ADDR` unset | start the service; confirm `SMG_ACME_ROOT` and the port-80 listener in `smg.env`; `certbot renew --dry-run` |
| `EADDRINUSE` on 443/80 | another web server (nginx/apache) is installed | stop/disable it; nothing else should bind 80/443 |
| Build fails with `no cached data for this query` | `.sqlx/` is incomplete | run `cargo sqlx prepare --workspace` on a dev machine with the dev database and commit `.sqlx/` |
| Build fails on `wasm-bindgen` version mismatch | CLI version differs from `Cargo.lock` | `deploy.sh` already installs the matching version; manually `cargo install wasm-bindgen-cli --version <version from Cargo.lock> --locked` |
| Health curl to `https://<yourdomain>/` warns after start | DNS not propagated yet or certificate not yet issued for that name | wait for DNS, then rerun; test `curl -vk https://<yourdomain>/` |

## 11. Local development vs this guide

For local development see the repository `README.md` (Dockerized PostgreSQL
and Mailpit, Vite dev server on 5173 proxying `/api` and `/ws`). Two README
statements predate the deployment support added here: it says the server does
not serve `web/dist` itself and that there is no plaintext listener — with
`SMG_WEB_ROOT`, `SMG_ACME_ROOT` and `SMG_HTTP_REDIRECT_ADDR` set (as this
runbook does) it serves the built web app and answers ACME challenges plus
HTTPS redirects on port 80. The README also lists the `SMG_BIND_ADDR` default
as `https://localhost:8443`, while the code default is `0.0.0.0:443`.
