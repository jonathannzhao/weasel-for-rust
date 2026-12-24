// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The text service DLL that Windows loads into every application.
//!
//! `register` and `ids` are for the setup program. Everything else is the DLL itself, public
//! only so that the tests can drive it.
mod attributes;
mod before;
mod candidates;
mod compartment;
mod composition;
#[doc(hidden)]
pub mod dll;
pub mod env;
pub mod ids;
pub mod key;
mod langbar;
mod link;
pub mod register;
mod service;
pub mod sta;
pub mod ui;
mod worker;
