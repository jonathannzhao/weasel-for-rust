# Working on crates/rime-core (the engine)

Read first, in this order: `src/engine.rs` (Engine = librime's Context + ConcreteEngine in one object, component traits,
events, Ticket), `src/candidate.rs`, `src/translation.rs`, `src/composition.rs` (Segment, Menu, Composition), `src/env.rs`
(shared configuration and dictionaries), `src/gear/commons.rs`, `src/gear/memory.rs`, `src/gear/switcher.rs`,
`src/gear/shape.rs` (small complete example). The reference is `src/rime` of librime 1.19.0.

How C++ maps to Rust here:
- `engine_->context()->X()` is `engine.X()`. Every component method receives `&Engine`; do not store the engine
  (a stored one must be `Weak`, from `engine.weak()`).
- Components have `&self` methods; state goes into `Cell`/`RefCell`. **Never hold a borrow (yours or the engine's
  `composition`, `commit_history`...) across a call into the engine that edits the context**: such calls run the whole
  pipeline and other components again. Clone the `Segment` (cheap: `Rc` menu) or copy the numbers you need, then drop the borrow.
- Notifications: implement `Listener`, keep the `Rc<dyn Listener>` inside your component, subscribe a `Weak` with
  `engine.subscribe(EventKind::.., weak)` when the component is created.
- Options are interned: `engine.get_option(sym!("ascii_mode"))`; names from schema files: `Sym::new(name)` once, at creation.
- Read all configuration once when the component is created, with `ticket.schema.config` and `ticket.path("key")`.
- Regular expressions: `rime_dict::regex::Regex` (`new` for regex_search, `new_full` for regex_match) and `Format`;
  they accept Boost syntax. Never compile a regex or parse configuration while a key is processed.
- Log what librime logs as ERROR or WARNING through `engine.env.log(..)`.

Speed is the point of the project: a key press through the WHOLE pipeline has a budget of 1.5 µs, so a component that has
nothing to do must be done in a few nanoseconds: check the cheapest condition first, no allocation, no string building, no
hash of strings on the way out. Translations are lazy: produce a candidate only when it is asked for.

Behaviour must equal librime's exactly, including quirks; port the C++ line by line in effect, not in style. Port the
cases of librime's own tests that concern a component, and test it with a fake translator as well. The whole engine is compared
with the official one, key by key, by `tests/parity/typing.sh`.
