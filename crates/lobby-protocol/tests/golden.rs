//! Snapshots pin the wire bytes: each test encodes a value, compares it with its `insta` snapshot
//! under `tests/snapshots/`, and decodes it back.
//!
//! After an intended wire change, run `INSTA_UPDATE=always cargo test -p lobby-protocol --test
//! golden` (or `cargo insta review`) and review the diff: a changed snapshot is a protocol change.

use lobby_protocol::{
    AccessToken, Attachment, AuthorRef, DrawingEpoch, ErrorBody, ErrorCode, ErrorDetail,
    ErrorEnvelope, InkBatch, InkPoint, InkRelay, JoinOutcome, JoinRequest, JoinStatus,
    JoinStatusRequest, JoinTicket, LobbyInfo, MagicChallenge, MagicCode, MagicCodeRequest,
    MagicCodeRequested, MagicCodeVerify, Message, MessageId, MessagePage, OwnerTransfer,
    PROTOCOL_VERSION, Preview, Quality, RefreshRequest, RefreshToken, RequestLabel, Sdp,
    SessionTokens, ShareId, SignOutRequest, SignedIn, StrokeId, UnixMs, User, UsernameChange,
    VerifyOutcome, WaitToken,
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

const SECRET_TOKEN: &str = "q8ZcXUvTq0n3o0b6s1Q2rA";
const SECRET_REFRESH: &str = "r9AdYVwUr1o4p1c7t2R3sB";
/// The ICE password inside the SDP samples: SDP is logged only at trace, never by `Debug`.
const SECRET_ICE_PWD: &str = "Tk7uYb3vXq9pLm2Rz8Wc4Nd6";
const SECRET_TICKET: &str = "v4BeZWxVs2p5q2d8u3S4tC";
const SECRET_CODE: &str = "80421579";
const SECRET_CHALLENGE: &str = "c6DgBZzXu4r7s4f0w5U6vE";
const SECRET_WAIT: &str = "w5CfAXyWt3q6r3e9v4T5uD";
const SECRETS: &[&str] = &[
    SECRET_CHALLENGE,
    SECRET_WAIT,
    SECRET_TOKEN,
    SECRET_REFRESH,
    SECRET_ICE_PWD,
    SECRET_TICKET,
    SECRET_CODE,
];

fn alice() -> User {
    User {
        id: "usr_9f0e7a9c1b2d3e4f5a6b7c8d".parse().unwrap(),
        username: "alice".parse().unwrap(),
        avatar: None,
        created_at: UnixMs(1_792_000_000_000),
    }
}

fn bob() -> User {
    User {
        id: "usr_0a1b2c3d4e5f60718293a4b5".parse().unwrap(),
        username: "Bob".parse().unwrap(),
        avatar: Some("blb_2582c529769d2a353bd49743".parse().unwrap()),
        created_at: UnixMs(1_792_000_100_000),
    }
}

fn share_id() -> ShareId {
    ShareId::new(3).unwrap()
}

fn ink_batch() -> InkBatch {
    InkBatch {
        share_id: share_id(),
        epoch: DrawingEpoch(2),
        stroke: StrokeId(7),
        seq: 4,
        prev: Some(InkPoint { x: 100, y: 200 }),
        points: vec![InkPoint { x: 110, y: 205 }, InkPoint { x: 65535, y: 0 }],
        end: false,
    }
}

fn sdp_sample() -> Sdp {
    Sdp::new(format!(
        "v=0\r\no=str0m-1 1 2 IN IP4 0.0.0.0\r\ns=-\r\nt=0 0\r\na=ice-lite\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=ice-ufrag:Hq5G\r\na=ice-pwd:{SECRET_ICE_PWD}\r\na=mid:0\r\na=sendrecv\r\n"
    ))
}

fn attachment_image_sample() -> Attachment {
    Attachment {
        id: "blb_2582c529769d2a353bd49743".parse().unwrap(),
        name: "cat.png".into(),
        mime_type: "image/png".into(),
        size: 81_234,
        preview: Some(Preview {
            width: 480,
            height: 320,
        }),
    }
}

fn attachment_file_sample() -> Attachment {
    Attachment {
        id: "blb_7d1e4f90a3b2c5d6e8f01a2b".parse().unwrap(),
        name: "notes.pdf".into(),
        mime_type: "application/pdf".into(),
        size: 523_001,
        preview: None,
    }
}

fn message_sample() -> Message {
    Message {
        id: MessageId::new(4182).unwrap(),
        author: AuthorRef {
            id: alice().id,
            username: "alice".into(),
            avatar: None,
            deactivated: false,
        },
        content: "**hi** see `x`".into(),
        attachments: vec![attachment_image_sample(), attachment_file_sample()],
        nonce: "9f2c4a1be07d4c55a1d0f3e2b6a7c8d9".parse().unwrap(),
        created_at: UnixMs(1_792_750_245_123),
        edited_at: None,
        reply_to: None,
        reactions: Vec::new(),
    }
}

fn tokens_sample() -> SessionTokens {
    SessionTokens {
        access_token: AccessToken::new(SECRET_TOKEN),
        access_expires_at: UnixMs(1_792_751_145_123),
        refresh_token: RefreshToken::new(SECRET_REFRESH),
        refresh_expires_at: UnixMs(1_795_342_245_123),
    }
}

fn lobby_info_sample() -> LobbyInfo {
    LobbyInfo {
        instance_id: "lby_5f0e7a9c1b2d3e4f5a6b7c8d".parse().unwrap(),
        name: "Friends".into(),
        icon: Some("blb_2582c529769d2a353bd49743".parse().unwrap()),
        upload_max_bytes: 10_485_760,
        magic_code_sends: 3,
        join_requests_enabled: true,
        set_up: true,
        owner: Some(alice().id),
        protocol_version: PROTOCOL_VERSION,
        server_version: "0.1.0".into(),
        capabilities: vec![
            "emotes_7tv".into(),
            "ink".into(),
            "push".into(),
            "screen_share".into(),
            "voice".into(),
        ],
    }
}

fn error_envelope_sample() -> ErrorEnvelope {
    ErrorEnvelope {
        error: ErrorBody {
            code: ErrorCode::RateLimited,
            message: "Too many requests".into(),
            detail: None,
            retry_after_ms: Some(14_250),
        },
    }
}

/// Keys are sorted whatever `serde_json` features other crates in the build turn on.
fn snapshot(name: &str, value: &Value) {
    insta::with_settings!({ sort_maps => true }, {
        insta::assert_json_snapshot!(name, value);
    });
}

fn check_rest<T>(name: &str, sample: T)
where
    T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug,
{
    let encoded = serde_json::to_value(&sample).unwrap();
    snapshot(&format!("rest_{name}"), &encoded);
    let decoded: T = serde_json::from_value(encoded).unwrap();
    assert_eq!(decoded, sample, "{name}: decoding drifted");
}

fn ticket() -> JoinTicket {
    JoinTicket::new(SECRET_TICKET)
}

fn magic_code_requested_sample() -> MagicCodeRequested {
    MagicCodeRequested {
        challenge: MagicChallenge::new(SECRET_CHALLENGE),
        label: RequestLabel::try_from("KQV".to_owned()).unwrap(),
    }
}

fn magic_code_verify_sample() -> MagicCodeVerify {
    MagicCodeVerify {
        challenge: MagicChallenge::new(SECRET_CHALLENGE),
        code: MagicCode::new(SECRET_CODE).unwrap(),
    }
}

fn verify_ask_to_join_sample() -> VerifyOutcome {
    VerifyOutcome::AskToJoin { ticket: ticket() }
}

fn wait_token() -> WaitToken {
    WaitToken::new(SECRET_WAIT)
}

fn join_sample() -> JoinRequest {
    JoinRequest {
        ticket: ticket(),
        username: "carol".parse().unwrap(),
    }
}

fn signed_in_sample() -> SignedIn {
    SignedIn {
        user: alice(),
        tokens: tokens_sample(),
    }
}

fn refresh_sample() -> RefreshRequest {
    RefreshRequest {
        refresh_token: RefreshToken::new(SECRET_REFRESH),
    }
}

fn message_page_sample() -> MessagePage {
    MessagePage {
        messages: vec![message_sample()],
        has_more: true,
        cursor: lobby_protocol::ChatCursor::new(310),
    }
}

#[test]
fn rest_bodies_match_their_snapshots() {
    check_rest("LobbyInfo", lobby_info_sample());
    check_rest("Attachment", attachment_image_sample());
    check_rest("ErrorEnvelope", error_envelope_sample());
    check_rest("RefreshRequest", refresh_sample());
    check_rest("SessionTokens", tokens_sample());
    check_rest("SignedIn", signed_in_sample());
    check_rest("MessagePage", message_page_sample());
    check_rest("OwnerTransfer", OwnerTransfer { user_id: bob().id });
    check_rest(
        "ScreenShare-minimal",
        lobby_protocol::ScreenShare {
            share_id: share_id(),
            audio: true,
            source: None,
            drawing: None,
            quality: Quality::UpTo1080,
        },
    );
    check_rest(
        "Quality",
        [Quality::UpTo1080, Quality::UpTo1440, Quality::UpTo2160],
    );
    check_rest(
        "InkBatch-pen_up",
        InkBatch {
            prev: None,
            points: vec![],
            end: true,
            ..ink_batch()
        },
    );
    check_rest(
        "InkRelay",
        InkRelay {
            author_id: bob().id,
            batch: ink_batch(),
        },
    );
    check_rest(
        "UsernameChange",
        UsernameChange {
            username: "alice_2".parse().unwrap(),
        },
    );
    check_rest(
        "ErrorEnvelope-conflict",
        ErrorEnvelope {
            error: ErrorBody {
                code: ErrorCode::Conflict,
                message: "Username already taken".into(),
                detail: Some(ErrorDetail::UsernameTaken),
                retry_after_ms: None,
            },
        },
    );
    check_rest(
        "MagicCodeRequest",
        MagicCodeRequest {
            email: "carol@example.com".parse().unwrap(),
        },
    );
    check_rest("MagicCodeRequested", magic_code_requested_sample());
    check_rest("MagicCodeVerify", magic_code_verify_sample());
    check_rest(
        "VerifyOutcome-session",
        VerifyOutcome::Session {
            session: signed_in_sample(),
        },
    );
    check_rest(
        "VerifyOutcome-pending_approval",
        VerifyOutcome::PendingApproval {
            wait_token: wait_token(),
        },
    );
    check_rest(
        "VerifyOutcome-create_lobby",
        VerifyOutcome::CreateLobby { ticket: ticket() },
    );
    check_rest("VerifyOutcome-ask_to_join", verify_ask_to_join_sample());
    check_rest("JoinRequest", join_sample());
    check_rest(
        "JoinOutcome-session",
        JoinOutcome::Session {
            session: signed_in_sample(),
        },
    );
    check_rest(
        "JoinOutcome-pending_approval",
        JoinOutcome::PendingApproval {
            wait_token: wait_token(),
        },
    );
    check_rest(
        "JoinStatusRequest",
        JoinStatusRequest {
            wait_token: wait_token(),
        },
    );
    check_rest("JoinStatus-pending_approval", JoinStatus::PendingApproval);
    check_rest(
        "JoinStatus-session",
        JoinStatus::Session {
            session: signed_in_sample(),
        },
    );
    check_rest("JoinStatus-declined", JoinStatus::Declined);
    check_rest("SignOutRequest", SignOutRequest { everywhere: true });
}

fn assert_no_secret(what: &str, debug: &str) {
    for secret in SECRETS {
        assert!(!debug.contains(secret), "{what} leaks a secret: {debug}");
    }
}

#[test]
fn debug_output_of_samples_contains_no_secret() {
    assert_no_secret("Sdp", &format!("{:?}", sdp_sample()));
    assert_no_secret("RefreshRequest", &format!("{:?}", refresh_sample()));
    assert_no_secret("SessionTokens", &format!("{:?}", tokens_sample()));
    assert_no_secret("SignedIn", &format!("{:?}", signed_in_sample()));
    assert_no_secret(
        "MagicCodeRequested",
        &format!("{:?}", magic_code_requested_sample()),
    );
    assert_no_secret(
        "MagicCodeVerify",
        &format!("{:?}", magic_code_verify_sample()),
    );
    assert_no_secret(
        "VerifyOutcome",
        &format!("{:?}", verify_ask_to_join_sample()),
    );
    assert_no_secret("JoinRequest", &format!("{:?}", join_sample()));
    assert_no_secret(
        "JoinOutcome",
        &format!(
            "{:?}",
            JoinOutcome::PendingApproval {
                wait_token: wait_token()
            }
        ),
    );
}
