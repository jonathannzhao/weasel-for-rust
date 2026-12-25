// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Everything around the engine that prepares and keeps its data: deployment of schemas and dictionaries,
//! maintenance tasks, management of user dictionaries, the settings of the schema switcher.
//! A port of librime's `deployer`, `lever/*` and of the maintenance half of its C API.
//!
//! * [`Deployer`]: the tasks and the thread they run on.
//! * [`UserDictManager`]: list, back up, restore, export, import and synchronize user dictionaries.
//! * [`Adoption`]: hands the words of one user dictionary to another one.
//! * [`words_of`]: the words and terms in texts that the user has given to learn from.
//! * [`SwitcherSettings`]: which schemas there are and which are selected.
//! * [`dict_header`]: the settings at the top of a `*.dict.yaml`.
//!
//! There is no global state. User dictionaries are opened by one process at a time: before anything in here
//! runs, whoever types has to close them (drop the engine's `Env`).

mod adopt;
mod deployer;
mod dictionaries;
mod header;
mod switcher;
mod system;
mod tasks;
mod texts;
mod user_dicts;

pub use adopt::{Adopted, Adoption};
pub use deployer::{Deployer, Job, Logger, Traits};
pub use header::dict_header;
pub use switcher::{SchemaInfo, SwitcherSettings};
pub use texts::{Learned, LearnedText, PLAIN_TEXTS, Term, Terms, is_plain_text, read_text, terms_of, words_of};
pub use user_dicts::UserDictManager;
