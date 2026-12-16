# Lobby Protocol v1

Normative protocol specification for **Lobby Protocol v1** (`protocolVersion: 1`, `/api/v1`).

The machine-readable wire contract lives in [`spec/generated/openapi.json`](generated/openapi.json), compiled from TypeSpec sources under [`spec/src/`](src/). This document specifies transport, ordering, sync, capability, origin, media, and error semantics that OpenAPI schemas alone cannot express.

---

## 1. Source of Truth, Versioning & Compatibility

1. **Wire schema authority:** `spec/generated/openapi.json` (OpenAPI 3.1 JSON) is the wire source of truth for all HTTP paths, methods, authentication (`BearerAuth`), query/path parameters, request/response bodies, and SSE event payloads.
   - *Proven by:* `cargo xtask check-spec`.
2. **Permanent URL prefix & version number:** Every API endpoint lives under `/api/v1` (except `/media/{id}`, `/media/{id}/preview`, and operational `/health`). The `/api/v1` URL prefix MUST remain unchanged across future protocol versions; breaking changes strictly increment `protocolVersion` (`1 -> 2 -> 3`).
   - *Proven by:* `lobby-server::integration conformance::core_slice_conformance_passes_against_lobby_server`.
3. **Permanent discovery fields:** `GET /api/v1/lobby` MUST always return `instanceId` (`lby_` + 24 lowercase hex), `name`, `uploadMaxBytes`, `magicCodeSends`, `joinRequestsEnabled`, `setUp`, `protocolVersion`, `serverVersion`, and `capabilities`.
   - *Proven by:* `lobby-server::integration conformance::core_slice_conformance_passes_against_lobby_server` and `lobby-conformance::schema`.
4. **Optional fields are absent, never `null`:** Servers and clients MUST omit absent optional JSON properties rather than sending `null`.
   - *Proven by:* `lobby-conformance::schema::tests::validates_embedded_openapi_spec_and_rejects_null_optional_fields`.
5. **Constraint freeze & JSON safe integers:** The constants in `crates/lobby-protocol/src/limits.rs` are normative v1 limits. Tightening or loosening a named scalar's `pattern` or length constraint in either direction is a breaking change requiring a `protocolVersion` bump. Monotonic 64-bit integer identifiers (`MessageId`, `ChatCursor`, `VoiceSessionId`, `ShareId`, `UnixMs`) MUST remain within IEEE-754 safe integer range (`<= 2^53 - 1`) so JavaScript clients never lose precision.
   - *Proven by:* `lobby-protocol::generated::generated_tests::replaced_scalar_examples_match_parsers`.
6. **SSE registry schema:** `SseEvents` in `openapi.json` is a type-checked registry mapping SSE `event:` names to their payload schemas; it is never sent on the wire as a JSON object.
   - *Proven by:* `cargo xtask check-spec` and `lobby-conformance::client::SseStream`.
7. **Forward compatibility:** Clients MUST ignore unknown SSE event names, unknown JSON object properties, unknown values of extensible enums (`ErrorCode`, `ErrorDetail`, `ClosedReason`, `VoiceEndReason`, `TrackPurpose`, `PushWakeupKind`), and unknown `ChatEvent.kind` values while still advancing `ChatCursor`.
   - *Proven by:* `lobby-protocol::generated` (extensible `Unknown` variants + `SseEvent::decode` returning `Ok(None)`) and `lobby-client` forward-compat integration tests.

---

## 2. Capabilities

`LobbyInfo.capabilities` lists optional capabilities supported by the server.

- **`core` (implicit, always required):** Discovery (`GET /lobby`), Magic Code auth + refresh + sign-out, Admission (Ask to Join, Vouch, Decline, Remove Member, Owner Transfer), Rename/Leave, SSE (`GET /events`), unified heartbeat (`POST /connections/{connId}/heartbeat`), connection presence & typing, Chat (list, send, get, edit, delete, reactions, search), and Media uploads/downloads (`/uploads`, `/users/me/avatar`, `/lobby/icon`, `/media/{id}`, `/media/{id}/preview`).
- **Optional capabilities (5 capabilities across 3 independent axes):**
  - `emotes_7tv`
  - `push`
  - Strict ladder: `voice` -> `screen_share` -> `ink` (`screen_share` implies `voice`; `ink` implies `screen_share` and `voice`).

