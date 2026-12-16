//! Who may come in: Magic Codes, the first Member of an empty Lobby (bootstrap), Ask to Join and
//! Waiting for a Vouch. [`standing`] decides where an email stands, for verify and join alike. Join
//! decides again in the transaction that spends its ticket, and any refusal drops the transaction,
//! so the ticket stays usable.

use std::time::Duration;

use lobby_protocol::{
    AccessRequestId, Email, JoinOutcome, JoinStatus, JoinTicket, MagicCode, RequestLabel, SignedIn,
    UnixMs, Username, VerifyOutcome, WaitToken,
};
use redb::WriteTransaction;
use tokio::time::Instant;
use tracing::{debug, info};

use super::{Domain, WriteError, Writer};
use crate::{
    client_ip::ClientIp,
    config::AuthConfig,
    db::{
        DbError,
        admission::{self, PendingCounts, WaitState},
        push, sessions, settings,
        users::{self, Profile},
    },
    limits::{CodeSend, Recipient},
    tokens::{self, Digest, Minted},
};

const TICKET_TTL: Duration = Duration::from_secs(10 * 60);
/// How long a wait token checks on a request to join. After that a new code shows where the request
/// stands and hands out a new one.
const WAIT_TTL: Duration = Duration::from_secs(30 * 24 * 3600);

/// A `POST /auth/join`, its session minted beforehand.
pub struct Join {
    pub ticket_hash: Digest,
    pub client: ClientIp,
    pub username: Username,
    pub minted: Minted,
}

/// A request for a Magic Code, its challenge minted beforehand.
pub struct CodeRequest {
    pub email: Email,
    pub client: ClientIp,
    pub challenge_hash: Digest,
    /// Printed in the mail, so a Member can tell which one answers their request.
    pub label: RequestLabel,
}

/// A challenge's Magic Code to check, its answers minted beforehand; at most one of them is
/// stored.
pub struct Verify {
    pub challenge_hash: Digest,
    pub code: MagicCode,
    pub minted: Minted,
    pub ticket: JoinTicket,
    pub ticket_hash: Digest,
}

#[derive(Debug)]
enum Standing {
    Member(Profile),
    /// Its Ask to Join waits for a Vouch, or was declined and the Decline still holds.
    Waiting(AccessRequestId),
    /// The bootstrap email of a Lobby that has never had a Member.
    CreateLobby,
    AskToJoin,
}

fn standing(
    tx: &WriteTransaction,
    auth: &AuthConfig,
    email: &Email,
) -> Result<Standing, WriteError> {
    if let Some(profile) = users::active_by_email(tx, email)? {
        return Ok(Standing::Member(profile));
    }
    if let Some(request) = admission::pending_for_email(tx, email)? {
        return Ok(Standing::Waiting(request));
    }
    if let Some(request) = admission::declined_for_email(tx, email)? {
        return Ok(Standing::Waiting(request));
    }
    if !users::any_user(tx)? {
        return if is_bootstrap(&auth.bootstrap_email, email) {
            Ok(Standing::CreateLobby)
        } else {
            Err(WriteError::NotSetUp)
        };
    }
    if !auth.join_requests_enabled {
        return Err(WriteError::Locked);
    }
    Ok(Standing::AskToJoin)
}

const MAX_PENDING_REQUESTS: i64 = 20;
pub const MAX_PENDING_PER_SITE: i64 = 5;
const MAX_PENDING_PER_MAILBOX: i64 = 2;

impl PendingCounts {
    fn full(&self) -> bool {
        self.total >= MAX_PENDING_REQUESTS
            || self.from_site >= MAX_PENDING_PER_SITE
            || self.for_mailbox >= MAX_PENDING_PER_MAILBOX
    }
}

fn is_bootstrap(configured: &str, email: &Email) -> bool {
    Email::parse(configured).is_ok_and(|b| &b == email)
}

fn new_code() -> MagicCode {
    let n: u32 = rand::random_range(0..100_000_000);
    MagicCode::new(format!("{n:08}")).expect("eight digits")
}

fn new_wait(
    tx: &WriteTransaction,
    request: &AccessRequestId,
    now: UnixMs,
) -> Result<WaitToken, DbError> {
    let (wait_token, wait_hash) = tokens::wait_token();
    let expires_at = now.saturating_add(WAIT_TTL);
    admission::insert_wait(tx, request, &wait_hash, expires_at, now)?;
    Ok(wait_token)
}

