// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Dictionaries of the input engine: spelling algebra, compiled tables, reverse lookup and the
//! user dictionary. Behaviour follows librime; the file formats and data structures are new.
pub mod algebra;
pub mod boost_order;
pub mod blob;
pub mod compile;
pub mod corrector;
pub mod dictionary;
pub mod encoder;
pub mod entry;
pub mod hash;
pub mod parallel;
pub mod prism;
pub mod regex;
pub mod script;
pub mod source;
pub mod table;
pub mod trie;
pub mod user;
pub use entry::{Code, DictEntry};
pub use rime_userdb_io::Value;
