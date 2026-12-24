// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! A small Chinese language model that runs on the processor alone, for ranking the candidates of an input method by
//! what stands before the cursor.
//!
//! [`Model`] is the read-only file with weights and tokenizer, shared by everybody. [`Scorer`] belongs to one
//! session: it remembers what has been computed for the text before the cursor and for its continuations, so that the
//! next key only costs what is new. [`Scorer::score`] is all that ranking needs; [`Scorer::extend`] and its
//! companions are for searches that build candidates token by token.

mod file;
mod kernel;
mod model;
mod pool;
mod scorer;
mod tokenizer;

pub use kernel::Isa;
pub use model::{Config, Model};
pub use scorer::{Adviser, Scorer, State};
pub use tokenizer::Tokenizer;

/// For `tools/lm-convert`: writing a model file.
#[doc(hidden)]
pub mod convert {
    pub use crate::model::{LayerWeights, Part, Rounded, Show, Weights, build, inputs};
    pub use crate::tokenizer::Piece;
}
