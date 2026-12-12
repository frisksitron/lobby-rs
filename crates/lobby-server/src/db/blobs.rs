//! `blobs` rows only: the files are `crate::blobs`.

use std::collections::HashSet;

use lobby_protocol::{Attachment, BlobId, MessageId, Preview, UnixMs, UserId};
use redb::{ReadableTable as _, WriteTransaction};

use super::{
    Db, DbError, codec,
    schema::{BLOBS, BLOBS_BY_PATH, BlobRow, StoredPreviewRow},
};
use crate::blobs::{BlobFiles, BlobKind, StoragePath, StoredBlob, StoredPreview};

pub const BATCH: usize = 500;

/// A new blob row: unclaimed with an expiry for chat attachments, neither for avatars and icons.
pub struct NewBlob<'a> {
    pub stored: &'a StoredBlob,
    pub preview: Option<&'a StoredPreview>,
    pub uploaded_by: &'a UserId,
    pub now: UnixMs,
    pub expires_at: Option<UnixMs>,
}

pub fn insert(tx: &WriteTransaction, b: NewBlob<'_>) -> Result<Attachment, DbError> {
    let row = BlobRow {
        id: b.stored.id.clone(),
        kind: b.stored.kind,
        storage_path: b.stored.path.as_str().to_owned(),
        mime_type: b.stored.mime.mime().to_owned(),
        size_bytes: b.stored.size,
        original_name: b.stored.name.clone(),
        uploaded_by: b.uploaded_by.clone(),
        message_id: None,
        preview: b.preview.map(|p| StoredPreviewRow {
            path: p.path.as_str().to_owned(),
            width: p.size.width,
            height: p.size.height,
        }),
        expires_at: b.expires_at,
        created_at: b.now,
    };
    {
        let mut blobs = BLOBS.open_write(tx)?;
        BLOBS.insert_in(&mut blobs, row.id.as_str(), &row)?;
    }
    {
        let mut by_path = tx.open_table(BLOBS_BY_PATH)?;
        by_path.insert(row.storage_path.as_str(), row.id.as_str())?;
        if let Some(preview) = &row.preview {
            by_path.insert(preview.path.as_str(), row.id.as_str())?;
        }
    }
    Ok(row_to_attachment(&row))
}

pub fn row_to_attachment(r: &BlobRow) -> Attachment {
    let preview = r.preview.as_ref().map(|p| Preview {
        width: p.width,
        height: p.height,
    });
    Attachment {
        id: r.id.clone(),
        name: r.original_name.clone(),
        mime_type: r.mime_type.clone(),
        size: r.size_bytes,
        preview,
    }
}

/// Looks up a blob's storage path inside a read or write transaction.
pub fn path_for(tx: &impl codec::ReadTx, id: &BlobId) -> Result<Option<StoragePath>, DbError> {
    let Some(row) = BLOBS.get(tx, id.as_str())? else {
        return Ok(None);
    };
    Ok(Some(stored_path(&row.storage_path)?))
}

/// Removes a blob row and its path index entries, returning the storage paths for the caller to
/// delete after the commit succeeds.
pub fn delete(tx: &WriteTransaction, id: &BlobId) -> Result<Option<BlobFiles>, DbError> {
    let row = {
        let mut blobs = BLOBS.open_write(tx)?;
        BLOBS.remove_in(&mut blobs, id.as_str())?
    };
    let Some(row) = row else {
        return Ok(None);
    };
    {
        let mut by_path = tx.open_table(BLOBS_BY_PATH)?;
        by_path.remove(row.storage_path.as_str())?;
        if let Some(preview) = &row.preview {
            by_path.remove(preview.path.as_str())?;
        }
    }
    Ok(Some(BlobFiles {
        blob: stored_path(&row.storage_path)?,
        preview: row
            .preview
            .as_ref()
            .map(|p| stored_path(&p.path))
            .transpose()?,
    }))
}

