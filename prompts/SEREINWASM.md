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
  synthetic data. Use these for every test. **No real Discord token here, no contact with Discord.**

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
- Upstream: frozen. Don't merge upstream. Never interact with ViceVerse-cz/Serein.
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

## When a session ends
Report per `prompts/_rules.md` ("When done"), plus the progress line: `SEREINWASM: phase N of 8, about X %`.

## Resume here
- Nothing started yet. Begin with Phase 0.