Normative rules:

1. **Sorted unique list & ladder invariant:** `LobbyInfo.capabilities` MUST be sorted lexicographically, contain no duplicates, and obey `ink => screen_share => voice`.
   - *Proven by:* `lobby-server::integration conformance::core_slice_conformance_passes_against_lobby_server`.
2. **Process-lifetime stability:** A server process's advertised capabilities MUST stay fixed for its lifetime; clients MUST re-read `ready.lobby.capabilities` on every `ready`.
   - *Proven by:* `lobby-client` capability resolution tests and desktop small-window `capabilities: []` scenario.
3. **Unadvertised routes return `404`:** Clients MUST NOT call endpoints belonging to capabilities absent from `capabilities`. Servers MUST answer unadvertised capability routes with `404 Not Found` (`ErrorCode::NOT_FOUND`) rather than stub responses. When `ink` is not advertised, `PATCH /api/v1/connections/{connId}/screen-share` MUST reject `drawing: true` with `404 NOT_FOUND` and the SFU MUST NOT offer the `ink` DataChannel.
   - *Proven by:* `lobby-server::router` and `lobby-server` capability gating tests.
4. **No unadvertised fields or events:** Servers MUST NOT emit SSE events (`voice_speaking`, `rtc_offer`, `voice_ended`, `watch_dropped`, `emote_upsert`, `emote_removed`) or optional fields (`Member.voice`, `ScreenShare.drawing`, `Ready.emotes`) for capabilities they do not advertise.
   - *Proven by:* `lobby-server` capability gating tests.

---

## 3. Browser Origins & CORS

Servers configure allowed browser origins via `http.allowed_origins` (default `[]`), validated at startup as exact `scheme://host[:port]` entries (no paths, trailing slashes, `*`, or `null`).

1. **Absent `Origin` header:** Requests without an `Origin` header (native desktop, mobile, Pidgin, CLI, bots) MUST be allowed.
   - *Proven by:* `lobby-server::integration server::health_and_hello`.
2. **Unmatched or duplicate `Origin` rejected:** Requests carrying an `Origin` header not matching `http.allowed_origins` (including `Origin: null` or multiple `Origin` headers) MUST be rejected with `403 Forbidden` and an `ErrorEnvelope`.
   - *Proven by:* `lobby-server::integration server::requests_with_an_origin_header_get_403`.
3. **Matching `Origin` headers:** Allowed browser requests MUST receive `Access-Control-Allow-Origin: <origin>`, `Vary: Origin`, `Access-Control-Allow-Methods: GET, POST, PUT, PATCH, DELETE, OPTIONS`, `Access-Control-Allow-Headers: Authorization, Content-Type, Last-Event-ID, Range, If-Range, If-None-Match`, and `Access-Control-Max-Age: 600`. `/media/*` responses MUST also send `Access-Control-Expose-Headers: Content-Range, Accept-Ranges, ETag` and `Vary: Origin`. Servers MUST NEVER send `Access-Control-Allow-Credentials`.
   - *Proven by:* `lobby-server::integration` CORS tests.
4. **Preflight & error responses:** `OPTIONS` preflight requests MUST run ahead of auth, behind the baseline per-IP rate limit, returning `204 No Content`. Outer middleware MUST attach CORS headers on error responses (`429`, `408`, `500`, `503`) for allowed origins.
   - *Proven by:* `lobby-server::integration` CORS tests.

---

## 4. Authentication, Sessions & Error Status Mapping

1. **Magic Code auth only:** Clients authenticate via `POST /api/v1/auth/magic-code`, `/magic-code/verify`, `/join`, `/join/status`, `/refresh`, and `/sign-out`. Authenticated endpoints (marked `BearerAuth` in `openapi.json`, including `POST /api/v1/auth/sign-out`) require `Authorization: Bearer <accessToken>`. Discovery (`GET /api/v1/lobby`), the five pre-session `/api/v1/auth/*` routes, and `/media/*` are unauthenticated.
   - *Proven by:* `lobby-server::integration auth` and `conformance::core_slice_conformance_passes_against_lobby_server`.
2. **Session survival across refresh:** Refreshing rotates the `(accessToken, refreshToken)` pair within the same `SessionId`. Presenting an already-spent refresh token after the new pair has been used revokes the entire session and closes active SSE streams with `event: closed { "reason": "session_revoked" }`.
   - *Proven by:* `lobby-server::integration auth::refresh_rotates_reissues_after_a_lost_response_and_revokes_on_reuse`.
