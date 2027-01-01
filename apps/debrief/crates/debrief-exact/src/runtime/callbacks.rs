//! The table of functions that .NET calls (`ICorProfilerCallback3`), and the small object that hands it out.
//!
//! On 32-bit Windows a function takes its arguments off the stack itself. So a place that we don't use needs a function with the right number of
//! arguments too: one too few, and the program's stack is wrong after the first call. [`ARGUMENTS`] holds the numbers of `corprof.h`, and the
//! compiler checks each function of ours against it.

use super::com::{
    Guid, Hr, Object, CANCEL, CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_NOINTERFACE, IID_CALLBACKS, IID_CLASS_FACTORY,
    IID_UNKNOWN, S_OK,
};
use super::{calls, guard, memory, writer};
use std::ffi::c_void;
use std::ptr::null_mut;

/// How many words each function takes, without the object itself.
#[rustfmt::skip]
const ARGUMENTS: [u8; 83] = [
    // 0: QueryInterface, AddRef, Release
    2, 0, 0,
    // 3: Initialize, Shutdown
    1, 0,
    // 5: AppDomainCreation, AppDomainShutdown, AssemblyLoad, AssemblyUnload, ModuleLoad, ModuleUnload (started, finished), ModuleAttachedToAssembly
    1, 2, 1, 2, 1, 2, 1, 2, 1, 2, 1, 2, 2,
    // 18: ClassLoad, ClassUnload (started, finished), FunctionUnloadStarted
    1, 2, 1, 2, 1,
    // 23: JITCompilation, JITCachedFunctionSearch (started, finished), JITFunctionPitched, JITInlining
    2, 3, 2, 2, 1, 3,
    // 29: ThreadCreated, ThreadDestroyed, ThreadAssignedToOSThread
    1, 1, 2,
    // 32: eight of remoting
    0, 2, 2, 0, 2, 0, 0, 2,
    // 40: UnmanagedToManagedTransition, ManagedToUnmanagedTransition
    2, 2,
    // 42: RuntimeSuspend (started, finished, aborted), RuntimeResume (started, finished), RuntimeThread (suspended, resumed)
    1, 0, 0, 0, 0, 1, 1,
    // 49: MovedReferences, ObjectAllocated, ObjectsAllocatedByClass, ObjectReferences, RootReferences
    4, 2, 3, 4, 2,
    // 54: ExceptionThrown, ExceptionSearch (function, filter: enter, leave; catcher found), ExceptionOSHandler (enter, leave)
    1, 1, 0, 1, 0, 1, 1, 1,
    // 62: ExceptionUnwind (function, finally: enter, leave), ExceptionCatcher (enter, leave)
    1, 0, 1, 0, 2, 0,
    // 68: COMClassicVTable (created, destroyed), ExceptionCLRCatcher (found, execute)
    4, 3, 0, 0,
    // 72: ThreadNameChanged, GarbageCollectionStarted, SurvivingReferences, GarbageCollectionFinished
    3, 3, 3, 0,
    // 76: FinalizeableObjectQueued, RootReferences2, HandleCreated, HandleDestroyed
    2, 5, 2, 1,
    // 80: InitializeForAttach, ProfilerAttachComplete, ProfilerDetachSucceeded
    3, 0, 0,
];

macro_rules! functions {
    ($($count:literal $unused:ident $put:ident ($($argument:ident),*);)*) => {
        $(
            unsafe extern "system" fn $unused(_: Object $(, $argument: usize)*) -> Hr {
                let _unused = ($($argument,)*);
                S_OK
            }
            impl Table {
                /// Puts a function in its place. The compiler stops a wrong number of arguments.
                const fn $put(mut self, place: usize, function: unsafe extern "system" fn(Object $(, word!($argument))*) -> Hr) -> Table {
                    assert!(ARGUMENTS[place] == $count, "the function takes another number of arguments");
                    self.0[place] = function as *const c_void;
                    self
                }
            }
        )*
        const UNUSED: [*const c_void; 6] = [$($unused as *const c_void),*];
    };
}
/// Every argument is one word: a number, or an address.
macro_rules! word {
    ($argument:ident) => {
        usize
    };
}

