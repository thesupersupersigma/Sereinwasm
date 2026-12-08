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
- Live Discord testing is allowed with the token from env var `DISCORD_TOKEN`:
  - **never print, log, echo, write to a file or commit the token's value**;
  - live tests only send/edit/delete/react in the one test channel in `SWASM_TEST_CHANNEL_ID`; reading
    elsewhere is fine;
  - keep live runs short and few (one login per test run, no reconnect loops);
  - fake mode (Serein's synthetic data: `demo` features, `crates/test-support`) is still the default for
    automated tests.
- Don't deploy, create releases, or change repository settings except where a prompt explicitly says so.
