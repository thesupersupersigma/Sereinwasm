# Standing rules for every Sereinwasm task

Every task prompt says "Read `prompts/_rules.md` first". These rules apply unless that prompt says otherwise.

## Where you run
- You are a **cloud** Claude Code session working on `github.com/thesupersupersigma/Sereinwasm`, branch `master`.
  Your workspace is thrown away when the session ends. **Anything not pushed is lost.**
- The owner's server (tsss-server) is unreachable from here. Don't try to reach it.
- Discord: synthetic data (fake mode) for all automated tests. Live Discord testing is allowed only as described
  in "Live Discord testing" below.

## Git
- Before the first commit of a session, run `git config user.name thesupersupersigma` and
  `git config user.email thesupersupersigma@gmail.com`. Don't rewrite earlier commits.
- Work directly on `master`. Pull first (`git pull --rebase origin master`).
- Commit after each working piece, one line, conventional prefix, **no trailers, no links**.
- **Push to `origin master` after every commit or two, and always before you finish.** If pushing to `master` is
  refused, push a branch named `task/<CODE>`, then say so clearly in your final report.
- Never touch upstream `ViceVerse-cz/Serein` (no pushes, PRs, issues, review requests).
- No tags or releases unless the prompt says so.
- Before your final push, update `brainstorm.md`: tick your task in the progress table and add **one line** to
  today's change-log entry (create the entry if missing; about 3 sentences per day total).

## Live Discord testing
- The token is in env var `DISCORD_TOKEN`; a private test channel ID is in `SWASM_TEST_CHANNEL_ID`.
- **Never print, log, echo, write to a file or commit the token's value.** Check it exists with
  `[ -n "$DISCORD_TOKEN" ]`; never run `env`/`printenv`/`set` unfiltered, never pass it on a command line, never
  put it in a screenshot, trace or report. Let the bridge read it from its own environment.
- Live tests only **send, edit, delete or react in that one test channel**. Reading anywhere else is fine.
- Keep live runs short and few: one login per test run, no reconnect loops, stop the bridge when the run ends.
- Fake mode stays the default for automated tests; a live run is a manual proof, never part of `cargo test`.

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
