//! Messages. The author must still be a Member and every attachment theirs, unclaimed and live.
//! Only its author edits or deletes a Message.

use lobby_protocol::{BlobId, Message, MessageId, SendNonce, UnixMs, UserId};
use tracing::debug;

use super::{Domain, WriteError, Writer};
use crate::db::{
    DbError,
    messages::{self, Inserted, NotChanged, ReactionRefused, StoredMessage},
    push,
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
    let push_enabled = w.lobby.has_capability(lobby_protocol::Capability::Push);
    let subs = if push_enabled {
        push::list_all_in_tx(&tx)?
    } else {
        Vec::new()
    };
    tx.commit().map_err(DbError::from)?;
    let message = stored.message.clone();
    let reply_author = message
        .reply_to
        .as_deref()
        .and_then(|r| r.author.as_ref())
        .map(|a| a.id.clone());
    w.lobby.reset_typing(&message.author.id);
    w.lobby.broadcast_chat_event(stored.into_event());
    if push_enabled {
        let (instance_id, recipients) = w.lobby.push_context();
        w.pusher.notify_message(
            &instance_id,
            &message,
            reply_author.as_ref(),
            &recipients,
            subs,
        );
    }
    Ok(message)
}

impl Domain {
    /// Stores the Message and broadcasts `event: chat` (`created`) to everyone, returning
    /// `(message, created)` where `created` is `false` on an idempotent duplicate `nonce`.
    pub async fn send_message_rest(
        &self,
        author: UserId,
        nonce: SendNonce,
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
