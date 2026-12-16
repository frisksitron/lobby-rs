//! Uploads, `/media`, and attachments in Messages, over real loopback sockets.

use std::io::Cursor;

use crate::common::*;
use image::{DynamicImage, ImageFormat, RgbImage};
use lobby_protocol::BlobId;
use lobby_server::testing::TestServer;
use serde_json::{Value, json};

const MAX_UPLOAD: usize = 1 << 20;

fn png(width: u32, height: u32) -> Vec<u8> {
    let img = DynamicImage::ImageRgb8(RgbImage::from_fn(width, height, |x, y| {
        image::Rgb([(x % 251) as u8, (y % 241) as u8, ((x + y) % 239) as u8])
    }));
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png).unwrap();
    out.into_inner()
}

fn encode_component(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

async fn upload_raw(env: &TestServer, token: &str, name: Option<&str>, body: &[u8]) -> RawResponse {
    let path = match name {
        Some(n) => format!("/api/v1/uploads?name={}", encode_component(n)),
        None => "/api/v1/uploads".to_owned(),
    };
    let bearer = format!("Bearer {token}");
    http_bytes(
        env.addr,
        "POST",
        &path,
        &[
            ("Authorization", bearer.as_str()),
            ("Content-Type", "application/octet-stream"),
        ],
        body,
    )
    .await
}

async fn upload(env: &TestServer, token: &str, name: &str, body: &[u8]) -> Value {
    let res = upload_raw(env, token, Some(name), body).await;
    assert_eq!(res.status, 201, "{}", String::from_utf8_lossy(&res.body));
    res.json()
}

async fn media(
    env: &TestServer,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> RawResponse {
    http_bytes(env.addr, method, path, headers, b"").await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_upload_is_201_with_its_attachment_and_every_refusal_is_a_400() {
    let env = TestServer::start_with_members(&["alice"], |_| {}).await;
    let token = access(&sign_in(&env, "alice").await);

    let image = upload(&env, &token, "cat.png", &png(960, 480)).await;
    assert_eq!(image["name"], "cat.png");
    assert_eq!(image["mimeType"], "image/png");
    assert_eq!(image["preview"], json!({"width": 480, "height": 240}));
    assert!(image["size"].as_u64().unwrap() > 100);
    assert!(image["id"].as_str().unwrap().starts_with("blb_"));

    let text = upload(&env, &token, "notes.txt", b"just some notes").await;
    assert_eq!(text["mimeType"], "text/plain");
    assert_eq!(text["size"], 15);
    assert!(
        text.get("preview").is_none(),
        "an absent preview is absent, never null: {text}"
    );

    // The name is the server's to sanitize, and a missing one becomes upload.bin.
    let bat = upload(
        &env,
        &token,
        r"..\..\AppData\Roaming\Startup\x.bat",
        b"echo hi",
    )
    .await;
    assert_eq!(bat["name"], "x.bat");
    let unnamed = upload_raw(&env, &token, None, b"bytes").await;
    assert_eq!(unnamed.json()["name"], "upload.bin");

    // The extension and the client's Content-Type decide nothing: the bytes do.
    let renamed_exe = upload_raw(&env, &token, Some("holiday.png"), b"MZ\x90\x00\x03rest").await;
    assert_envelope(&to_http(&renamed_exe), 400, "INVALID_REQUEST");
    assert_eq!(
        renamed_exe.json()["error"]["message"],
        "Executable files are not allowed"
    );
    let script = upload_raw(&env, &token, Some("run"), b"#!/bin/sh\necho hi\n").await;
    assert_eq!(
        script.json()["error"]["message"],
        "Executable files are not allowed"
    );
    let svg = upload_raw(&env, &token, Some("a.svg"), b"<svg xmlns='x'/>").await;
    assert_envelope(&to_http(&svg), 400, "INVALID_REQUEST");
    assert_eq!(svg.json()["error"]["message"], "Unsupported file type");
    let empty = upload_raw(&env, &token, Some("empty.txt"), b"").await;
    assert_envelope(&to_http(&empty), 400, "INVALID_REQUEST");
    assert_eq!(empty.json()["error"]["message"], "Request body is required");

    let anonymous = http_bytes(env.addr, "POST", "/api/v1/uploads", &[], b"x").await;
    assert_envelope(&to_http(&anonymous), 401, "AUTH_FAILED");

    // An image that does not decode is still stored, as a file card without a preview.
    let broken = upload(&env, &token, "broken.png", b"\x89PNG\r\n\x1a\nnot really").await;
    assert_eq!(broken["mimeType"], "image/png");
    assert!(broken.get("preview").is_none());

    // Only the 6 accepted uploads left files behind.
    assert_eq!(blob_files(&env).await.len(), 6);
    assert!(env.shutdown().await.is_clean());
}

fn to_http(raw: &RawResponse) -> HttpResponse {
    HttpResponse {
        status: raw.status,
        headers: raw.headers.clone(),
        body: String::from_utf8_lossy(&raw.body).into_owned(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_oversized_upload_is_a_413_by_content_length_and_when_streamed() {
    let env = TestServer::start_with_members(&["alice"], |c| {
        c.storage.upload_max_bytes = MAX_UPLOAD as u64;
    })
    .await;
    let token = access(&sign_in(&env, "alice").await);
    let bearer = format!("Bearer {token}");
    let auth = ("Authorization", bearer.as_str());

    let declared = (MAX_UPLOAD * 4).to_string();
    let early = http_bytes(
        env.addr,
        "POST",
        "/api/v1/uploads?name=big.bin",
        &[auth, ("Content-Length", declared.as_str())],
        b"",
    )
    .await;
    assert_envelope(&to_http(&early), 413, "PAYLOAD_TOO_LARGE");
    // One byte over, declared exactly: ours, with the upload copy.
    let one_over = vec![b'a'; MAX_UPLOAD + 1];
    let res = upload_raw(&env, &token, Some("big.txt"), &one_over).await;
    assert_envelope(&to_http(&res), 413, "PAYLOAD_TOO_LARGE");
    assert_eq!(
        res.json()["error"]["message"],
        "File exceeds the upload size limit"
    );

    // Streamed: no Content-Length, chunked, and bigger than the layer's backstop.
    let mut chunked = Vec::new();
    for _ in 0..8 {
        chunked.extend_from_slice(format!("{:x}\r\n", MAX_UPLOAD / 2).as_bytes());
        chunked.extend_from_slice(&vec![b'a'; MAX_UPLOAD / 2]);
        chunked.extend_from_slice(b"\r\n");
    }
    chunked.extend_from_slice(b"0\r\n\r\n");
    let streamed = http_bytes(
        env.addr,
        "POST",
        "/api/v1/uploads?name=stream.txt",
        &[auth, ("Transfer-Encoding", "chunked")],
        &chunked,
    )
    .await;
    assert_envelope(&to_http(&streamed), 413, "PAYLOAD_TOO_LARGE");
    let mut just_over = Vec::new();
    just_over.extend_from_slice(format!("{:x}\r\n", MAX_UPLOAD + 1).as_bytes());
    just_over.extend_from_slice(&one_over);
    just_over.extend_from_slice(b"\r\n0\r\n\r\n");
    let res = http_bytes(
        env.addr,
        "POST",
        "/api/v1/uploads?name=stream.txt",
        &[auth, ("Transfer-Encoding", "chunked")],
        &just_over,
    )
    .await;
    assert_eq!(res.status, 413, "{}", String::from_utf8_lossy(&res.body));
    assert_eq!(
        blob_files(&env).await.len(),
        0,
        "a refused upload leaves no file behind"
    );

    let exact = vec![b'a'; MAX_UPLOAD];
    let ok = upload(&env, &token, "exact.txt", &exact).await;
    assert_eq!(ok["size"], MAX_UPLOAD);
    assert_eq!(blob_files(&env).await.len(), 1);
    assert!(env.shutdown().await.is_clean());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn media_serves_ranges_validators_and_dispositions() {
    let env = TestServer::start_with_members(&["alice"], |_| {}).await;
    let token = access(&sign_in(&env, "alice").await);
    let bytes = png(960, 480);
    let image = upload(&env, &token, "naïve cat.png", &bytes).await;
    let id = image["id"].as_str().unwrap().to_owned();
    let full = format!("/media/{id}");
    let etag = format!("\"{id}\"");

    let res = media(&env, "GET", &full, &[]).await;
    assert_eq!(res.status, 200);
    assert_eq!(res.body, bytes);
    assert_eq!(res.header("content-type"), Some("image/png"));
    assert_eq!(
        res.header("cache-control"),
        Some("public, max-age=31536000, immutable")
    );
    assert_eq!(
        res.header("etag"),
        Some(etag.as_str()),
        "ours, not tower-http's"
    );
    assert_eq!(res.header("last-modified"), None);
    assert_eq!(res.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(
        res.header("content-security-policy"),
        Some("default-src 'none'; sandbox")
    );
    assert_eq!(
        res.header("content-disposition"),
        Some("inline; filename=\"na_ve cat.png\"; filename*=UTF-8''na%C3%AFve%20cat.png")
    );
    assert_eq!(res.header("accept-ranges"), Some("bytes"));

    let res = media(&env, "GET", &format!("{full}?download=1"), &[]).await;
    assert!(
        res.header("content-disposition")
            .unwrap()
            .starts_with("attachment; ")
    );

    let total = bytes.len();
    let res = media(&env, "GET", &full, &[("Range", "bytes=0-3")]).await;
    assert_eq!(res.status, 206);
    assert_eq!(res.body, bytes[..4]);
    let content_range = format!("bytes 0-3/{total}");
    assert_eq!(res.header("content-range"), Some(content_range.as_str()));
    assert_eq!(res.header("etag"), Some(etag.as_str()));
    let res = media(&env, "GET", &full, &[("Range", "bytes=-5")]).await;
    assert_eq!((res.status, res.body), (206, bytes[total - 5..].to_vec()));
    let from = format!("bytes={}-", total - 2);
    let res = media(&env, "GET", &full, &[("Range", from.as_str())]).await;
    assert_eq!((res.status, res.body), (206, bytes[total - 2..].to_vec()));
    let past = format!("bytes={total}-");
    let res = media(&env, "GET", &full, &[("Range", past.as_str())]).await;
    assert_eq!(res.status, 416, "{}", String::from_utf8_lossy(&res.body));
    // If-Range with our tag keeps the range; with another validator it is the whole file.
    let res = media(
        &env,
        "GET",
        &full,
        &[("Range", "bytes=0-3"), ("If-Range", etag.as_str())],
    )
    .await;
    assert_eq!(res.status, 206);
    let res = media(
        &env,
        "GET",
        &full,
        &[("Range", "bytes=0-3"), ("If-Range", "\"other\"")],
    )
    .await;
    assert_eq!((res.status, res.body.len()), (200, total));

    // Validators: our ETag answers 304 (strong, weak, list, star), anything else is a 200,
    // and a capability URL never 412s.
    for value in [
        etag.clone(),
        format!("W/{etag}"),
        format!("\"nope\", {etag}"),
        "*".to_owned(),
    ] {
        let res = media(&env, "GET", &full, &[("If-None-Match", value.as_str())]).await;
        assert_eq!(res.status, 304, "{value}");
        assert!(res.body.is_empty());
        assert_eq!(res.header("etag"), Some(etag.as_str()));
        assert_eq!(
            res.header("cache-control"),
            Some("public, max-age=31536000, immutable")
        );
        assert_eq!(res.header("x-content-type-options"), Some("nosniff"));
    }
    let res = media(&env, "GET", &full, &[("If-None-Match", "\"nope\"")]).await;
    assert_eq!(res.status, 200);
    for (name, value) in [
        ("If-Match", "\"nope\""),
        ("If-Unmodified-Since", "Sat, 01 Jan 2000 00:00:00 GMT"),
        ("If-Modified-Since", "Sat, 01 Jan 2099 00:00:00 GMT"),
    ] {
        let res = media(&env, "GET", &full, &[(name, value)]).await;
        assert_eq!(res.status, 200, "{name} must not decide anything");
        assert_eq!(res.header("etag"), Some(etag.as_str()), "{name}");
        assert_eq!(res.header("last-modified"), None, "{name}");
    }

    let res = media(&env, "HEAD", &full, &[]).await;
    assert_eq!(res.status, 200);
    assert!(res.body.is_empty());
    let length = total.to_string();
    assert_eq!(res.header("content-length"), Some(length.as_str()));
    assert_eq!(res.header("etag"), Some(etag.as_str()));

    let preview = media(&env, "GET", &format!("{full}/preview"), &[]).await;
    assert_eq!(preview.status, 200);
    assert_eq!(preview.header("content-type"), Some("image/jpeg"));
    assert_eq!(&preview.body[..3], &[0xFF, 0xD8, 0xFF]);
    let preview_tag = format!("\"{id}-preview\"");
    assert_eq!(preview.header("etag"), Some(preview_tag.as_str()));
    assert_eq!(
        preview.header("content-disposition"),
        Some("inline; filename=\"na_ve cat.jpg\"; filename*=UTF-8''na%C3%AFve%20cat.jpg")
    );
    let decoded = image::load_from_memory(&preview.body).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (480, 240));
    let res = media(
        &env,
        "GET",
        &format!("{full}/preview"),
        &[("If-None-Match", preview_tag.as_str())],
    )
    .await;
    assert_eq!(res.status, 304);
    let res = media(
        &env,
        "GET",
        &format!("{full}/preview"),
        &[("If-None-Match", etag.as_str())],
    )
    .await;
    assert_eq!(res.status, 200, "the full image's tag is not the preview's");

    let zip = upload(&env, &token, "a.zip", b"PK\x03\x04rest of a zip").await;
    let res = media(
        &env,
        "GET",
        &format!("/media/{}", zip["id"].as_str().unwrap()),
        &[],
    )
    .await;
    assert_eq!(res.header("content-type"), Some("application/zip"));
    assert!(
        res.header("content-disposition")
            .unwrap()
            .starts_with("attachment; filename=\"a.zip\"")
    );
    let text = upload(&env, &token, "t.txt", b"hello").await;
    let missing = media(
        &env,
        "GET",
        &format!("/media/{}/preview", text["id"].as_str().unwrap()),
        &[],
    )
    .await;
    assert_envelope(&to_http(&missing), 404, "NOT_FOUND");
    assert_eq!(
        missing.json()["error"]["message"],
        "Media preview not found"
    );

    let unknown = media(&env, "GET", &format!("/media/{}", BlobId::random()), &[]).await;
    assert_envelope(&to_http(&unknown), 404, "NOT_FOUND");
    assert_eq!(unknown.json()["error"]["message"], "Media not found");
    let malformed = media(&env, "GET", "/media/not-a-blob", &[]).await;
    assert_envelope(&to_http(&malformed), 400, "INVALID_REQUEST");
    assert!(env.shutdown().await.is_clean());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stored_executable_name_and_a_hostile_one_are_served_safely() {
    let env = TestServer::start_with_members(&["alice"], |_| {}).await;
    let token = access(&sign_in(&env, "alice").await);
    let bat = upload(&env, &token, r"..\..\x.bat", b"echo hi").await;
    assert_eq!(bat["name"], "x.bat");
    let res = media(
        &env,
        "GET",
        &format!("/media/{}", bat["id"].as_str().unwrap()),
        &[],
    )
    .await;
    assert_eq!(res.header("content-type"), Some("text/plain"));
    assert!(
        res.header("content-disposition")
            .unwrap()
            .starts_with("attachment; filename=\"x.bat\"")
    );
    assert_eq!(res.header("x-content-type-options"), Some("nosniff"));
    assert!(env.shutdown().await.is_clean());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_blob_that_is_not_yours_expired_or_claimed_is_attachment_invalid() {
    let env = TestServer::start_with_members(&["alice", "bob"], |_| {}).await;
    let alice = sign_in(&env, "alice").await;
    let bob = sign_in(&env, "bob").await;
    let (alice_token, bob_token) = (access(&alice), access(&bob));

    let bobs = upload(&env, &bob_token, "bobs.txt", b"bob's").await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let stale = upload(&env, &alice_token, "stale.txt", b"stale").await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let mine = upload(&env, &alice_token, "mine.txt", b"mine").await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    env.expire_blob(&stale).await;

    for (label, ids) in [
        ("another Member's", vec![bobs.clone()]),
        ("expired", vec![stale.clone()]),
        ("one bad among good", vec![mine.clone(), bobs.clone()]),
    ] {
        let res = send_message_http(env.addr, &alice_token, &nonce(), "x", &ids).await;
        assert_envelope(&res, 400, "ATTACHMENT_INVALID");
        assert_eq!(
            res.json()["error"]["message"],
            "One or more attachments are no longer available",
            "{label}"
        );
    }

    let idemp = nonce();
    let res = send_message_http(
        env.addr,
        &alice_token,
        &idemp,
        "mine",
        std::slice::from_ref(&mine),
    )
    .await;
    assert_eq!(res.status, 201, "{}", res.body);
    assert_eq!(res.json()["id"], 1, "refused sends stored nothing");

    let again = send_message_http(
        env.addr,
        &alice_token,
        &nonce(),
        "again",
        std::slice::from_ref(&mine),
    )
    .await;
    assert_envelope(&again, 400, "ATTACHMENT_INVALID");

    // A resend of the stored Message (same nonce) replays it though its blob is claimed now.
    let replay = send_message_http(
        env.addr,
        &alice_token,
        &idemp,
        "mine",
        std::slice::from_ref(&mine),
    )
    .await;
    assert_eq!(replay.status, 200, "{}", replay.body);
    let body = replay.json();
    assert_eq!(body["id"], 1);
    assert_eq!(body["attachments"][0]["id"], mine.as_str());
    assert!(env.shutdown().await.is_clean());
}

/// Only its author edits or deletes a Message. Everyone sees the edit and the removal live,
/// history follows, and a deleted Message's files go with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_author_edits_and_deletes_a_message_and_nobody_else_can() {
    let env = TestServer::start_with_members(&["alice", "bob"], |_| {}).await;
    let alice = access(&sign_in(&env, "alice").await);
    let bob = access(&sign_in(&env, "bob").await);
    let (mut a, _) = connect_sse(env.addr, &alice).await;
    let (mut b, _) = connect_sse(env.addr, &bob).await;
    let cat = upload(&env, &alice, "cat.png", &png(640, 480)).await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let attach = std::slice::from_ref(&cat);
    let created = send_message_http(env.addr, &alice, &nonce(), "teh cat", attach).await;
    assert_eq!(created.status, 201, "{}", created.body);
    let id = created.json()["id"].as_i64().unwrap();
    let _ = next_chat_event(&mut a, "created").await;
    let _ = next_chat_event(&mut b, "created").await;
    assert_eq!(
        blob_files(&env).await.len(),
        2,
        "the picture and its preview"
    );

    let msg_path = format!("/api/v1/messages/{id}");
    let refused = req_auth_json(
        env.addr,
        "PATCH",
        &msg_path,
        &bob,
        &json!({"content": "bob was here"}),
    )
    .await;
    assert_envelope(&refused, 403, "FORBIDDEN");
    let refused = req_auth_empty(env.addr, "DELETE", &msg_path, &bob).await;
    assert_envelope(&refused, 403, "FORBIDDEN");

    let edited = req_auth_json(
        env.addr,
        "PATCH",
        &msg_path,
        &alice,
        &json!({"content": "the cat"}),
    )
    .await;
    assert_eq!(edited.status, 204, "{}", edited.body);
    let _ = next_chat_event(&mut a, "edited").await;
    let seen_ev = next_chat_event(&mut b, "edited").await;
    assert_eq!(seen_ev["cursor"], 2);
    assert_eq!(seen_ev["event"]["messageId"], id);
    assert_eq!(seen_ev["event"]["content"], "the cat");
    let edited_at = seen_ev["event"]["editedAt"].as_i64().unwrap();
    let page = get_auth(env.addr, "/api/v1/messages", &bob).await.json();
    assert_eq!(page["messages"][0]["content"], "the cat");
    assert_eq!(page["messages"][0]["editedAt"], edited_at);
    assert_eq!(
        page["messages"][0]["attachments"][0]["id"],
        cat.as_str(),
        "an edit keeps the attachments"
    );

    let deleted = req_auth_empty(env.addr, "DELETE", &msg_path, &alice).await;
    assert_eq!(deleted.status, 204, "{}", deleted.body);
    let _ = next_chat_event(&mut a, "deleted").await;
    assert_eq!(
        next_chat_event(&mut b, "deleted").await,
        json!({"cursor": 3, "event": {"kind": "deleted", "messageId": id}})
    );
    let page = get_auth(env.addr, "/api/v1/messages", &bob).await.json();
    assert_eq!(page["messages"], json!([]));

    // Reconnecting with a Last-Event-ID from before the edit receives only the delete: superseded
    // content was scrubbed so deleted text never crosses the wire.
    let (_fresh, fresh_ready) = connect_sse(env.addr, &bob).await;
    let instance_id = fresh_ready["lobby"]["instanceId"].as_str().unwrap();
    assert_eq!(fresh_ready["cursor"], 3);
    assert_eq!(fresh_ready["sync"]["kind"], "reset");
    let (mut delta_sse, delta_ready) =
        connect_sse_with(env.addr, &bob, "online", Some(&format!("{instance_id}:1"))).await;
    assert_eq!(delta_ready["cursor"], 3);
    assert_eq!(delta_ready["sync"]["kind"], "delta");
    assert_eq!(delta_ready["sync"]["through"], 3);
    let replayed = next_sse(&mut delta_sse).await;
    assert_eq!(replayed.event, "chat");
    assert_eq!(replayed.data["event"]["kind"], "deleted");
    assert_eq!(
        media(&env, "GET", &format!("/media/{cat}"), &[])
            .await
            .status,
        404
    );
    assert_eq!(blob_files(&env).await.len(), 0, "its files went with it");
    let again = req_auth_empty(env.addr, "DELETE", &msg_path, &alice).await;
    assert_envelope(&again, 404, "NOT_FOUND");
    assert!(env.shutdown().await.is_clean());
}

/// A deleted Message stays deleted: the same send again (its answer was lost, so the client
/// retries its nonce) returns 404 NOT_FOUND and stores nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_send_retried_after_its_message_was_deleted_does_not_bring_it_back() {
    let env = TestServer::start_with_members(&["alice", "bob"], |_| {}).await;
    let alice = access(&sign_in(&env, "alice").await);
    let bob = access(&sign_in(&env, "bob").await);
    let (mut b, _) = connect_sse(env.addr, &bob).await;
    let idemp = nonce();
    let res = send_message_http(
        env.addr,
        &alice,
        &idemp,
        "the wifi password is hunter2",
        &[],
    )
    .await;
    assert_eq!(res.status, 201, "{}", res.body);
    let id = res.json()["id"].as_i64().unwrap();
    next_chat_event(&mut b, "created").await;
    let del = req_auth_empty(
        env.addr,
        "DELETE",
        &format!("/api/v1/messages/{id}"),
        &alice,
    )
    .await;
    assert_eq!(del.status, 204, "{}", del.body);
    next_chat_event(&mut b, "deleted").await;

    let retry = send_message_http(
        env.addr,
        &alice,
        &idemp,
        "the wifi password is hunter2",
        &[],
    )
    .await;
    assert_envelope(&retry, 404, "NOT_FOUND");
    send_and_confirm(env.addr, &alice, "never mind").await;
    assert_eq!(
        next_chat_event(&mut b, "created").await["event"]["message"]["content"],
        "never mind",
        "bob never hears the deleted one again"
    );
    let page = get_auth(env.addr, "/api/v1/messages", &bob).await.json();
    assert_eq!(page["messages"].as_array().map(Vec::len), Some(1));
    assert!(env.shutdown().await.is_clean());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn media_is_limited_generously_and_uploads_are_limited_to_ten_a_minute() {
    let env = TestServer::start_with_members(&["alice"], |c| c.http.rate_limits = true).await;
    let token = access(&sign_in(&env, "alice").await);
    let first = upload(&env, &token, "a.txt", b"x").await;
    let id = first["id"].as_str().unwrap().to_owned();
    for i in 0..100 {
        let res = media(&env, "GET", &format!("/media/{id}"), &[]).await;
        assert_eq!(res.status, 200, "request {i}");
    }
    // Both variants have their own bucket, and a 304 counts like any other answer.
    for _ in 0..50 {
        let res = media(
            &env,
            "GET",
            &format!("/media/{id}"),
            &[("If-None-Match", &format!("\"{id}\""))],
        )
        .await;
        assert_eq!(res.status, 304);
    }
    for _ in 0..9 {
        upload(&env, &token, "b.txt", b"y").await;
    }
    let eleventh = upload_raw(&env, &token, Some("c.txt"), b"z").await;
    assert_envelope(&to_http(&eleventh), 429, "RATE_LIMITED");
    assert!(eleventh.header("retry-after").is_some());
    assert!(env.shutdown().await.is_clean());
}