impl Domain {
    pub async fn issue_code(&self, r: CodeRequest) -> Result<(), WriteError> {
        self.run_at_front_door(move |w| {
            let CodeRequest {
                email,
                client,
                challenge_hash,
                label,
            } = r;
            let instant = Instant::now();
            let tx = w.db.write()?;
            let recipient = if users::active_by_email(&tx, &email)?.is_some()
                || (is_bootstrap(&w.cfg.auth.bootstrap_email, &email) && !users::any_user(&tx)?)
            {
                Recipient::Member
            } else {
                Recipient::Stranger
            };
            let send = match w.code_sends.try_acquire(&email, client, recipient, instant) {
                Ok(send) => send,
                Err(retry_at) => {
                    info!(
                        domain = email.domain(),
                        "magic code not sent: send cap reached"
                    );
                    let wait = retry_at.saturating_duration_since(instant);
                    return Err(WriteError::CodesCapped(wait));
                }
            };
            let now = UnixMs::now();
            let code = new_code();
            let hash = tokens::code_digest(&email, code.expose());
            let expires_at = now.saturating_add(w.cfg.auth.magic_code_ttl);
            admission::insert_code(&tx, &challenge_hash, &email, &hash, expires_at, now)?;
            tx.commit().map_err(DbError::from)?;
            match send {
                CodeSend::Mail => {
                    w.mailer.send_code(&email, &code, &label);
                    info!(domain = email.domain(), "magic code issued");
                }
                CodeSend::Withhold => info!(
                    domain = email.domain(),
                    "magic code not mailed: a shared send cap is reached"
                ),
            }
            Ok(())
        })
        .await
    }

    pub async fn verify_code(&self, v: Verify) -> Result<VerifyOutcome, WriteError> {
        self.run_at_front_door(move |w| verify(w, v)).await
    }
}

fn verify(w: &mut Writer, v: Verify) -> Result<VerifyOutcome, WriteError> {
    let Verify {
        challenge_hash,
        code,
        minted,
        ticket,
        ticket_hash,
    } = v;
    let now = UnixMs::now();
    let tx = w.db.write()?;
    let email = match check_code(&tx, &challenge_hash, &code, now) {
        Ok(email) => email,
        Err(e @ WriteError::NoLiveCode) => {
            // Unknown challenge: nothing was mutated, so skip the empty commit.
            debug!(error = %e, "magic code refused");
            return Err(e);
        }
        Err(e) => {
            // A counted attempt sticks.
            tx.commit().map_err(DbError::from)?;
            debug!(error = %e, "magic code refused");
            return Err(e);
        }
    };
    let ticket_expires = now.saturating_add(TICKET_TTL);
    let outcome = match standing(&tx, &w.cfg.auth, &email) {
        Err(e) => {
            // The code was right and is spent either way.
            tx.commit().map_err(DbError::from)?;
            info!(domain = email.domain(), error = %e, "verify: no way in");
            return Err(e);
        }
        Ok(Standing::Member(profile)) => {
            let session = sessions::create(&tx, &profile.id, &minted.pair(), now)?;
            tx.commit().map_err(DbError::from)?;
            info!(user = %profile.id, session = session.0, "signed in with a magic code");
            return Ok(VerifyOutcome::Session {
                session: SignedIn {
                    user: profile.user(),
                    tokens: minted.into_tokens(),
                },
            });
        }
        Ok(Standing::Waiting(request)) => VerifyOutcome::PendingApproval {
            wait_token: new_wait(&tx, &request, now)?,
        },
        Ok(Standing::CreateLobby) => {
            admission::insert_ticket(&tx, &email, &ticket_hash, ticket_expires, now)?;
            VerifyOutcome::CreateLobby { ticket }
        }
        Ok(Standing::AskToJoin) => {
            admission::insert_ticket(&tx, &email, &ticket_hash, ticket_expires, now)?;
            VerifyOutcome::AskToJoin { ticket }
        }
    };
    tx.commit().map_err(DbError::from)?;
    debug!(domain = email.domain(), ?outcome, "magic code verified");
    Ok(outcome)
}

fn name_free(tx: &WriteTransaction, username: &Username, email: &Email) -> Result<(), WriteError> {
    match users::taken(tx, username, email, None)? {
        Some(taken) => Err(taken.into()),
        None => Ok(()),
    }
}

