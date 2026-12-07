//! CBOR serialization and typed `redb` table helpers for `lobby-client`. Never panics on corrupt
//! bytes: CBOR decode failures stay distinct from storage IO errors so callers only evict caches
//! or move corrupt files aside on actual corruption.

use std::{io, marker::PhantomData};

use redb::{
    Key, ReadOnlyTable, ReadTransaction, ReadableTable, Table, TableDefinition, WriteTransaction,
};
use serde::{Serialize, de::DeserializeOwned};

use crate::PersistError;

/// Internal error keeping CBOR decode corruption distinct from storage IO failures.
#[derive(Debug)]
pub(super) enum StoreErr {
    Decode(String),
    Read(io::Error),
    Write(io::Error),
}

impl From<StoreErr> for PersistError {
    fn from(err: StoreErr) -> Self {
        match err {
            StoreErr::Decode(msg) => PersistError::Read(io::Error::other(msg)),
            StoreErr::Read(e) => PersistError::Read(e),
            StoreErr::Write(e) => PersistError::Write(e),
        }
    }
}

pub(super) fn io_err(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

pub(super) fn read_err(e: impl std::fmt::Display) -> StoreErr {
    StoreErr::Read(io_err(e))
}

pub(super) fn write_err(e: impl std::fmt::Display) -> StoreErr {
    StoreErr::Write(io_err(e))
}

pub(super) fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>, StoreErr> {
    let mut buf = Vec::new();
    ciborium::into_writer(value, &mut buf).map_err(write_err)?;
    Ok(buf)
}

pub(super) fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, StoreErr> {
    ciborium::from_reader(bytes).map_err(|e| StoreErr::Decode(e.to_string()))
}

pub struct TypedTable<K: Key + 'static, V> {
    def: TableDefinition<'static, K, &'static [u8]>,
    _value: PhantomData<fn() -> V>,
}

impl<K: Key + 'static, V> Copy for TypedTable<K, V> {}
impl<K: Key + 'static, V> Clone for TypedTable<K, V> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K: Key + 'static, V> TypedTable<K, V> {
    pub const fn new(name: &'static str) -> Self {
        Self {
            def: TableDefinition::new(name),
            _value: PhantomData,
        }
    }

    pub(super) fn open_read(
        self,
        tx: &ReadTransaction,
    ) -> Result<ReadOnlyTable<K, &'static [u8]>, StoreErr> {
        tx.open_table(self.def).map_err(read_err)
    }

    pub(super) fn open_write<'txn>(
        self,
        tx: &'txn WriteTransaction,
    ) -> Result<Table<'txn, K, &'static [u8]>, StoreErr> {
        tx.open_table(self.def).map_err(write_err)
    }
}

impl<K: Key + 'static, V: DeserializeOwned> TypedTable<K, V> {
    pub(super) fn get_read<'a>(
        self,
        tx: &ReadTransaction,
        key: impl std::borrow::Borrow<K::SelfType<'a>>,
    ) -> Result<Option<V>, StoreErr> {
        let table = self.open_read(tx)?;
        let Some(guard) = table.get(key).map_err(read_err)? else {
            return Ok(None);
        };
        Ok(Some(decode(guard.value())?))
    }

    pub(super) fn get_in<'a>(
        self,
        table: &impl ReadableTable<K, &'static [u8]>,
        key: impl std::borrow::Borrow<K::SelfType<'a>>,
    ) -> Result<Option<V>, StoreErr> {
        let Some(guard) = table.get(key).map_err(read_err)? else {
            return Ok(None);
        };
        Ok(Some(decode(guard.value())?))
    }
}

impl<K: Key + 'static, V: Serialize + DeserializeOwned> TypedTable<K, V> {
    pub(super) fn insert_in<'a>(
        self,
        table: &mut Table<'_, K, &'static [u8]>,
        key: impl std::borrow::Borrow<K::SelfType<'a>>,
        value: &V,
    ) -> Result<(), StoreErr> {
        let bytes = encode(value)?;
        table.insert(key, bytes.as_slice()).map_err(write_err)?;
        Ok(())
    }
}
