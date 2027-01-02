//! Every place of this crate that catches a fault tells the panic hook so: the work asks what the hook would be told.

use crate::common::Collect;
use paddock_jobs::{
    CancelToken, Decision, EventSink, JobError, JobPool, JobRegistry, JobSnapshot, WalkOptions,
    Workers, caught, is_caught, par_map_ordered, par_walk, pipeline_ordered,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Runs `door` with a question for its work, and gives back what the work heard.
fn told(door: impl FnOnce(Arc<dyn Fn() + Send + Sync>)) -> bool {
    let heard = Arc::new(AtomicBool::new(false));
    let inside = heard.clone();
    door(Arc::new(move || {
        inside.fetch_or(is_caught(), Ordering::SeqCst);
    }));
    heard.load(Ordering::SeqCst)
}

struct Asks(Arc<dyn Fn() + Send + Sync>);
impl EventSink for Asks {
    fn emit(&self, _: &JobSnapshot) {
        (self.0)();
    }
}

#[test]
fn a_fault_in_a_job_is_waited_for() {
    assert!(told(|ask| {
        let job = JobRegistry::new(Collect::new()).register("a", "A", None);
        job.run(|_| {
            ask();
            Ok(())
        })
        .unwrap();
    }));
}

#[test]
fn a_fault_in_work_on_the_pool_is_waited_for() {
    assert!(told(|ask| {
        let pool = JobPool::new(Workers::one());
        let answer = pool.offload(move || ask());
        pool.shutdown();
        drop(answer);
    }));
}

#[test]
fn a_fault_in_what_a_pipeline_reads_or_does_is_waited_for() {
    assert!(told(|ask| {
        let source = (0..1).inspect(|_| ask());
        pipeline_ordered(
            source,
            Workers::one(),
            1,
            &CancelToken::new(),
            Ok,
            |_: i32| Ok(()),
        )
        .unwrap();
    }));
    assert!(told(|ask| {
        let work = |i: u32| -> Result<u32, JobError> {
            ask();
            Ok(i)
        };
        par_map_ordered(vec![1], Workers::one(), &CancelToken::new(), &(), work).unwrap();
    }));
}

#[test]
fn a_fault_in_what_hears_of_a_job_is_waited_for() {
    assert!(told(|ask| {
        drop(JobRegistry::new(Arc::new(Asks(ask))).register("a", "A", None));
    }));
}

#[test]
fn a_fault_in_the_filter_of_a_walk_is_waited_for() {
    assert!(told(|ask| {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("a"), "").unwrap();
        let options = WalkOptions::default().with_filter(move |_| {
            ask();
            Decision::Include
        });
        par_walk(folder.path(), &options, &CancelToken::new(), &()).unwrap();
    }));
}

#[test]
fn a_fault_comes_back_and_the_next_work_goes_on() {
    assert_eq!(caught(|| 7).unwrap(), 7);
    let fault = caught(|| panic!("went wrong")).unwrap_err();
    assert_eq!(fault.downcast_ref::<&str>(), Some(&"went wrong"));
    assert!(!is_caught(), "nobody waits for a fault any more");
}

#[test]
fn only_the_first_fault_of_this_thread_is_waited_for() {
    assert!(!is_caught());
    caught(|| {
        let elsewhere = std::thread::spawn(is_caught).join().unwrap();
        assert!(!elsewhere, "another thread");
        // What the work itself catches doesn't take the outer one away.
        caught(|| ()).unwrap();
        assert!(is_caught());
        assert!(!is_caught(), "a second one on its way ends the program");
        // Clean-up on the way may still do work of its own.
        caught(|| assert!(is_caught())).unwrap();
        assert!(!is_caught());
    })
    .unwrap();
    assert!(!is_caught());
}
