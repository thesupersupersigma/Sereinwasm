# Sereinwasm — Brainstorm & Design Doc

> A browser version of Serein, the native Rust/egui unofficial Discord client. The Discord
> networking keeps running natively on tsss-server. Only the egui UI runs in the browser (WASM),
> and the two talk over one "bridge" WebSocket. The core tension: Serein was built to be a
> standalone desktop app with no backend, and this fork adds one on purpose.
>
> This doc is a living record. Nothing gets deleted. Ideas move between sections as decisions
> get made. Add a date when you move something.

Last updated: 2026-12-08

---

## 0. The Core Framing (read this first)

Serein (github.com/ViceVerse-cz/Serein, MIT/Apache-2.0, ~560k lines of Rust) is a native
Discord client using egui + wgpu. It logs in with your account (user token), not a bot.

Browsers can't talk to Discord's API directly (CORS, no raw TCP/UDP, no custom TLS). So the
web version splits Serein in two:

```
 Browser tab (WASM)                       tsss-server (native, Docker via Coolify)
 ┌──────────────────────┐   bridge WS    ┌──────────────────────────────────────┐
 │ ui crate (egui)      │ ◀────────────▶ │ bridge: discord-api + discord-gateway│ ──▶ Discord
 │ eframe web runner    │  (Cloudflare   │ (+ discord-voice later)              │
 │ one <canvas>         │   Tunnel +     │ holds the token, Chrome-like TLS     │
 └──────────────────────┘   Access)      └──────────────────────────────────────┘
```

The browser never sees the Discord token and never talks to Discord.

---

## 1. Accepted Decisions

### 1.1 Base project: fork Serein
**Decision: build on Serein, not a from-scratch client.**
- It's the only maintained Rust Discord *user* client with a GUI found (2026-12-03). The others
  were TUIs (Concord, Disrust), abandoned (rustcord, LemonCord) or Tauri wrappers around
  discord.com.
- egui has a first-class web target (eframe web runner, WebGL/WebGPU via wgpu).
- License (MIT OR Apache-2.0) allows a fork, including a closed or monetized one later. Keep
  their LICENSE files and THIRD_PARTY_NOTICES.md.

### 1.2 Verified: the UI already compiles to WASM (2026-12-03)
**Decision: reuse `crates/ui` unchanged as the browser half.**
Ran `cargo check --target wasm32-unknown-unknown` on Serein's pinned toolchain (1.100.1):

| Crate | Lines | WASM? |
|---|---|---|
| `ui` | 173k | ✅ after one change: workspace `client-core = { path = "crates/client-core", default-features = false }` (turns off the `transport` feature, which pulls in wreq/BoringSSL/tokio-net) |
| `model`, `discord-protocol`, `session-cache` | ~31k | ✅ no changes |
| `extensions` (wasmi plugin host) | 11k | ✅ comes along with `ui` |
| `discord-api`, `discord-gateway` | 29k | ❌ wreq + BoringSSL + tokio-tungstenite; **these stay native on the bridge** |
| `apps/desktop` | 67k | ❌ ~435 `tokio::` refs, rusqlite, keyring, rfd, arboard, winit; **gets split into a bridge half and a web-shell half** |
| `discord-voice` | 31k | ❌ native (cpal, libopus, UDP); see 2.1 |

Caveats: `cargo check` isn't a running app. Expect runtime issues (`getrandom` needs the
`wasm_js` backend, plus `time` local-offset, `sys-locale`, `fluent-templates` `walkdir`).

### 1.3 Architecture: Option B, split client
**Decision: native networking on tsss-server, UI in the browser, one bridge WebSocket between them.**
- `discord-api`/`discord-gateway` run **unchanged** on the server. That keeps Serein's Chrome-
  like TLS/HTTP2 fingerprint (`wreq` + BoringSSL + `client-core::fingerprint`) and avoids
  rewriting ~29k lines of transport.
- The token lives only on the server (see 1.6).
- The bridge protocol mostly serializes boundaries that already exist: `client-core` has
  `Action`/`Event`/`Command` enums per area (user_actions, group_actions, read_state, permissions,
  notifications, screen, voice…), and `model` already derives serde in ~65 places.
- Works with "no inbound ports": the bridge is a normal HTTPS/WSS service behind the existing
  Cloudflare Tunnel.
- Rejected: Option A, a thin relay (see 3).

