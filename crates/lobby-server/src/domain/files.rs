//! Files and their rows: chat attachments, avatars and the Lobby's icon.

use std::{sync::Arc, time::Duration};

use axum::{BoxError, body::Bytes};
use futures_util::Stream;
use lobby_protocol::{Attachment, BlobId, LobbyInfo, UnixMs, User, UserId};
use redb::WriteTransaction;
use tokio::sync::Semaphore;
use tracing::info;

use super::{Domain, WriteError};
use crate::{
    blobs::{BlobError, BlobFiles, BlobKind, BlobStore, StoredBlob, StoredPreview},
    db::{
        DbError,
        blobs::{self, NewBlob},
        settings, users,
    },
};

/// An upload nobody attaches to a Message is deleted after this.
pub const UNCLAIMED_TTL: Duration = Duration::from_secs(24 * 3600);

/// Files on disk that no row names yet.
pub struct Staged {
    blobs: BlobStore,
    blob: StoredBlob,
    preview: Option<StoredPreview>,
    kept: bool,
}

impl Staged {
    pub async fn upload<S, E>(
        blobs: &BlobStore,
        cpu: &Arc<Semaphore>,
        kind: BlobKind,
        name: Option<&str>,
        body: S,
    ) -> Result<Staged, BlobError>
    where
        S: Stream<Item = Result<Bytes, E>> + Unpin,
        E: Into<BoxError>,
    {
        let mut upload = Staged::new(blobs, blobs.save(kind, name, body).await?);
        if kind != BlobKind::ChatAttachment {
            return Ok(Staged::new(blobs, blobs.banner(cpu, &upload.blob).await?));
        }
        upload.preview = blobs.make_preview(cpu, &upload.blob).await;
        Ok(upload)
    }

    fn new(blobs: &BlobStore, blob: StoredBlob) -> Staged {
        Staged {
            blobs: blobs.clone(),
            blob,
            preview: None,
            kept: false,
        }
    }

    fn keep(mut self) {
        self.kept = true;
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if !self.kept {
            self.blobs.discard(self.blob.files(self.preview.as_ref()));
        }
    }
}

impl Domain {
    pub async fn store_upload(&self, by: UserId, staged: Staged) -> Result<Attachment, WriteError> {
        self.run(move |w| {
            let now = UnixMs::now();
            let tx = w.db.write()?;
            let attachment = blobs::insert(
                &tx,
                NewBlob {
                    stored: &staged.blob,
                    preview: staged.preview.as_ref(),
                    uploaded_by: &by,
                    now,
                    expires_at: Some(now.saturating_add(UNCLAIMED_TTL)),
                },
            )?;
            tx.commit().map_err(DbError::from)?;
            staged.keep();
            Ok(attachment)
        })
        .await
    }

    pub async fn set_avatar(&self, me: UserId, new: Option<Staged>) -> Result<User, WriteError> {
        self.run(move |w| {
            let now = UnixMs::now();
            let tx = w.db.write()?;
            let Some(profile) = users::active_profile(&tx, &me)? else {
                return Err(WriteError::Removed);
            };
            let mut user = profile.user();
            let default_avatar = settings::default_avatar(&tx)?;
            let id = new
                .as_ref()
                .map(|n| n.blob.id.clone())
                .or_else(|| default_avatar.clone());
            if id == profile.avatar {
                return Ok(user);
            }
            if let Some(new) = &new {
                insert_row(&tx, new, &me, now)?;
            }
            users::set_avatar(&tx, &me, id.as_ref(), now)?;
            let old = if profile.avatar != default_avatar {
                delete_row(&tx, profile.avatar.as_ref())?
            } else {
                None
            };
            tx.commit().map_err(DbError::from)?;
            let custom = new.is_some();
            settle(&w.blobs, new, old);
            w.lobby.avatar_changed(&me, id.clone());
            info!(user = %me, custom, "avatar changed");
            user.avatar = id;
            Ok(user)
        })
        .await
    }

    pub async fn set_icon(&self, me: UserId, new: Option<Staged>) -> Result<LobbyInfo, WriteError> {
        self.run(move |w| {
            let now = UnixMs::now();
            let tx = w.db.write()?;
            if users::active_profile(&tx, &me)?.is_none() {
                return Err(WriteError::Removed);
            }
            let current = settings::icon(&tx)?;
            if new.is_none() && current.is_none() {
                return Ok(w.lobby.info());
            }
            if let Some(new) = &new {
                insert_row(&tx, new, &me, now)?;
            }
            let id = new.as_ref().map(|n| n.blob.id.clone());
            settings::set_icon(&tx, id.as_ref(), now)?;
            let old = delete_row(&tx, current.as_ref())?;
            tx.commit().map_err(DbError::from)?;
            settle(&w.blobs, new, old);
            let lobby = w.lobby.icon_changed(id.clone());
            info!(user = %me, set = id.is_some(), "Lobby icon changed");
            Ok(lobby)
        })
        .await
    }
}

fn settle(blobs: &BlobStore, new: Option<Staged>, old: Option<BlobFiles>) {
    if let Some(new) = new {
        new.keep();
    }
    if let Some(old) = old {
        blobs.discard(old);
    }
}

fn insert_row(
    tx: &WriteTransaction,
    staged: &Staged,
    by: &UserId,
    now: UnixMs,
) -> Result<(), WriteError> {
    blobs::insert(
        tx,
        NewBlob {
            stored: &staged.blob,
            preview: None,
            uploaded_by: by,
            now,
            expires_at: None,
        },
    )?;
    Ok(())
}

fn delete_row(
    tx: &WriteTransaction,
    old: Option<&BlobId>,
) -> Result<Option<BlobFiles>, WriteError> {
    match old {
        Some(id) => Ok(blobs::delete(tx, id)?),
        None => Ok(None),
    }
}
