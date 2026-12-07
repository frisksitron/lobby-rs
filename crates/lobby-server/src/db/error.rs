#[derive(Debug, thiserror::Error)]
pub enum DbError {
    /// A unique constraint failed; the message names what collided.
    #[error("constraint failed: {0}")]
    Conflict(String),
    /// A stored value that our own types reject: a bug or a corrupt database.
    #[error("unexpected stored value: {0}")]
    Corrupt(String),
    #[error("storage error: {0}")]
    Storage(String),
}

impl From<redb::StorageError> for DbError {
    fn from(e: redb::StorageError) -> Self {
        match e {
            redb::StorageError::Corrupted(msg) => Self::Corrupt(msg),
            other => Self::Storage(other.to_string()),
        }
    }
}

impl From<redb::TransactionError> for DbError {
    fn from(e: redb::TransactionError) -> Self {
        match e {
            redb::TransactionError::Storage(s) => s.into(),
            other => Self::Storage(other.to_string()),
        }
    }
}

impl From<redb::TableError> for DbError {
    fn from(e: redb::TableError) -> Self {
        match e {
            redb::TableError::Storage(s) => s.into(),
            other => Self::Storage(other.to_string()),
        }
    }
}

impl From<redb::CommitError> for DbError {
    fn from(e: redb::CommitError) -> Self {
        match e {
            redb::CommitError::Storage(s) => s.into(),
            other => Self::Storage(other.to_string()),
        }
    }
}
