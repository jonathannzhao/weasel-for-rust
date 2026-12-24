// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Where configuration files live (resource.{h,cc} and the resolver factories of service.cc).

use std::path::{Path, PathBuf};

/// Plain data, no globals.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DataDirs {
    pub shared: PathBuf,
    pub user: PathBuf,
    pub prebuilt: PathBuf,
    pub staging: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResourceType {
    pub name: &'static str,
    pub prefix: &'static str,
    pub suffix: &'static str,
}

pub const CONFIG: ResourceType = ResourceType { name: "config", prefix: "", suffix: ".yaml" };

impl ResourceType {
    /// `ResourceResolver::ToResourceId`: strips prefix and suffix of a file name.
    pub fn to_resource_id(&self, file_path: &str) -> String {
        let path = if cfg!(windows) { file_path.replace('\\', "/") } else { file_path.to_string() };
        let start = if path.starts_with(self.prefix) { self.prefix.len() } else { 0 };
        // librime passes the end position as a length, so a non-empty prefix keeps part of the suffix.
        let count = path.len() - if path.ends_with(self.suffix) { self.suffix.len() } else { 0 };
        let end = (start + count).min(path.len());
        path.get(start..end).unwrap_or_default().to_string()
    }

    /// `ResourceResolver::ToFilePath`: adds whatever is missing of prefix and suffix.
    pub fn to_file_path(&self, resource_id: &str) -> String {
        let has_parent = Path::new(resource_id).parent().is_some_and(|p| !p.as_os_str().is_empty());
        let prefix = if !has_parent && !resource_id.starts_with(self.prefix) { self.prefix } else { "" };
        let suffix = if resource_id.ends_with(self.suffix) { "" } else { self.suffix };
        format!("{prefix}{resource_id}{suffix}")
    }
}

/// `ResourceResolver::ResolvePath`: the absolute path in `root`, whether or not the file exists.
pub fn resolve(root: &Path, ty: &ResourceType, resource_id: &str) -> PathBuf {
    let path = root.join(format!("{}{resource_id}{}", ty.prefix, ty.suffix));
    std::path::absolute(&path).unwrap_or(path)
}

/// `FallbackResourceResolver::ResolvePath`: the file in `fallback` if only that one exists, else in `root`.
pub fn resolve_with_fallback(root: &Path, fallback: &Path, ty: &ResourceType, resource_id: &str) -> PathBuf {
    let path = resolve(root, ty, resource_id);
    if !path.exists() {
        let other = resolve(fallback, ty, resource_id);
        if other.exists() {
            return other;
        }
    }
    path
}

impl DataDirs {
    /// Source files: the user's own copy first, then the shared one.
    pub fn resolve_source(&self, ty: &ResourceType, resource_id: &str) -> PathBuf {
        resolve_with_fallback(&self.user, &self.shared, ty, resource_id)
    }

    /// Compiled files: staging first, then prebuilt.
    pub fn resolve_deployed(&self, ty: &ResourceType, resource_id: &str) -> PathBuf {
        resolve_with_fallback(&self.staging, &self.prebuilt, ty, resource_id)
    }

    /// Files that only the user folder has, such as user.yaml.
    pub fn resolve_user(&self, ty: &ResourceType, resource_id: &str) -> PathBuf {
        resolve(&self.user, ty, resource_id)
    }

    /// Where compiled files are written.
    pub fn resolve_staging(&self, ty: &ResourceType, resource_id: &str) -> PathBuf {
        resolve(&self.staging, ty, resource_id)
    }
}
