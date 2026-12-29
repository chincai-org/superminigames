# SuperMiniGames

A server-authoritative, 2-player match service. Each match is a series of rounds; every round
picks one of five board games — chess, checkers, xiangqi, shogi, doushouqi — and players earn
rank-based points that decide the match.

- `crates/` — Rust workspace: `server`, `engine`, `protocol`, `client`, `logic`, `core`, five game crates.
- `web/` — browser UI (Vite + Svelte) that loads the `client` crate compiled to WebAssembly.
- `apps/tauri/` — optional desktop/mobile shell around the same web UI.
- `tools/` — `botclient` (scripted/test client) and `loadtest` (50k-match harness).
- `spec/` — requirements (`SPEC.md`), architecture (`PLAN.md`), task list (`TASK.md`).

## Prerequisites

- Rust (the pinned toolchain in `rust-toolchain.toml` is installed by `rustup` automatically).
- PostgreSQL 16+ and a local SMTP inbox such as [Mailpit](https://mailpit.axllent.org/).
- `sqlx` CLI, `wasm-bindgen` CLI, and the WASM target:
  ```sh
  cargo install sqlx-cli --no-default-features --features postgres
  cargo install wasm-bindgen-cli
  rustup target add wasm32-unknown-unknown
  ```
- Node.js + npm (for `web/`; Vite 7 needs Node `^20.19.0 || >=22.12.0`).
- For local HTTPS certificates: `mkcert` (or any certificate trusted by your browser/tools).

To host a public server instead of running locally, see section 8 and `ops/RUNBOOK.md`; the
deploy script installs the toolchain, Node, PostgreSQL and certbot for you.

## 1. Start PostgreSQL and Mailpit

If you do not already have PostgreSQL running, start one with Docker:

```sh
docker run -d --name superminigames-postgres \
  -e POSTGRES_PASSWORD=dev -e POSTGRES_DB=superminigames \
  -p 127.0.0.1:5432:5432 postgres:16

docker run -d --name superminigames-mailpit \
  -p 127.0.0.1:1025:1025 -p 127.0.0.1:8025:8025 axllent/mailpit
```

Mailpit catches all outgoing mail; its web inbox is at <http://localhost:8025>.

## 2. Configure `.env`

The server reads its configuration from environment variables; it does not load `.env` itself.
Create an uncommitted `.env` in the repository root (it is git-ignored):

```sh
DATABASE_URL=postgres://postgres:dev@localhost:5432/superminigames
SMG_EMAIL_DSN=smtp://localhost:1025
SMG_EMAIL_FROM=no-reply@localhost

# Public TLS listener and same-origin list. Add the UI origins you actually open.
SMG_BIND_ADDR=127.0.0.1:8443
SMG_PUBLIC_BASE_URL=https://localhost:8443
SMG_ALLOWED_ORIGINS=https://localhost:8443,http://localhost:5173,http://localhost:4173

SMG_TLS_CERT=./localhost.pem
SMG_TLS_KEY=./localhost-key.pem

# Optional:
# SMG_METRICS_ADDR=127.0.0.1:9090   # /healthz, /readyz, /metrics on loopback
# SMG_LOG=info
# SMG_MAX_LIVE_MATCHES=50000
```

`SMG_ALLOWED_ORIGINS` must contain every origin the browser opens the UI from (the WebSocket
upgrade and cookie-authenticated requests check it). `SMG_PUBLIC_BASE_URL` is the base used in
confirmation and password-reset links.

## 3. TLS certificate

The server only speaks TLS 1.3 (no plaintext listener). Generate a locally trusted certificate
at the paths `.env` expects (both files are git-ignored):

```sh
mkcert -install
mkcert -cert-file localhost.pem -key-file localhost-key.pem localhost 127.0.0.1 ::1
```

## 4. Create the database schema

Migrations are not applied automatically by the server; run them from the repository root:

```sh
set -a && . ./.env && set +a
sqlx database create
sqlx migrate run --source migrations
```
## 5. Run the server

```sh
set -a && . ./.env && set +a
cargo run -p superminigames-server
```

The public TLS listener is `SMG_BIND_ADDR` (default `0.0.0.0:443`; the example `.env` above sets
`127.0.0.1:8443` for local development). The internal health listener is on `SMG_METRICS_ADDR`
(default `127.0.0.1:9090`):

```sh
curl http://127.0.0.1:9090/healthz
curl http://127.0.0.1:9090/readyz
```

The server binary serves the REST API and `/ws`. It can also serve the built web app itself: set
`SMG_WEB_ROOT=/path/to/web/dist` and every non-API path is served from that directory (SPA
fallback to `index.html`). With `SMG_WEB_ROOT` unset unmatched paths are a bare 404. Optionally,
`SMG_HTTP_REDIRECT_ADDR=0.0.0.0:80` opens a plaintext listener that only redirects to HTTPS and
answers ACME HTTP-01 challenges from `SMG_ACME_ROOT` (used by the deployment in section 8).
For local development use the Vite proxy below.

## 6. Run the web UI

```sh
cd web
npm ci
npm run build:wasm     # rebuilds crates/client into web/src/wasm
NODE_EXTRA_CA_CERTS="$HOME/.local/share/mkcert/rootCA.pem" \
  VITE_SERVER_URL=https://localhost:8443 npm run dev
```

Open <http://localhost:5173>. Vite proxies `/api` and `/ws` to the TLS server, so the browser
talks to one origin and the `__Host-smg_session` cookie works as in production. For the
production-shaped preview: `npm run build && VITE_SERVER_URL=https://localhost:8443 npm run preview`
on <http://localhost:4173>. In a deployment the server serves that same `npm run build` output
itself (`SMG_WEB_ROOT`), so players open one HTTPS origin for both UI and API.

If a browser refuses the `Secure` cookie on plain `http://localhost`, either serve the UI over
HTTPS (a reverse proxy in front of `web/dist` and the API) or use a browser that treats
`localhost` as a secure context.

Desktop/mobile shell: see `apps/tauri/README.md`.

## 7. Play a match

1. **Register** an account in the web UI (username, email, password).
2. **Confirm the email.** Mailpit shows the message at <http://localhost:8025>; the link carries
   a one-time `token`. The current web bundle has no `/verify` or `/reset` screen, so confirm
   locally with the API:
   ```sh
   curl -k -X POST https://localhost:8443/api/v1/email/verify \
     -H 'content-type: application/json' \
     -d '{"token":"<token from the email link>"}'
   ```
   (Password reset works the same way with `POST /api/v1/password/reset` and
   `{"token":"…","new_password":"…"}`.)
3. **Sign in** in the web UI. The home screen has three entries:
   - **Play now** — join the quick-match queue (needs a second player queued).
   - **Browse lobbies** — join an open public lobby, or join a private lobby by its code.
   - **Create lobby** — host a lobby with rounds and minutes per round. Both players press
     **Ready**, then the host presses **Start**.
4. **Two players on one machine**: use two separate browser profiles (or one normal + one private
   window) and register/sign in a different account in each. Both press **Play now**, or one
   creates a lobby and the other joins it.
5. **In a round**: click/tap a piece, then its destination square. The **Menu** has Resign,
   Offer draw and Leave match. Rounds run automatically; the results overlay shows places and
   points, and the final screen shows match ranks.
## 8. Host a server and play with friends

The steps above run a local server on your machine. To let other people play, host it on a
public Ubuntu 24.04 server with a domain name (`<yourdomain>`):

1. **Point DNS** at the server: an `A` record (and `AAAA` if IPv6) for `<yourdomain>`, and make
   sure ports 80 and 443 reach it.
2. **Run the deploy script** from a checkout of this repository on the server:
   ```sh
   sudo ./ops/deploy.sh <yourdomain> you@example.com
   ```
   It installs PostgreSQL, the Rust toolchain, Node and certbot, creates the least-privilege
   `smg_app` database user, builds and installs the release server and web app under
   `/opt/smg`, issues a Let's Encrypt certificate, runs the migrations, installs the
   `superminigames.service` systemd unit plus nightly backup timer, and opens only SSH, 443 and
   80 in ufw.
3. **Fill in the secrets** it leaves blank in `/etc/smg/smg.env` (`SMG_EMAIL_DSN` and
   `SMG_EMAIL_FROM` for your SMTP mail account), then rerun the same command to start the
   service. The script never writes secrets for you.
4. **Open `https://<yourdomain>/`** in a browser, register an account, click the confirmation
   link from the email, sign in, and share the URL with the other player. Each player joins
   **Play now** or one creates a lobby and the other joins with the code (section 7, steps 3–5).

Full details — env reference, certificate renewal, backups/restore, upgrades, logs, health
checks and troubleshooting — are in `ops/RUNBOOK.md`. For a quick local multiplayer test, use
two browser profiles on one machine with the dev server (section 7, step 4).

## Development commands

- Formatting, Clippy and tests are normally run by your editor hooks/CI:
  `cargo fmt --all`, `cargo clippy --all-targets ... -D warnings`, `cargo test`.
- Rule checks: `scripts/check-deps.sh`, `scripts/check-clause-ids.sh`,
  `scripts/check-verus-escapes.sh`.
- Criterion benchmarks: `scripts/bench.sh compare` (non-blocking vs `benches-baseline/`);
  refresh baselines with `scripts/bench.sh save`. See `benches-baseline/README.md`.
- Load test: `tools/loadtest` (see `tools/loadtest/RESULTS.md`).
- Web checks: `cd web && npm run check && npm run test`.
- Never commit `.env`, `*.pem` certificate files, `target/`, or generated `web/src/wasm/`.


## License

Source code is licensed under the [Apache License 2.0](./LICENSE)