3. **Domain rules:** Username `"everyone"` (case-insensitive) is reserved and rejected with `400 INVALID_REQUEST`. `POST /api/v1/messages` allows empty `content` if and only if `attachmentIds` is non-empty. Typing notifications (`POST /connections/{connId}/typing`) are throttled per Member (2 s), reset on message send, and never echoed to the sender.
4. **HTTP error status mapping:** All API errors return `ErrorEnvelope` (`{ "error": { "code", "message", "detail"?, "retryAfterMs"? } }`):
   - `400 Bad Request`: `INVALID_REQUEST`, `ATTACHMENT_INVALID`, `MESSAGE_TOO_LONG`, `MESSAGE_TOO_NESTED`, `NOT_IN_VOICE`, `LIMIT_REACHED` (per-message reactions / Lobby emote cap).
   - `401 Unauthorized`: `AUTH_FAILED`, `AUTH_EXPIRED`.
   - `403 Forbidden`: `FORBIDDEN`.
   - `404 Not Found`: `NOT_FOUND` (including unadvertised capability routes).
   - `409 Conflict`: `CONFLICT`, `VOICE_STATE_INVALID_TRANSITION`, `VOICE_NEGOTIATION_INVALID_STATE`.
   - `410 Gone`: `CONNECTION_CLOSED`.
   - `413 Payload Too Large`: `PAYLOAD_TOO_LARGE`.
   - `429 Too Many Requests`: `RATE_LIMITED`, `VOICE_JOIN_COOLDOWN`, `VOICE_STATE_COOLDOWN`, `SIGNALING_RATE_LIMITED` — MUST include `error.retryAfterMs` and HTTP `Retry-After` (whole seconds, rounded up, minimum `1`).
   - `503 Service Unavailable`: `UNAVAILABLE`, `LIMIT_REACHED` (global capacity: pending access requests, Voice room full, concurrent Screen Share limit).
   - `500 Internal Server Error` / `502` / `504`: `INTERNAL_ERROR`, `VOICE_JOIN_FAILED`, `VOICE_NEGOTIATION_FAILED`, `VOICE_NEGOTIATION_TIMEOUT`.

---

## 5. Chat Pagination & Idempotency

1. **Message send idempotency:** `POST /api/v1/messages` requires `nonce` to be 16–64 characters of `[A-Za-z0-9_-]`. A new message returns `201 Created`; retrying the same `nonce` returns `200 OK` with the existing `Message` without broadcasting a duplicate `event: chat`. If the message created by that `nonce` has since been deleted, retrying the same `nonce` returns `404 NOT_FOUND`.
   - *Proven by:* `lobby-server::integration conformance::core_slice_conformance_passes_against_lobby_server`.
2. **History pagination (`GET /api/v1/messages`):** Returns `MessagePage` in **ascending `id` order** (oldest first), default `limit = 50`, maximum `100`. When `before` is supplied, only messages with `id < before` are returned.
3. **Search pagination (`GET /api/v1/messages/search`):** Returns `MessagePage` in **descending `id` order** (newest first), default `limit = 25`, maximum `50`. When `before` is supplied, only matches with `id < before` are returned.

---

## 6. Live Event Stream (`GET /api/v1/events`), Heartbeat & Bounded Sync

1. **Pre-stream errors & headers:** Auth, query validation (`presence != offline`), rate limiting, and draining checks MUST run before opening the SSE stream and return normal HTTP `ErrorEnvelope` JSON (`400`/`401`/`403`/`429`/`503`). A successful stream MUST respond `200 OK` with `Content-Type: text/event-stream` and SHOULD send `Cache-Control: no-cache` and `X-Accel-Buffering: no`.
   - *Proven by:* `lobby-server::integration conformance::core_slice_conformance_passes_against_lobby_server`.
2. **SSE `id:` assignment & `ready`:**
   - The first SSE event MUST be `event: ready` and MUST **omit** the SSE `id:` field so standard SSE clients never advance `Last-Event-ID` ahead of history or replay.
   - Every `event: chat` frame (both replayed delta frames and live frames) MUST carry `id: <instanceId>:<cursor>`.
   - All other SSE event types (`ready`, `pong`, `closed`, `member_upsert`, `member_removed`, `lobby_update`, `typing_start`, voice/share/emote/access-request events) MUST omit `id:`.
   - *Proven by:* `lobby-server::integration conformance::core_slice_conformance_passes_against_lobby_server`.
