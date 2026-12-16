#!/usr/bin/env node
// Standalone spec-only Lobby Protocol v1 `core` client (zero `lobby-*` deps).
// Reads only HTTP + SSE as defined in `spec/generated/openapi.json` to exercise:
//   1. Discovery (`GET /api/v1/lobby`)
//   2. Magic Code sign-in (`POST /auth/magic-code`, `/verify`, `/join`)
//   3. SSE `GET /api/v1/events` + `ready` (`sync: reset`)
//   4. `reset` protocol: discard cache, buffer live `chat` up to 500, fetch `GET /messages`,
//      apply page, replay buffered `cursor > page.cursor`, track `Last-Event-ID` from `page.cursor`
//   5. Unified heartbeat (`POST /connections/{connId}/heartbeat` -> 204 + `event: pong`)
//   6. Send & receive messages (`POST /messages` -> 201 + live `event: chat`)
//   7. Reconnect with `Last-Event-ID` -> `sync: delta` + direct-stream replayed `event: chat`

import assert from "node:assert/strict";
import crypto from "node:crypto";
import fs from "node:fs";

const [baseUrl, email, codeFile] = process.argv.slice(2);
if (!baseUrl || !email || !codeFile) {
  console.error("usage: node core-client.mjs <baseUrl> <email> <serverLogFile>");
  process.exit(2);
}

const SYNC_DELTA_MAX = 500;

async function jsonReq(method, path, { token, body } = {}) {
  const headers = {};
  if (token) headers["Authorization"] = `Bearer ${token}`;
  if (body !== undefined) headers["Content-Type"] = "application/json";
  const res = await fetch(`${baseUrl}${path}`, {
    method,
    headers,
    body: body !== undefined ? JSON.stringify(body) : undefined,
  });
  const text = await res.text();
  const data = text ? JSON.parse(text) : null;
  return { status: res.status, data, headers: res.headers };
}

