//! Incremental SSE frame reader and conversion from generated wire events into `LiveEvent`.

use lobby_protocol::{
    AccessRequest, AccessRequestOutcome, AccessRequestRemoved, Attachment, AuthorRef, ChatEvent,
    Emote, LobbyInfo, Member, MemberRemoved, Message, Preview, Reaction, ReplyRef, RtcOffer,
    RtcTrack, ScreenShare, SequencedEvent, SourceSize, TrackPurpose, TypingStart, VoiceEndReason,
    VoiceEnded, VoiceSpeaking, VoiceState, WatchDropped,
    generated::{self, ClosedReason, SseEvent},
};
use tracing::warn;

use crate::{
    api::RESPONSE_MAX_BYTES,
    connection::{LiveEvent, ReadySnapshot},
};

/// One frame produced by [`SseReader::next`].
#[derive(Debug)]
pub(super) enum SseItem {
    Event(SseEvent),
    /// An unknown event name, comment, or undecodable payload: proves the stream is alive without
    /// delivering an application event.
    Ignored,
}

#[derive(Debug, thiserror::Error)]
pub(super) enum SseReadError {
    #[error("SSE stream read error: {0}")]
    Transport(#[from] reqwest::Error),
    #[error("SSE event exceeded size limit")]
    Oversized,
}

pub(super) struct SseReader {
    res: reqwest::Response,
    buf: Vec<u8>,
    event_name: Option<String>,
    data_lines: Vec<String>,
    data_bytes: usize,
    eof: bool,
}

impl SseReader {
    pub(super) fn new(res: reqwest::Response) -> Self {
        Self {
            res,
            buf: Vec::with_capacity(4096),
            event_name: None,
            data_lines: Vec::new(),
            data_bytes: 0,
            eof: false,
        }
    }

    pub(super) async fn next(&mut self) -> Result<Option<SseItem>, SseReadError> {
        loop {
            if let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
                let mut line_bytes = self.buf.drain(..=pos).collect::<Vec<u8>>();
                // Pop '\n' and optional preceding '\r'.
                line_bytes.pop();
                if line_bytes.last() == Some(&b'\r') {
                    line_bytes.pop();
                }
                let line = String::from_utf8_lossy(&line_bytes);
                if let Some(item) = self.feed_line(&line)? {
                    return Ok(Some(item));
                }
                continue;
            }
            if self.eof {
                if !self.buf.is_empty() {
                    let mut line_bytes = std::mem::take(&mut self.buf);
                    if line_bytes.last() == Some(&b'\r') {
                        line_bytes.pop();
                    }
                    let line = String::from_utf8_lossy(&line_bytes);
                    let _ = self.feed_line(&line)?;
                }
                if let Some(item) = self.dispatch_buffered() {
                    return Ok(Some(item));
                }
                return Ok(None);
            }
            match self.res.chunk().await? {
                Some(chunk) => {
                    if self.buf.len() + chunk.len() > RESPONSE_MAX_BYTES {
                        return Err(SseReadError::Oversized);
                    }
                    self.buf.extend_from_slice(&chunk);
                }
                None => {
                    self.eof = true;
                }
            }
        }
    }