functions! {
    0 unused_0 put_0 ();
    1 unused_1 put_1 (a);
    2 unused_2 put_2 (a, b);
    3 unused_3 put_3 (a, b, c);
    4 unused_4 put_4 (a, b, c, d);
    5 unused_5 put_5 (a, b, c, d, e);
}

#[repr(C)]
struct Table([*const c_void; 83]);
// SAFETY: addresses of functions, never changed.
unsafe impl Sync for Table {}

impl Table {
    const fn unused() -> Table {
        let mut table = [std::ptr::null(); 83];
        let mut place = 0;
        while place < table.len() {
            table[place] = UNUSED[ARGUMENTS[place] as usize];
            place += 1;
        }
        Table(table)
    }

    /// The first three, which every interface has.
    const fn object(mut self, query: unsafe extern "system" fn(Object, *const Guid, *mut Object) -> Hr) -> Table {
        self.0[0] = query as *const c_void;
        self.0[1] = counted as *const c_void;
        self.0[2] = counted as *const c_void;
        self
    }
}

static CALLBACKS: Table = Table::unused()
    .object(query)
    .put_1(3, initialize)
    .put_0(4, shutdown)
    .put_1(15, calls::unloads)
    .put_3(24, calls::compiled)
    .put_3(28, calls::melts)
    .put_1(42, memory::stops)
    .put_0(46, memory::runs_again)
    .put_4(49, memory::moved)
    .put_2(50, memory::allocated)
    .put_4(52, memory::references)
    .put_1(54, calls::thrown)
    .put_1(62, calls::unwind_begins)
    .put_0(63, calls::unwind_ends)
    .put_3(73, memory::collection_begins)
    .put_3(74, memory::stayed)
    .put_0(75, memory::collection_ends)
    .put_5(77, memory::roots);

/// An object of ours: nothing but its table. It lives as long as the library.
#[repr(transparent)]
struct Instance<T: 'static>(&'static T);

static PROFILER: Instance<Table> = Instance(&CALLBACKS);

fn address<T>(of: &'static Instance<T>) -> Object {
    std::ptr::from_ref(of).cast_mut().cast()
}

/// `AddRef` and `Release`: nothing is ever freed, so nobody counts.
unsafe extern "system" fn counted(_: Object) -> u32 {
    1
}

unsafe extern "system" fn query(this: Object, wanted: *const Guid, to: *mut Object) -> Hr {
    // SAFETY: .NET gives a name and a place for the answer.
    unsafe {
        let known = *wanted == IID_UNKNOWN || IID_CALLBACKS.contains(&*wanted);
        *to = if known { this } else { null_mut() };
        if known {
            S_OK
        } else {
            E_NOINTERFACE
        }
    }
}

unsafe extern "system" fn initialize(_: Object, unknown: usize) -> Hr {
    guard(CANCEL, || super::initialize(unknown as Object))
}

unsafe extern "system" fn shutdown(_: Object) -> Hr {
    guard(S_OK, || {
        writer::finish();
        S_OK
    })
}

// ---- the object that makes the other one (`IClassFactory`)

#[repr(C)]
struct Factory {
    query: unsafe extern "system" fn(Object, *const Guid, *mut Object) -> Hr,
    add: unsafe extern "system" fn(Object) -> u32,
    release: unsafe extern "system" fn(Object) -> u32,
    create: unsafe extern "system" fn(Object, Object, *const Guid, *mut Object) -> Hr,
    lock: unsafe extern "system" fn(Object, usize) -> Hr,
}

static FACTORY: Factory = Factory {
    query: query_factory,
    add: counted,
    release: counted,
    create,
    lock: unused_1,
};
static MAKER: Instance<Factory> = Instance(&FACTORY);

