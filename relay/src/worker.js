/**
 * YouRust Listening Together ("Jam") WebSocket Relay
 * Cloudflare Worker + Durable Object (Free plan compatible via SQLite-backed DO).
 *
 * Keeps room state strictly in memory inside each room's Durable Object instance.
 * No audio, cookies, Google accounts, or personal tokens ever pass through this relay.
 */

const MAX_ROOM_MEMBERS = 32;
const CODE_RE = /^[ABCDEFGHJKMNPQRSTUVWXYZ23456789]{6}$/;

const JOIN_PAGE = `<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Listen together in YouRust</title>
<style>
  :root { color-scheme: light dark; font: 16px/1.5 system-ui, sans-serif; }
  main { max-width: 35rem; margin: 12vh auto; padding: 0 1rem; }
  input { width: 100%; box-sizing: border-box; font: inherit; }
</style>
<main>
  <h1>Listen together in YouRust</h1>
  <p id="invalid">No valid room invitation was found.</p>
  <div id="invite" hidden>
    <p><a id="open">Open YouRust</a></p>
    <p><label for="link">Using the portable app? Copy this link into Listen together.</label></p>
    <input id="link" readonly>
  </div>
</main>
<script>
  const link = location.hash.slice(1);
  if (/^yourust:\\/\\/jam\\/[ABCDEFGHJKMNPQRSTUVWXYZ23456789]{6}(?:\\?r=[A-Za-z0-9%._~-]+)?$/.test(link)) {
    document.getElementById('open').href = link;
    document.getElementById('link').value = link;
    document.getElementById('invite').hidden = false;
    document.getElementById('invalid').hidden = true;
  }
</script>
</html>`;

function normalizeCode(raw) {
  if (typeof raw !== "string") return null;
  const cleaned = raw.replace(/[\s-]/g, "").toUpperCase();
  const code = cleaned.length === 8 && cleaned.startsWith("JM") ? cleaned.slice(2) : cleaned;
  return CODE_RE.test(code) ? code : null;
}

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    if (url.pathname === "/health") {
      return new Response("ok", { status: 200 });
    }
    if (request.headers.get("Upgrade")?.toLowerCase() !== "websocket") {
      if (request.method === "GET" && url.pathname === "/join") {
        return new Response(JOIN_PAGE, {
          headers: { "Content-Type": "text/html; charset=utf-8", "Referrer-Policy": "no-referrer" },
        });
      }
      return new Response("YouRust Jam Relay (WebSocket endpoint: /jam)", { status: 200 });
    }

    // Use a single coordinator shard per room code once `hello` arrives, or route via ?c=CODE.
    const queryCode = normalizeCode(url.searchParams.get("c") || "");
    if (queryCode) {
      const id = env.JAM_ROOM.idFromName(queryCode);
      return env.JAM_ROOM.get(id).fetch(request);
    }

    // Default entry: accept WebSocket and forward into a room shard determined by `hello`.
    const pair = new WebSocketPair();
    const [client, server] = Object.values(pair);
    server.accept();

    let attached = null;
    let pendingSocket = null;

    server.addEventListener("message", async (evt) => {
      if (typeof evt.data !== "string") return;
      if (attached) {
        attached.send(evt.data);
        return;
      }
      let msg;
      try {
        msg = JSON.parse(evt.data);
      } catch {
        server.close(1003, "invalid json");
        return;
      }
      if (msg?.t !== "hello") return;
      const code = normalizeCode(msg.code);
      if (!code) {
        server.send(JSON.stringify({ t: "err", code: "not_found", fatal: true }));
        server.close(1000, "invalid code");
        return;
      }
      const id = env.JAM_ROOM.idFromName(code);
      const stub = env.JAM_ROOM.get(id);
      const resp = await stub.fetch("https://room.internal/ws", {
        headers: { Upgrade: "websocket" },
      });
      pendingSocket = resp.webSocket;
      if (!pendingSocket) {
        server.send(JSON.stringify({ t: "err", code: "connection_lost", fatal: true }));
        server.close(1011, "room unavailable");
        return;
      }
      pendingSocket.accept();
      attached = pendingSocket;
      pendingSocket.addEventListener("message", (roomEvt) => {
        try {
          server.send(roomEvt.data);
        } catch {
          pendingSocket.close(1000, "client gone");
        }
      });
      pendingSocket.addEventListener("close", () => {
        try {
          server.close(1000, "room closed");
        } catch {}
      });
      pendingSocket.send(evt.data);
    });

    server.addEventListener("close", () => {
      try {
        attached?.close(1000, "client closed");
      } catch {}
    });

    return new Response(null, { status: 101, webSocket: client });
  },
};

export class JamRoom {
  constructor() {
    this.hostId = null;
    this.control = false;
    this.queue = true;
    this.members = new Map(); // id -> { id, name, ws, lastReqAt, reqBurst }
    this.latestState = null; // { data, updatedAt }
  }

  membersList() {
    return Array.from(this.members.values(), (m) => ({ id: m.id, name: m.name }));
  }

  broadcast(payload, skipId = null) {
    const text = typeof payload === "string" ? payload : JSON.stringify(payload);
    for (const [id, m] of this.members.entries()) {
      if (id === skipId) continue;
      try {
        m.ws.send(text);
      } catch {}
    }
  }

  sendTo(id, payload) {
    const m = this.members.get(id);
    if (!m) return;
    try {
      m.ws.send(typeof payload === "string" ? payload : JSON.stringify(payload));
    } catch {}
  }

