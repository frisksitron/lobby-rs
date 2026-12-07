//! CBOR serialization and typed `redb` table helpers. Never panics on corrupt bytes: every
//! decode failure returns [`DbError::Corrupt`].

use std::marker::PhantomData;

use redb::{
    Key, ReadOnlyTable, ReadTransaction, ReadableTable, ReadableTableMetadata as _, Table,
    TableDefinition, WriteTransaction,
};
use serde::{Serialize, de::DeserializeOwned};

use super::DbError;

/// Shared read surface across `redb`'s two transaction types (`ReadTransaction` and
/// `WriteTransaction`) so read helpers are written once instead of in `*_read` pairs.
pub trait ReadTx {
    type Table<'txn, K: Key + 'static>: ReadableTable<K, &'static [u8]>
    where
        Self: 'txn;

    fn open_raw<K: Key + 'static>(
        &self,
        def: TableDefinition<'static, K, &'static [u8]>,
    ) -> Result<Self::Table<'_, K>, DbError>;
}

impl ReadTx for ReadTransaction {
    type Table<'txn, K: Key + 'static> = ReadOnlyTable<K, &'static [u8]>;

    fn open_raw<K: Key + 'static>(
        &self,
        def: TableDefinition<'static, K, &'static [u8]>,
    ) -> Result<Self::Table<'_, K>, DbError> {
        Ok(self.open_table(def)?)
    }
}

impl ReadTx for WriteTransaction {
    type Table<'txn, K: Key + 'static> = Table<'txn, K, &'static [u8]>;

    fn open_raw<K: Key + 'static>(
        &self,
        def: TableDefinition<'static, K, &'static [u8]>,
    ) -> Result<Self::Table<'_, K>, DbError> {
        Ok(self.open_table(def)?)
    }
}

pub fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>, DbError> {
    let mut buf = Vec::new();
    ciborium::into_writer(value, &mut buf)
        .map_err(|e| DbError::Storage(format!("cbor encode: {e}")))?;
    Ok(buf)
}

pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, DbError> {
    ciborium::from_reader(bytes).map_err(|e| DbError::Corrupt(e.to_string()))
}

/// Compile-time typed view over a `redb` table storing CBOR-encoded values in `&[u8]`.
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

    pub fn open_read(
        self,
        tx: &ReadTransaction,
    ) -> Result<ReadOnlyTable<K, &'static [u8]>, DbError> {
        Ok(tx.open_table(self.def)?)
    }

    pub fn open_write<'txn>(
        self,
        tx: &'txn WriteTransaction,
    ) -> Result<Table<'txn, K, &'static [u8]>, DbError> {
        Ok(tx.open_table(self.def)?)
    }
    pub fn is_empty(self, tx: &impl ReadTx) -> Result<bool, DbError> {
        let table = tx.open_raw(self.def)?;
        Ok(table.is_empty()?)
    }
}

impl<K: Key + 'static, V: DeserializeOwned> TypedTable<K, V> {
    pub fn get<'a>(
        self,
        tx: &impl ReadTx,
        key: impl std::borrow::Borrow<K::SelfType<'a>>,
    ) -> Result<Option<V>, DbError> {
        let table = tx.open_raw(self.def)?;
        self.get_in(&table, key)
    }

    pub fn get_read<'a>(
        self,
        tx: &ReadTransaction,
        key: impl std::borrow::Borrow<K::SelfType<'a>>,
    ) -> Result<Option<V>, DbError> {
        self.get(tx, key)
    }

    pub fn get_in<'a>(
        self,
        table: &impl ReadableTable<K, &'static [u8]>,
        key: impl std::borrow::Borrow<K::SelfType<'a>>,
    ) -> Result<Option<V>, DbError> {
        let Some(guard) = table.get(key)? else {
            return Ok(None);
        };
        Ok(Some(decode(guard.value())?))
    }
}

impl<K: Key + 'static, V: Serialize + DeserializeOwned> TypedTable<K, V> {
    pub fn insert_in<'a>(
        self,
        table: &mut Table<'_, K, &'static [u8]>,
        key: impl std::borrow::Borrow<K::SelfType<'a>>,
        value: &V,
    ) -> Result<(), DbError> {
        let bytes = encode(value)?;
        table.insert(key, bytes.as_slice())?;
        Ok(())
    }

    pub fn remove_in<'a>(
        self,
        table: &mut Table<'_, K, &'static [u8]>,
        key: impl std::borrow::Borrow<K::SelfType<'a>>,
    ) -> Result<Option<V>, DbError> {
        let Some(guard) = table.remove(key)? else {
            return Ok(None);
        };
        Ok(Some(decode(guard.value())?))
    }
}

/// Serializes `[u8; 32]` as a CBOR byte string rather than a 32-element integer array.
pub mod bytes32 {
    use serde::{Deserializer, Serializer, de};

    pub fn serialize<S: Serializer>(val: &[u8; 32], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(val)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[u8; 32], D::Error> {
        struct Visitor;
        impl de::Visitor<'_> for Visitor {
            type Value = [u8; 32];
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a 32-byte digest")
            }
            fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<Self::Value, E> {
                v.try_into()
                    .map_err(|_| E::invalid_length(v.len(), &"32 bytes"))
            }
        }
        d.deserialize_bytes(Visitor)
    }
}

/// Serializes `Option<[u8; 32]>` as a CBOR byte string or null.
pub mod opt_bytes32 {
    use serde::{Deserializer, Serializer, de};

    pub fn serialize<S: Serializer>(val: &Option<[u8; 32]>, s: S) -> Result<S::Ok, S::Error> {
        match val {
            Some(b) => s.serialize_bytes(b),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<[u8; 32]>, D::Error> {
        struct Visitor;
        impl<'de> de::Visitor<'de> for Visitor {
            type Value = Option<[u8; 32]>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an optional 32-byte digest")
            }
            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_some<D2: Deserializer<'de>>(self, d: D2) -> Result<Self::Value, D2::Error> {
                super::bytes32::deserialize(d).map(Some)
            }
            fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<Self::Value, E> {
                let arr: [u8; 32] = v
                    .try_into()
                    .map_err(|_| E::invalid_length(v.len(), &"32 bytes"))?;
                Ok(Some(arr))
            }
        }
        d.deserialize_option(Visitor)
    }
}
