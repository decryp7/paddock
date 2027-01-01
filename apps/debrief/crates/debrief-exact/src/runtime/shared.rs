//! Tables that all threads use. Each lock is held for a look or a change only, never while .NET is asked.

use super::com::Info;
use super::memory::Memory;
use super::{clock, metadata};
use crate::counts::{Lost, ThreadCounts};
use crate::limits;
use crate::report::Record;
use crate::settings::Settings;
use crate::small::Melted;
use crate::stack::Method;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

/// Everything that is shared. Set once, by the start.
pub static SHARED: OnceLock<Shared> = OnceLock::new();

/// Takes a lock. A panic while it was held was caught and counted, and the tables are whole after each step, so a marked lock is used on.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug)]
pub struct Shared {
    pub settings: Settings,
    pub info: Info,
    pub methods: Mutex<Methods>,
    pub modules: Mutex<HashMap<usize, Arc<Module>>>,
    pub melted: Mutex<Melted>,
    pub classes: Mutex<Classes>,
    pub threads: Mutex<Threads>,
    pub memory: Memory,
    /// Pictures with their types and holders, in the order of the file.
    pub pictures: Mutex<Vec<Vec<Record>>>,
    pub pictures_not_kept: AtomicU64,
    pub exceptions: AtomicU64,
    pub compiled: AtomicU64,
    pub calls_without_table: AtomicU64,
    pub methods_left_out: AtomicU64,
}

/// A file with code.
#[derive(Debug)]
pub struct Module {
    pub name: String,
    pub counted: bool,
}

/// The counted methods, and the ones that are known not to be.
#[derive(Debug, Default)]
pub struct Methods {
    by_id: HashMap<usize, Option<Method>>,
    /// Number 1 stands first.
    pub names: Vec<(String, Arc<Module>)>,
    left_out: usize,
}

/// The types that were met.
#[derive(Debug, Default)]
pub struct Classes {
    by_id: HashMap<usize, Class>,
    /// Name and .NET's number, by our own number.
    pub names: Vec<(String, usize)>,
}

/// What a thread needs to know of a type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Class {
    /// Our own number.
    pub number: u32,
    /// Objects of this type may differ in size: arrays and texts.
    pub sizes_differ: bool,
    /// Its objects are followed.
    pub followed: bool,
}

/// The sums of the threads.
#[derive(Debug, Default)]
pub struct Threads {
    pub all: Vec<Arc<ThreadCounts>>,
    free: Vec<Arc<ThreadCounts>>,
}

impl Shared {
    pub fn new(settings: Settings, info: Info) -> Shared {
        Shared {
            settings,
            info,
            methods: Mutex::default(),
            modules: Mutex::default(),
            melted: Mutex::default(),
            classes: Mutex::default(),
            threads: Mutex::default(),
            memory: Memory::default(),
            pictures: Mutex::default(),
            pictures_not_kept: AtomicU64::new(0),
            exceptions: AtomicU64::new(0),
            compiled: AtomicU64::new(0),
            calls_without_table: AtomicU64::new(0),
            methods_left_out: AtomicU64::new(0),
        }
    }

    #[cfg(feature = "red-proof")]
    pub fn has(&self, fault: crate::settings::Fault) -> bool {
        self.settings.fault == Some(fault)
    }

    /// Ticks now.
    #[inline(always)]
    pub fn now(&self) -> u64 {
        #[cfg(feature = "red-proof")]
        if self.has(crate::settings::Fault::Clock) {
            return 0;
        }
        clock::now()
    }

