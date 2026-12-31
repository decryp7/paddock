//! Helpers shared by the agent's integration tests.

use dyno_agent::cli::ask;
use dyno_core::protocol::{Message, Reply, Request};
use dyno_core::time::Timestamp;
use paddock_ipc::BodyPeer;

/// A sample whose only disk is almost full (the low-disk alert raises a critical alarm).
pub fn full_disk_sample() -> dyno_core::metrics::SystemSample {
    let mut s = dyno_platform::fake::quiet_sample(Timestamp(0));
    s.disks = vec![dyno_core::metrics::DiskSample {
        id: "c".into(),
        name: "C:".into(),
        mount: "C:".into(),
        total: 100 << 30,
        free: 2 << 30,
        removable: false,
        read_at: dyno_core::time::Timestamp(0),
    }];
    s
}

/// The first alarm the agent lists, waiting for it to be raised.
pub fn wait_for_alarm(peer: &BodyPeer<Message>) -> dyno_core::alarms::Alarm {
    paddock_testkit::wait_for("an alarm to be raised", || {
        let Reply::AlarmList(dyno_core::alarms::AlarmList { alarms: list, .. }) = ask(
            peer,
            Request::Alarms {
                filter: Default::default(),
            },
        )
        .unwrap() else {
            panic!("alarms")
        };
        list.into_iter().next()
    })
}
