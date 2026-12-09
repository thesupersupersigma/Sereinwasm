# Deploying Sereinwasm (Coolify + Cloudflare Tunnel + Cloudflare Access)

Written for the owner, who already runs Coolify behind a Cloudflare Tunnel with Cloudflare Access. The result:
`https://swasm.thesupersupersigma.com` serves the web app, and the same container runs the bridge, which holds your
Discord session. Nothing secret is in the repository; everything below goes into Coolify and Cloudflare.

> **Read first.** A Discord *user* token is full access to your account: whoever has it can read your DMs, post
> as you and change your settings. Third-party clients and automating a user account are against Discord's Terms
> of Service, and accounts have been terminated for it. You run this at your own risk. Keep the token only in
> Coolify's secret field, never in a chat, an AI tool, a screenshot, a commit or a log.

What the image contains (see `Dockerfile`): the web app built with trunk, renamed per build by
`tools/swasm-randomize` (canvas id, file names, WebSocket path), and the bridge built for baseline x86-64 (no
AVX, fine on the E5620s). It runs as a non-root user, keeps its data in `/data`, listens on port 8080 and has a
health check on `/healthz`.

## 1. Coolify: the application

1. **+ New → Application → Public Repository**:
   - Repository: `https://github.com/thesupersupersigma/Sereinwasm`
   - Branch: `master`
   - Build Pack: **Dockerfile** (Dockerfile location `/Dockerfile`, base directory `/`).
2. **Network / Ports**: Ports Exposes `8080`. Leave "Ports Mappings" empty: the tunnel reaches the container,
   nothing on the host needs the port.
3. **Environment Variables**:

   | Name | Value | Kind |
   |---|---|---|
   | `SWASM_BUILD_SEED` | a random string, for example the output of `openssl rand -hex 16` | **Build Variable** (tick "Build Variable"; not needed at runtime) |
   | `DISCORD_TOKEN` | your Discord token (step 4) | runtime, **tick "Is Secret" / locked** |
   | `CF_ACCESS_TEAM_DOMAIN` | `<your team>.cloudflareaccess.com` (step 3) | runtime |
   | `CF_ACCESS_AUD` | the application's AUD tag (step 3) | runtime |

   Optional: `SWASM_BIND` (default `0.0.0.0:8080`), `SWASM_DATA_DIR` (default `/data`). Never set
   `SWASM_INSECURE_DEV` or `SWASM_FAKE` here: the first turns authentication off (the bridge then only listens
   on loopback, so the site would be unreachable), the second replaces Discord with synthetic data.

   A new `SWASM_BUILD_SEED` gives the next build new file names and a new WebSocket path. Changing it now and
   then is the point; reusing it is harmless.
4. **Persistent Storage**: add a volume, destination path `/data`. It keeps the bridge's device identity
   (`discord-device.json`, so Discord sees the same device after a restart) and staged uploads.
5. **Health check**: the image has one (`/healthz`). In Coolify's Health Check tab you can enable it with path
   `/healthz`, port `8080`.
6. **Deploy**. The first build is slow (Rust toolchain, BoringSSL, the wasm build): expect 30–60 minutes on the
   server; later builds reuse Docker's cache for the toolchain layer only. Coolify has no inbound webhook here,
   so **every redeploy is a manual "Redeploy" click** after pushing to `master`.

## 2. Cloudflare Tunnel: the hostname

1. Cloudflare dashboard → **Zero Trust → Networks → Tunnels** → your tunnel → **Public Hostname → Add**.
2. Subdomain `swasm`, domain `thesupersupersigma.com`, path empty.
3. Service: **HTTP** → the container on port 8080. With cloudflared running in Coolify's Docker network, use the
   container's name from Coolify (Application → "Container Name"/network alias) as `http://<name>:8080`;
   otherwise whatever address your other Coolify apps use.
4. WebSockets: the app needs them. In the dashboard for `thesupersupersigma.com` → **Network** → make sure
   **WebSockets** is on (it is on by default). No per-hostname setting is needed for tunnels.

## 3. Cloudflare Access: who may open it

1. **Zero Trust → Access → Applications → Add an application → Self-hosted**.
2. Application domain: `swasm.thesupersupersigma.com` (no path, so it covers the WebSocket and `/media` too).
3. Session duration: your choice (24 hours is fine).
4. Policy: **Allow**, Include → **Emails** → your own email only. No other rules.
5. Save, then open the application again → **Overview** (or "Basic information"): copy the
   **Application Audience (AUD) Tag** into Coolify's `CF_ACCESS_AUD`.
