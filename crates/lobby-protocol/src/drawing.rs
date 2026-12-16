//! Ink: viewers draw on a Screen Share over an unreliable WebRTC DataChannel (`ink`). Points
//! refer to the share's source, so a layer or encoder change never moves a stroke.

use serde::{Deserialize, Serialize};

pub use crate::generated::{InkBatch, InkPoint, InkRelay};

/// Label of the server-offered unreliable unordered SCTP DataChannel carrying Ink JSON frames.
pub const INK_CHANNEL_LABEL: &str = "ink";
/// Maximum UTF-8 JSON size of a single inbound `InkBatch` (leaves headroom for `InkRelay` wrap).
pub const INK_MAX_BATCH_BYTES: usize = 3968;
/// Maximum UTF-8 JSON size of a single Ink DataChannel message (`InkRelay` on the wire).
pub const INK_MAX_MESSAGE_BYTES: usize = 4096;
/// Drop outbound Ink batches on a peer's SCTP channel once its send buffer exceeds this size.
pub const INK_BUFFERED_AMOUNT_MAX: usize = 32 * 1024;

/// The server advances it when drawing turns on or off and when the source size changes. A batch
/// with an old epoch is stale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DrawingEpoch(pub u32);

/// Chosen by the author, unique per author per share.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StrokeId(pub u32);
