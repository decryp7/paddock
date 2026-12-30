//! The trial's own log, beside the program: one line for each event, with the milliseconds since the start.

use std::cell::{Cell, RefCell};
use std::fmt::Display;
use std::fs::File;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Instant;

/// More lines than ten minutes of dragging make.
const MOST_LINES: u32 = 300_000;

pub struct Journal {
    file: RefCell<File>,
    began: Instant,
    lines: Cell<u32>,
    pub path: PathBuf,
}

impl Journal {
    /// A new file beside the program.
    pub fn new() -> io::Result<Self> {
        let program = std::env::current_exe()?;
        let name = jiff::Zoned::now().strftime("docking-trial-%Y-%m-%d-%H%M%S.log").to_string();
        let path = program.with_file_name(name);
        let file = File::options().write(true).create_new(true).open(&path)?;
        // GPUI's own warnings and a panic belong to the same story; they can come from any thread.
        let second = file.try_clone()?;
        let began = Instant::now();
        let _ = log::set_boxed_logger(Box::new(Engine {
            file: Mutex::new(second.try_clone()?),
            began,
        }));
        log::set_max_level(log::LevelFilter::Warn);
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |why| {
            let _ = writeln!(&second, "{:>10.1}  PANIC     {why}", ms(began));
            before(why);
        }));
        Ok(Self {
            file: RefCell::new(file),
            began,
            lines: Cell::new(0),
            path,
        })
    }

    pub fn now(&self) -> f64 {
        ms(self.began)
    }

    pub fn line(&self, event: &str, facts: impl Display) {
        let lines = self.lines.get();
        self.lines.set(lines.saturating_add(1));
        let written = match lines {
            0..MOST_LINES => writeln!(self.file.borrow_mut(), "{:>10.1}  {event:<9} {facts}", self.now()),
            MOST_LINES => writeln!(self.file.borrow_mut(), "{:>10.1}  FULL      the log ends here", self.now()),
            _ => Ok(()),
        };
        if let Err(e) = written {
            eprintln!("the log can't be written: {e}");
        }
    }
}

fn ms(began: Instant) -> f64 {
    began.elapsed().as_secs_f64() * 1000.0
}

struct Engine {
    file: Mutex<File>,
    began: Instant,
}

impl log::Log for Engine {
    fn enabled(&self, about: &log::Metadata<'_>) -> bool {
        about.level() <= log::Level::Warn
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata())
            && let Ok(mut file) = self.file.lock()
        {
            let _ = writeln!(
                file,
                "{:>10.1}  engine    {} {}: {}",
                ms(self.began),
                record.level(),
                record.target(),
                record.args()
            );
        }
    }

    fn flush(&self) {}
}
