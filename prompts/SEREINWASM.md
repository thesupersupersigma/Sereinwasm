# SEREINWASM — build the whole browser port (master prompt)

## Context
- **Read `CLAUDE.md` and `prompts/_rules.md` first and follow them.** Then read `brainstorm.md` (sections 0, 1
  and the progress table). Everything is already decided. **Don't reopen decisions.** If something truly can't be
  done as decided, pick the closest option, log it as a dated update in `brainstorm.md`, and continue.
- This is a **multi-session** prompt. Every session gets the same start message:
  `Read prompts/SEREINWASM.md and continue.`
  Each session: read `## Resume here
- Phase 0 done (2026-12-08). `master` pushed. GitHub default branch is still `main`: the session's proxy refused
  the settings change, so the owner must switch it (Settings → General → Default branch) and then delete `main`.
- Phase 1 done (2026-12-08). `apps/web` (package `web`) renders `ui::MessagingUi` over `test_support::demo_state()`.
  Build: `cd apps/web && trunk build --release` (trunk 0.22.2 and wasm-bindgen-cli 0.2.130 from their GitHub
  release binaries into `~/.cargo/bin`). wasm-opt needs the feature flags in `index.html`. Browser-side crates use
  `web_time::{Instant, SystemTime}` instead of `std::time` (std clocks panic in wasm32); `time` gets
  `wasm-bindgen` via `apps/web`. getrandom 0.4 needs only the `wasm_js` feature (no rustflags).
- Linux desktop build needs: `apt-get install libgtk-4-dev libwebkitgtk-6.0-dev libgstreamer1.0-dev
  libgstreamer-plugins-base1.0-dev libxkbcommon-dev libwayland-dev libx11-dev libxi-dev libxrandr-dev
  libxcursor-dev libvulkan-dev libasound2-dev libpulse-dev cmake libclang-dev pkg-config libfontconfig1-dev`.
- Headless check: serve `apps/web/dist` and open it in Playwright Chromium with
  `--use-gl=angle --use-angle=swiftshader --enable-unsafe-swiftshader` (WebGL2 via SwiftShader).
- Phase 2 done (2026-12-08). `crates/bridge-protocol`: `ServerMessage`/`ClientMessage` in a `{v,type,data}` envelope,
  `encode`/`decode` (size + version checks). Payloads are `client_core::Command`/`Event` via new `serde` features in
  `model` and `client-core` (cfg_attr derives; wire helpers in `model::wire`: lossless `Patch`, zeroized strings,
  interned `&'static str` labels, instants as remaining ms). `Event::TokenRefreshed` is `serde(skip)` (never sent).
  A `Snapshot` is a list of events the browser applies to a fresh `State` (no serde on `State` itself).
  Gotchas: never use `#[serde(flatten)]` on these types (serde buffering can't hold i128); `&'static str` fields
  need the `auth::Label` alias plus `with`, or serde treats them as borrowed.
- Phase 3 done (2026-12-08). `apps/bridge` (package `bridge`): axum 0.8 server; `/healthz` open; web build
  (`SWASM_DIST`, default `dist`) and WebSocket behind Cloudflare Access JWT (`access.rs`, jsonwebtoken RS256,
  cached JWKS, refresh on unknown kid at most every 30 s). WS path `/ws` unless `dist/swasm-build.json` has `ws_path`.
  The real session reuses desktop's `apps/desktop/src/connection.rs` + `spotify.rs` via `#[path]`, with root-level
  shims in `apps/bridge/src/main.rs` for `game_activity`, `uploads`, `system_idle`; upstream edits were only
  `use eframe::egui` → `egui` and `platform::idle::system_idle` → `crate::system_idle`. `hub.rs` keeps the snapshot
  (latest Startup/Ready + bounded log, 64 MiB / 200k events) and broadcasts deltas. Fake mode answers `Send`
  (SendResult + Message) and `History` (synthetic pages); other commands are accepted silently.
  Run locally: `SWASM_INSECURE_DEV=1 SWASM_DIST=apps/web/dist cargo run -p bridge -- --fake` (port 8080).
- Not done in Phase 3: local-store/SQLite persistence on the bridge (cache is in memory only); uploads; the real
  Discord path has never run (no token in cloud sessions).
- Phase 4 done (2026-12-08). `apps/web` default build talks to the bridge (`src/link.rs`): WS URL = same origin +
  path from `<meta name="swasm-ws">` (default `/ws`); Hello → Snapshot (replaces `State`, generation from the
  snapshot) → Events; every UI `Command` goes out as an `Action`; reconnect backoff 1 s → 30 s with a
  "Reconnecting…" badge. `--features demo` keeps the offline Phase 1 build. User-facing strings in `apps/web` are
  plain English (not Fluent) for now. E2E: `docs/screenshots/web-bridge-fake.png` (open server at (32,117), channel
  at (160,142), composer at (640,769) in a 1280×800 viewport).
- Phase 5 in progress (2026-12-08). Done: fake bridge answers Send, History, Edit, Delete, Pin, Reactions
  (bounded message store); WS-level fake-mode test in `apps/bridge/src/server.rs`; voice is blocked in the browser
  (`link.rs` → `state.command_rejected` + "Voice isn't available in the browser yet") and refused by the bridge;
  `docs/web-feature-status.md` lists every area. Remaining, in order:
  1. Media through the bridge: `/media?url=` proxy on the bridge (Discord CDN hosts only, size-capped, behind
     Access) and a web-side image loader feeding the same textures desktop's `apps/desktop/src/avatars.rs` feeds
     `ui` (study how `MessagingUi` receives avatar/attachment textures first).
  2. Uploads: `<input type=file>` → bytes over WS (new protocol message, bounded) → bridge builds
     `uploads::UploadRequest` (shim in `apps/bridge/src/main.rs`) and sends it on `Connection.uploads`.
  3. Clipboard (web-sys Clipboard API), notifications (Web Notifications API), settings in `localStorage`
     (desktop logic: `apps/desktop/src/app_settings.rs`).
  4. Desktop-only areas: confirm nothing crashes and add "desktop only" labels where the UI offers them.
  The desktop's offline fixture responder (`Desktop::command`, `apps/desktop/src/main.rs` ~4167–5067) has more
  arms the fake bridge can mirror when a feature needs a fake-mode proof.
- Phases 6–8 untouched.
