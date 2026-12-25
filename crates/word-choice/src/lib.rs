// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Which word does the user mean?
//!
//! Three things are put together: what a language model expects after the text before the caret
//! ([`LanguageModel`]), what this user has chosen in similar places ([`Habits`]), and how the input
//! can be read. [`Beam`] finds whole sentences: it lets the model write, but only what the typed
//! letters can stand for ([`Pieces`]). [`Guesser`] does the same for what the letters would stand for
//! if some of them had not gone wrong ([`Slips`]), and with words of other languages among the Chinese ones ([`Foreign`]).
use std::time::{Duration, Instant};

mod beam;
mod guess;
mod habits;
mod hash;
mod keys;
mod lessons;
mod model;
mod pieces;
mod slips;
mod foreign;

pub use beam::{Beam, Edge, Edges, Held, Line, Limits};
pub use guess::{Bounds, Guess, Guesser, Means, Mixed, Part, TOGETHER};
pub use habits::{Habits, Place, Rates};
pub use hash::{TextHash, hash_text};
pub use keys::{Before, Haste, Keys, Kind};
pub use lessons::{Counts, Lessons, Measured, Trust};
pub use model::open_model;
pub use pieces::{PieceBuilder, Pieces, Reading};
pub use slips::{Repair, Slips, Spelling};
pub use foreign::Foreign;

/// A position in what the model has read: the context, and tokens after it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct State(pub u32);

/// A model that predicts the next token. States are kept until the context changes.
pub trait LanguageModel {
    fn set_context(&mut self, text: &str);
    /// The same if there is only so much time: then the context may be only the end of the text. False if it is.
    fn set_context_within(&mut self, text: &str, _time: Duration) -> bool {
        self.set_context(text);
        true
    }
    /// Reads a part of a text in advance, beside the context, in about that time. False if nothing had to be done: then
    /// `set_context` takes no more time than that itself.
    fn read_ahead(&mut self, _text: &str, _time: Duration) -> bool {
        false
    }
    /// After the whole context.
    fn context_state(&self) -> State;
    /// The last tokens of the context, at most `n`, the latest last: each with the state before it.
    fn context_tail(&self, n: usize, out: &mut Vec<(State, u32)>);
    /// Runs the model for all pairs together. False if there is no room for more states.
    fn extend(&mut self, items: &[(State, u32)], out: &mut Vec<State>) -> bool;
    /// Drops all states except these, and what they come from.
    fn make_room(&mut self, _keep: &[State]) {}
    /// So many more states find a place.
    fn room(&self) -> usize {
        usize::MAX
    }
    /// Another number if states have been dropped that way.
    fn cleared(&self) -> usize {
        0
    }
    /// How many pairs can be done until then, judging by how long it has taken lately.
    fn fits(&self, _deadline: Instant) -> usize {
        usize::MAX
    }
    /// The state after `token` if it is there already.
    fn child(&self, state: State, token: u32) -> Option<State>;
    /// Natural logarithms of the probabilities of all tokens.
    fn log_probs(&self, state: State) -> &[f32];
    /// Called when somebody begins to type after a pause: what the system has put aside comes back.
    fn wake(&self) {}
    /// Asks the system not to put the weights aside. False if it does.
    fn stay_in_memory(&self) -> bool {
        false
    }
    fn num_tokens(&self) -> usize;
    /// What tells the pieces of this model from those of another; 0 if it cannot say. What is counted of some texts
    /// depends on the pieces alone, so a file of counts names this to be sure that it fits the model.
    fn fingerprint(&self) -> u64 {
        0
    }
    /// The text of a token; empty if it does not stand for characters.
    fn piece(&self, token: u32) -> &str;
    /// How the model spells a text.
    fn encode(&self, text: &str, out: &mut Vec<u32>);
    /// From now on the probabilities take account of these texts, too. The context is empty afterwards. False if the model
    /// cannot do that.
    fn study(&mut self, _lessons: Option<Lessons>) -> bool {
        false
    }
}
