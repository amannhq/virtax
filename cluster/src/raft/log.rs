use std::fmt::Debug;
use std::io;
use std::ops::RangeBounds;
use std::path::Path;

use fjall::{Database, Keyspace, KeyspaceCreateOptions, PersistMode};
use openraft::storage::{IOFlushed, RaftLogStorage};
use openraft::type_config::alias::{EntryOf, LogIdOf, VoteOf};
use openraft::{LogState, OptionalSend, RaftLogReader};
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::{Types, io};

const VOTE: &str = "vote";
const COMMITTED: &str = "committed";
const PURGED: &str = "purged";

#[derive(Clone)]
pub struct Log {
    database: Database,
    entries: Keyspace,
    meta: Keyspace,
}

impl Log {
    pub fn open(at: &Path) -> io::Result<Self> {
        let database = Database::builder(at).open().map_err(io)?;
        let entries = database
            .keyspace("entries", KeyspaceCreateOptions::default)
            .map_err(io)?;
        let meta = database
            .keyspace("meta", KeyspaceCreateOptions::default)
            .map_err(io)?;
        Ok(Self {
            database,
            entries,
            meta,
        })
    }

    fn read<T: DeserializeOwned>(&self, key: &str) -> io::Result<Option<T>> {
        self.meta
            .get(key)
            .map_err(io)?
            .map(|value| serde_json::from_slice(&value).map_err(io))
            .transpose()
    }

    fn write<T: Serialize>(&self, key: &str, value: &T) -> io::Result<()> {
        let mut batch = self.database.batch().durability(Some(PersistMode::SyncAll));
        batch.insert(&self.meta, key, serde_json::to_vec(value).map_err(io)?);
        batch.commit().map_err(io)
    }

    fn last(&self) -> io::Result<Option<LogIdOf<Types>>> {
        self.entries
            .last_key_value()
            .map(|guard| {
                let value = guard.value().map_err(io)?;
                serde_json::from_slice::<EntryOf<Types>>(&value)
                    .map(|entry| entry.log_id)
                    .map_err(io)
            })
            .transpose()
    }
}

impl RaftLogReader<Types> for Log {
    async fn try_get_log_entries<RB: RangeBounds<u64> + Clone + Debug + OptionalSend>(
        &mut self,
        range: RB,
    ) -> Result<Vec<EntryOf<Types>>, io::Error> {
        let from = match range.start_bound() {
            std::ops::Bound::Included(at) => *at,
            std::ops::Bound::Excluded(at) => at.saturating_add(1),
            std::ops::Bound::Unbounded => 0,
        };
        self.entries
            .range(from.to_be_bytes()..)
            .map(|guard| {
                let value = guard.value().map_err(io)?;
                serde_json::from_slice::<EntryOf<Types>>(&value).map_err(io)
            })
            .take_while(|entry| {
                entry
                    .as_ref()
                    .map_or(true, |entry| range.contains(&entry.log_id.index))
            })
            .collect()
    }

    async fn read_vote(&mut self) -> Result<Option<VoteOf<Types>>, io::Error> {
        self.read(VOTE)
    }
}

impl RaftLogStorage<Types> for Log {
    type LogReader = Self;

    async fn get_log_state(&mut self) -> Result<LogState<Types>, io::Error> {
        let last_purged_log_id = self.read(PURGED)?;
        let last_log_id = self.last()?.or(last_purged_log_id);
        Ok(LogState {
            last_purged_log_id,
            last_log_id,
        })
    }

    async fn get_log_reader(&mut self) -> Self::LogReader {
        self.clone()
    }

    async fn save_vote(&mut self, vote: &VoteOf<Types>) -> Result<(), io::Error> {
        self.write(VOTE, vote)
    }

    async fn save_committed(&mut self, committed: Option<LogIdOf<Types>>) -> Result<(), io::Error> {
        self.write(COMMITTED, &committed)
    }

    async fn read_committed(&mut self) -> Result<Option<LogIdOf<Types>>, io::Error> {
        Ok(self.read::<Option<LogIdOf<Types>>>(COMMITTED)?.flatten())
    }

    async fn append<I>(&mut self, entries: I, callback: IOFlushed<Types>) -> Result<(), io::Error>
    where
        I: IntoIterator<Item = EntryOf<Types>> + OptionalSend,
        I::IntoIter: OptionalSend,
    {
        let mut batch = self.database.batch().durability(Some(PersistMode::SyncAll));
        for entry in entries {
            batch.insert(
                &self.entries,
                entry.log_id.index.to_be_bytes(),
                serde_json::to_vec(&entry).map_err(io)?,
            );
        }
        let written = batch.commit().map_err(io);
        let reported = written
            .as_ref()
            .map(|_| ())
            .map_err(|error| io::Error::new(error.kind(), error.to_string()));
        callback.io_completed(reported);
        written
    }

    async fn truncate_after(
        &mut self,
        last_log_id: Option<LogIdOf<Types>>,
    ) -> Result<(), io::Error> {
        let from = last_log_id.map_or(0, |id| id.index.saturating_add(1));
        let mut batch = self.database.batch().durability(Some(PersistMode::SyncAll));
        for guard in self.entries.range(from.to_be_bytes()..) {
            batch.remove(&self.entries, guard.key().map_err(io)?);
        }
        batch.commit().map_err(io)
    }

    async fn purge(&mut self, log_id: LogIdOf<Types>) -> Result<(), io::Error> {
        let mut batch = self.database.batch().durability(Some(PersistMode::SyncAll));
        batch.insert(&self.meta, PURGED, serde_json::to_vec(&log_id).map_err(io)?);
        for guard in self.entries.range(..=log_id.index.to_be_bytes()) {
            batch.remove(&self.entries, guard.key().map_err(io)?);
        }
        batch.commit().map_err(io)
    }
}
