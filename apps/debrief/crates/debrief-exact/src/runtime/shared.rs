//! Tables that all threads use. Each lock is held for a look or a change only, never while .NET is asked.

use super::com::Info;
use super::memory::Memory;
use super::{clock, metadata};
use crate::counts::{Lost, ThreadCounts};
use crate::heap::Size;
use crate::limits;
use crate::names::Name;
use crate::report::Record;
use crate::settings::Settings;
use crate::small::Melted;
use crate::who::{self, ClassNumber, Method};
use std::collections::HashMap;
use std::num::NonZeroU32;
use std::sync::atomic::{
    AtomicU64,
    Ordering::{Relaxed, Release},
};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, TryLockError};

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
    pub objects_without_table: AtomicU64,
    pub methods_left_out: AtomicU64,
    pub methods_not_known: AtomicU64,
    pub sizes_not_known: AtomicU64,
    /// How many modules .NET unloaded. A thread that remembers types looks here whether what it remembers still holds.
    pub unloaded: AtomicU64,
}

/// A file with code.
#[derive(Debug)]
pub struct Module {
    /// `None`: .NET doesn't say it.
    pub name: Option<String>,
    /// Whether it was chosen. `None`: without a name nobody knows.
    pub counted: Option<bool>,
}

/// What became of the question about a method.
enum Look {
    Counted {
        name: Name,
        module: Arc<Module>,
        modules: Vec<usize>,
    },
    NotChosen(Vec<usize>),
    /// .NET didn't say what it is, and these are the modules that the answer rests on, as far as it said that.
    NotKnown(Vec<usize>),
}

/// What is known under .NET's numbers. .NET gives a number anew once the code behind it is gone, so each entry knows the modules that it rests on,
/// and it goes with the first of them. An entry without a module goes with any: nobody knows which one it rests on.
#[derive(Debug)]
pub struct ById<T>(HashMap<usize, (T, Box<[usize]>)>);

impl<T> Default for ById<T> {
    fn default() -> ById<T> {
        ById(HashMap::new())
    }
}

impl<T: Copy> ById<T> {
    fn get(&self, id: usize) -> Option<T> {
        self.0.get(&id).map(|(known, _)| *known)
    }

    fn insert(&mut self, id: usize, known: T, modules: Vec<usize>) {
        self.0.insert(id, (known, modules.into()));
    }

    fn forget(&mut self, module: usize) {
        self.0.retain(|_, (_, modules)| !modules.is_empty() && !modules.contains(&module));
    }
}

/// The counted methods, and the ones that are known not to be.
#[derive(Debug, Default)]
pub struct Methods {
    by_id: ById<Option<Method>>,
    /// The first method stands first.
    pub names: Vec<(Name, Arc<Module>)>,
}

impl Methods {
    /// Remembers a method that isn't counted. `true`: it is new here, or there is no room to remember it.
    fn leaves_out(&mut self, id: usize, modules: Vec<usize>) -> bool {
        let new = self.by_id.get(id).is_none();
        if new && self.by_id.0.len() < self.names.len() + limits::LEFT_OUT {
            self.by_id.insert(id, None, modules);
        }
        new
    }
}

/// The types that were met.
#[derive(Debug, Default)]
pub struct Classes {
    by_id: ById<Class>,
    /// Name and .NET's number, the first type first.
    pub names: Vec<(Name, usize)>,
}

/// Whether two objects of a type may differ in size. One without a name may be a text, so each object is asked.
fn may_differ_in_size(name: &Name) -> bool {
    match name {
        Name::Whole(text) | Name::Part(text) => text.ends_with(']') || text == "System.String",
        Name::Unknown => true,
    }
}