  async fetch() {
    const pair = new WebSocketPair();
    const [client, server] = Object.values(pair);
    server.accept();

    let memberId = null;

    server.addEventListener("message", (evt) => {
      if (typeof evt.data !== "string") return;
      let msg;
      try {
        msg = JSON.parse(evt.data);
      } catch {
        return;
      }
      if (!msg || typeof msg.t !== "string") return;

      if (!memberId) {
        if (msg.t !== "hello") return;
        const wantHost = Boolean(msg.host);
        const name = String(msg.name || "Guest").trim().slice(0, 32) || "Guest";
        const id =
          typeof msg.client_id === "string" && msg.client_id.trim()
            ? msg.client_id.trim().slice(0, 48)
            : `m-${crypto.randomUUID().slice(0, 12)}`;

        if (wantHost) {
          if (this.hostId && this.hostId !== id && this.members.has(this.hostId)) {
            server.send(JSON.stringify({ t: "err", code: "code_taken", fatal: true }));
            server.close(1000, "code taken");
            return;
          }
          this.hostId = id;
        } else {
          if (!this.hostId || this.members.size === 0) {
            server.send(JSON.stringify({ t: "err", code: "not_found", fatal: true }));
            server.close(1000, "not found");
            return;
          }
          if (this.members.size >= MAX_ROOM_MEMBERS && !this.members.has(id)) {
            server.send(JSON.stringify({ t: "err", code: "full", fatal: true }));
            server.close(1000, "full");
            return;
          }
        }

        memberId = id;
        this.members.set(id, { id, name, ws: server, lastReqAt: 0, reqBurst: 0 });
        this.sendTo(id, {
          t: "welcome",
          you: id,
          host: this.hostId,
          control: this.control,
          queue: this.queue,
          members: this.membersList(),
        });

        if (!wantHost && this.latestState) {
          const copy = { ...this.latestState.data };
          if (copy.playing && typeof copy.pos === "number") {
            copy.pos += Math.max(0, Date.now() - this.latestState.updatedAt);
          }
          this.sendTo(id, copy);
        }

        this.broadcast(
          { t: "members", host: this.hostId, members: this.membersList() },
          id,
        );
        return;
      }

      const sender = this.members.get(memberId);
      if (!sender) return;

      switch (msg.t) {
        case "ping":
          this.sendTo(memberId, { t: "pong" });
          break;
        case "state":
          if (memberId === this.hostId) {
            msg.t = "state";
            this.latestState = { data: msg, updatedAt: Date.now() };
            this.broadcast(msg, memberId);
          }
          break;
        case "tick":
          if (memberId === this.hostId) {
            if (this.latestState) {
              if (msg.vid !== undefined) this.latestState.data.vid = msg.vid;
              if (msg.pos !== undefined) this.latestState.data.pos = msg.pos;
              if (msg.playing !== undefined) this.latestState.data.playing = msg.playing;
              this.latestState.updatedAt = Date.now();
            }
            this.broadcast(msg, memberId);
          }
          break;
        case "control":
          if (memberId === this.hostId) {
            this.control = Boolean(msg.on);
            this.queue = Boolean(msg.queue);
            this.broadcast({ t: "control", on: this.control, queue: this.queue }, memberId);
          }
          break;
        case "req": {
          const cmd = msg.cmd;
          if (!cmd || typeof cmd.k !== "string") return;
          const now = Date.now();
          if (now - sender.lastReqAt < 1000) {
            sender.reqBurst += 1;
            if (sender.reqBurst > 6) {
              this.sendTo(memberId, { t: "err", code: "slow_down", fatal: false });
              return;
            }
          } else {
            sender.lastReqAt = now;
            sender.reqBurst = 1;
          }
          const isControl = cmd.k !== "add" && cmd.k !== "next";
          if (memberId !== this.hostId) {
            if (isControl && !this.control) {
              this.sendTo(memberId, { t: "err", code: "host_only_playback", fatal: false });
              return;
            }
            if (!isControl && !this.queue) {
              this.sendTo(memberId, { t: "err", code: "adding_off", fatal: false });
              return;
            }
          }
          this.sendTo(this.hostId, { t: "req", from: memberId, name: sender.name, cmd });
          break;
        }
        case "end":
          if (memberId === this.hostId) {
            this.broadcast({ t: "err", code: "host_ended", fatal: true }, memberId);
            for (const [id, m] of this.members.entries()) {
              if (id !== memberId) {
                try {
                  m.ws.close(1000, "host ended");
                } catch {}
              }
            }
            this.members.clear();
            this.hostId = null;
            this.latestState = null;
          }
          break;
        case "bye":
          this.removeMember(memberId);
          try {
            server.close(1000, "bye");
          } catch {}
          break;
      }
    });

    const onClose = () => {
      if (memberId) {
        this.removeMember(memberId);
        memberId = null;
      }
    };
    server.addEventListener("close", onClose);
    server.addEventListener("error", onClose);

    return new Response(null, { status: 101, webSocket: client });
  }

  removeMember(id) {
    if (!this.members.delete(id)) return;
    if (this.members.size === 0) {
      this.hostId = null;
      this.latestState = null;
      return;
    }
    if (this.hostId === id) {
      this.hostId = this.members.keys().next().value;
    }
    this.broadcast({ t: "members", host: this.hostId, members: this.membersList() });
  }
}