    /// The number of a method, or `None` when it isn't counted. The first question about a method decides.
    pub fn method(&self, id: usize) -> Option<Method> {
        if let Some(known) = lock(&self.methods).by_id.get(&id) {
            return *known;
        }
        let found = self.look_up(id);
        let mut methods = lock(&self.methods);
        // Another thread may have been faster; then its answer holds.
        if let Some(known) = methods.by_id.get(&id) {
            return *known;
        }
        let Some(found) = found else {
            if methods.left_out < limits::LEFT_OUT {
                methods.left_out += 1;
                methods.by_id.insert(id, None);
            }
            return None;
        };
        // Number 0 stands for the outside, so the last one is one below the limit.
        let number = methods.names.len() + 1;
        let method = (number < limits::METHODS as usize).then_some(Method(number as u32));
        if method.is_some() {
            methods.names.push(found);
        } else {
            self.methods_left_out.fetch_add(1, Relaxed);
        }
        methods.by_id.insert(id, method);
        method
    }

    /// The number of a method that was asked about before. Never asks .NET.
    pub fn known_method(&self, id: usize) -> Option<Method> {
        lock(&self.methods).by_id.get(&id).copied().flatten()
    }

    /// Name and module of a method that is to be counted.
    fn look_up(&self, id: usize) -> Option<(String, Arc<Module>)> {
        let function = self.info.function(id)?;
        let known = lock(&self.modules).get(&function.module).cloned();
        let module = known.unwrap_or_else(|| {
            let path = metadata::module_name(self.info, function.module);
            let module = Arc::new(Module {
                counted: self.settings.counts_module(&path),
                name: path,
            });
            lock(&self.modules).entry(function.module).or_insert(module).clone()
        });
        if !module.counted {
            return None;
        }
        let name = metadata::method_name(self.info, &function);
        self.settings.counts_type(&name.of).then_some((name.name, module))
    }

    /// A type. `None`: there are too many.
    pub fn class(&self, id: usize) -> Option<Class> {
        if let Some(known) = lock(&self.classes).by_id.get(&id) {
            return Some(*known);
        }
        let name = metadata::class_name(self.info, id);
        let sizes_differ = name.ends_with(']') || name == "System.String";
        let followed = self.settings.follow.as_deref() == Some(name.as_str());
        let mut classes = lock(&self.classes);
        if let Some(known) = classes.by_id.get(&id) {
            return Some(*known);
        }
        if classes.names.len() >= limits::CLASSES {
            return None;
        }
        let class = Class {
            number: classes.names.len() as u32,
            sizes_differ,
            followed,
        };
        classes.names.push((name, id));
        classes.by_id.insert(id, class);
        Some(class)
    }

    /// Sums for a new thread. `None`: there are too many threads at once.
    pub fn take_counts(&self) -> Option<Arc<ThreadCounts>> {
        #[cfg(feature = "red-proof")]
        if self.has(crate::settings::Fault::OneTable) {
            let mut threads = lock(&self.threads);
            if threads.all.is_empty() {
                threads.all.push(Arc::default());
            }
            return threads.all.first().cloned();
        }
        let mut threads = lock(&self.threads);
        if let Some(free) = threads.free.pop() {
            return Some(free);
        }
        if threads.all.len() >= limits::THREADS {
            return None;
        }
        #[cfg(feature = "red-proof")]
        let counts = Arc::new(ThreadCounts::new(if self.has(crate::settings::Fault::NoCallers) {
            0
        } else {
            limits::CALLERS
        }));
        #[cfg(not(feature = "red-proof"))]
        let counts = Arc::new(ThreadCounts::default());
        threads.all.push(Arc::clone(&counts));
        Some(counts)
    }

    /// A thread has ended. The next one goes on in its table; the sums stay.
    pub fn give_back(&self, counts: Arc<ThreadCounts>) {
        #[cfg(feature = "red-proof")]
        if self.has(crate::settings::Fault::OneTable) {
            return;
        }
        lock(&self.threads).free.push(counts);
    }

    /// What is missing outside the threads' own tables.
    pub fn lost(&self) -> Lost {
        Lost {
            calls_without_table: self.calls_without_table.load(Relaxed),
            methods: self.methods_left_out.load(Relaxed),
            ..Lost::default()
        }
    }
}
