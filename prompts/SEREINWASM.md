# SEREINWASM — build the whole browser port (master prompt)

## Context
- **Read `CLAUDE.md` and `prompts/_rules.md` first and follow them.** Then read `brainstorm.md` (sections 0, 1
  and the progress table). Everything is already decided. **Don't reopen decisions.** If something truly can't be
  done as decided, pick the closest option, log it as a dated update in `brainstorm.md`, and continue.
- This is a **multi-session** prompt. Every session gets the same start message:
  `Read prompts/SEREINWASM.md and continue.`
  Each session: read `## Resume here` at the bottom, continue from there, push often, keep `Resume here` current.
  Work through the phases in order. When a session's context is getting full, stop at a clean point, push, and
  report.
- Model: Opus, effort high. Read-only/research subagents may use Sonnet.
- Project: Serein (Rust/egui Discord client) split in two:
  - **browser:** `crates/ui` compiled to WASM inside a new `apps/web` (eframe web runner);
  - **server:** a new native `apps/bridge` running Serein's unchanged `discord-api`, `discord-gateway`,
    `session-cache`, `local-store`, talking to the browser over one WebSocket.
- Forked from upstream commit `11dc638fe5d5cd688a1197278d95c1d220bc3d77` (2026-12-03).
- Verified 2026-12-03: `ui`, `model`, `discord-protocol`, `session-cache` pass `cargo check --target
  wasm32-unknown-unknown` once the workspace dependency is `client-core = { path = "crates/client-core",
  default-features = false }` (turns off its `transport` feature: wreq/BoringSSL/tokio-net). Crates that need
  transport must enable `client-core/transport` themselves.
- `crates/ui` has a `demo` feature, and `apps/desktop` has `*_demo.rs` binaries plus `crates/test-support` with
  synthetic data. Use these for every automated test. Live Discord testing is allowed under the rules in
  `prompts/_rules.md` ("Live Discord testing"): token only from `DISCORD_TOKEN`, writes only in
  `SWASM_TEST_CHANNEL_ID`, short and few runs.

## Fixed decisions (summary; the reasoning is in brainstorm.md)
- Single user only (the owner), behind Cloudflare Access. No multi-account, no account system.
- Hostname: **`swasm.thesupersupersigma.com`**. The web app and bridge share it: static files at `/`, WebSocket at
  `/ws/<random path>` (see Phase 6).
- Auth: the bridge verifies the `Cf-Access-Jwt-Assertion` header on every HTTP request and WS upgrade, against
  the team's JWKS (`https://<CF_ACCESS_TEAM_DOMAIN>/cdn-cgi/access/certs`), checking `aud == CF_ACCESS_AUD`.
  If those env vars are missing, the bridge **refuses to start** unless `SWASM_INSECURE_DEV=1`, which also forces
  it to bind `127.0.0.1` only.
- Token: env var `DISCORD_TOKEN` (a Coolify secret). Never logged, held in `zeroize` types like upstream does.
  No login UI in v1.
- Cache: on the bridge (`session-cache` + `local-store` SQLite in `SWASM_DATA_DIR`, default `/data`). On connect the
  browser gets a full snapshot, then deltas. Browser `localStorage` holds UI prefs only.
- Wire format: JSON (serde_json) in a versioned envelope `{"v":1,"type":"...","data":{...}}`. Binary WS frames
  are reserved for voice (channel byte `0x01` = voice audio). Define the reservation, don't implement it.
- Voice: **not in this prompt.** It gets its own prompt later. Keep all voice code and UI compiling on desktop.
  On web, voice buttons show a "voice isn't available in the browser yet" state instead of being removed.
- Rendering: wgpu WebGL2 backend by default (widest support).
- Upstream: frozen until v1, then one sync (Phase 9; brainstorm 1.15). Fetch only; never push, PR or ping
  ViceVerse-cz/Serein. Cherry-picking upstream security fixes before then is fine.
