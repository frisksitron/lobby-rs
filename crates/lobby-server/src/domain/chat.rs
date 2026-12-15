//! Messages. The author must still be a Member and every attachment theirs, unclaimed and live.
//! Only its author edits or deletes a Message.

use lobby_protocol::{Ack, BlobId, Message, MessageId, Rid, ServerMsg, UnixMs, UserId};
use tracing::{debug, info};

use super::{Domain, WriteError, Writer};
use crate::{
    db::{
        DbError,
        messages::{self, Inserted, NotChanged, ReactionRefused, StoredMessage},
        push,
    },
    tiers::ConnId,
};

impl From<NotChanged> for WriteError {
    fn from(no: NotChanged) -> Self {
        match no {
            NotChanged::Missing => Self::MessageMissing,
            NotChanged::NotAuthor => Self::NotYourMessage,
            NotChanged::AuthorRemoved => Self::Removed,
        }
    }
}

impl From<ReactionRefused> for WriteError {
    fn from(no: ReactionRefused) -> Self {
        match no {
            ReactionRefused::Missing => Self::MessageMissing,
            ReactionRefused::AuthorRemoved => Self::Removed,
            ReactionRefused::TooManyReactions => Self::TooManyReactions,
        }
    }
}

fn publish_new_message(
    w: &Writer,
    tx: redb::WriteTransaction,
    stored: StoredMessage,
) -> Result<Message, WriteError> {
    let subs = push::list_all_in_tx(&tx)?;
    tx.commit().map_err(DbError::from)?;
    let message = stored.message.clone();
    let reply_author = message
        .reply_to
        .as_deref()
        .and_then(|r| r.author.as_ref())
        .map(|a| a.id.clone());
    w.lobby.reset_typing(&message.author.id);
    w.lobby.broadcast_chat_event(stored.into_event());
    let (instance_id, recipients) = w.lobby.push_context();
    w.pusher.notify_message(
        &instance_id,
        &message,
        reply_author.as_ref(),
        &recipients,
        subs,
    );
    Ok(message)
}

impl Domain {
    /// Stores the Message and broadcasts `CHAT_EVENT(Created)` to everyone, or replays the one
    /// stored under the same `nonce` to `conn` alone.
    pub async fn send_message(
        &self,
        author: UserId,
        conn: ConnId,
        nonce: Rid,
        content: String,
        attachments: Vec<BlobId>,
        reply_to: Option<MessageId>,
    ) -> Result<(), WriteError> {
        self.run(move |w| {
            let tx = w.db.write()?;
            let stored = messages::insert(
                &tx,
                &author,
                &content,
                nonce.as_str(),
                &attachments,
                reply_to,
                UnixMs::now(),
            )?;
            match stored {
                Inserted::New(stored) => {
                    let message = publish_new_message(w, tx, stored)?;
                    debug!(id = message.id.get(), "message stored");
                }
                Inserted::Duplicate(stored) => {
                    let id = stored.message.id.get();
                    info!(id, "duplicate nonce: replayed to the sender");
                    w.lobby
                        .reply_to(&author, conn, &ServerMsg::ChatEvent(stored.into_event()));
                }
                Inserted::Deleted => {
                    info!("duplicate nonce of a deleted Message: acknowledged");
                    w.lobby
                        .reply_to(&author, conn, &ServerMsg::Ack(Ack::new(nonce)));
                }
                Inserted::AttachmentsUnavailable => return Err(WriteError::AttachmentInvalid),
                Inserted::AuthorRemoved => return Err(WriteError::Removed),
                Inserted::ReplyMissing => return Err(WriteError::MessageMissing),
            }
            Ok(())
        })
        .await
    }

    /// REST variant of [`Domain::send_message`], returning `(message, created)` where `created` is
    /// `false` on an idempotent duplicate `nonce`.
    pub async fn send_message_rest(
        &self,
        author: UserId,
        nonce: Rid,
        content: String,
        attachments: Vec<BlobId>,
        reply_to: Option<MessageId>,
    ) -> Result<(Message, bool), WriteError> {
        self.run(move |w| {
            let tx = w.db.write()?;
            let stored = messages::insert(
                &tx,
                &author,
                &content,
                nonce.as_str(),
                &attachments,
                reply_to,
                UnixMs::now(),
            )?;
            match stored {
                Inserted::New(stored) => {
                    let message = publish_new_message(w, tx, stored)?;
                    debug!(id = message.id.get(), "message stored via REST");
                    Ok((message, true))
                }
                Inserted::Duplicate(stored) => Ok((stored.message, false)),
                Inserted::Deleted => Err(WriteError::MessageMissing),
                Inserted::AttachmentsUnavailable => Err(WriteError::AttachmentInvalid),
                Inserted::AuthorRemoved => Err(WriteError::Removed),
                Inserted::ReplyMissing => Err(WriteError::MessageMissing),
            }
        })
        .await
    }

    pub async fn set_reaction(
        &self,
        user: UserId,
        id: MessageId,
        emoji: String,
        active: bool,
    ) -> Result<(), WriteError> {
        self.run(move |w| {
            let tx = w.db.write()?;
            if let Some(ev) = messages::set_reaction(&tx, &user, id, &emoji, active)?? {
                tx.commit().map_err(DbError::from)?;
                w.lobby.broadcast_chat_event(ev);
                debug!(id = id.get(), %emoji, active, "reaction updated");
            }
            Ok(())
        })
        .await
    }

    pub async fn edit_message(
        &self,
        author: UserId,
        id: MessageId,
        content: String,
    ) -> Result<(), WriteError> {
        self.run(move |w| {
            let tx = w.db.write()?;
            let ev = messages::edit(&tx, &author, id, &content, UnixMs::now())??;
            tx.commit().map_err(DbError::from)?;
            w.lobby.broadcast_chat_event(ev);
            debug!(id = id.get(), "message edited");
            Ok(())
        })
        .await
    }

    /// Deletes the Message and its attachments and broadcasts `CHAT_EVENT(Deleted)` to everyone.
    /// The attachments' files go after the commit.
    pub async fn delete_message(&self, author: UserId, id: MessageId) -> Result<(), WriteError> {
        self.run(move |w| {
            let tx = w.db.write()?;
            let deleted = messages::delete(&tx, &author, id, UnixMs::now())??;
            tx.commit().map_err(DbError::from)?;
            for f in deleted.files {
                w.blobs.discard(f);
            }
            w.lobby.broadcast_chat_event(deleted.event);
            debug!(id = id.get(), "message deleted");
            Ok(())
        })
        .await
    }
}
