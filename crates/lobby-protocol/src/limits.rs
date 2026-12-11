use std::{ops::RangeInclusive, time::Duration};

pub const MESSAGE_MAX_CHARS: usize = 8000;
pub const MESSAGE_NESTING_MAX: usize = 32;
pub const HISTORY_DEFAULT: u8 = 50;
pub const HISTORY_MAX: u8 = 100;
pub const SEARCH_QUERY_MAX_CHARS: usize = 200;
pub const SEARCH_DEFAULT: u8 = 25;
pub const SEARCH_MAX: u8 = 50;
/// The most events `READY` carries in a delta catch-up. A client further behind gets a snapshot.
pub const SYNC_DELTA_MAX: usize = 500;
pub const ATTACHMENTS_MAX: usize = 10;
pub const REACTION_EMOJI_MAX_BYTES: usize = 40;
pub const REACTIONS_PER_MESSAGE_MAX: usize = 20;
pub const EMOTE_NAME_LEN: RangeInclusive<usize> = 1..=32;
pub const SEVENTV_ID_LEN: RangeInclusive<usize> = 20..=32;
pub const EMOTES_MAX: usize = 500;
pub const EMOTE_MAX_EDGE: u16 = 512;
pub const REPLY_SNIPPET_MAX_CHARS: usize = 160;
pub const USERNAME_LEN: RangeInclusive<usize> = 3..=32;
pub const MAGIC_CODE_ATTEMPTS: u32 = 5;
/// The window of the per-email cap on mailed Magic Codes (`LobbyInfo::magic_code_sends`).
pub const MAGIC_CODE_SEND_WINDOW: Duration = Duration::from_secs(10 * 60);
pub const TYPING_SEND_INTERVAL: Duration = Duration::from_secs(3);
pub const TYPING_EXPIRY: Duration = Duration::from_secs(6);
/// Points in one `INK` batch.
pub const INK_POINTS_MAX: usize = 64;
/// JSON request bodies on every non-upload REST route.
pub const JSON_BODY_MAX_BYTES: usize = 64 * 1024;
pub const IMAGE_MAX_EDGE: u32 = 16_384;
pub const PUSH_DEVICE_ID_MAX_LEN: usize = 128;
pub const PUSH_ENDPOINT_MAX_LEN: usize = 512;
pub const PUSH_TOKEN_MAX_LEN: usize = 512;
pub const PUSH_SUBSCRIPTIONS_PER_USER_MAX: usize = 16;
