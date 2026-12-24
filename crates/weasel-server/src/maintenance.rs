// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What the server asks of the deployment half of the engine.
use crate::log::Log;
use crate::place::{LOG_NAME, Place};
use rime_levers::{Deployer, Traits};
use std::sync::Arc;
use std::sync::mpsc::channel;

pub trait Maintenance {
    /// `RimeStartMaintenance(full_check = false)` and waiting for its end: rebuilds what the
    /// user has edited since the last deployment. False if there was nothing to do. `notify`
    /// receives the ("deploy", "start" | "success" | "failure") messages. No user dictionary may
    /// be open meanwhile.
    fn run(&mut self, place: &Place, log: &Arc<Log>, notify: &mut dyn FnMut(&str, &str)) -> bool;
}

pub fn deployer(place: &Place, log: &Arc<Log>) -> Deployer {
    let log = log.clone();
    Deployer::new(Traits {
        shared_data_dir: place.dirs.shared.clone(),
        user_data_dir: place.dirs.user.clone(),
        prebuilt_data_dir: Some(place.dirs.prebuilt.clone()),
        staging_dir: Some(place.dirs.staging.clone()),
        distribution: place.distribution.clone(),
        app_name: LOG_NAME.to_string(),
        log_dir: Some(place.log_dir.clone()),
    })
    .with_logger(move |message| log.write(message))
}

/// The real thing.
pub struct Levers;
impl Maintenance for Levers {
    fn run(&mut self, place: &Place, log: &Arc<Log>, notify: &mut dyn FnMut(&str, &str)) -> bool {
        let mut d = deployer(place, log);
        let (tx, rx) = channel();
        let started = d.start_maintenance(false, move |kind, value| {
            let _ = tx.send((kind.to_string(), value.to_string()));
        });
        d.join_maintenance_thread();
        for (kind, value) in rx.try_iter() {
            notify(&kind, &value);
        }
        started
    }
}
