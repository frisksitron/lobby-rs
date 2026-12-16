//! Maps `VoiceRefusal` to the REST `ApiError` envelope in one place.

use axum::http::StatusCode;
use lobby_protocol::ErrorCode;
use tokio::time::Instant;

use crate::{error::ApiError, voice::VoiceRefusal};

pub(crate) fn voice_api_error(refusal: VoiceRefusal, now: Instant) -> ApiError {
    let code = match refusal {
        VoiceRefusal::JoinCooldown(_) => ErrorCode::VoiceJoinCooldown,
        VoiceRefusal::AlreadyInVoice | VoiceRefusal::NotConnected => {
            ErrorCode::VoiceStateInvalidTransition
        }
        VoiceRefusal::VoiceFull | VoiceRefusal::ShareLimit => ErrorCode::LimitReached,
        VoiceRefusal::UnmuteCooldown(_) => ErrorCode::VoiceStateCooldown,
        VoiceRefusal::StaleAnswer | VoiceRefusal::RestartInvalid => {
            ErrorCode::VoiceNegotiationInvalidState
        }
        VoiceRefusal::NotInVoice => ErrorCode::NotInVoice,
        VoiceRefusal::ShareNotAvailable => ErrorCode::NotFound,
        VoiceRefusal::WatchSelf => ErrorCode::InvalidRequest,
    };
    let status = match refusal {
        VoiceRefusal::JoinCooldown(_) | VoiceRefusal::UnmuteCooldown(_) => {
            StatusCode::TOO_MANY_REQUESTS
        }
        VoiceRefusal::AlreadyInVoice
        | VoiceRefusal::NotConnected
        | VoiceRefusal::StaleAnswer
        | VoiceRefusal::RestartInvalid => StatusCode::CONFLICT,
        VoiceRefusal::ShareNotAvailable => StatusCode::NOT_FOUND,
        VoiceRefusal::WatchSelf | VoiceRefusal::NotInVoice => StatusCode::BAD_REQUEST,
        VoiceRefusal::VoiceFull | VoiceRefusal::ShareLimit => StatusCode::SERVICE_UNAVAILABLE,
    };
    let mut err = ApiError::new(status, code, refusal.to_string());
    err.retry_after = refusal
        .retry_at()
        .map(|at| at.saturating_duration_since(now));
    err
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// Each refusal's code, and whether it says when to try again.
    #[test]
    fn every_voice_refusal_has_its_code_and_a_cooldown_says_when_it_ends() {
        let now = Instant::now();
        let ends = now + Duration::from_secs(15);
        let table = [
            (
                VoiceRefusal::JoinCooldown(ends),
                ErrorCode::VoiceJoinCooldown,
            ),
            (
                VoiceRefusal::UnmuteCooldown(ends),
                ErrorCode::VoiceStateCooldown,
            ),
            (
                VoiceRefusal::AlreadyInVoice,
                ErrorCode::VoiceStateInvalidTransition,
            ),
            (
                VoiceRefusal::NotConnected,
                ErrorCode::VoiceStateInvalidTransition,
            ),
            (VoiceRefusal::VoiceFull, ErrorCode::LimitReached),
            (VoiceRefusal::ShareLimit, ErrorCode::LimitReached),
            (
                VoiceRefusal::StaleAnswer,
                ErrorCode::VoiceNegotiationInvalidState,
            ),
            (
                VoiceRefusal::RestartInvalid,
                ErrorCode::VoiceNegotiationInvalidState,
            ),
            (VoiceRefusal::NotInVoice, ErrorCode::NotInVoice),
            (VoiceRefusal::ShareNotAvailable, ErrorCode::NotFound),
            (VoiceRefusal::WatchSelf, ErrorCode::InvalidRequest),
        ];
        for (refusal, code) in table {
            let err = voice_api_error(refusal, now);
            assert_eq!(err.code, code, "{refusal:?}");
            assert_eq!(err.message, refusal.to_string(), "{refusal:?}");
            let cooldown = matches!(
                refusal,
                VoiceRefusal::JoinCooldown(_) | VoiceRefusal::UnmuteCooldown(_)
            );
            assert_eq!(
                err.retry_after,
                cooldown.then_some(Duration::from_secs(15)),
                "{refusal:?}"
            );
        }
    }
}
