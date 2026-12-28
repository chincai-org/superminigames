# SuperMiniGames desktop and mobile wrapper (T7.5, WSP-7)

Tauri 2 around the same web UI in `web/`. The wrapper adds no protocol, no clock
and no rule of its own (WSP-7, UIX-9): it is a window with a WebView that loads
the built UI and lets it talk to the server exactly as a browser does.

## Why the window loads an origin, not a bundled copy

The browser UI authenticates with the `__Host-smg_session` cookie, and SEC-7
refuses a credential in a URL, so the gateway upgrade must carry that cookie as a
header. A WebView cannot set a header on a `WebSocket`, and a bundled
`tauri://localhost` page is a different origin from the API, so the cookie would
never be sent. DEC-68 settles the deployment instead: the web app is served from
the same host as the API. This wrapper loads that origin.

```text
Tauri window ── http(s)://<host> ──┬── /            static web/dist
                                   ├── /api/v1/...  REST
                                   └── /ws          gateway (cookie + upgrade)
```

That is the same shape the Vite dev server produces with its proxy
(`web/vite.config.ts`), so nothing about the UI changes between a browser and the
desktop or mobile shell.

## Run it on the desktop

```bash
# terminal 1: the server
cargo run -p superminigames-server

# terminal 2: the UI on one origin with the API proxied
cd web && npm run build && npm run preview      # http://localhost:4173

# terminal 3: the shell
cd apps/tauri && npm install && npm run dev
```

`SMG_APP_URL` overrides the origin the window opens (default
`http://localhost:4173`). In production it is the deployed origin that serves
`web/dist` with `/api` and `/ws` reverse-proxied, which is what DEC-68 assumes.

`tauri.conf.json` names `../../../web/dist` as `frontendDist`, which Tauri checks
at compile time, so build the UI once before building the shell:

```bash
cd web && npm run build
cd apps/tauri/src-tauri && cargo build
```

A full match in this shell is the T7.6 human gate: the wrapper cannot be verified
by a test, only by playing one.

## Run it on mobile

The same `main.rs` builds for Android and iOS; nothing in the wrapper is
desktop-specific. Only the origin differs, and a phone app is started by the
launcher rather than a shell, so it has no environment to read `SMG_APP_URL` from.
The origin is therefore also baked in at build time (`build.rs` reruns when it
changes):

```bash
SMG_APP_URL=https://<host> npx tauri android build     # APK/AAB
SMG_APP_URL=https://<host> npx tauri ios build         # macOS only
```

Tauri writes the platform project into `src-tauri/gen/android` /
`src-tauri/gen/apple` on the first build (`npx tauri android init` creates it on
its own).

Prerequisites, none of which live in this repository:

- Android: JDK 17, the Android SDK (`ANDROID_HOME`), the NDK (`NDK_HOME`) and the
  Rust Android targets (`rustup target add aarch64-linux-android
  armv7-linux-androideabi i686-linux-android x86_64-linux-android`).
- iOS: macOS with Xcode and the Rust iOS targets. The Tauri CLI only exposes `ios`
  subcommands on macOS.

A deployed `https://` origin works as is (DEC-68). An `http://` origin — the local
emulator at `http://10.0.2.2:4173`, say — is blocked by Android's default network
policy until `android:usesCleartextTraffic="true"` is set in the generated
`AndroidManifest.xml`.

## Icons

`src-tauri/icons/icon.png` is a flat placeholder written by hand (a PNG needs no
toolchain), because Tauri's context macro refuses to build without one. Replace it
when there is real artwork, then regenerate the whole set — desktop sizes, the
Windows store logos, `icon.icns`, `icon.ico`, the Android mipmaps in
`icons/android/` and the iOS AppIcon set in `icons/ios/`:

```bash
cd apps/tauri && npx tauri icon src-tauri/icons/icon.png
```

`tauri.conf.json` lists the desktop icons under `bundle.icon`. Nothing else in the
wrapper depends on them.
