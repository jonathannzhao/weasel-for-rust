// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! The input engine: a port of librime. See `engine` for the main loop and `gear` for the
//! components that schemas are made of.
pub mod candidate;
pub mod composition;
pub mod engine;
pub mod env;
pub mod gear;
pub mod key;
mod key_names;
pub mod menu_builder;
pub mod schema;
pub mod session;
pub mod sym;
pub mod translation;
