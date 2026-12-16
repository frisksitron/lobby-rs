//! Identifiers. Prefixed ids are `prefix_<24 lowercase hex>`, validated on parse.

use std::{borrow::Borrow, fmt, num::NonZeroU64, ops::Deref, str::FromStr};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IdError {
    #[error("invalid {kind}: expected \"{prefix}_\" followed by 24 lowercase hex characters")]
    Prefixed {
        kind: &'static str,
        prefix: &'static str,
    },
    #[error("invalid {kind}: expected {min}-64 characters of [A-Za-z0-9_-]")]
    Token { kind: &'static str, min: usize },
    #[error("invalid {kind}: expected an integer greater than 0")]
    NotPositive { kind: &'static str },
}

const HEX_LEN: usize = 24;

fn is_valid_prefixed(prefix: &str, s: &str) -> bool {
    s.strip_prefix(prefix)
        .and_then(|rest| rest.strip_prefix('_'))
        .is_some_and(|hex| {
            hex.len() == HEX_LEN && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
}

#[cfg(feature = "rand")]
fn random_prefixed(prefix: &str) -> String {
    use std::fmt::Write as _;
    let bytes: [u8; HEX_LEN / 2] = rand::random();
    let mut s = String::with_capacity(prefix.len() + 1 + HEX_LEN);
    s.push_str(prefix);
    s.push('_');
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

macro_rules! prefixed_id {
    ($(#[$meta:meta])* $name:ident, $prefix:literal) => {
        $(#[$meta])*
        #[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(Box<str>);

        impl $name {
            pub const PREFIX: &'static str = $prefix;

            pub fn as_str(&self) -> &str {
                &self.0
            }

            #[cfg(feature = "rand")]
            pub fn random() -> Self {
                Self(random_prefixed($prefix).into_boxed_str())
            }

            fn invalid() -> IdError {
                IdError::Prefixed { kind: stringify!($name), prefix: $prefix }
            }
        }

        impl FromStr for $name {
            type Err = IdError;
            fn from_str(s: &str) -> Result<Self, IdError> {
                if is_valid_prefixed($prefix, s) { Ok(Self(s.into())) } else { Err(Self::invalid()) }
            }
        }

        impl TryFrom<String> for $name {
            type Error = IdError;
            fn try_from(s: String) -> Result<Self, IdError> {
                if is_valid_prefixed($prefix, &s) {
                    Ok(Self(s.into_boxed_str()))
                } else {
                    Err(Self::invalid())
                }
            }
        }

        impl From<$name> for String {
            fn from(id: $name) -> String {
                id.0.into_string()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({})", stringify!($name), self.0)
            }
        }
    };
}

prefixed_id!(UserId, "usr");
prefixed_id!(AccessRequestId, "acr");
prefixed_id!(
    /// Media URL component; a 96-bit random capability.
    BlobId,
    "blb"
);
prefixed_id!(
    /// Generated once per database, so a client can detect a reset Lobby at the same URL.
    LobbyInstanceId,
    "lby"
);

/// A Message's position in the Lobby's single Chat (`messages.seq`); also the page cursor.
/// Always > 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "i64", into = "i64")]
pub struct MessageId(i64);

impl MessageId {
    pub fn new(seq: i64) -> Result<Self, IdError> {
        if seq > 0 {
            Ok(Self(seq))
        } else {
            Err(IdError::NotPositive { kind: "MessageId" })
        }
    }

    pub fn get(self) -> i64 {
        self.0
    }
}

impl TryFrom<i64> for MessageId {
    type Error = IdError;
    fn try_from(seq: i64) -> Result<Self, IdError> {
        Self::new(seq)
    }
}

impl From<MessageId> for i64 {
    fn from(id: MessageId) -> i64 {
        id.0
    }
}

impl fmt::Display for MessageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl FromStr for MessageId {
    type Err = IdError;
    fn from_str(s: &str) -> Result<Self, IdError> {
        let n: i64 = s
            .parse()
            .map_err(|_| IdError::NotPositive { kind: "MessageId" })?;
        Self::new(n)
    }
}

/// Monotonic chat event log position (`0` before the first chat event).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct ChatCursor(u64);

impl ChatCursor {
    pub const ZERO: Self = Self(0);

    pub const fn new(cursor: u64) -> Self {
        Self(cursor)
    }

    pub const fn get(self) -> u64 {
        self.0
    }
}

impl From<u64> for ChatCursor {
    fn from(cursor: u64) -> Self {
        Self(cursor)
    }
}

impl From<ChatCursor> for u64 {
    fn from(cursor: ChatCursor) -> u64 {
        cursor.0
    }
}

impl fmt::Display for ChatCursor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl FromStr for ChatCursor {
    type Err = std::num::ParseIntError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(Self(s.parse()?))
    }
}

/// Monotonic SDP offer revision within one Voice session.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct OfferRev(u32);

impl OfferRev {
    pub const fn new(rev: u32) -> Self {
        Self(rev)
    }

    pub const fn get(self) -> u32 {
        self.0
    }
}

impl From<u32> for OfferRev {
    fn from(rev: u32) -> Self {
        Self(rev)
    }
}

impl From<OfferRev> for u32 {
    fn from(rev: OfferRev) -> u32 {
        rev.0
    }
}

impl fmt::Display for OfferRev {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Server-assigned per Voice join; every RTC frame carries it. Always > 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "u64", into = "u64")]
pub struct VoiceSessionId(NonZeroU64);

impl VoiceSessionId {
    pub fn new(generation: u64) -> Result<Self, IdError> {
        NonZeroU64::new(generation)
            .map(Self)
            .ok_or(IdError::NotPositive {
                kind: "VoiceSessionId",
            })
    }

    pub fn get(self) -> u64 {
        self.0.get()
    }
}

impl TryFrom<u64> for VoiceSessionId {
    type Error = IdError;
    fn try_from(generation: u64) -> Result<Self, IdError> {
        Self::new(generation)
    }
}

impl From<VoiceSessionId> for u64 {
    fn from(id: VoiceSessionId) -> u64 {
        id.get()
    }
}

impl fmt::Display for VoiceSessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Server-assigned when a Screen Share starts. It survives bitrate, encoder and layer changes, and
/// changes when the share restarts or its source changes. Always > 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "u64", into = "u64")]
pub struct ShareId(NonZeroU64);

impl ShareId {
    pub fn new(id: u64) -> Result<Self, IdError> {
        NonZeroU64::new(id)
            .map(Self)
            .ok_or(IdError::NotPositive { kind: "ShareId" })
    }

    pub fn get(self) -> u64 {
        self.0.get()
    }
}

impl TryFrom<u64> for ShareId {
    type Error = IdError;
    fn try_from(id: u64) -> Result<Self, IdError> {
        Self::new(id)
    }
}

impl From<ShareId> for u64 {
    fn from(id: ShareId) -> u64 {
        id.get()
    }
}

impl fmt::Display for ShareId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

macro_rules! token_id {
    ($(#[$meta:meta])* $name:ident, min = $min:expr) => {
        $(#[$meta])*
        #[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(Box<str>);

        impl $name {
            pub const MIN_LEN: usize = $min;
            pub const MAX_LEN: usize = 64;

            pub fn as_str(&self) -> &str {
                &self.0
            }

            pub fn into_string(self) -> String {
                self.0.into_string()
            }

            fn is_valid(s: &str) -> bool {
                (Self::MIN_LEN..=Self::MAX_LEN).contains(&s.len())
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            }

            fn invalid() -> IdError {
                IdError::Token {
                    kind: stringify!($name),
                    min: Self::MIN_LEN,
                }
            }
        }

        impl Deref for $name {
            type Target = str;
            fn deref(&self) -> &str {
                &self.0
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl Borrow<str> for $name {
            fn borrow(&self) -> &str {
                &self.0
            }
        }

        impl PartialEq<str> for $name {
            fn eq(&self, other: &str) -> bool {
                self.as_str() == other
            }
        }

        impl PartialEq<&str> for $name {
            fn eq(&self, other: &&str) -> bool {
                self.as_str() == *other
            }
        }

        impl PartialEq<String> for $name {
            fn eq(&self, other: &String) -> bool {
                self.as_str() == other.as_str()
            }
        }

        impl FromStr for $name {
            type Err = IdError;
            fn from_str(s: &str) -> Result<Self, IdError> {
                if Self::is_valid(s) {
                    Ok(Self(s.into()))
                } else {
                    Err(Self::invalid())
                }
            }
        }

        impl TryFrom<String> for $name {
            type Error = IdError;
            fn try_from(s: String) -> Result<Self, IdError> {
                if Self::is_valid(&s) {
                    Ok(Self(s.into_boxed_str()))
                } else {
                    Err(Self::invalid())
                }
            }
        }

        impl From<$name> for String {
            fn from(id: $name) -> String {
                id.0.into_string()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({})", stringify!($name), self.0)
            }
        }
    };
}

token_id!(
    /// Live SSE connection identifier assigned by the server in `ready`.
    ConnId,
    min = 1
);

token_id!(
    /// Client-chosen idempotency key for a Message (1-64 chars of `[A-Za-z0-9_-]`; `POST /messages`
    /// requires at least 16 chars via [`SendNonce`]).
    Nonce,
    min = 1
);

token_id!(
    /// Client-chosen idempotency key required by `POST /api/v1/messages` (16-64 chars).
    SendNonce,
    min = 16
);

impl From<SendNonce> for Nonce {
    fn from(nonce: SendNonce) -> Self {
        Self(nonce.0)
    }
}
