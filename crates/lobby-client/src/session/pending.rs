//! Outstanding connection-scoped REST commands and their client-side deadlines.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use lobby_protocol::VoiceFlags;

use crate::{
    connection::CmdId,
    media::{ShareOpId, VoiceCallId},
};

pub const COMMAND_DEADLINE: Duration = Duration::from_secs(5);

const ANSWER_DEADLINE: Duration = Duration::from_secs(10);

/// Which command a [`CmdId`] belongs to, so its terminal outcome is handled by the right logic.
/// Voice commands name their Voice session, and share and watch commands their share or watch: a
/// late outcome of an ended one is ignored, never applied to the next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Command {
    MessageSend {
        nonce: String,
    },
    /// An edit, delete, or reaction: the SSE broadcast changes the state, so only failure matters.
    MessageChange,
    VoiceJoin {
        call: VoiceCallId,
    },
    VoiceLeave,
    /// `previous` is what the controls showed before the request: a refusal puts it back.
    VoiceStateSet {
        call: VoiceCallId,
        previous: VoiceFlags,
    },
    RtcAnswer {
        call: VoiceCallId,
    },
    RtcRestart,
    ShareStart {
        call: VoiceCallId,
        share: ShareOpId,
    },
    ShareStop,
    Watch {
        call: VoiceCallId,
        watch: ShareOpId,
    },
    Unwatch,
    DrawingSet,
    PresenceSet,
}

#[derive(Debug, Default)]
pub(super) struct PendingCommands {
    /// Each command sent and not answered, with its deadline. A Watch past it stays, with none:
    /// the server may still take or refuse it, and its answer counts.
    deadlines: HashMap<CmdId, (Command, Option<Instant>)>,
}

impl PendingCommands {
    pub(super) fn insert(&mut self, id: CmdId, command: Command, now: Instant) {
        let wait = match command {
            Command::RtcAnswer { .. } => ANSWER_DEADLINE,
            _ => COMMAND_DEADLINE,
        };
        self.deadlines.insert(id, (command, Some(now + wait)));
    }

    pub(super) fn remove(&mut self, id: CmdId) -> Option<Command> {
        self.deadlines.remove(&id).map(|(c, _)| c)
    }

    pub(super) fn remove_send_nonce(&mut self, nonce: &str) {
        let id = self.deadlines.iter().find_map(|(id, (c, _))| match c {
            Command::MessageSend { nonce: n } if n == nonce => Some(*id),
            _ => None,
        });
        if let Some(id) = id {
            self.deadlines.remove(&id);
        }
    }

    pub(super) fn expired(&mut self, now: Instant) -> Vec<(CmdId, Command)> {
        let mut gone = Vec::new();
        self.deadlines.retain(|id, (command, deadline)| {
            if deadline.is_none_or(|d| d > now) {
                return true;
            }
            gone.push((*id, command.clone()));
            *deadline = None;
            matches!(command, Command::Watch { .. })
        });
        gone
    }

    pub(super) fn drain(&mut self) -> Vec<(CmdId, Command)> {
        self.deadlines.drain().map(|(id, (c, _))| (id, c)).collect()
    }

    pub(super) fn next_deadline(&self) -> Option<Instant> {
        self.deadlines.values().filter_map(|(_, d)| *d).min()
    }
}