### 1.4 Voice: deferred, NOT skipped
**Decision: v1 ships text-only, but the bridge protocol reserves room for voice from day one.**
- Leave `discord-voice` in the bridge's workspace. Don't delete it or any voice UI.
- The protocol has a separate binary audio channel/stream ID reserved even if unused in v1. That
  way adding voice later doesn't mean redesigning the protocol.
- Direction for later is in 2.1.

### 1.5 Development runs in cloud Claude Code
**Decision: Claude Code on the web (claude.ai/code), working on a GitHub copy of the fork.**
- Cloud sessions can build both the native bridge and the WASM UI. (This session already
  compiled Serein crates for wasm32 in the cloud.)
- Cloud sessions can't reach tsss-server (no inbound ports; sandbox network is allowlisted).
  Deploy goes **GitHub → Coolify pulls and builds**. Claude Code never deploys.
- ⚠️ **Gotcha:** Serein ships an `AGENTS.md` and `.agents/skills/serein-delivery/` that tell
  agents to commit, push, open PRs and ping reviewers automatically. Those rules conflict with
  Super's (he handles git himself). First change in the fork: replace `AGENTS.md` and add a
  `CLAUDE.md` with this project's rules. Open question 4.3 covers how git works in cloud sessions.
- Update (2026-12-03): git question settled in 1.8. The AGENTS.md rewrite is still needed
  because its review-pinging and upstream-PR habits are wrong for this fork.

### 1.6 The bridge must be gated (security)
**Decision: nothing reaches the bridge without authentication in front of it.**
- The bridge holds a live user token. Anyone who reaches it can act as the account (read DMs,
  send messages). An unauthenticated bridge is the same as posting the token publicly.
- Randomized names (1.7) don't protect anything here. Only real auth does. Method is open
  question 4.2.

### 1.7 Build-time name randomization (hardening)
**Decision: a post-build step randomizes everything nameable in the shipped web bundle.**
- Since egui draws to one `<canvas>`, the DOM is nearly empty. What can be randomized:
  - the canvas element `id` and any wrapper element ids/classes in `index.html`
  - `.wasm` and `.js` glue filenames (random per build, not just content-hashed)
  - the bridge WebSocket path (e.g. `/ws/<random>`), injected at build time
  - `<title>`/favicon left neutral
- Seeded per build, with a mapping file written next to the build output (not shipped) so
  errors can still be debugged.
- Optional later: rename wasm-bindgen import/export names. Fragile, low value; see 2.4.

### 1.8 Repo, branch and git workflow (decided 2026-12-03)
**Decision: repo is `github.com/thesupersupersigma/Sereinwasm`, a public fork. Cloud Claude Code
does all git work itself (commit, push, PR). Integration branch is `master`.**
- Exception to Super's usual "agents don't run git" rule, made on purpose for this project.
- ⚠️ Checked 2026-12-03: the fork's default branch is currently **`main`**, not `master`.
  Either rename it on GitHub (Settings → Branches → rename `main` → `master`) or keep `main`.
  The CLAUDE.md must name whichever is real.
- ⚠️ GitHub fork PRs default to targeting the **upstream** repo (ViceVerse-cz/Serein).
  CLAUDE.md must say PRs target `thesupersupersigma/Sereinwasm` `master`, never upstream, and
  never request reviews from upstream maintainers or bots.
- Commit messages: no Claude session links, ever. Author identity is thesupersupersigma
  (all lowercase); his real name never goes in anything.
- Public repo means **no secrets in git**: the token, Cloudflare Access settings, bridge URL and
  per-build randomization seed live in Coolify env vars, not the repo. The randomization *script*
  being public is fine. Its output differs every build.