3. **Direct-stream delta replay vs reset fallback:**
   - When `Last-Event-ID: <instanceId>:<cursor>` matches the Lobby instance, `cursor <= current`, at most `SYNC_DELTA_MAX` (500) chat events follow `cursor`, and the serialized delta stays within the server's 4 MiB replay budget, `ready.sync` MUST be `{ "kind": "delta", "through": <current> }`, followed immediately by replayed `event: chat` frames (zero frames when `cursor == current`) before draining the live queue. Overlapping live `chat` events with `cursor <= through` MUST be deduplicated.
   - Missing, malformed, wrong-`instanceId`, future (`cursor > current`), `> 500` gap, or over-budget `Last-Event-ID` values MUST fall back to `{ "kind": "reset" }`.
   - *Proven by:* `lobby-server::integration conformance::core_slice_conformance_passes_against_lobby_server` and `spec/examples/core-client.mjs`.
4. **Normative `reset` rules:** When `ready.sync` is `{ "kind": "reset" }`, a client:
   - MUST discard all cached chat state and clear any held `Last-Event-ID` cursor;
   - MUST buffer incoming live `event: chat` frames (up to `SYNC_DELTA_MAX = 500`; exceeding the cap triggers reconnect) while fetching `GET /api/v1/messages`, apply `MessagePage`, and replay buffered events with `cursor > page.cursor`;
   - MUST send `Last-Event-ID` only for a cursor whose chat state it actually holds (`page.cursor` once applied, never `ready.cursor` on its own).
   - *Proven by:* `spec/examples/core-client.mjs` and `lobby-client` sync tests.
5. **Unified bidirectional heartbeat & live re-auth:**
   - On stream open, the server initializes the connection's `auth_deadline` to the opening access token's `accessExpiresAt`.
   - Clients MUST send `POST /api/v1/connections/{connId}/heartbeat` every `ready.heartbeatMs` (default 10,000 ms) and immediately on OS resume, refreshing their access token before expiry so subsequent heartbeats carry the fresh token for the same session.
   - On acceptance, the server MUST advance `auth_deadline` to `max(current_deadline, token_expires_at)` (never backward), return `204 No Content`, and enqueue `event: pong` (`{}`) on that SSE stream. `event: pong` is the sole keepalive (servers do not emit `: keepalive` comments).
   - *Proven by:* `lobby-server::integration conformance::core_slice_conformance_passes_against_lobby_server`.
6. **Terminal `event: closed` reasons & timeouts:**
   - `heartbeat_timeout`: no accepted heartbeat for `2.5 * heartbeatMs`.
   - `auth_expired`: `auth_deadline` reached without a live heartbeat carrying a fresher token.
   - `replaced`: a second `GET /api/v1/events` opened for the same session.
   - `session_revoked`: session signed out, refresh token reused, or user left Lobby.
   - `removed`: Member removed by the owner.
   - `slow_consumer`: outbound SSE buffer overflowed.
   - `going_away`: graceful server shutdown.
   - Any queued `voice_ended` frame MUST be flushed before `event: closed` ends the stream.
   - *Proven by:* `lobby-server::integration conformance::sse_stream_closes_on_heartbeat_timeout` and `conformance::sse_stream_emits_going_away_and_drains_cleanly_on_shutdown`.
7. **Inactive `connId` returns `410 Gone`:** Any `/api/v1/connections/{connId}/...` call where `connId` is not live for the authenticated `(user, session)` MUST return `410 Gone` with `ErrorCode::CONNECTION_CLOSED`.
   - *Proven by:* `lobby-server::integration conformance::core_slice_conformance_passes_against_lobby_server`.

---

## 7. Ordering Rules

1. **Event-before-response:** SSE events caused by a REST command MAY arrive before the command's HTTP response completes. Clients MUST correlate outcomes by identifier (`nonce`, `messageId`, `voiceSessionId`), never by arrival order.
   - *Proven by:* `lobby-client` event-before-response integration test.
2. **Concurrent HTTP requests:** The server provides no ordering guarantee between concurrent HTTP requests; clients serialize stateful commands as needed while allowing `heartbeat`, `typing`, and `voice/answer` to bypass the serial queue.
   - *Proven by:* `lobby-client` connection queue tests.

