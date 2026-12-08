# Standing rules for every Sereinwasm task

Every task prompt says "Read `prompts/_rules.md` first". These rules apply unless that prompt says otherwise.

## Where you run
- You are a **cloud** Claude Code session working on `github.com/thesupersupersigma/Sereinwasm`, branch `master`.
  Your workspace is thrown away when the session ends. **Anything not pushed is lost.**
- The owner's server (tsss-server) is unreachable from here. Don't try to reach it.
- No real Discord tokens, no contact with Discord. Use synthetic data only.

## Git
- Work directly on `master`. Pull first (`git pull --rebase origin master`).
- Commit after each working piece, one line, conventional prefix, **no trailers, no links**.
- **Push to `origin master` after every commit or two, and always before you finish.** If pushing to `master` is
  refused, push a branch named `task/<CODE>`, then say so clearly in your final report.
- Never touch upstream `ViceVerse-cz/Serein` (no pushes, PRs, issues, review requests).
- No tags or releases unless the prompt says so.
- Before your final push, update `brainstorm.md`: tick your task in the progress table and add **one line** to
  today's change-log entry (create the entry if missing; about 3 sentences per day total).

## Doing the work
- Serein's toolchain is pinned (`rust-toolchain.toml`, 1.100.1). Use it. WASM target: `wasm32-unknown-unknown`.
- Don't rewrite upstream code you don't need to. Prefer new crates (`apps/web`, `apps/bridge`,
  `crates/bridge-protocol`) and small, feature-gated changes in upstream crates, so cherry-picking upstream fixes
  stays possible (see brainstorm 1.15).
- Keep `apps/desktop` (package `serein`) building natively. Don't break the desktop app.
- New crates must be added to the workspace `members` in the root `Cargo.toml` (`apps/web`, `apps/bridge`; `crates/*` and `tools/*` are already globbed).
- Never delete voice code (`crates/discord-voice`, voice UI). Voice is postponed, not dropped.
- Proofs in proportion to the change: `cargo check` / `cargo test -p <crate>` for what you touched, a wasm32
  build for anything browser-side, and for UI work a headless-browser screenshot (Playwright) of the running
  page. Don't run the whole workspace test suite unless the prompt asks.
- A flaky test isn't a proof: find the cause.
- If a step turns out much bigger than the prompt said, stop before it, push what you have, and say so.
- Keep a `## Resume here` section at the bottom of your task's prompt file current after each push (what's done,
  what's next, anything surprising), so a new session can continue.
- Scratch files go in `ignored/` (git-ignored). Never commit large binaries, downloads or build output.

## When done
Reply with, in this order:
1. `<CODE> done` or `<CODE> stopped at <part>`.
2. Commits pushed, one line each (short hash + message).
3. A plain-English summary (what works now, for a non-expert).
4. The technical detail: proofs run and their results, files/crates touched.
5. Unproven / not done / known issues.
6. Anything the owner must do by hand (with exact steps).
