//! Incremental SSE frame reader and dispatch from generated wire events into `LiveEvent`.

use lobby_protocol::{ClosedReason, Ready, SseEvent, TrackPurpose};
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
    decoder: lobby_protocol::sse::SseDecoder,
    eof: bool,
}

impl SseReader {
    pub(super) fn new(res: reqwest::Response) -> Self {
        Self {
            res,
            decoder: lobby_protocol::sse::SseDecoder::new(RESPONSE_MAX_BYTES),
            eof: false,
        }
    }

    pub(super) async fn next(&mut self) -> Result<Option<SseItem>, SseReadError> {
        loop {
            match self
                .decoder
                .next_item()
                .map_err(|_| SseReadError::Oversized)?
            {
                Some(lobby_protocol::sse::SseItem::Comment) => return Ok(Some(SseItem::Ignored)),
                Some(lobby_protocol::sse::SseItem::Frame(frame)) => {
                    return Ok(Some(decode_frame(&frame)));
                }
                None => {}
            }
            if self.eof {
                self.decoder.finish_eof();
                return Ok(None);
            }
            match self.res.chunk().await? {
                Some(chunk) => {
                    self.decoder
                        .push(&chunk)
                        .map_err(|_| SseReadError::Oversized)?;
                }
                None => {
                    self.eof = true;
                }
            }
        }
    }
}

fn decode_frame(frame: &lobby_protocol::sse::RawSseFrame) -> SseItem {
    match SseEvent::decode(&frame.event, &frame.data) {
        Ok(Some(ev)) => SseItem::Event(ev),
        Ok(None) => SseItem::Ignored,
        Err(e) => {
            warn!(event = %frame.event, error = %e, "undecodable SSE event ignored");
            SseItem::Ignored
        }
    }
}

pub(super) enum ClassifiedSse {
    Live(LiveEvent),
    Pong,
    Closed(ClosedReason),
    Ready(Box<Ready>),
}

pub(super) fn classify(ev: SseEvent) -> ClassifiedSse {
    match ev {
        SseEvent::Ready(r) => ClassifiedSse::Ready(r),
        SseEvent::Pong(_) => ClassifiedSse::Pong,
        SseEvent::Closed(c) => ClassifiedSse::Closed(c.reason),
        SseEvent::Chat(ev) => ClassifiedSse::Live(LiveEvent::Chat(ev)),
        SseEvent::MemberUpsert(m) => ClassifiedSse::Live(LiveEvent::MemberUpsert(m.member)),
        SseEvent::MemberRemoved(r) => ClassifiedSse::Live(LiveEvent::MemberRemoved(r)),
        SseEvent::AccessRequestUpsert(a) => {
            ClassifiedSse::Live(LiveEvent::AccessRequestUpsert(a.request))
        }
        SseEvent::AccessRequestRemoved(r) => {
            ClassifiedSse::Live(LiveEvent::AccessRequestRemoved(r))
        }
        SseEvent::LobbyUpdate(l) => ClassifiedSse::Live(LiveEvent::LobbyUpdate(Box::new(l.lobby))),
        SseEvent::EmoteUpsert(e) => ClassifiedSse::Live(LiveEvent::EmoteUpsert(e.emote)),
        SseEvent::EmoteRemoved(e) => ClassifiedSse::Live(LiveEvent::EmoteRemoved(e.name)),
        SseEvent::TypingStart(t) => ClassifiedSse::Live(LiveEvent::TypingStart(t)),
        SseEvent::VoiceSpeaking(s) => ClassifiedSse::Live(LiveEvent::VoiceSpeaking(s)),
        SseEvent::RtcOffer(mut o) => {
            o.tracks.retain(|t| t.purpose != TrackPurpose::Unknown);
            ClassifiedSse::Live(LiveEvent::RtcOffer(o))
        }
        SseEvent::VoiceEnded(e) => ClassifiedSse::Live(LiveEvent::VoiceEnded(e)),
        SseEvent::WatchDropped(d) => ClassifiedSse::Live(LiveEvent::WatchDropped(d)),
    }
}

pub(super) fn ready_snapshot(r: Ready) -> ReadySnapshot {
    ReadySnapshot {
        conn_id: r.conn_id,
        me: r.me,
        email: r.email,
        lobby: r.lobby,
        members: r.members,
        access_requests: r.access_requests,
        emotes: r.emotes,
        cursor: r.cursor.get(),
    }
}