/// Inside `messages::insert`'s transaction: claims every id for `message_id`. `Ok(true)` iff each
/// one was claimable: this author's, unclaimed, not expired.
pub fn claim(
    tx: &WriteTransaction,
    message_id: MessageId,
    ids: &[BlobId],
    author: &UserId,
    now: UnixMs,
) -> Result<bool, DbError> {
    let mut blobs = BLOBS.open_write(tx)?;
    let mut rows = Vec::with_capacity(ids.len());
    for id in ids {
        let Some(row) = BLOBS.get_in(&blobs, id.as_str())? else {
            return Ok(false);
        };
        let valid = row.kind == BlobKind::ChatAttachment
            && &row.uploaded_by == author
            && row.message_id.is_none()
            && row.expires_at.is_none_or(|exp| exp > now);
        if !valid {
            return Ok(false);
        }
        rows.push(row);
    }
    for mut row in rows {
        row.message_id = Some(message_id);
        row.expires_at = None;
        BLOBS.insert_in(&mut blobs, row.id.as_str(), &row)?;
    }
    Ok(true)
}

/// What `/media` needs. Any existing row is served, claimed or not: the id is the capability.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaRow {
    pub path: StoragePath,
    pub preview: Option<StoragePath>,
    pub mime: String,
    pub name: String,
}

fn stored_path(s: &str) -> Result<StoragePath, DbError> {
    StoragePath::parse(s).map_err(|e| DbError::Corrupt(e.to_string()))
}

pub fn media(db: &Db, id: &BlobId) -> Result<Option<MediaRow>, DbError> {
    let tx = db.read()?;
    let Some(r) = BLOBS.get_read(&tx, id.as_str())? else {
        return Ok(None);
    };
    Ok(Some(MediaRow {
        path: stored_path(&r.storage_path)?,
        preview: r
            .preview
            .as_ref()
            .map(|p| stored_path(&p.path))
            .transpose()?,
        mime: r.mime_type,
        name: r.original_name,
    }))
}

/// One batch: deletes up to 500 expired unclaimed rows and returns their files, which the caller
/// deletes after the commit.
pub fn take_expired(tx: &WriteTransaction, now: UnixMs) -> Result<Vec<BlobFiles>, DbError> {
    let expired: Vec<BlobId> = {
        let blobs = BLOBS.open_write(tx)?;
        let mut ids = Vec::new();
        for entry in blobs.iter()? {
            let (_, v) = entry?;
            let row: BlobRow = codec::decode(v.value())?;
            if row.message_id.is_none() && row.expires_at.is_some_and(|exp| exp < now) {
                ids.push(row.id);
                if ids.len() >= BATCH {
                    break;
                }
            }
        }
        ids
    };
    let mut files = Vec::with_capacity(expired.len());
    for id in &expired {
        if let Some(f) = delete(tx, id)? {
            files.push(f);
        }
    }
    Ok(files)
}

/// Inside the transaction that deletes a Message: removes its attachment rows and returns their
/// files for the caller to discard after commit.
pub fn take_of_message(tx: &WriteTransaction, ids: &[BlobId]) -> Result<Vec<BlobFiles>, DbError> {
    let mut files = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(f) = delete(tx, id)? {
            files.push(f);
        }
    }
    Ok(files)
}

#[cfg(feature = "test-support")]
pub fn expire_for_test(tx: &WriteTransaction, id: &str) -> Result<(), DbError> {
    let mut table = BLOBS.open_write(tx)?;
    let mut row = BLOBS
        .get_in(&table, id)?
        .ok_or_else(|| DbError::Corrupt(format!("missing blob {id}")))?;
    row.expires_at = Some(UnixMs(1));
    BLOBS.insert_in(&mut table, id, &row)
}

/// The orphan sweep's question: which of these root-relative paths does a row name, as its file
/// or its preview?
pub fn known_paths(db: &Db, rels: &[String]) -> Result<HashSet<String>, DbError> {
    let tx = db.read()?;
    let by_path = tx.open_table(BLOBS_BY_PATH)?;
    let mut known = HashSet::new();
    for rel in rels {
        if by_path.get(rel.as_str())?.is_some() {
            known.insert(rel.clone());
        }
    }
    Ok(known)
}