    fn feed_line(&mut self, line: &str) -> Result<Option<SseItem>, SseReadError> {
        if line.is_empty() {
            return Ok(self.dispatch_buffered());
        }
        if line.starts_with(':') {
            return Ok(Some(SseItem::Ignored));
        }
        let (field, raw_val) = match line.split_once(':') {
            Some((k, v)) => (k, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "event" => {
                self.event_name = Some(raw_val.to_owned());
            }
            "data" => {
                self.data_bytes += raw_val.len() + 1;
                if self.data_bytes > RESPONSE_MAX_BYTES {
                    return Err(SseReadError::Oversized);
                }
                self.data_lines.push(raw_val.to_owned());
            }
            "id" | "retry" => {}
            _ => {}
        }
        Ok(None)
    }

    fn dispatch_buffered(&mut self) -> Option<SseItem> {
        let event_name = self.event_name.take();
        self.data_bytes = 0;
        if self.data_lines.is_empty() {
            return None;
        }
        let data = std::mem::take(&mut self.data_lines).join("\n");
        let name = event_name.as_deref().unwrap_or("message");
        match SseEvent::decode(name, &data) {
            Ok(Some(ev)) => Some(SseItem::Event(ev)),
            Ok(None) => Some(SseItem::Ignored),
            Err(e) => {
                warn!(event = name, error = %e, "undecodable SSE event ignored");
                Some(SseItem::Ignored)
            }
        }
    }
}

pub(super) enum ClassifiedSse {
    Live(LiveEvent),
    Pong,
    Closed(ClosedReason),
    Ready(Box<generated::Ready>),
}

pub(super) fn classify(ev: SseEvent) -> ClassifiedSse {
    match ev {
        SseEvent::Ready(r) => ClassifiedSse::Ready(r),
        SseEvent::Pong(_) => ClassifiedSse::Pong,
        SseEvent::Closed(c) => ClassifiedSse::Closed(c.reason),
        SseEvent::Chat(ev) => ClassifiedSse::Live(LiveEvent::Chat(convert_sequenced(ev))),
        SseEvent::MemberUpsert(m) => {
            ClassifiedSse::Live(LiveEvent::MemberUpsert(convert_member(m.member)))
        }
        SseEvent::MemberRemoved(r) => {
            ClassifiedSse::Live(LiveEvent::MemberRemoved(MemberRemoved {
                user_id: r.user_id,
            }))
        }
        SseEvent::AccessRequestUpsert(a) => ClassifiedSse::Live(LiveEvent::AccessRequestUpsert(
            convert_access_request(a.request),
        )),
        SseEvent::AccessRequestRemoved(r) => {
            ClassifiedSse::Live(LiveEvent::AccessRequestRemoved(AccessRequestRemoved {
                id: r.id,
                outcome: match r.outcome {
                    generated::AccessRequestOutcome::VouchedIn => AccessRequestOutcome::VouchedIn,
                    generated::AccessRequestOutcome::Declined => AccessRequestOutcome::Declined,
                },
                handled_by: r.handled_by,
                handled_at: r.handled_at,
            }))
        }
        SseEvent::LobbyUpdate(l) => {
            ClassifiedSse::Live(LiveEvent::LobbyUpdate(Box::new(convert_lobby(l.lobby))))
        }
        SseEvent::EmoteUpsert(e) => {
            ClassifiedSse::Live(LiveEvent::EmoteUpsert(convert_emote(e.emote)))
        }
        SseEvent::EmoteRemoved(e) => ClassifiedSse::Live(LiveEvent::EmoteRemoved(e.name)),
        SseEvent::TypingStart(t) => {
            ClassifiedSse::Live(LiveEvent::TypingStart(TypingStart { user_id: t.user_id }))
        }
        SseEvent::VoiceSpeaking(s) => {
            ClassifiedSse::Live(LiveEvent::VoiceSpeaking(VoiceSpeaking {
                user_id: s.user_id,
                speaking: s.speaking,
            }))
        }
        SseEvent::RtcOffer(o) => ClassifiedSse::Live(LiveEvent::RtcOffer(RtcOffer {
            voice_session_id: o.voice_session_id,
            rev: o.rev.get(),
            sdp: o.sdp,
            tracks: o
                .tracks
                .into_iter()
                .filter_map(|t| {
                    let purpose = match t.purpose {
                        generated::TrackPurpose::VoiceAudio => TrackPurpose::VoiceAudio,
                        generated::TrackPurpose::ScreenVideo => TrackPurpose::ScreenVideo,
                        generated::TrackPurpose::ScreenAudio => TrackPurpose::ScreenAudio,
                        generated::TrackPurpose::WatchVideo => TrackPurpose::WatchVideo,
                        generated::TrackPurpose::WatchAudio => TrackPurpose::WatchAudio,
                        generated::TrackPurpose::Unknown => return None,
                    };
                    Some(RtcTrack {
                        mid: t.mid.as_str().to_owned(),
                        user_id: t.user_id,
                        purpose,
                    })
                })
                .collect(),
        })),
        SseEvent::VoiceEnded(e) => ClassifiedSse::Live(LiveEvent::VoiceEnded(VoiceEnded {
            voice_session_id: e.voice_session_id,
            reason: match e.reason {
                generated::VoiceEndReason::Timeout => VoiceEndReason::Timeout,
                generated::VoiceEndReason::Failed => VoiceEndReason::Failed,
                generated::VoiceEndReason::ConnectionLost => VoiceEndReason::ConnectionLost,
                generated::VoiceEndReason::Replaced => VoiceEndReason::Replaced,
                generated::VoiceEndReason::Kicked => VoiceEndReason::Kicked,
                generated::VoiceEndReason::Shutdown => VoiceEndReason::Shutdown,
                generated::VoiceEndReason::Unknown => VoiceEndReason::Failed,
            },
        })),
        SseEvent::WatchDropped(d) => ClassifiedSse::Live(LiveEvent::WatchDropped(WatchDropped {
            frames: d.frames,
            downlink_bps: d.downlink_bps,
        })),
    }
}

pub(super) fn convert_ready(r: generated::Ready) -> ReadySnapshot {
    ReadySnapshot {
        conn_id: r.conn_id,
        me: r.me,
        email: r.email,
        lobby: convert_lobby(r.lobby),
        members: r.members.into_iter().map(convert_member).collect(),
        access_requests: r
            .access_requests
            .into_iter()
            .map(convert_access_request)
            .collect(),
        emotes: r.emotes.into_iter().map(convert_emote).collect(),
        cursor: r.cursor.get(),
    }
}

fn convert_lobby(l: generated::LobbyInfo) -> LobbyInfo {
    LobbyInfo {
        instance_id: l.instance_id,
        name: l.name.as_str().to_owned(),
        icon: l.icon,
        upload_max_bytes: l.upload_max_bytes,
        magic_code_sends: l.magic_code_sends,
        join_requests_enabled: l.join_requests_enabled,
        set_up: l.set_up,
        owner: l.owner,
        protocol_version: l.protocol_version,
        server_version: l.server_version.as_str().to_owned(),
        capabilities: l.capabilities,
    }
}

fn convert_member(m: generated::Member) -> Member {
    Member {
        id: m.id,
        username: m.username,
        avatar: m.avatar,
        created_at: m.created_at,
        presence: m.presence,
        voice: m.voice.map(|v| VoiceState {
            joining: v.joining,
            muted: v.muted,
            deafened: v.deafened,
            speaking: v.speaking,
            screen_share: v.screen_share.map(|s| ScreenShare {
                share_id: s.share_id,
                audio: s.audio,
                source: s.source.map(|sz| SourceSize {
                    width: sz.width,
                    height: sz.height,
                }),
                drawing: s.drawing,
                quality: s.quality,
            }),
        }),
    }
}

fn convert_access_request(a: generated::AccessRequest) -> AccessRequest {
    AccessRequest {
        id: a.id,
        username: a.username,
        requester_label: a.requester_label.as_str().to_owned(),
        created_at: a.created_at,
    }
}

fn convert_emote(e: generated::Emote) -> Emote {
    Emote {
        name: e.name,
        seven_tv_id: e.seven_tv_id,
        animated: e.animated,
        width: e.width,
        height: e.height,
        added_by: e.added_by,
        created_at: e.created_at,
    }
}

fn convert_sequenced(ev: generated::SequencedEvent) -> SequencedEvent {
    SequencedEvent {
        cursor: ev.cursor.get(),
        event: match ev.event {
            generated::ChatEvent::Created { message } => ChatEvent::Created {
                message: Box::new(convert_message(*message)),
            },
            generated::ChatEvent::Edited {
                message_id,
                content,
                edited_at,
            } => ChatEvent::Edited {
                message_id,
                content,
                edited_at,
            },
            generated::ChatEvent::Deleted { message_id } => ChatEvent::Deleted { message_id },
            generated::ChatEvent::ReactionSet {
                message_id,
                user_id,
                emoji,
                active,
            } => ChatEvent::ReactionSet {
                message_id,
                user_id,
                emoji: emoji.as_str().to_owned(),
                active,
            },
            generated::ChatEvent::Unknown => ChatEvent::Unknown,
        },
    }
}

fn convert_message(m: generated::Message) -> Message {
    Message {
        id: m.id,
        author: convert_author(m.author),
        content: m.content,
        attachments: m
            .attachments
            .into_iter()
            .map(|a| Attachment {
                id: a.id,
                name: a.name.as_str().to_owned(),
                mime_type: a.mime_type.as_str().to_owned(),
                size: a.size,
                preview: a.preview.map(|p| Preview {
                    width: p.width,
                    height: p.height,
                }),
            })
            .collect(),
        nonce: m.nonce.as_str().to_owned(),
        created_at: m.created_at,
        edited_at: m.edited_at,
        reply_to: m.reply_to.map(|r| {
            Box::new(ReplyRef {
                id: r.id,
                author: r.author.map(convert_author),
                content: r.content,
                deleted: r.deleted,
            })
        }),
        reactions: m
            .reactions
            .into_iter()
            .map(|rx| Reaction {
                emoji: rx.emoji.as_str().to_owned(),
                users: rx.users,
            })
            .collect(),
    }
}

fn convert_author(a: generated::AuthorRef) -> AuthorRef {
    AuthorRef {
        id: a.id,
        username: a.username,
        avatar: a.avatar,
        deactivated: a.deactivated,
    }
}
