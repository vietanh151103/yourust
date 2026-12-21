# YouRust Listening Together Relay (Cloudflare Worker)

Self-hostable WebSocket relay for **YouRust** Listening Together ("Jam") rooms. Compatible with the **Cloudflare Workers Free Plan** (uses SQLite-backed Durable Objects).

- **Privacy:** Only relays 6-character room codes, display names, `video_id`, queue items, and millisecond playback positions. Audio, Google cookies, and account tokens never touch the relay.
- **Internet** — Host a room using the shared YouRust relay. Friends with the same relay can enter the six-character code.
- **LAN / VPN** — Select **LAN / VPN** when hosting. The app opens the room on the host's device, and guests paste `IP:PORT#CODE`.

## Deploy (Tiếng Việt / English)

1. Install Wrangler CLI (if not installed):
   ```bash
   npm install -g wrangler
   ```
2. Sign in and deploy from `relay/`:
   ```bash
   cd relay
   wrangler login
   wrangler deploy
   ```
3. Verify that `GET /health` on the printed Worker URL returns `ok`. For a shared YouRust build, put the public URL in [`default-url.txt`](default-url.txt) and rebuild. For a private override, paste it into **Listening Together → Custom Internet relay**. Both `https://` and `wss://` are accepted.

## Local Health Check
`GET /health` returns HTTP `200 ok`.
WebSocket endpoint: `wss://<your-worker>.workers.dev/jam`.

`GET /join` serves the page opened by the Discord **Listen together** button. The browser reads the invitation from the URL fragment. **Open YouRust** uses the `yourust://` protocol registered by the Inno Setup installer. Guests can also copy the invitation into the app, including when running the portable build.
