# YouRust Listening Together Relay (Cloudflare Worker)

Self-hostable WebSocket relay for **YouRust** Listening Together ("Jam") rooms. Compatible with the **Cloudflare Workers Free Plan** (uses SQLite-backed Durable Objects).

- **Privacy:** Only relays 6-character room codes, display names, `video_id`, queue items, and millisecond playback positions. Audio, Google cookies, and account tokens never touch the relay.
- **No setup needed for LAN / VPN:** Leave **Relay server** blank in YouRust to host rooms directly over Wi-Fi / Tailscale / Radmin VPN (`IP:PORT#CODE`).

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
3. Copy the printed URL (e.g. `https://yourust-jam-relay.<subdomain>.workers.dev`), change `https://` to `wss://` (YouRust also auto-upgrades `https://`), and paste it into **YouRust → Cùng nghe → Máy chủ trung chuyển (Relay server)**.

## Local Health Check
`GET /health` returns HTTP `200 ok`.
WebSocket endpoint: `wss://<your-worker>.workers.dev/jam`.