/// What a thread needs to know of a type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Class {
    /// Our own number.
    pub number: ClassNumber,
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
            objects_without_table: AtomicU64::new(0),
            methods_left_out: AtomicU64::new(0),
            methods_not_known: AtomicU64::new(0),
            sizes_not_known: AtomicU64::new(0),
            unloaded: AtomicU64::new(0),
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
        if let Some(known) = lock(&self.methods).by_id.get(id) {
            return known;
        }
        let (name, modules) = match self.look_up(id) {
            Look::Counted { name, module, modules } => (Some((name, module)), modules),
            Look::NotChosen(modules) => (None, modules),
            Look::NotKnown(modules) => {
                // .NET asks about one method once for each place that calls it. It is one method all the same.
                if lock(&self.methods).leaves_out(id, modules) {
                    self.methods_not_known.fetch_add(1, Relaxed);
                }
                return None;
            }
        };
        let mut methods = lock(&self.methods);
        // Another thread may have been faster; then its answer holds.
        if let Some(known) = methods.by_id.get(id) {
            return known;
        }
        let Some(name) = name else {
            methods.leaves_out(id, modules);
            return None;
        };
        let method = Some(methods.names.len() + 1)
            .filter(|n| *n <= limits::METHODS as usize)
            .and_then(|n| Method::new(n as u32));
        if method.is_some() {
            methods.names.push(name);
        } else {
            self.methods_left_out.fetch_add(1, Relaxed);
        }
        methods.by_id.insert(id, method, modules);
        method
    }

    /// The number of a method that was asked about before. Never asks .NET.
    pub fn known_method(&self, id: usize) -> Option<Method> {
        lock(&self.methods).by_id.get(id).flatten()
    }

    /// .NET unloads a module. What was known under the numbers of its methods and types is forgotten; names and sums stay.
    pub fn unloads(&self, module: usize) {
        lock(&self.modules).remove(&module);
        lock(&self.methods).by_id.forget(module);
        lock(&self.classes).by_id.forget(module);
        // Last: a thread that sees the new count finds the tables without the old entries.
        self.unloaded.fetch_add(1, Release);
    }

    /// Whether a method is counted, and its name.
    fn look_up(&self, id: usize) -> Look {
        let Some(function) = self.info.function(id) else {
            return Look::NotKnown(Vec::new());
        };
        let known = lock(&self.modules).get(&function.module).cloned();
        let module = match known {
            Some(module) => module,
            None => {
                let path = metadata::module_name(self.info, function.module);
                let module = Arc::new(Module {
                    counted: path.as_deref().map(|p| self.settings.counts_module(p)),
                    name: path,
                });
                Arc::clone(lock(&self.modules).entry(function.module).or_insert(module))
            }
        };
        match module.counted {
            Some(true) => {}
            Some(false) => return Look::NotChosen(vec![function.module]),
            // Without a name nobody can say whether it was chosen. When all are, it is.
            None if self.settings.modules.is_empty() => {}
            None => return Look::NotKnown(vec![function.module]),
        }
        let found = metadata::method_name(self.info, &function);
        match self.settings.counts_type(&found.of) {
            Some(true) => Look::Counted {
                name: found.name,
                module,
                modules: found.modules,
            },
            Some(false) => Look::NotChosen(found.modules),
            None => Look::NotKnown(found.modules),
        }
    }

    /// A type. `None`: there are too many.
    pub fn class(&self, id: usize) -> Option<Class> {
        if let Some(known) = lock(&self.classes).by_id.get(id) {
            return Some(known);
        }
        let mut modules = Vec::new();
        let name = metadata::class_name(self.info, id, &mut modules);
        #[cfg(feature = "red-proof")]
        let name = if self.has(crate::settings::Fault::NoNames) {
            Name::Unknown
        } else {
            name
        };
        let sizes_differ = may_differ_in_size(&name);
        let followed = self.settings.follow.as_deref().is_some_and(|wanted| name.is(wanted) == Some(true));
        let mut classes = lock(&self.classes);
        if let Some(known) = classes.by_id.get(id) {
            return Some(known);
        }
        if classes.names.len() >= limits::CLASSES {
            return None;
        }
        let class = Class {
            number: ClassNumber::new(classes.names.len() as u32 + 1)?,
            sizes_differ,
            followed,
        };
        classes.names.push((name, id));
        classes.by_id.insert(id, class, modules);
        Some(class)
    }

    /// The type of an object, as the tables and the file name it.
    pub fn class_of(&self, id: usize) -> who::Class {
        self.class(id).map_or(who::Class::Unknown, |c| who::Class::Known(c.number))
    }

    /// Whether .NET's number still stands for this type.
    pub fn still(&self, class: ClassNumber, id: usize) -> bool {
        lock(&self.classes).by_id.get(id).is_some_and(|c| c.number == class)
    }

    /// An object's size. The results tell how often .NET didn't say one.
    pub fn bytes(&self, object: usize) -> Size {
        let size = self.info.object_bytes(object).and_then(NonZeroU32::new);
        if size.is_none() {
            self.sizes_not_known.fetch_add(1, Relaxed);
        }
        size
    }

    /// Sums for a new thread. `None`: there are too many threads at once.
    pub fn take_counts(&self) -> Option<Arc<ThreadCounts>> {
        #[cfg(feature = "red-proof")]
        if self.has(crate::settings::Fault::NoTable) {
            return None;
        }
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
        // While Windows ends a process it also runs this, and the other threads are gone by then. One of them may have held the lock, so nobody waits
        // here without an end. Without the lock the table is simply not used again; its sums stay.
        for _ in 0..1000 {
            match self.threads.try_lock() {
                Ok(mut threads) => return threads.free.push(counts),
                Err(TryLockError::Poisoned(threads)) => return threads.into_inner().free.push(counts),
                Err(TryLockError::WouldBlock) => std::thread::yield_now(),
            }
        }
    }

    /// What is missing outside the threads' own tables.
    pub fn lost(&self) -> Lost {
        Lost {
            calls_without_table: self.calls_without_table.load(Relaxed),
            allocations: self.objects_without_table.load(Relaxed),
            methods: self.methods_left_out.load(Relaxed),
            methods_not_known: self.methods_not_known.load(Relaxed),
            sizes: self.sizes_not_known.load(Relaxed),
            ..Lost::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// .NET gives the number 7 to a method of module 1, unloads that, and gives 7 to another one.
    #[test]
    fn what_rests_on_an_unloaded_module_is_forgotten() {
        let mut known = ById::default();
        known.insert(7, "a method of 1", vec![1]);
        known.insert(8, "List<a type of 1>", vec![2, 1]);
        known.insert(9, "a method of 2", vec![2]);
        known.forget(1);
        known.insert(10, "nobody knows whose", vec![]);
        assert_eq!((known.get(7), known.get(8), known.get(9)), (None, None, Some("a method of 2")));
        known.forget(3);
        assert_eq!((known.get(9), known.get(10)), (Some("a method of 2"), None));
    }

    #[test]
    fn whose_objects_differ_in_size() {
        let whole = |name: &str| may_differ_in_size(&Name::Whole(name.to_string()));
        assert!(whole("System.String") && whole("Slot[]") && !whole("Small"));
        assert!(may_differ_in_size(&Name::Part("?[]".to_string())) && !may_differ_in_size(&Name::Part("List<?>".to_string())));
        assert!(may_differ_in_size(&Name::Unknown), "it may be a text");
    }

    /// .NET asks about method 7 at each place that calls it.
    #[test]
    fn an_unknown_method_counts_once() {
        let mut methods = Methods::default();
        assert!(methods.leaves_out(7, vec![1]));
        assert!(!methods.leaves_out(7, vec![1]) && !methods.leaves_out(7, vec![1]));
        assert!(methods.leaves_out(8, vec![]), "another one");
        methods.by_id.forget(1);
        assert!(methods.leaves_out(7, vec![2]), "the number stands for another method now");
    }
}
