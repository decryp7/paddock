//! What GPUI's seeds find: work whose order is left to chance. The planted bug is a save that does not wait for the one before.

use gpui::{AppContext, Context, Task, TestAppContext};
use std::sync::{Arc, Mutex};

type Disk = Arc<Mutex<Option<u32>>>;

/// A value that is written in the background on every change.
struct Saver {
    disk: Disk,
    last: Option<Task<()>>,
    /// The planted bug: writes run side by side, and the older one may end last.
    planted: bool,
}

impl Saver {
    fn save(&mut self, value: u32, cx: &mut Context<Self>) {
        let (disk, before) = (self.disk.clone(), if self.planted { None } else { self.last.take() });
        let write = cx.background_spawn(async move {
            if let Some(before) = before {
                before.await;
            }
            *disk.lock().unwrap() = Some(value);
        });
        if let Some(old) = self.last.replace(write) {
            old.detach();
        }
    }
}

fn last_value_wins(cx: &mut TestAppContext, planted: bool) {
    let disk = Disk::default();
    let saver = cx.new(|_| Saver {
        disk: disk.clone(),
        last: None,
        planted,
    });
    saver.update(cx, |s, cx| {
        s.save(1, cx);
        s.save(2, cx);
    });
    cx.run_until_parked();
    assert_eq!(*disk.lock().unwrap(), Some(2), "the older value was written last");
}

#[gpui::test(iterations = 50)]
fn the_last_value_is_on_the_disk(cx: &mut TestAppContext) {
    last_value_wins(cx, false);
}

/// Run it on purpose: `--ignored` finds the seed, `SEED=<n>` repeats it.
#[gpui::test(iterations = 50)]
#[ignore = "a planted bug, run by seeds.sh"]
fn planted_order_bug(cx: &mut TestAppContext) {
    last_value_wins(cx, true);
}
