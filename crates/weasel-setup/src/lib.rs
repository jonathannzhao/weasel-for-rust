// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Installs and removes the input method.
//!
//! [`plan`] works out what has to be done and changes nothing. [`system`] executes a plan and
//! can take it back. [`migrate`] brings the user's data from the official version. [`setup`] ties
//! all to a command line; [`real`] is this machine. Tests
//! replace the last one by an invented machine.
pub mod migrate;
pub mod options_dialog;
pub mod plan;
pub mod private_copy;
pub mod product;
pub mod real;
pub mod schema_list;
pub mod setup;
pub mod system;
pub mod text;
