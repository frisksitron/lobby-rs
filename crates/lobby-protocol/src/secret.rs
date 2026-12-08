//! Secret newtypes: transparent on the wire, `***` in `Debug`, and zeroized on drop so no
//! derived `Debug` or freed heap block leaks credentials.

use std::fmt;

use serde::{Deserialize, Serialize, Serializer};
use zeroize::Zeroize as _;

use crate::ValueError;

macro_rules! opaque_secret {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn new(token: impl Into<String>) -> Self {
                Self(token.into())
            }

            pub fn expose(&self) -> &str {
                &self.0
            }
        }

        impl Drop for $name {
            fn drop(&mut self) {
                self.0.zeroize();
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(concat!(stringify!($name), "(***)"))
            }
        }
    };
}

opaque_secret!(
    /// Opaque bearer token (32 random bytes, base64url). Sent in `IDENTIFY` and `Authorization`.
    AccessToken
);
opaque_secret!(
    /// Opaque refresh token (32 random bytes, base64url), rotated on every refresh.
    RefreshToken
);
opaque_secret!(
    /// Proof this device checked a code for an email no Member uses: what choosing a name spends.
    /// 32 random bytes, base64url; ten minutes, once.
    JoinTicket
);
opaque_secret!(
    /// Proof that this device asked to join (32 random bytes, base64url): what Waiting for a
    /// Vouch checks with, and what turns into a session once a Member Vouches.
    WaitToken
);
opaque_secret!(
    /// Which request a Magic Code answers (32 random bytes, base64url). Only the device that
    /// asked holds it, so only it can spend that code's attempts.
    MagicChallenge
);
opaque_secret!(
    #[derive(Default)]
    SmtpPassword
);

/// Exactly 8 ASCII digits. A secret: `Debug` prints `***` and drop zeroizes the buffer.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct MagicCode(String);

impl MagicCode {
    pub const LEN: usize = 8;

    pub fn new(code: impl Into<String>) -> Result<Self, ValueError> {
        let mut raw = code.into();
        let trimmed = raw.trim();
        let valid = !trimmed.is_empty()
            && trimmed.chars().count() == Self::LEN
            && trimmed.bytes().all(|b| b.is_ascii_digit());
        if trimmed.is_empty() {
            raw.zeroize();
            return Err(ValueError::Invalid("code is required"));
        }
        if trimmed.chars().count() != Self::LEN {
            raw.zeroize();
            return Err(ValueError::Invalid("invalid code length"));
        }
        if !valid {
            raw.zeroize();
            return Err(ValueError::Invalid("code must contain only digits"));
        }
        if trimmed.len() == raw.len() {
            return Ok(Self(raw));
        }
        let code = trimmed.to_owned();
        raw.zeroize();
        Ok(Self(code))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl Drop for MagicCode {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl Serialize for MagicCode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl TryFrom<String> for MagicCode {
    type Error = ValueError;
    fn try_from(s: String) -> Result<Self, ValueError> {
        Self::new(s)
    }
}

impl fmt::Debug for MagicCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MagicCode(***)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_never_prints_the_secret() {
        assert_eq!(format!("{:?}", AccessToken::new("abc")), "AccessToken(***)");
        assert_eq!(
            format!("{:?}", RefreshToken::new("abc")),
            "RefreshToken(***)"
        );
        assert_eq!(format!("{:?}", JoinTicket::new("abc")), "JoinTicket(***)");
        assert_eq!(
            format!("{:?}", MagicCode::new("12345678").unwrap()),
            "MagicCode(***)"
        );
    }
}
