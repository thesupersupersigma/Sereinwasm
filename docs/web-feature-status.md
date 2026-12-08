# Sereinwasm: feature status in the browser

How each Serein feature behaves in the web client (`apps/web`) talking to the bridge (`apps/bridge`).

Legend:
- **works (fake)**: verified end to end against `bridge --fake` (synthetic data).
- **wired**: the browser sends the same `client_core::Command` the desktop app sends, and the bridge hands it to
  desktop Serein's own `Connection`. Expected to work with a real session; live runs (prompts/_rules.md) are noted
  where done. Fake mode accepts the command without a visible effect.
- **not yet**: needs browser-specific work in a later Phase 5 step.
- **desktop only**: depends on the local machine; the web client does not offer it.
- **postponed**: voice and video, which get their own prompt.

Last updated: 2026-12-08 (Phase 5 in progress).

| Area | Feature | Status |
|---|---|---|
| Session | Snapshot on connect, live events, several tabs at once | works (fake) |
| Session | Reconnect with backoff, "Reconnecting…" badge, fresh snapshot after reconnect | works (fake) |
| Reading | Servers, channels, DMs in the sidebar | works (fake) |
| Reading | Channel history and paging older messages | works (fake) |
| Reading | Threads, forums, archives, pins, search | wired |
| Reading | Unread/read state, mark read | wired |
| Writing | Send, reply | works (fake) |
| Writing | Edit, delete, pin | works (fake) |
| Writing | Reactions (add/remove, who reacted) | works (fake) |
| Writing | Typing indicators | wired (fake mode sends none) |
| Writing | Mentions, emoji picker, stickers, GIFs, polls, slash commands, forwarding | wired |
| Attachments | Uploading files to a message (`<input type=file>` → `UploadBegin` + binary frames → bridge stages on disk → desktop's upload path); up to 10 files, 100 MB together | works (fake) |
| Attachments | Pasting files or images (browser `paste` event; a file list outranks the file name as text, as on desktop) and dropping files on the window | works (fake) |
| Attachments | Pasted text longer than one message attached as `message.txt`, like Discord | works (fake) |
| Attachments | Image previews in the upload tray, files on new forum posts, sharing emoji/stickers as images, external file hosts, server emoji from dropped files | not yet (forum posts with files are refused with a notice) |
| Media | Avatars, server icons, emoji, stickers, attachment and embed images (`/media` proxy on the bridge; URLs from desktop's `media_urls.rs`; decoded by the browser) | works (fake: generated placeholder images) |
| Media | Animated GIF/WebP/APNG playback, video stills, Lottie stickers, application icons | not yet: first frame or fallback art |
| Media | Attachment downloads ("save as") | not yet |
| Browser | Clipboard: copy and paste text (eframe's browser clipboard), paste into the composer | works (fake) |
| Browser | Message alerts (Web Notifications API): same queue and rules as desktop (`State::take_notification`), not while Do Not Disturb or while the conversation is in view, one alert per conversation, clicking opens it; permission asked on the first click or from settings; snapshot replay never alerts | works (fake: `swasm:notify-test` makes the synthetic friend write a DM) |
| Browser | Notification sounds, taskbar/tab unread badge | not yet |
| Browser | Device settings kept in `localStorage` (`swasm.prefs.v1`): language, theme, colour preset, notifications, text sizes, chat display options, keybinds, expanded folders, time format | works (fake) |
| Browser | Per-account channel preferences and GIF favourites kept across reloads | not yet: reset on reload |
| Account | Profiles, server settings view, friends, invites | wired |
| Desktop | System tray, global hotkeys, game activity detection, native file dialogs, auto-update, window controls | desktop only (not offered; no crash) |
| Desktop | Extensions (wasmi plugins) | not yet decided (brainstorm 2.3) |
| Voice | Joining calls, screen share, camera | postponed: voice controls show "Voice isn't available in the browser yet"; the bridge also refuses voice commands |

Known gaps in the bridge itself: the session cache is in memory only (no `local-store` SQLite yet), and the real
Discord path has only been compiled and unit-tested. A live run was tried on 2026-12-08 from a cloud container
whose egress proxy does not carry WebSocket upgrades, so the gateway never connected (REST to discord.com was
reachable); it needs a machine with direct network access.