---

## 8. Media & Uploads (`/api/v1/uploads`, `/media/{id}`)

1. **Capability URLs:** `/media/{id}` and `/media/{id}/preview` are **unauthenticated** capability URLs (blobs are addressed by unguessable 96-bit `BlobId`s) and support both `GET` and `HEAD`.
2. **MIME sniffing & safety headers:** Uploads (`POST /api/v1/uploads`, `PUT /users/me/avatar`, `PUT /lobby/icon`) sniff file magic bytes and reject executables, HTML, and SVG. Responses serve the sniffed `Content-Type` (JPEG for `/preview`) and MUST send `X-Content-Type-Options: nosniff`, `Content-Security-Policy: default-src 'none'; sandbox`, `Cache-Control: public, max-age=31536000, immutable`, and `ETag: "<id>"` (or `"<id>-preview"`). Passing `?download=1` sets `Content-Disposition: attachment; filename="..."`.
3. **Conditional & range requests:** `/media/{id}` supports `If-None-Match` (`304 Not Modified`) and single byte `Range` / `If-Range` (`206 Partial Content` / `416 Range Not Satisfiable`) with `Accept-Ranges: bytes`.

---

## 9. Media Profile (`voice`, `screen_share`, `ink`) & Push Wake-ups (`push`)

Signaling routes for `voice`, `screen_share`, and `push` are formally specified in `openapi.json`. The WebRTC media profile is defined by the reference implementation (`crates/lobby-protocol/src/media_profile.rs`, `crates/lobby-server/src/sfu/`, and `crates/lobby-client/src/media/`):

- **Audio:** Opus 48 kHz with RFC 6464 client-to-mixer audio-level header extension (`V` flag drives `voice_speaking` with 200 ms hangover). `VoiceFlags` normalizes `deafened => muted`, and unmuting while deafened also undeafens. `DELETE /voice` is idempotent and does not emit `voice_ended` to the caller.
- **Video:** H.264 Constrained Baseline Level 5.2 (`profile-level-id=42e034`), 60 fps, quality tiers `1080` (6 Mbps), `1440` (10 Mbps), `2160` (20 Mbps), BWE starting at 150% of top tier. `Member.voice.screenShare` appears once the first video frame is flowing (`Streaming`).
- **Transport:** Server-only SDP offerer (`RtcOffer` with pooled RTP m-lines; ICE-lite over UDP + passive ICE-TCP fallback; `RestartPolicy` default 3 attempts × 10 s).
- **DataChannel Ink (`ink` capability):**
  - Offered by the server SFU in `RtcOffer` only when `ink` is advertised: in-band DCEP (`negotiated: false`, `protocol: ""`), unreliable, unordered SCTP DataChannel (`label: "ink"`, `ordered: false`, `maxRetransmits: 0`).
  - `RtcOffer.tracks` lists RTP media mids only and MUST exclude the `m=application` DataChannel mid. Clients without Screen Share MAY reject `m=application` (port `0` in `RtcAnswer`) or accept and ignore it.
  - Frames MUST be sent as SCTP UTF-8 **text** messages (WebRTC String PPID 51, `binary: false`): `InkBatch` (client -> SFU, at most **3968** bytes and **64** points, rate-limited to **40 batches/sec** per peer) and `InkRelay` (SFU -> Sharer and Watchers, never echoed to author, at most **4096** bytes).
  - The server advances `DrawingEpoch` whenever drawing toggles or `source` size changes; batches with stale epochs are silently dropped. Receivers break stroke lines on gaps in `seq` and use `prev` to connect adjacent batches.
  - Backpressure: senders drop outbound Ink batches when SCTP `buffered_amount() + payload.len() > 32768` bytes.
  - *Proven by:* `lobby-server::sfu::loopback::ink_flows_over_datachannel_only_to_sharer_and_watchers_for_current_epoch`.
- **Push wake-ups (`push` capability):** When `push` is advertised, the server POSTs opaque JSON `PushWakeup` payloads to each device's registered `endpoint` (never chat content or usernames) and deletes subscriptions whose endpoint responds `404` or `410`. The downstream relay-to-FCM/APNs transport (`lobby-push`) is an internal hosting detail outside Protocol v1.