- No GitHub Actions CI (the owner chose none). Delete upstream's workflows.
- Server CPU: 2× Xeon E5620, **no AVX**. Native builds for the server must target baseline `x86-64` (no
  `target-cpu=native`, no `x86-64-v2/v3`, check that nothing in the bridge's dependency tree requires AVX at runtime).

---

## Phase 0 — Bootstrap the fork (small)
- Branch: rename to `master`: `git branch -M master`, `git push -u origin master`, then try
  `gh api -X PATCH repos/thesupersupersigma/Sereinwasm -f default_branch=master`. If that works,
  `git push origin --delete main`. If `gh` is missing or refused, **leave `main` alone** and list the
  default-branch switch under "owner must do".
- Delete `.agents/` (upstream agent skills) and everything in `.github/workflows/`. Keep `.github/ISSUE_TEMPLATE`
  and the PR template only if harmless; otherwise delete them too.
- `.gitignore`: add `/ignored/` and `/apps/web/dist/`. (This fork commits `brainstorm.md` and `prompts/` on
  purpose: cloud sessions can only see what's in git.)
- README: add a short section at the top: what Sereinwasm is, that it's an unofficial fork of Serein (link), keep
  upstream's licence notices. Handle `thesupersupersigma` only.
- Apply the `client-core` `default-features = false` change and add `features = ["transport"]` wherever a crate
  needs transport, so `apps/desktop` still builds natively.
- **Done when:** `cargo check -p serein` (the desktop app, native) and `cargo check --target wasm32-unknown-unknown -p ui` both pass;
  pushed.

## Phase 1 — Web shell with demo data
- New crate `apps/web` (binary for wasm32): eframe `WebRunner`, renders `crates/ui` with its `demo` feature and
  synthetic data from `crates/test-support`, so the full client UI shows in a browser with fake servers/channels/
  messages. No networking yet.
- Build with **trunk** (`apps/web/index.html`, `Trunk.toml`). Fix runtime-only WASM problems: `getrandom`
  (`wasm_js` backend + the needed cfg/rustflags in `.cargo/config.toml` scoped to wasm32), `time` local offset,
  `sys-locale`, `fluent-templates` `walkdir` (embed locales at compile time instead), fonts/assets loaded from
  bundled bytes, not the filesystem.
- Anything in `crates/ui` that can't run in a browser: put it behind `cfg(target_arch = "wasm32")` with the
  smallest change possible.
- **Done when:** `trunk build --release` succeeds, the page loads in headless Chromium (Playwright) with no console
  errors, and a screenshot shows the demo client UI. Commit a small screenshot to `docs/screenshots/web-demo.png`.
  If Playwright's browser download is blocked here, use any headless browser available; if none, say so and rely
  on the build + a wasm-bindgen test.

## Phase 2 — `crates/bridge-protocol`
- Shared by `apps/web` (wasm32) and `apps/bridge` (native). serde types only, no tokio.
- Envelope `{v, type, data}`. Messages:
  - server→browser: `Hello{protocol_version, build_id}`, `Snapshot{...}`, `Event{...}` (wrap the existing
    `client-core` `Event` enums + gateway-derived model updates), `ActionResult{request_id, ok|err}`,
    `Error{code, message}`.
  - browser→server: `Hello`, `Action{request_id, ...}` (wrap the existing `client-core` `Action`/`Command` enums
    the desktop app dispatches), `Ping`.
  - Reserve binary channel `0x01` for voice and document it.
- Reuse `model`/`client-core` types with serde derives. Add derives behind a `serde` feature in those crates if
  missing, rather than duplicating types.
- **Done when:** round-trip tests for every message type pass; compiles for both native and wasm32.

## Phase 3 — `apps/bridge` (native server)
- axum (or the closest fit for the existing tokio version) + tokio. Serves the trunk `dist/` statically at `/`,
  the WebSocket at the configured path, `/healthz` (no auth needed for healthz only).
- Owns the Discord session: start the gateway and API clients exactly the way `apps/desktop` does (study its
  `connection.rs`/`main.rs` and move the non-UI orchestration into the bridge, reusing code instead of rewriting it).
  Keep the fingerprint/`client-core::fingerprint` behaviour unchanged.
- One Discord session. Many browser tabs may connect; each gets a snapshot, then the same deltas.
- **Fake mode** `--fake` (also `SWASM_FAKE=1`): no Discord, feeds synthetic data from `crates/test-support` and
  accepts actions (sending a message echoes it back as an event). This is what every cloud test uses.
- Cloudflare Access JWT verification as described above (cache the JWKS, refresh on unknown `kid`). Unit-test it
  with a locally generated key pair.
- Config, all env: `DISCORD_TOKEN`, `CF_ACCESS_TEAM_DOMAIN`, `CF_ACCESS_AUD`, `SWASM_DATA_DIR`, `SWASM_BIND`
  (default `0.0.0.0:8080`), `SWASM_INSECURE_DEV`, `SWASM_FAKE`. CLI flags mirror them (`--fake`, `--bind`, ...).
- Logging: no token, no message contents, bounded.
- **Done when:** `cargo test -p bridge` passes (JWT tests, protocol handling in fake mode) and
  `SWASM_INSECURE_DEV=1 cargo run -p bridge -- --fake` serves `/healthz`.

## Phase 4 — Wire the web app to the bridge
- `apps/web` connects to the WS (same origin, path from the build config), sends `Hello`, applies `Snapshot`/
  `Event`s to the UI state the desktop app would normally fill, and turns UI actions into `Action` messages.
- Reconnect with backoff. Show a small "reconnecting…" state. A fresh snapshot replaces state on reconnect.
- **Done when:** with the bridge in `--fake` + `SWASM_INSECURE_DEV=1`, Playwright loads the page, sees the fake
  servers/channels, sends a message, and sees it appear. Screenshot `docs/screenshots/web-bridge-fake.png`.

## Phase 5 — Port the rest of the app layer for text use
Go through `apps/desktop/src` and give each feature a web path, in this order, committing per feature:
1. reading channels/DMs/threads, history paging, unread/read state;
2. send/edit/delete/reply, reactions, typing indicators, mentions, emoji;
3. attachments: upload through `<input type=file>` → bytes over WS → bridge uploads them (limit size, bounded
   memory); downloads/opening media via browser URLs proxied by the bridge (only Discord CDN hosts, behind the
   same auth);
4. clipboard (`web-sys` Clipboard API), notifications (Web Notifications API, permission prompt on first use),
   settings persisted to the bridge or `localStorage` per brainstorm 1.11;
5. everything else that makes sense in a browser (profiles, server settings view, search, polls, slash commands);
6. desktop-only features (tray, global hotkeys, game activity, native file dialogs, auto-update): a clear
   "desktop only" state on web, not a crash.
- Voice/video: keep the UI, show the "not available in the browser yet" state.
- **Done when:** each feature works in fake mode end to end (Playwright where practical), and
  `docs/web-feature-status.md` lists every feature as works / desktop-only / postponed (voice).

## Phase 6 — Build-time name randomization (hardening)
- A small Rust tool (`tools/swasm-randomize`, preferred over shell) run after `trunk build`, seeded from env
  `SWASM_BUILD_SEED` (random if unset):
  - random canvas `id` and any element ids/classes in `index.html` (and the matching references in the JS glue);
  - random `.wasm`/`.js` file names (not only content hashes), rewriting references;
  - a random WebSocket path, written into the web build config and into `dist/swasm-build.json`, which the
    bridge reads at startup to know its WS path;
  - a neutral `<title>` ("swasm") and favicon.
  - Write the name mapping to `ignored/build-map-<seed>.json` (not shipped) for debugging.
- **Done when:** two builds with different seeds produce different names, and both work against the fake bridge.

## Phase 7 — Docker image + deploy docs
- Multi-stage `Dockerfile` at repo root:
  1. builder: pinned Rust toolchain, wasm32 target, trunk, wasm-bindgen-cli at the version `Cargo.lock` needs,
     everything BoringSSL needs to build (cmake, clang, perl, go if required); builds `apps/web` with trunk, runs
     `swasm-randomize` (build arg `SWASM_BUILD_SEED`), builds `apps/bridge --release` for baseline x86-64;
  2. runtime: slim Debian, non-root user, the bridge binary + `dist/`, `VOLUME /data`, `EXPOSE 8080`,
     `HEALTHCHECK` on `/healthz`.
- Check: `docker build` works here if Docker is available. If it isn't, at least run every builder step natively and
  say the image itself is unproven.
- `docs/deploy.md`: exact, numbered steps for the owner, written for someone who already runs Coolify behind a
  Cloudflare Tunnel with Cloudflare Access:
  1. Coolify: new app from the public GitHub repo, branch `master`, Dockerfile build, build arg
     `SWASM_BUILD_SEED` (random), persistent volume for `/data`, env vars `DISCORD_TOKEN` (secret),
     `CF_ACCESS_TEAM_DOMAIN`, `CF_ACCESS_AUD`, port 8080. Note that Coolify has no inbound webhook here, so
     redeploys are a manual "Redeploy" click.
  2. Cloudflare Tunnel: public hostname `swasm.thesupersupersigma.com` → the container (WebSockets on).
  3. Cloudflare Access: self-hosted application for that hostname, policy = only the owner's email, where to copy
     the AUD tag from.
  4. How to get the Discord token into the env var **without** pasting it into any chat or AI tool, and a warning
     that a user token is full account access and third-party clients are against Discord's terms.
  5. First-run checks (`/healthz`, open the site, expected logs) and how to roll back (redeploy previous commit).
- **Done when:** Dockerfile + `docs/deploy.md` are pushed.

## Phase 8 — Final check
- Clean build from scratch: native `serein` (desktop app) still builds; `apps/web` release build; `bridge` tests; fake-mode
  end-to-end Playwright run.
- Update `brainstorm.md`: progress table 100 %, the voice prompt listed as next.
- Final report per `_rules.md`, ending with the owner's manual steps (pointing to `docs/deploy.md`).

## Phase 9 — Sync upstream Serein (after v1)
- Sync upstream Serein (merge ViceVerse-cz/Serein main), fix fallout in bridge-protocol serde derives and the
  bridge's #[path] reuse of connection.rs, re-run fake and live tests.
- Fetch only (`git fetch https://github.com/ViceVerse-cz/Serein main`); never push or open PRs there.
- **Done when:** the merge is pushed to `master`, desktop/web/bridge build, `cargo test -p bridge-protocol -p bridge`
  pass, the fake-mode Playwright run passes, and one short live run (per `_rules.md`) passes.

## When a session ends
Report per `prompts/_rules.md` ("When done"), plus the progress line: `SEREINWASM: phase N of 9, about X %`.

## Resume here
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
  `docs/web-feature-status.md` lists every area. Session 2 added (all proven in fake mode by Playwright scripts in
  `apps/web/e2e/`, each needing `bridge --fake` on :8080 and a fresh `trunk build --release`):
  - media: `/media?url=` on the bridge (`media.rs`: Discord CDN + GIF hosts only, https, no redirects, 32 MiB
    cap, 16 at once; fake mode serves generated PNGs) and `apps/web/src/images.rs` (desktop's URL logic moved to
    `apps/desktop/src/media_urls.rs`, shared by `#[path]`; browser decodes; animations show the first frame);
  - uploads: `UploadBegin` + binary `UPLOAD_DATA` (0x02) frames, 100 MiB / 10 files, bridge stages files on disk
    (`staging.rs`) and hands them to desktop's upload path (`discord.rs`); `apps/web/src/uploads.rs`;
  - notifications: `apps/web/src/notify.rs` (Web Notifications, desktop's queue and rules); a snapshot replay never
    alerts (`link.rs` drains the queue). Fake trigger: sending `swasm:notify-test` makes the synthetic friend write
    a DM (`fake.rs` `NOTIFY_TEST`). Headless Chromium reports `Notification.permission` as "denied" even after
    `grantPermissions`; `notify-run.js` stands in "granted" on a wrapper class;
  - paste and drop: `apps/web/src/paste.rs` answers the composer's `AttachmentPaste` (before it, pasting text
    into the web composer did nothing): text back to the composer, long text as `message.txt`, files from the
    browser `paste` event (capture listener; a file list outranks its name as text), dropped files via eframe's
    `dropped_files` (`web_file()`, no read into memory);
  - settings: `apps/web/src/prefs.rs` keeps device preferences, theme and colour preset in `localStorage`
    (`swasm.prefs.v1`), merged field by field over defaults, desktop's bounds. `paste-run.js` covers paste, drop,
    load and save+reload.
  Remaining for Phase 5: per-account channel preferences and GIF favourites across reloads; attachment downloads;
  animated media; upload-tray image previews; files on new forum posts; walk the desktop-only areas (tray,
  hotkeys, game activity, updates, window controls) in the web build and label any that the UI offers; then make
  `docs/web-feature-status.md` list every row as works / desktop only / postponed.
  Screenshot note: take them at `deviceScaleFactor: 1`; at 2, headless Chromium reports
  `devicePixelContentBoxSize` in CSS px and the page renders doubled (a headless quirk, not an app bug).
  The desktop's offline fixture responder (`Desktop::command`, `apps/desktop/src/main.rs` ~4167–5067) has more
  arms the fake bridge can mirror when a feature needs a fake-mode proof.
- Session 2 (2026-12-08): restored this prompt's phase text (a Phase 1 edit had cut it to the Resume notes), added
  Phase 9, live-testing rules (`_rules.md`, `CLAUDE.md`), cherry-picked upstream `e1b6e32` (serde_json 1.0.157).
  Web deep links: `#/channels/<server or @me>/<channel>` opens that channel; the hash follows the open channel.
- Live Discord run: **not possible from the cloud containers.** In session 2 (after a restart) `DISCORD_TOKEN` and
  `SWASM_TEST_CHANNEL_ID` were present; the bridge started (one login) but only ever published `Disconnected`:
  the cloud egress proxy carries HTTPS (REST `/api/v10/gateway` → 200) but not WebSocket upgrades
  (`/root/.ccr/README.md`, "Not supported through the proxy"), so the gateway cannot connect. The bridge was stopped
  at once (no reconnect loop); nothing was sent. Run it on a machine with direct network access:
  1. `cd apps/web && trunk build --release && cd ../.. && cargo build -p bridge`
  2. `SWASM_INSECURE_DEV=1 SWASM_DIST=apps/web/dist SWASM_DATA_DIR=ignored/live-data ./target/debug/bridge
     > ignored/bridge-live.log 2>&1 &` (one login; the bridge reads the token itself)
  3. `node apps/web/e2e/bridge-run.js http://127.0.0.1:8080 "$SWASM_TEST_CHANNEL_ID" ignored/e2e-live`
  4. stop the bridge (`pkill -f target/debug/bridge`), check `ignored/bridge-live.log` for errors.
  The script (proved in fake mode against channel 21: open by link, send, edit via ↑, delete via Shift-hover
  trash, all confirmed by an observer WS client) deletes by id over the protocol if anything newer arrived in the
  channel or a step failed, so it leaves nothing behind. Screenshots of a live run may show real names: keep them
  in `ignored/`, never commit them.
- Fuzz lockfile: `cargo metadata --locked --manifest-path fuzz/Cargo.toml` already failed before session 2 (the
  fork's crate changes aren't in `fuzz/Cargo.lock`); not fixed, fuzzing isn't part of this port.
- Phases 6–9 untouched.
