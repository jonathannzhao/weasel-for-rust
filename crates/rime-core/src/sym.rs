// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Interned names: segment tags, candidate types and the like come from a small closed
//! vocabulary (code and schema files), so they are compared as integers while typing.
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Copy)]
pub struct Sym(&'static &'static str);

// there is only one of each
impl PartialEq for Sym {
    #[inline]
    fn eq(&self, o: &Sym) -> bool {
        std::ptr::eq(self.0, o.0)
    }
}
impl Eq for Sym {}
impl std::hash::Hash for Sym {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        std::ptr::hash(self.0, h);
    }
}

impl Sym {
    pub fn new(s: &str) -> Sym {
        static TABLE: OnceLock<Mutex<HashMap<&'static str, Sym>>> = OnceLock::new();
        let mut t = TABLE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&s) = t.get(s) {
            return s;
        }
        let leaked: &'static str = Box::leak(s.to_owned().into_boxed_str());
        let sym = Sym(Box::leak(Box::new(leaked)));
        t.insert(leaked, sym);
        sym
    }
    pub fn as_str(self) -> &'static str {
        self.0
    }
}
impl std::fmt::Debug for Sym {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}
impl PartialEq<str> for Sym {
    fn eq(&self, o: &str) -> bool {
        self.as_str() == o
    }
}

/// `sym!("abc")`: looked up once, then a plain load.
#[macro_export]
macro_rules! sym {
    ($s:literal) => {{
        static S: std::sync::OnceLock<$crate::sym::Sym> = std::sync::OnceLock::new();
        *S.get_or_init(|| $crate::sym::Sym::new($s))
    }};
}