### 1.9 Bridge auth = Cloudflare Access (decided 2026-12-03)
**Decision: Cloudflare Access in front of both the web app and the bridge, same as the webshell.**
- Resolves 4.2. No auth code to write for v1.
- Bridge should still verify the `Cf-Access-Jwt-Assertion` header (Cloudflare's signed JWT) so a
  request that bypasses the tunnel somehow is still rejected. Cheap defense in depth.

### 1.10 v1 is single-account (decided 2026-12-03)
**Decision: v1 serves exactly one Discord account (Super's).** Resolves 4.5. Multi-account for
visitors is in 2.6, with real caveats.
- Update (2026-12-03): no longer just v1. **Single-user permanently: only Super, behind
  Cloudflare Access.** Multi-account moved to Rejected (see 3).

### 1.12 Branch rename to `master` (decided 2026-12-03)
**Decision: Claude renames the fork's `main` to `master` as its first git step.** Resolves 4.7.
- `git branch -M master` only renames the *local* branch. Full sequence:
  `git branch -M master` → `git push -u origin master` → switch GitHub's default branch to
  `master` → `git push origin --delete main`.
- Switching the default branch is a repo **setting**, not git. Claude can only do it if the
  session's GitHub access allows (`gh api -X PATCH repos/thesupersupersigma/Sereinwasm -f
  default_branch=master`). If refused, Super clicks it in Settings → General → Default branch.
  `main` can't be deleted while it's still the default.

### 1.13 Hosting: GitHub only (decided 2026-12-03)
**Decision: no Forgejo mirror.** Resolves 4.8. Coolify deploys straight from GitHub.

### 1.14 Wire format: JSON for v1 (decided 2026-12-03)
**Decision: bridge ↔ browser messages are JSON (serde_json, already a dependency on both
sides) for v1. Voice audio (later) uses binary WebSocket frames on the reserved channel (1.4).**
Resolves 4.9. Every message is wrapped in a versioned envelope (`{"v":1,"type":...,"data":...}`)
so switching formats or adding voice later doesn't break old tabs.

### 1.15 Upstream: freeze, cherry-pick fixes (decided 2026-12-03)
**Decision: freeze at the forked commit. Don't merge upstream Serein wholesale. Cherry-pick
specific upstream fixes (mostly protocol/`discord-api`/`discord-gateway`) when Discord changes
something and Serein fixes it first.** Resolves 4.10.
- Add `upstream` remote (`ViceVerse-cz/Serein`) for fetching only. Never push to it, never PR to it.
- Record the forked upstream commit hash in this doc once Claude does the first session.
- **Update 2026-12-08: decision changed from freeze to one sync after v1.** Upstream stays frozen until v1 ships
  (security fixes may still be cherry-picked, e.g. upstream `e1b6e32`, serde_json RUSTSEC-2026-0649/0650). After
  Phase 8, Phase 9 merges ViceVerse-cz/Serein `main` once and fixes the fallout. Fetch only, never push there.

### 1.11 Session cache lives on the bridge (decided 2026-12-03)
**Decision: the bridge runs `session-cache`/`local-store` natively. The browser gets an initial
snapshot, then deltas.** Resolves 4.6 and settles 2.2.
- Reuses Serein's working native caching instead of porting SQLite to IndexedDB.
- Browser only stores UI prefs (theme, layout) in localStorage.
- Reconnecting the tab = fresh snapshot. Discord gateway session survives tab closes.

### 1.16 Workflow: one master prompt, cloud sessions only (decided 2026-12-08)
**Decision: the whole build is one multi-session prompt, `prompts/SEREINWASM.md`, run in cloud Claude Code
sessions. Each session gets the same start message, `Read prompts/SEREINWASM.md and continue.`, and continues from
its `## Resume here` section.** The owner has little time for this project.
- Everything is decided up front (this doc + the prompt). Agents don't reopen decisions. If something truly can't
  work as decided, they take the closest option and log a dated update here.
- The owner starts each session by hand (option b). A scheduled task that auto-starts sessions was offered and
  turned down.
- **Unlike the owner's other projects, `brainstorm.md` and `prompts/` are committed** (to a public repo), because
  cloud sessions only see what's in git. They hold no secrets.
- Cloud agents commit and push to `master` themselves (1.8).

### 1.17 Hostname: `swasm.thesupersupersigma.com` (decided 2026-12-08)
**Decision: one hostname for both.** Static web app at `/`, bridge WebSocket at a randomized `/ws/<path>` (1.7).
One Cloudflare Access application covers both. Resolves 4.11.

### 1.18 Token via env var (decided 2026-12-08)
**Decision: the bridge reads `DISCORD_TOKEN` from a Coolify secret env var. No login UI in v1.** Resolves 4.12.
Simplest option for a single user. The owner enters it in Coolify, never in a chat or AI tool.

### 1.19 Voice gets its own prompt later (decided 2026-12-08)
**Decision: voice isn't part of SEREINWASM.md. It gets a separate prompt after v1.** 1.4 still holds: voice code
stays compiling on desktop, the protocol reserves binary channel `0x01`, and web voice buttons show a "not
available in the browser yet" state.

### 1.20 No CI (decided 2026-12-08)
**Decision: delete upstream's GitHub workflows and don't add our own.** Upstream's workflows build and publish
Serein packages, which is useless for this fork and would only fail. A CI of our own adds little because the agent
checks builds before every commit and Coolify builds on deploy.

---

## 1A. Progress

| Phase | What | Status |
|---|---|---|
| 0 | Bootstrap fork (master branch, remove upstream agent files/CI, client-core feature) | ☑ |
| 1 | Web shell with demo data (trunk, eframe web) | ☑ |
| 2 | `crates/bridge-protocol` | ☑ |
| 3 | `apps/bridge` (fake mode, CF Access JWT, real session) | ☑ |
| 4 | Web app ↔ bridge end to end (fake mode) | ☑ |
| 5 | Port app layer for text use | ☑ (every area works in fake mode or is labelled desktop only / postponed; see `docs/web-feature-status.md`) |
| 6 | Build-time name randomization | ☑ |
| 7 | Dockerfile + `docs/deploy.md` | ☑ (image built and run in fake mode here; the live test is the owner's first deploy) |
| 8 | Final check | ☐ |
| 9 | Sync upstream Serein (merge ViceVerse-cz/Serein main), fix fallout in bridge-protocol serde derives and the bridge's #[path] reuse of connection.rs, re-run fake and live tests | ☐ |
| **Total** | | **8 of 10 phases done: about 80 %** |

Next after v1: voice prompt (1.19).

---

## 2. Under Consideration

- **2.1 Voice design (deferred; see 1.4).** The browser can't do Discord's UDP voice transport or
  load Serein's native audio stack. Likely shape: the bridge runs `discord-voice` natively (UDP,
  encryption, DAVE E2EE via the `davey`/`openmls` crates it already uses). The browser captures
  and plays audio with Web Audio + WebCodecs (Opus) and streams frames to the bridge over the
  reserved binary channel (or WebRTC to the bridge for lower latency). Decide when v1 text works.
- ~~**2.2 Local storage in the browser.**~~ Moved to Accepted 2026-12-03, see 1.11.
- **2.3 Extensions.** The wasmi plugin host compiles to WASM. Running plugins in the browser
  vs. on the bridge depends on what each plugin touches. Not v1.
- **2.4 Deeper obfuscation** (wasm-bindgen symbol renaming, wasm-opt name stripping). Low value
  on top of 1.7 for the effort.
- ~~**2.6 Multi-account**~~ Moved to Rejected 2026-12-03 (see 3). Original notes kept below.
- **2.6 Multi-account / "anyone who visits can log in" (post-v1).** Technically possible:
  bridge spawns one isolated session per visitor, each with its own token, cache and gateway
  connection. Real problems to solve before doing it:
  - **Super holds strangers' Discord tokens.** A token is full account access. A bug, a leak,
    or a compromised server means other people's accounts get taken over, and it's on him.
  - **Ban risk is shared.** Every account would connect from the same home Comcast IP with the
    same client fingerprint. Discord's spam/selfbot detection could flag one and take the rest
    with it.
  - **Cloudflare Access doesn't fit "anyone."** Its free plan caps at 50 users. "Anyone who
    visits" means replacing it with the bridge's own login, which reopens 1.6.
  - **Server load.** Each account is a gateway connection + cache on 2010-era Xeons.
  - Lighter alternative: allowlist of friends (emails in Cloudflare Access), each bringing their
    own token, tokens encrypted at rest and wiped on logout. Decide after v1.
- **2.5 Rendering backend.** wgpu-on-WebGPU vs WebGL2 fallback. Default to WebGL2 for widest
  compatibility, test WebGPU later.

---

## 3. Rejected Ideas

- **Option A, thin relay (browser runs everything, server just forwards bytes).** Would mean
  rewriting `discord-api`/`discord-gateway` on browser `fetch`/WebSocket (~29k lines), losing
  the Chrome-like TLS fingerprint (Discord would see the relay's TLS), and putting the token in
  the browser. Rejected 2026-12-03 in favor of 1.3.
- **Concord / other TUI clients as the base.** They'd need a terminal emulator (xterm.js) in the
  browser. Worse UX and no real benefit. See 1.1.
- **Multi-account / letting visitors log in with their own tokens.** Rejected 2026-12-03: Super
  only, behind Cloudflare Access, permanently. Reasons (holding strangers' tokens, shared ban
  risk on one IP, Cloudflare Access limits) are in 2.6.
- **Forgejo mirror.** Not needed. GitHub is the only host (1.13).
- **DOM-based UI with CSS-module class hashing.** Not needed. egui's canvas rendering already
  removes almost all DOM surface. See 1.7.

---

## 4. Open Questions

- ~~4.1 Name~~ → Sereinwasm (1.8). ~~4.2 Auth~~ → Cloudflare Access (1.9). ~~4.3 Git~~ → Claude
  does it all (1.8). ~~4.4 Hosting~~ → public fork (1.8). ~~4.5 Users~~ → one for v1 (1.10).
  ~~4.6 State~~ → bridge (1.11). All resolved 2026-12-03.
- ~~4.7~~ → rename to master (1.12). ~~4.8~~ → no mirror (1.13). ~~4.9~~ → JSON (1.14).
  ~~4.10~~ → freeze + cherry-pick (1.15). All resolved 2026-12-03.
- ~~4.11~~ → `swasm.thesupersupersigma.com` (1.17). ~~4.12~~ → env var (1.18). Resolved 2026-12-08.
- *(no open questions left; the build is specified in `prompts/SEREINWASM.md`)*
- **4.11** Subdomain names for the web app and bridge (e.g. one host with the bridge on a path,
  vs two hosts). One host is simpler for Cloudflare Access (one app, one cookie). Leaning one host.
- **4.12** Login flow on the bridge: token pasted once into a bridge-only setup page (stored in
  a Coolify secret / encrypted file), vs Serein's own login flow (email/password/QR) run on the
  bridge. Decide during build.

---

## 5. Change Log

- **2026-12-09 (build, session 3)**: Phase 5 finished (per-account prefs, downloads, animated media, tray previews,
  forum-post files, desktop-only labels); Phase 6 `tools/swasm-randomize`; Phase 7 Dockerfile and `docs/deploy.md`.
- **2026-12-08 (build, session 3)**: No live Discord runs from cloud sessions any more (proxy blocks WebSockets, token
  removed); the owner's first Coolify deploy is the live test, with a checklist at the end of `docs/deploy.md`.
- **2026-12-08 (build, session 2)**: Live testing allowed (rules in CLAUDE.md/_rules.md); git identity set; upstream
  `e1b6e32` (serde_json advisories) cherry-picked; Phase 9 (one upstream sync after v1) added; 1.15 changed from
  freeze to one sync. Phase 5: deep links, media through a bridge `/media` proxy, uploads over the WebSocket,
  browser notifications, composer paste/drop (fixed: pasted text was dropped in the web composer), settings in
  `localStorage`, all proven in fake mode with Playwright. Live Discord run tried: the cloud egress proxy carries no
  WebSocket upgrades, so the gateway can't connect from cloud sessions; the live run needs the owner's machine.
- **2026-12-08 (build)**: Phase 0 done: `master` created from upstream `11dc638`, upstream agent skills, workflows,
  issue/PR templates and release scripts removed, `client-core` transport made opt-in. Phase 1 done: `apps/web` shows
  the demo client in Chromium; browser-side crates now use `web-time` clocks (std clocks panic in wasm32). Phase 2 done: `bridge-protocol` wraps
  `client-core`'s own `Command`/`Event` (new `serde` features in `model`/`client-core`); snapshots are event lists. Phase 3 done: `apps/bridge` runs desktop's own
  `connection.rs` (compiled in via `#[path]`), Access JWT checks, fake mode; real Discord path compiles but is untested. Phase 4 done: the
  browser shows the fake bridge's servers and history and a typed message round-trips (Playwright).
- **2026-12-08**: Switched to a single multi-session master prompt in cloud Claude Code (1.16). Decided hostname
  `swasm.thesupersupersigma.com`, token via env var, voice as a separate later prompt, no CI. Wrote CLAUDE.md,
  AGENTS.md, prompts/_rules.md, prompts/SEREINWASM.md.
- **2026-12-03 (round 3)**: Multi-account rejected for good (Super only). Branch → `master`
  via Claude (with the default-branch setting caveat). GitHub only, no Forgejo. JSON wire format
  with versioned envelope. Freeze upstream, cherry-pick fixes. Design is ready to hand off to
  build phase.
- **2026-12-03 (round 2)**: Named Sereinwasm. Accepted Cloudflare Access, Claude-does-all-git
  on `master`, public fork, single account for v1, cache on bridge. Found fork's default branch
  is actually `main`, and that fork PRs target upstream by default. Logged multi-account as
  post-v1 with caveats (2.6).
- **2026-12-03**: Doc created. Researched Rust Discord clients and picked Serein. Test-compiled
  Serein crates for wasm32: `ui` + protocol/model crates compile with one feature flag change.
  Accepted Option B split architecture, voice deferred-not-skipped, cloud Claude Code,
  mandatory bridge auth, build-time name randomization. Rejected thin relay. Found Serein's
  AGENTS.md auto-push rules conflict with Super's git workflow.