impl Domain {
    pub async fn join(&self, j: Join) -> Result<JoinOutcome, WriteError> {
        self.run_at_front_door(move |w| {
            let Join {
                ticket_hash,
                client,
                username,
                minted,
            } = j;
            let now = UnixMs::now();
            let tx = w.db.write()?;
            let email = admission::consume_ticket(&tx, &ticket_hash, now)??;
            match standing(&tx, &w.cfg.auth, &email)? {
                Standing::Member(_) => Err(WriteError::EmailTaken),
                Standing::Waiting(request) => {
                    let wait_token = new_wait(&tx, &request, now)?;
                    tx.commit().map_err(DbError::from)?;
                    info!(request = %request.as_str(), domain = email.domain(),
                        "join: the request already waits");
                    Ok(JoinOutcome::PendingApproval { wait_token })
                }
                Standing::CreateLobby => {
                    name_free(&tx, &username, &email)?;
                    let profile = users::insert(&tx, &username, &email, now)?;
                    settings::set_first_owner(&tx, &profile.id, now)?;
                    let session = sessions::create(&tx, &profile.id, &minted.pair(), now)?;
                    tx.commit().map_err(DbError::from)?;
                    w.lobby.bootstrapped(profile.clone());
                    info!(user = %profile.id, session = session.0,
                        "the first Member joined (bootstrap)");
                    Ok(JoinOutcome::Session {
                        session: SignedIn {
                            user: profile.user(),
                            tokens: minted.into_tokens(),
                        },
                    })
                }
                Standing::AskToJoin => {
                    name_free(&tx, &username, &email)?;
                    let site = client.site_key().to_string();
                    let waiting = admission::pending_counts(&tx, &site, &email)?;
                    if waiting.full() {
                        info!(
                            domain = email.domain(),
                            "join refused: too many requests wait"
                        );
                        return Err(WriteError::TooManyRequests);
                    }
                    let request = admission::insert_request(&tx, &username, &email, &site, now)?;
                    let wait_token = new_wait(&tx, &request.id, now)?;
                    let push_enabled = w.lobby.has_capability(lobby_protocol::Capability::Push);
                    let subs = if push_enabled {
                        push::list_all_in_tx(&tx)?
                    } else {
                        Vec::new()
                    };
                    tx.commit().map_err(DbError::from)?;
                    info!(request = %request.id.as_str(), domain = email.domain(),
                        "access requested");
                    w.lobby.access_request_upserted(request);
                    if push_enabled {
                        let (instance_id, recipients) = w.lobby.push_context();
                        w.pusher
                            .notify_access_request(&instance_id, &recipients, subs);
                    }
                    Ok(JoinOutcome::PendingApproval { wait_token })
                }
            }
        })
        .await
    }

    pub async fn sign_in_after_vouch(
        &self,
        wait_hash: Digest,
        minted: Minted,
    ) -> Result<JoinStatus, WriteError> {
        self.run_at_front_door(move |w| {
            let now = UnixMs::now();
            let tx = w.db.write()?;
            let Some(WaitState::VouchedIn { user }) = admission::wait_state(&tx, &wait_hash, now)?
            else {
                return Err(WriteError::InvalidWait);
            };
            let Some(profile) = users::active_profile(&tx, &user)? else {
                return Err(WriteError::InvalidWait);
            };
            admission::use_wait(&tx, &wait_hash, now)?;
            let session = sessions::create(&tx, &profile.id, &minted.pair(), now)?;
            tx.commit().map_err(DbError::from)?;
            info!(user = %profile.id, session = session.0, "signed in after a Vouch");
            Ok(JoinStatus::Session {
                session: SignedIn {
                    user: profile.user(),
                    tokens: minted.into_tokens(),
                },
            })
        })
        .await
    }
}

fn check_code(
    tx: &WriteTransaction,
    challenge_hash: &Digest,
    code: &MagicCode,
    now: UnixMs,
) -> Result<Email, WriteError> {
    let Some(row) = admission::challenged_code(tx, challenge_hash)? else {
        return Err(WriteError::NoLiveCode);
    };
    if !admission::count_attempt(tx, challenge_hash)? {
        return Err(WriteError::TooManyAttempts);
    }
    let typed = tokens::code_digest(&row.email, code.expose());
    if !tokens::same_digest(&row.code_hash, &typed) {
        return Err(WriteError::InvalidCode);
    }
    if row.expires_at <= now {
        return Err(WriteError::CodeExpired);
    }
    admission::use_code(tx, challenge_hash, now)?;
    Ok(row.email)
}
