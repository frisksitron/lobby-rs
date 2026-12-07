//! Decoded pictures the Shell keeps for the Lobbies it left, so a switch back draws their avatars
//! and attachments on its first frame instead of initials. Only the newest [`KEPT_LOBBIES`]: each
//! holds up to `DECODED_BUDGET_BYTES` of decoded pictures. Chat state itself hydrates from
//! `lobby.redb`.

use std::collections::VecDeque;

use gpui_kit::Entity;
use lobby_client::LobbyOrigin;

use crate::components::MediaImages;

pub const KEPT_LOBBIES: usize = 3;

pub struct KeptLobby {
    pub images: Entity<MediaImages>,
}

/// The newest first.
#[derive(Default)]
pub struct Kept(VecDeque<(LobbyOrigin, KeptLobby)>);

impl Kept {
    pub fn keep(&mut self, origin: LobbyOrigin, lobby: KeptLobby) {
        self.take(&origin);
        self.0.push_front((origin, lobby));
        self.0.truncate(KEPT_LOBBIES);
    }

    pub fn take(&mut self, origin: &LobbyOrigin) -> Option<KeptLobby> {
        let at = self.0.iter().position(|(o, _)| o == origin)?;
        self.0.remove(at).map(|(_, lobby)| lobby)
    }
}
