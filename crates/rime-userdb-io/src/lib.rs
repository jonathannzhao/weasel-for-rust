// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! File formats of Rime user dictionaries, behaving like librime 1.19:
//! LevelDB directories (read only), `*.userdb.txt` snapshots and the
//! import/export table, plus the two merge rules.
//!
//! Keys are bytes: `"code \ttext"`, each code syllable followed by one space.

mod entries;
mod leveldb;
mod merge;
mod snappy;
mod text;
mod value;

pub use entries::{Entries, EntriesIter};
pub use leveldb::{ReadReport, read_leveldb, read_leveldb_with_report};
pub use merge::{import_value, merge_value};
pub use text::{read_table_export, read_text, write_table_export, write_text};
pub use value::Value;

use std::fmt;

/// A whole dictionary as read from disk.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// `("/tick", "123")`, ... sorted by key.
    pub meta: Vec<(String, String)>,
    pub entries: Entries,
}

impl Snapshot {
    /// Value of a metadata key such as `/tick` or `/user_id`.
    pub fn meta_value(&self, key: &str) -> Option<&str> {
        self.meta
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// The tick librime would use: 1 when absent or unreadable (`get_tick_count`).
    pub fn tick(&self) -> u64 {
        self.meta_value("/tick")
            .and_then(|s| value::stoul(s.as_bytes()))
            .unwrap_or(1)
    }
}

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    /// Nothing readable as a database was found, or the data is too large.
    Corrupt(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Corrupt(what) => write!(f, "corrupt user dictionary: {what}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn value_packs_like_iostreams() {
        for (dee, text) in [
            (0.0, "0"),
            (0.5, "0.5"),
            (123456.7, "123457"),
            (999999.5, "1e+06"),
            (0.0001, "0.0001"),
            (0.0000123456789, "1.23457e-05"),
        ] {
            let v = Value {
                commits: -1,
                dee,
                tick: 9,
            };
            assert_eq!(v.format(), format!("c=-1 d={text} t=9"));
        }
        assert_eq!(
            Value::parse(b"c=2 d=1e99999 t=3"),
            Some(Value {
                commits: 2,
                dee: 0.0,
                tick: 3
            })
        );
        assert_eq!(Value::parse(b"c=x"), None);
    }

    #[test]
    fn crc32c_known_answer() {
        assert_eq!(leveldb::crc32c(b"123456789"), 0xe306_9283);
    }
}
