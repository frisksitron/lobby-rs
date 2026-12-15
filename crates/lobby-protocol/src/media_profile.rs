//! Cross-end media profile constants shared by `lobby-server` (SFU) and `lobby-client` (RTC).
//! These are not wire DTOs: they hold the shared H.264, BWE, restart, and Ink channel limits.

pub use crate::drawing::{INK_BUFFERED_AMOUNT_MAX, INK_CHANNEL_LABEL, INK_MAX_MESSAGE_BYTES};
pub use crate::encoder::{
    BWE_START_BPS, DESIRE_PERCENT, FPS, FRAME_INTERVAL, H264_LEVEL, H264Level, MIN_SPACING,
    QUALITIES, Quality, Row, bps_for, desired_bps, fit,
};
pub use crate::voice::{RestartPolicy, SPEAKING_HANGOVER};
