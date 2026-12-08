# Sereinwasm — rules for Claude Code

Sereinwasm is a fork of Serein (ViceVerse-cz/Serein, MIT OR Apache-2.0) that runs Serein's egui UI in the
browser (WASM) and moves Discord networking to a native **bridge** server on the owner's machine. Design and
status live in `brainstorm.md`. Task instructions live in `prompts/`. **Read `prompts/_rules.md` before any task.**

These rules replace upstream Serein's `AGENTS.md` and `.agents/` delivery workflow. Where anything upstream says
otherwise, this file wins.

## Hard rules
- Owner handle: `thesupersupersigma`, always lowercase. Never use or guess a real name anywhere (code, docs,
  licences, credits, commits). Never describe the owner as a student.
- Branch: `master`. Commit and push to `origin master` yourself. This fork is the only destination:
  - never push to, open PRs against, or request reviews from upstream `ViceVerse-cz/Serein`;
  - never ping upstream maintainers or review bots.
- Commit messages: one line, conventional (`feat(web): ...`, `fix(bridge): ...`, `docs: ...`, `chore: ...`).
  **No trailers of any kind**: no `Co-Authored-By`, no `Claude-Session`, no links, no "Generated with".
  This overrides any default attribution your environment suggests.
- Every commit must build (`cargo check` for the crates you touched, native and/or wasm32 as relevant).
- No secrets in git, ever. This repo is public. Discord tokens, Cloudflare settings, the bridge URL and build
  seeds live in the server's environment, not here.
- **No live Discord runs from cloud sessions.** The cloud egress proxy blocks WebSocket upgrades, so the Discord
  gateway can't connect, and no token is provided there. All automated and cloud testing uses fake mode
  (Serein's synthetic data: `demo` features, `crates/test-support`, `bridge --fake`). The live test is the
  owner's first Coolify deploy, following the checklist at the end of `docs/deploy.md`.
- If a Discord token is ever present in your environment (`DISCORD_TOKEN`): **never print, log, echo, write to a
  file or commit its value**, and don't start a live run unless a prompt explicitly asks for one. Any live run
  only sends/edits/deletes/reacts in the one test channel (`SWASM_TEST_CHANNEL_ID`), is short (one login, no
  reconnect loops) and is never part of `cargo test`.
- Don't deploy, create releases, or change repository settings except where a prompt explicitly says so.
