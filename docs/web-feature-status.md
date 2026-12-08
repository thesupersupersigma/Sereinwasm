# Sereinwasm: feature status in the browser

How each Serein feature behaves in the web client (`apps/web`) talking to the bridge (`apps/bridge`).

Legend:
- **works (fake)**: verified end to end against `bridge --fake` (synthetic data), by a Playwright script in
  `apps/web/e2e/` or a WebSocket-level bridge test.
- **works (wired)**: the browser sends the same `client_core::Command` the desktop app sends and applies the same
  events; the bridge hands commands to desktop Serein's own `Connection`. Fake mode accepts these without a
  visible effect, so they are proven by the shared code path, not by a run. The owner's first deploy
  (`docs/deploy.md`, live-test checklist) is the first live run of the whole real path.
- **desktop only**: depends on the local machine; the web build says "This needs the Serein desktop app" or
  leaves the control out. Never a crash.
- **postponed**: voice and video, which get their own prompt; and picture uploads for icons/emoji/stickers (see
  the row).

Last updated: 2026-12-08 (Phase 5 done).

| Area | Feature | Status |
|---|---|---|
| Session | Snapshot on connect, live events, several tabs at once | works (fake) |
| Session | Reconnect with backoff, "Reconnecting…" badge, fresh snapshot after reconnect | works (fake) |
| Session | Deep links `#/channels/<server or @me>/<channel>`; the address follows the open channel | works (fake) |
| Reading | Servers, channels, DMs in the sidebar | works (fake) |
| Reading | Channel history and paging older messages | works (fake) |
| Reading | Threads, forums, archives, pins, search | works (wired) |
| Reading | Unread/read state, mark read | works (wired) |
| Writing | Send, reply | works (fake) |
| Writing | Edit, delete, pin | works (fake) |
| Writing | Reactions (add/remove, who reacted) | works (fake) |
| Writing | Typing indicators | works (wired; fake mode sends none) |
| Writing | Mentions, emoji picker, stickers, GIFs, polls, slash commands, forwarding | works (wired) |
| Writing | New forum posts, with or without files | works (fake: WebSocket-level test `forum_posts_carry_uploaded_files`) |
| Writing | GIF favourites and emoji usage saved to Discord (desktop's post-frame `take_gif_favorites_command`, `take_emoji_frecency_command`), preload retries, removed reply targets | works (wired) |
| Attachments | Uploading files to a message (`<input type=file>` → `UploadBegin` + binary frames → bridge stages on disk → desktop's upload path); up to 10 files, 100 MB together | works (fake) |
| Attachments | Pasting files or images (browser `paste` event) and dropping files on the window | works (fake) |
| Attachments | Pasted text longer than one message attached as `message.txt`, like Discord | works (fake) |
| Attachments | Image previews in the upload tray and the tray's full-size viewer (decoded by the browser) | works (fake) |
| Attachments | Saving attachments and embedded images ("Download", "Save"): the bridge's `/download` streams the original CDN object (Discord media hosts only, 500 MB cap) as an attachment; the browser's download manager saves it | works (fake: `files-run.js`, bridge test `downloads_are_attachments_and_only_for_media_hosts`) |
| Attachments | Copying an image to the clipboard (Clipboard API, as PNG) | implemented, not checked automatically (writing an image to the clipboard needs a real browser session) |
| Media | Avatars, server icons, emoji, stickers, attachment and embed images (`/media` proxy on the bridge; URLs from desktop's `media_urls.rs`; decoded by the browser) | works (fake: generated placeholder images) |
| Media | Animated GIF/WebP/APNG playback (frames decoded with desktop's `image` crate version, 600 frames / 48 MiB cap, yielding to the browser between frames) | works (fake: animated placeholder) |
| Media | Video stills, Lottie stickers, application icons | fallback art (desktop decodes these with native video/Lottie code) |
| Browser | Clipboard: copy and paste text, paste into the composer | works (fake) |
| Browser | Message alerts (Web Notifications API): desktop's queue and rules, one per conversation, clicking opens it; snapshot replay never alerts | works (fake) |
| Browser | Notification sounds, taskbar/tab unread badge | desktop only (native audio output; the browser shows the notification without a sound) |
| Browser | Device settings in `localStorage` (`swasm.prefs.v1`): language, theme, colour preset, notifications, text sizes, chat display options, keybinds, expanded folders, time format | works (fake) |
| Browser | Per-account channel preferences (favourites, pins, collapsed categories, last channel per server) and the GIF favourites fallback in `localStorage` (`swasm.channels.v1.<account>`, `swasm.gifs.v1.<account>`) | works (fake: `files-run.js`) |
| Account | Profiles, server settings view, friends, invites | works (wired) |
| Account | Choosing a picture for the profile, a group DM, a server, a role, or uploading server emoji/stickers | postponed: ends at once with "Choosing pictures isn't available in the browser yet" (desktop resizes them natively) |
| Desktop | Settings → General (startup, window, graphics), Updates, Game activity, Extensions, Themes; custom font import | desktop only: each page says "This needs the Serein desktop app"; font import is left out |
| Desktop | System tray, global hotkeys, native file dialogs, auto-update, window controls | desktop only (not offered; the tray switch is disabled with its own note; no crash) |
| Voice | Joining calls, screen share, camera | postponed: voice controls show "Voice isn't available in the browser yet"; the bridge also refuses voice commands |

Known gaps in the bridge itself: the session cache is in memory only (no `local-store` SQLite yet), and the real
Discord path has only been compiled and unit-tested. Cloud sessions can't reach the Discord gateway (their egress
proxy blocks WebSockets), so the owner's first deploy is the live test (`docs/deploy.md`, section 6).
