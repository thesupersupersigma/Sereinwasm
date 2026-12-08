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
- Next: Phase 3 (`apps/bridge`).
