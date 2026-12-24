// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
use std::fmt;

/// Why a configuration could not be produced.
#[derive(Clone, Debug, PartialEq)]
pub enum ConfigError {
    /// The file does not exist.
    NotFound(String),
    /// The file exists but could not be read or written.
    Io(String),
    /// Malformed YAML; line and column count from 1.
    Yaml { line: usize, column: usize, message: String },
    /// An `__include`, `__patch` or preset could not be resolved; librime writes no build file in this case.
    Link(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::NotFound(path) => write!(f, "nonexistent config file: {path}"),
            ConfigError::Io(message) => write!(f, "{message}"),
            ConfigError::Yaml { line, column, message } => {
                write!(f, "error parsing YAML at line {line}, column {column}: {message}")
            }
            ConfigError::Link(message) => write!(f, "error building config: {message}"),
        }
    }
}

impl std::error::Error for ConfigError {}