6. Your team domain is under **Zero Trust → Settings → Custom Pages** (or the "Team domain" field):
   `<team>.cloudflareaccess.com`. Put it in `CF_ACCESS_TEAM_DOMAIN` (with or without `https://`).

The bridge checks the `Cf-Access-Jwt-Assertion` header on every request and WebSocket upgrade against your
team's public keys and the AUD tag. Without both variables it refuses to start. `/healthz` is the only path it
answers without that header (Cloudflare Access still guards it from the internet).

## 4. The Discord token, without pasting it anywhere else

The token goes straight from your browser into Coolify, on your own computer, in one copy-paste:

1. In a desktop browser, open `https://discord.com/app` and log in.
2. Open the developer tools (F12) → **Network** tab, type `api` in the filter, then click any channel.
3. Click one of the `messages`/`science` requests → **Headers** → **Request Headers** → `authorization`.
   Right-click its value → **Copy value**.
4. Paste it directly into Coolify's `DISCORD_TOKEN` field (secret), save. Close the developer tools.

Never paste it into a chat, an AI tool (including Claude), an issue, a commit or a screenshot. If you think it
leaked, change your Discord password: that invalidates the token. Then put the new token into Coolify and
redeploy (no rebuild is needed for an environment-only change: "Restart" is enough).

## 5. First run checks and rollback

1. Coolify → the application → **Logs**. Expected lines (the first two may swap with `discord: connecting`; no token, no names, no messages):
   ```
   [bridge] WebSocket path from the build's swasm-build.json
   [bridge] listening on 0.0.0.0:8080
   [bridge] discord: connecting
   [bridge] discord: account data received
   [bridge] discord: ready (N servers, M channels)
   ```
   If the first line is missing or says `invalid ws_path; using /ws`, the randomizer step didn't run: rebuild.
   `rejected request: ...` lines mean a request reached the bridge without a valid Access token (for example
   the tunnel pointing past Access, or a wrong `CF_ACCESS_AUD`).
2. Health: Coolify → **Terminal** for the container → `curl -fsS http://127.0.0.1:8080/healthz` prints `ok`.
3. Open `https://swasm.thesupersupersigma.com`: Cloudflare Access asks for your email code, then the page shows
   "Connecting to the bridge…" and your servers and DMs appear.
4. **Rollback**: Coolify → **Deployments** → pick the last good deployment → **Redeploy**. Or set the
   application's commit (General → "Git Commit SHA") to the previous commit on `master` and deploy; clear it
   afterwards so later deploys follow `master` again.
5. Stop everything quickly: Coolify → **Stop**. The Discord session ends with the container.

## 6. Live test checklist (this first deploy is the live test)

Cloud sessions cannot reach Discord's gateway (their proxy blocks WebSockets), so this deploy is the first time
the real Discord path runs. Use a channel only you can see (a private test server or channel) for the writes.

1. **Connect**: open the site, pass Access. ☐ The app gets past "Connecting to the bridge…" and
   "Waiting for the Discord session…" and shows your servers within a minute.
2. **Open the test channel**: click it in the sidebar, or open
   `https://swasm.thesupersupersigma.com/#/channels/<server id>/<channel id>`. ☐ History loads; scrolling up
   loads older messages; avatars and images appear.
3. **Send**: type `swasm live test` and press Enter. ☐ It appears once, without a red "not sent" mark.
4. **Edit**: press ↑ (or hover → Edit), change it to `swasm live test (edited)`, Enter. ☐ It shows "(edited)".
5. **Delete**: hover → hold Shift → click the trash icon. ☐ It disappears. Check in the Discord app that
   the message is really gone.
6. Optional: attach a small file (📎 or drag it in) and send; ☐ it uploads and can be saved again
   (right-click → Save). React with an emoji and remove it again.

**If a step fails**, send back (in a new Claude Code session, as text; never the token):
- the **container logs** around the failure: Coolify → Logs, the last ~100 lines. The bridge only logs fixed
  labels and counts, so they are safe to share; check anyway that no token-like string is in them;
- the **browser console**: F12 → Console, copy the red lines (and, for connection problems, F12 → Network →
  filter `WS` → the WebSocket's status code);
- which step failed and what the app showed (the status text or toast). A screenshot is fine if it shows only
  the test channel; screenshots of other conversations may show private names.

Those go into a cloud session, which reproduces the problem against the fake bridge and fixes it; then
Redeploy and repeat the checklist.