async function waitForMagicCode(logPath, label) {
  const deadline = Date.now() + 10_000;
  while (Date.now() < deadline) {
    if (fs.existsSync(logPath)) {
      const log = fs.readFileSync(logPath, "utf8").replace(/\x1b\[[0-9;]*m/g, "");
      const re = new RegExp(
        `label="?${label}"?[^\\n]*code="?(\\d{8})"?|code="?(\\d{8})"?[^\\n]*label="?${label}"?`,
      );
      const m = log.match(re);
      if (m) return m[1] || m[2];
    }
    await new Promise((r) => setTimeout(r, 50));
  }
  throw new Error(`timed out waiting for Magic Code with label ${label} in ${logPath}`);
}

class SseReader {
  constructor(response) {
    this.reader = response.body.getReader();
    this.decoder = new TextDecoder();
    this.buf = "";
  }

  async nextEvent(timeoutMs = 5000) {
    const timer = new Promise((_, rej) =>
      setTimeout(() => rej(new Error("SSE nextEvent timeout")), timeoutMs),
    );
    return Promise.race([this._next(), timer]);
  }

  async _next() {
    while (true) {
      const normalized = this.buf.replace(/\r\n/g, "\n");
      const idx = normalized.indexOf("\n\n");
      if (idx !== -1) {
        const raw = normalized.slice(0, idx);
        this.buf = normalized.slice(idx + 2);
        return this._parse(raw);
      }
      const { value, done } = await this.reader.read();
      if (done) return null;
      this.buf += this.decoder.decode(value, { stream: true });
    }
  }

  _parse(raw) {
    let event = "message";
    let id = null;
    const dataLines = [];
    for (const line of raw.split("\n")) {
      if (!line || line.startsWith(":")) continue;
      const sep = line.indexOf(":");
      const field = sep === -1 ? line : line.slice(0, sep);
      let val = sep === -1 ? "" : line.slice(sep + 1);
      if (val.startsWith(" ")) val = val.slice(1);
      if (field === "event") event = val;
      else if (field === "id") id = val;
      else if (field === "data") dataLines.push(val);
    }
    const data = JSON.parse(dataLines.join("\n"));
    return { event, id, data };
  }

  async close() {
    try {
      await this.reader.cancel();
    } catch {}
  }
}

async function openEvents(token, lastEventId = null) {
  const headers = { Authorization: `Bearer ${token}` };
  if (lastEventId) headers["Last-Event-ID"] = lastEventId;
  const res = await fetch(`${baseUrl}/api/v1/events?presence=online`, { headers });
  assert.equal(res.status, 200, `GET /events failed: ${res.status}`);
  assert.ok(
    (res.headers.get("content-type") || "").startsWith("text/event-stream"),
    "expected text/event-stream",
  );
  return new SseReader(res);
}

// --- Run independent spec-only core flow ---

// 1. Discovery
const lobbyRes = await jsonReq("GET", "/api/v1/lobby");
assert.equal(lobbyRes.status, 200);
assert.equal(lobbyRes.data.protocolVersion, 1);
assert.ok(Array.isArray(lobbyRes.data.capabilities));
const instanceId = lobbyRes.data.instanceId;

// 2. Magic Code bootstrap sign-in
const reqRes = await jsonReq("POST", "/api/v1/auth/magic-code", { body: { email } });
assert.equal(reqRes.status, 200);
const code = await waitForMagicCode(codeFile, reqRes.data.label);

const verRes = await jsonReq("POST", "/api/v1/auth/magic-code/verify", {
  body: { challenge: reqRes.data.challenge, code },
});
assert.equal(verRes.status, 200);
let session;
if (verRes.data.next === "session") {
  session = verRes.data.session;
} else if (verRes.data.next === "create_lobby") {
  const joinRes = await jsonReq("POST", "/api/v1/auth/join", {
    body: { ticket: verRes.data.ticket, username: "spec_client" },
  });
  assert.equal(joinRes.status, 200);
  assert.equal(joinRes.data.next, "session");
  session = joinRes.data.session;
} else {
  throw new Error(`unexpected verify outcome: ${verRes.data.next}`);
}
const token = session.tokens.accessToken;

// 3. Seed one message before opening SSE so `reset` genuinely fetches history
const seedRes = await jsonReq("POST", "/api/v1/messages", {
  token,
  body: { nonce: `seed-${crypto.randomBytes(8).toString("hex")}`, content: "seeded before SSE" },
});
assert.equal(seedRes.status, 201);

// 4. Open SSE -> `ready` with `sync: { kind: "reset" }`
let messages = new Map([[999999, { id: 999999, content: "stale local cache" }]]);
let heldCursor = null;

const sse1 = await openEvents(token);
const ready1 = await sse1.nextEvent();
assert.equal(ready1.event, "ready");
assert.equal(ready1.id, null);
assert.equal(ready1.data.sync.kind, "reset");
const connId = ready1.data.connId;

// Follow the 3 normative `reset` rules:
// (a) discard cached chat state
messages.clear();
// (b) buffer live chat events up to SYNC_DELTA_MAX while fetching GET /messages
const liveBuffer = [];
// Trigger a concurrent live send while history fetch is in flight
const [pageRes, concurrentSend] = await Promise.all([
  jsonReq("GET", "/api/v1/messages?limit=50", { token }),
  jsonReq("POST", "/api/v1/messages", {
    token,
    body: { nonce: `live-${crypto.randomBytes(8).toString("hex")}`, content: "concurrent live" },
  }),
]);
assert.equal(pageRes.status, 200);
assert.equal(concurrentSend.status, 201);

// Drain the live chat event from SSE into buffer
const liveEv = await sse1.nextEvent();
assert.equal(liveEv.event, "chat");
liveBuffer.push(liveEv.data);
assert.ok(liveBuffer.length <= SYNC_DELTA_MAX);

// Apply page, then replay buffered events with cursor > page.cursor
for (const m of pageRes.data.messages) messages.set(m.id, m);
heldCursor = pageRes.data.cursor;
for (const ev of liveBuffer) {
  if (ev.cursor > heldCursor) {
    if (ev.event.kind === "created") messages.set(ev.event.message.id, ev.event.message);
    heldCursor = ev.cursor;
  }
}
assert.ok(messages.has(seedRes.data.id), "reset page includes seeded message");
assert.ok(messages.has(concurrentSend.data.id), "reset + replay includes concurrent message");
assert.ok(!messages.has(999999), "stale cache was discarded");

// (c) Last-Event-ID is derived strictly from heldCursor
const lastEventId = `${instanceId}:${heldCursor}`;

// 5. Heartbeat -> 204 + `event: pong`
const hbRes = await jsonReq("POST", `/api/v1/connections/${encodeURIComponent(connId)}/heartbeat`, {
  token,
});
assert.equal(hbRes.status, 204);
const pong = await sse1.nextEvent();
assert.equal(pong.event, "pong");
assert.deepEqual(pong.data, {});

// 6. Disconnect, post a missed message, reconnect with `Last-Event-ID` -> `sync: delta`
await sse1.close();
const missedRes = await jsonReq("POST", "/api/v1/messages", {
  token,
  body: { nonce: `miss-${crypto.randomBytes(8).toString("hex")}`, content: "sent offline" },
});
assert.equal(missedRes.status, 201);

const sse2 = await openEvents(token, lastEventId);
const ready2 = await sse2.nextEvent();
assert.equal(ready2.event, "ready");
assert.equal(ready2.id, null);
assert.equal(ready2.data.sync.kind, "delta");
assert.ok(ready2.data.sync.through > heldCursor);

const replayed = await sse2.nextEvent();
assert.equal(replayed.event, "chat");
assert.equal(replayed.data.event.kind, "created");
assert.equal(replayed.data.event.message.id, missedRes.data.id);
assert.equal(replayed.data.event.message.content, "sent offline");
await sse2.close();

console.log("spec-only core-client: ALL CHECKS PASSED");