unsafe extern "system" fn query_factory(this: Object, wanted: *const Guid, to: *mut Object) -> Hr {
    // SAFETY: .NET gives a name and a place for the answer.
    unsafe {
        let known = *wanted == IID_UNKNOWN || *wanted == IID_CLASS_FACTORY;
        *to = if known { this } else { null_mut() };
        if known {
            S_OK
        } else {
            E_NOINTERFACE
        }
    }
}

unsafe extern "system" fn create(_: Object, outer: Object, wanted: *const Guid, to: *mut Object) -> Hr {
    if outer.is_null() {
        // SAFETY: as in `query`.
        unsafe { query(address(&PROFILER), wanted, to) }
    } else {
        CLASS_E_NOAGGREGATION
    }
}

/// [`settings::CLSID`](crate::settings::CLSID) in the form that .NET hands over.
const CLASS: Guid = Guid(0x9D3A_6C0E, 0x52B7, 0x4E0B, [0x8F, 0x1C, 0x6A, 0x4E, 0x2D, 0x7B, 0x91, 0x5F]);

/// The one function that the library exports. .NET loads the library and asks it for the profiler.
///
/// # Safety
/// .NET calls it: two names, and a place for the answer.
#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(class: *const Guid, wanted: *const Guid, to: *mut Object) -> Hr {
    // SAFETY: as above.
    unsafe {
        if *class == CLASS {
            query_factory(address(&MAKER), wanted, to)
        } else {
            *to = null_mut();
            CLASS_E_CLASSNOTAVAILABLE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_class_is_the_one_that_debrief_names() {
        let Guid(a, b, c, d) = CLASS;
        let tail: String = d[2..].iter().map(|x| format!("{x:02X}")).collect();
        assert_eq!(
            format!("{{{a:08X}-{b:04X}-{c:04X}-{:02X}{:02X}-{tail}}}", d[0], d[1]),
            crate::settings::CLSID
        );
    }

    /// A panic while we start. Any other failing answer would be an error in the event log of Windows.
    #[cfg(feature = "red-proof")]
    #[test]
    fn a_panic_at_the_start_asks_dotnet_to_go_on_without_us() {
        use crate::settings::{FAULT, OUT, PARENT};
        let folder = tempfile::tempdir().unwrap();
        let mut env = paddock_testkit::env_lock();
        env.set(OUT, folder.path().join("run.nettrace"));
        env.set(PARENT, super::super::parent::parent().unwrap().to_string());
        env.set(FAULT, "panic");
        let before = super::super::CAUGHT.load(std::sync::atomic::Ordering::Relaxed);
        let answer = unsafe { initialize(null_mut(), 0) };
        // The start silences panics. Without this nobody would see why a check below failed.
        drop(std::panic::take_hook());
        assert_eq!(
            super::super::CAUGHT.load(std::sync::atomic::Ordering::Relaxed),
            before + 1,
            "it did panic"
        );
        assert_eq!(answer, CANCEL);
    }

    /// The way that .NET goes: library, factory, profiler. And what it gets for names that are not ours.
    #[test]
    fn the_way_from_the_library_to_the_profiler() {
        unsafe {
            let (mut maker, mut profiler) = (null_mut(), null_mut());
            assert_eq!(DllGetClassObject(&CLASS, &IID_CLASS_FACTORY, &mut maker), S_OK);
            let table = *maker.cast::<*const Factory>();
            for wanted in IID_CALLBACKS {
                assert_eq!(((*table).create)(maker, null_mut(), &wanted, &mut profiler), S_OK);
                assert_eq!(profiler, address(&PROFILER));
            }
            assert_eq!(((*table).create)(maker, null_mut(), &CLASS, &mut profiler), E_NOINTERFACE);
            assert!(profiler.is_null());
            assert_eq!(((*table).create)(maker, maker, &IID_UNKNOWN, &mut profiler), CLASS_E_NOAGGREGATION);
            assert_eq!(
                DllGetClassObject(&IID_UNKNOWN, &IID_CLASS_FACTORY, &mut maker),
                CLASS_E_CLASSNOTAVAILABLE
            );
            assert!(maker.is_null());
        }
    }
}
