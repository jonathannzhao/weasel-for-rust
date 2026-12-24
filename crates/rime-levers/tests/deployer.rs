// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! The cases of librime/test/deployer_test.cc.
use rime_levers::{Deployer, Traits};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;

type Messages = Arc<Mutex<Vec<(String, String)>>>;

fn recorder(messages: &Messages) -> impl Fn(&str, &str) + Send + 'static {
    let messages = messages.clone();
    move |a, b| messages.lock().expect("not poisoned").push((a.to_string(), b.to_string()))
}

fn said(messages: &Messages) -> Vec<String> {
    messages.lock().expect("not poisoned").iter().map(|(a, b)| format!("{a}={b}")).collect()
}

fn deployer() -> Deployer {
    Deployer::new(Traits::default())
}

#[test]
fn starting_without_jobs_does_nothing() {
    let mut d = deployer();
    assert!(!d.start_work(true, |_, _| panic!("no message is sent")));
    assert!(!d.is_working() && !d.is_maintenance_mode());
    assert!(d.join_maintenance_thread());
}

#[test]
fn reports_jobs_that_fail_or_panic() {
    let mut d = deployer();
    let (messages, ran) = (Messages::default(), Arc::new(Mutex::new(Vec::new())));
    for (i, outcome) in [Some(false), None, Some(true)].into_iter().enumerate() {
        let ran = ran.clone();
        d.schedule(move |_| {
            ran.lock().expect("not poisoned").push(i);
            outcome.expect("this message belongs to the test")
        });
    }
    assert!(d.start_work(true, recorder(&messages)));
    assert!(!d.join_maintenance_thread());
    // a job that fails does not stop the rest
    assert_eq!(*ran.lock().expect("not poisoned"), [0, 1, 2]);
    assert_eq!(said(&messages), ["deploy=start", "deploy=failure"]);
}

#[test]
fn runs_on_a_thread_of_its_own() {
    for maintenance_mode in [true, false] {
        let mut d = deployer();
        let messages = Messages::default();
        let (started, has_started) = channel::<ThreadId>();
        let (release, released) = channel::<()>();
        d.schedule(move |_| {
            started.send(std::thread::current().id()).expect("the test listens");
            released.recv().is_ok()
        });
        assert!(d.start_work(maintenance_mode, recorder(&messages)));
        assert_ne!(has_started.recv().expect("the job runs"), std::thread::current().id());
        assert!(d.is_working());
        assert_eq!(d.is_maintenance_mode(), maintenance_mode);
        release.send(()).expect("the job waits");
        assert!(d.join_maintenance_thread());
        assert!(!d.is_working() && !d.is_maintenance_mode());
        assert_eq!(said(&messages), ["deploy=start", "deploy=success"]);
    }
}

#[test]
fn takes_jobs_that_come_while_it_works() {
    let mut d = deployer();
    let ran = Arc::new(Mutex::new(Vec::new()));
    let job = |i: i32| {
        let ran = ran.clone();
        move |_: &mut Deployer| {
            ran.lock().expect("not poisoned").push(i);
            true
        }
    };
    let (started, has_started) = channel::<()>();
    let (release, released) = channel::<()>();
    let first = job(1);
    d.schedule(move |d| {
        started.send(()).expect("the test listens");
        released.recv().is_ok() && first(d)
    });
    assert!(d.start_work(true, |_, _| {}));
    has_started.recv().expect("the job runs");
    // a second thread is refused, but its jobs join the running one
    d.schedule(job(2));
    assert!(!d.start_work(true, |_, _| {}));
    d.schedule(job(3));
    release.send(()).expect("the job waits");
    assert!(d.join_maintenance_thread());
    assert_eq!(*ran.lock().expect("not poisoned"), [1, 2, 3]);
    assert!(!d.has_pending_jobs());
}

#[test]
fn takes_jobs_that_come_while_it_reports_success() {
    let mut d = deployer();
    let messages = Messages::default();
    let (reporting, is_reporting) = channel::<()>();
    let (scheduled, was_scheduled) = channel::<()>();
    let (record, seen) = (recorder(&messages), messages.clone());
    d.schedule(|_| true);
    assert!(d.start_work(true, move |a, b| {
        record(a, b);
        if said(&seen) == ["deploy=start", "deploy=success"] {
            reporting.send(()).expect("the test listens");
            was_scheduled.recv().expect("the test answers");
        }
    }));
    is_reporting.recv().expect("the first job is done");
    d.schedule(|d| {
        d.user_id = "follow-up".to_string();
        true
    });
    scheduled.send(()).expect("the thread waits");
    assert!(d.join_maintenance_thread());
    assert_eq!(d.user_id, "follow-up", "what the thread has found out comes back");
    assert_eq!(said(&messages), ["deploy=start", "deploy=success", "deploy=success"]);
}

#[test]
fn dropping_waits_for_the_thread() {
    let finished = Arc::new(Mutex::new(false));
    {
        let mut d = deployer();
        let finished = finished.clone();
        d.schedule(move |_| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            *finished.lock().expect("not poisoned") = true;
            true
        });
        assert!(d.start_work(false, |_, _| {}));
    }
    assert!(*finished.lock().expect("not poisoned"));
}

#[test]
fn a_thread_whose_listener_panics_does_not_block_the_next() {
    let mut d = deployer();
    d.schedule(|_| true);
    assert!(d.start_work(true, |_, _| panic!("this message belongs to the test")));
    assert!(!d.join_maintenance_thread());
    assert!(!d.is_working());
    let messages = Messages::default();
    assert!(d.has_pending_jobs() && d.start_work(true, recorder(&messages)));
    assert!(d.join_maintenance_thread());
    assert_eq!(said(&messages), ["deploy=start", "deploy=success"]);
}
