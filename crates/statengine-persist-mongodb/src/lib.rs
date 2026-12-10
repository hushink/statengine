//! MongoDB-backed snapshot persistence for `statengine`.
//!
//! [`MongoPersister`] stores each machine snapshot as a JSON binary in a MongoDB
//! collection and implements the core [`statengine_core::Persister`] contract
//! with optimistic revisions. Revisions are enforced with a conditional
//! `update_one`; the initial insert relies on the `_id` unique index to detect
//! races.

use core::fmt;
use core::hash::Hash;
use core::marker::PhantomData;

use mongodb::bson::spec::BinarySubtype;
use mongodb::bson::{Binary, Document, doc};
use mongodb::sync::{Client, Collection};
use serde::Serialize;
use serde::de::DeserializeOwned;
use statengine_core::{Event, MachineId, MachineSnapshot, PersistError, Persister};

type PersistTypes<Ctx, S, E> = fn() -> (Ctx, S, E);

/// A MongoDB-backed snapshot persister.
///
/// The connection URL must include a database name; the default collection is
/// `statengine_snapshots`. Collections are created lazily on first insert.
pub struct MongoPersister<Ctx: 'static, S: 'static, E: Event> {
    collection: Collection<Document>,
    _marker: PhantomData<PersistTypes<Ctx, S, E>>,
}

impl<Ctx: 'static, S: 'static, E: Event> MongoPersister<Ctx, S, E> {
    /// Connects to `url` and uses the default `statengine_snapshots` collection.
    pub fn connect(url: &str) -> Result<Self, PersistError> {
        Self::with_collection(url, "statengine_snapshots")
    }

    /// Connects to `url` and uses a custom collection.
    pub fn with_collection(url: &str, collection: impl Into<String>) -> Result<Self, PersistError> {
        let collection = collection.into();
        if collection.is_empty()
            || !collection
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '_')
        {
            return Err(PersistError::backend(
                "collection name must contain only ASCII letters, digits, and `_`",
            ));
        }

        let client = Client::with_uri_str(url).map_err(backend)?;
        let database = client
            .default_database()
            .ok_or_else(|| PersistError::backend("MongoDB URL must include a database name"))?;

        Ok(Self {
            collection: database.collection(&collection),
            _marker: PhantomData,
        })
    }
}

impl<Ctx, S, E> Persister<Ctx, S, E> for MongoPersister<Ctx, S, E>
where
    Ctx: Send + Serialize + DeserializeOwned + 'static,
    S: Clone + Eq + Hash + Send + Sync + Serialize + DeserializeOwned + 'static,
    E: Event + Serialize + DeserializeOwned,
{
    fn save(
        &mut self,
        id: &MachineId,
        expected_revision: u64,
        snapshot: MachineSnapshot<Ctx, S, E>,
    ) -> Result<u64, PersistError> {
        let next = expected_revision
            .checked_add(1)
            .ok_or_else(|| PersistError::backend("revision overflow"))?;
        let next_db =
            i64::try_from(next).map_err(|_| PersistError::backend("revision exceeds i64::MAX"))?;
        let expected_db = i64::try_from(expected_revision)
            .map_err(|_| PersistError::backend("revision exceeds i64::MAX"))?;
        let data = serde_json::to_vec(&snapshot.with_revision(next))
            .map_err(|error| PersistError::backend(format!("encode snapshot: {error}")))?;

        let filter = doc! { "_id": id.as_str(), "revision": expected_db };
        let update = doc! {
            "$set": {
                "revision": next_db,
                "data": Binary { subtype: BinarySubtype::Generic, bytes: data.clone() },
            },
        };
        let updated = self
            .collection
            .update_one(filter, update)
            .run()
            .map_err(backend)?;
        if updated.matched_count == 1 {
            return Ok(next);
        }

        let row = self
            .collection
            .find_one(doc! { "_id": id.as_str() })
            .run()
            .map_err(backend)?;

        match row {
            None if expected_revision == 0 => {
                let document = doc! {
                    "_id": id.as_str(),
                    "revision": next_db,
                    "data": Binary { subtype: BinarySubtype::Generic, bytes: data },
                };
                match self.collection.insert_one(document).run() {
                    Ok(_) => Ok(next),
                    Err(error) if is_duplicate_key(&error) => {
                        Err(PersistError::revision_conflict(0, 1))
                    }
                    Err(error) => Err(backend(error)),
                }
            }
            None => Err(PersistError::revision_conflict(expected_revision, 0)),
            Some(row) => {
                let actual = row
                    .get_i64("revision")
                    .map_err(|error| PersistError::backend(format!("decode revision: {error}")))?;
                let actual = u64::try_from(actual)
                    .map_err(|_| PersistError::backend("stored revision is negative"))?;
                Err(PersistError::revision_conflict(expected_revision, actual))
            }
        }
    }

    fn load(&mut self, id: &MachineId) -> Result<Option<MachineSnapshot<Ctx, S, E>>, PersistError> {
        let row = self
            .collection
            .find_one(doc! { "_id": id.as_str() })
            .run()
            .map_err(backend)?;
        match row {
            Some(row) => {
                let bytes = row
                    .get_binary_generic("data")
                    .map_err(|error| PersistError::backend(format!("decode snapshot: {error}")))?;
                Ok(Some(serde_json::from_slice(bytes).map_err(|error| {
                    PersistError::backend(format!("decode snapshot: {error}"))
                })?))
            }
            None => Ok(None),
        }
    }

    fn delete(&mut self, id: &MachineId) -> Result<(), PersistError> {
        self.collection
            .delete_one(doc! { "_id": id.as_str() })
            .run()
            .map_err(backend)?;
        Ok(())
    }
}

fn is_duplicate_key(error: &mongodb::error::Error) -> bool {
    matches!(
        error.kind.as_ref(),
        mongodb::error::ErrorKind::Write(
            mongodb::error::WriteFailure::WriteError(write_error)
        ) if write_error.code == 11000
    )
}

fn backend(error: impl fmt::Display) -> PersistError {
    PersistError::backend(error.to_string())
}
