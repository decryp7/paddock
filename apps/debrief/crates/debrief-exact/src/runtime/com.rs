//! The two interfaces of .NET that the library asks: `ICorProfilerInfo3` and `IMetaDataImport`.
//!
//! Both are tables of functions. The numbers below are the places in those tables, read from .NET's own `corprof.h` and `cor.h`. They never change:
//! Microsoft adds new functions in new interfaces. Every function here turns a failed call into `None`.

use crate::limits;
use std::ffi::c_void;
use std::ptr::{null, null_mut};

/// A result of .NET: below 0 is a failure.
pub type Hr = i32;
/// An interface of .NET.
pub type Object = *mut c_void;

pub const S_OK: Hr = 0;
pub const E_FAIL: Hr = 0x8000_4005_u32 as Hr;
pub const E_NOINTERFACE: Hr = 0x8000_4002_u32 as Hr;
pub const CLASS_E_NOAGGREGATION: Hr = 0x8004_0110_u32 as Hr;
pub const CLASS_E_CLASSNOTAVAILABLE: Hr = 0x8004_0111_u32 as Hr;
/// "Run on without me". Into the event log of Windows .NET then writes an information, and for every other failing answer an error
/// (`profilinghelper.cpp` of coreclr v1.0.0, which still holds the part for .NET Framework).
pub const CANCEL: Hr = 0x8013_1375_u32 as Hr;

/// The name of an interface or class.
#[repr(C)]
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct Guid(pub u32, pub u16, pub u16, pub [u8; 8]);

pub const IID_UNKNOWN: Guid = Guid(0, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);
pub const IID_CLASS_FACTORY: Guid = Guid(1, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);
pub const IID_CALLBACKS: [Guid; 3] = [
    Guid(0x176F_BED1, 0xA55C, 0x4796, [0x98, 0xCA, 0xA9, 0xDA, 0x0E, 0xF8, 0x83, 0xE7]),
    Guid(0x8A8C_C829, 0xCCF2, 0x49FE, [0xBB, 0xAE, 0x0F, 0x02, 0x22, 0x28, 0x07, 0x1A]),
    Guid(0x4FD2_ED52, 0x7731, 0x4B8D, [0x94, 0x69, 0x03, 0xD2, 0xCC, 0x30, 0x86, 0xC5]),
];
const IID_INFO3: Guid = Guid(0xB555_ED4F, 0x452A, 0x4E54, [0x8B, 0x39, 0xB5, 0x36, 0x0B, 0xAD, 0x32, 0xA0]);
const IID_IMPORT: Guid = Guid(0x7DAC_8207, 0xD3AE, 0x4C75, [0x9B, 0x67, 0x92, 0x80, 0x1A, 0x49, 0x7D, 0x44]);

/// What .NET shall report (`COR_PRF_MONITOR`).
pub mod events {
    pub const MODULES: u32 = 0x4;
    pub const COMPILED: u32 = 0x20;
    pub const EXCEPTIONS: u32 = 0x40;
    pub const COLLECTIONS: u32 = 0x80;
    pub const OBJECTS: u32 = 0x100;
    pub const CALLS: u32 = 0x1000;
    pub const PAUSES: u32 = 0x1_0000;
    pub const NOTHING_MELTED: u32 = 0x20_0000;
    /// Has to be there for [`OBJECTS`]: .NET then uses slower code for new objects.
    pub const OBJECTS_POSSIBLE: u32 = 0x80_0000;
}

/// Calls the function at a place of an object's table.
macro_rules! call {
    ($object:expr, $place:literal, ($($ty:ty),*) -> $result:ty, $($argument:expr),* $(,)?) => {{
        let object: Object = $object;
        // SAFETY: the caller holds a live object of the interface whose table has this function at this place.
        let function: unsafe extern "system" fn(Object $(, $ty)*) -> $result = std::mem::transmute(*(*object.cast::<*const *const c_void>()).add($place));
        function(object $(, $argument)*)
    }};
}

/// Asks for a text that says how long it is. `ask` gets a buffer and where the length goes.
fn text(mut ask: impl FnMut(*mut u16, u32, *mut u32) -> Hr) -> Option<String> {
    let mut buffer = vec![0u16; 256];
    for _ in 0..2 {
        let mut length = 0;
        if ask(buffer.as_mut_ptr(), buffer.len() as u32, &mut length) < 0 {
            return None;
        }
        let length = length as usize;
        if length <= buffer.len() {
            // The length counts the zero at the end.
            return Some(String::from_utf16_lossy(buffer.get(..length.saturating_sub(1))?));
        }
        buffer.resize(length.min(4 * limits::NAME), 0);
    }
    Some(String::from_utf16_lossy(&buffer).trim_end_matches('\0').to_string())
}

/// .NET's answers about the running program. It lives as long as the program.
#[derive(Debug, Clone, Copy)]
pub struct Info(Object);

// SAFETY: Microsoft documents `ICorProfilerInfo` as free-threaded; the pointer is never released.
unsafe impl Send for Info {}
// SAFETY: as above.
unsafe impl Sync for Info {}

/// A method, as .NET knows it while the program runs.
#[derive(Debug, Clone)]
pub struct Function {
    /// Its class with type arguments; 0 when .NET can't say.
    pub class: usize,
    /// Its module.
    pub module: usize,
    /// Its number in the module's tables.
    pub token: u32,
    /// Its own type arguments.
    pub arguments: Vec<usize>,
}

/// A class, as .NET knows it while the program runs.
#[derive(Debug, Clone)]
pub struct Class {
    /// Its module.
    pub module: usize,
    /// Its number in the module's tables.
    pub token: u32,
    /// Its base class, or 0.
    pub parent: usize,
    /// Its type arguments.
    pub arguments: Vec<usize>,
}

/// A range of memory of one generation (`COR_PRF_GC_GENERATION_RANGE`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Range {
    /// 0 to 2, 3 for large and 4 for pinned objects.
    pub generation: u32,
    pub start: usize,
    pub length: usize,
    pub reserved: usize,
}

/// .NET fills lists in the way it fills texts: it says how many there are. At most `most` are taken.
fn list<T: Clone + Default>(first: usize, most: usize, mut ask: impl FnMut(u32, *mut u32, *mut T) -> Hr) -> Option<Vec<T>> {
    let mut all = vec![T::default(); first];
    for _ in 0..2 {
        let mut count = 0;
        if ask(all.len() as u32, &mut count, all.as_mut_ptr()) < 0 {
            return None;
        }
        let count = count as usize;
        if count <= all.len() {
            all.truncate(count);
            return Some(all);
        }
        all.resize(count.min(most), T::default());
    }
    Some(all)
}

impl Info {
    /// Takes the interface out of what `Initialize` gets.
    ///
    /// # Safety
    /// `unknown` is the object that .NET handed to `Initialize`.
    pub unsafe fn from(unknown: Object) -> Result<Info, Hr> {
        let mut info = null_mut();
        let hr = call!(unknown, 0, (*const Guid, *mut Object) -> Hr, &IID_INFO3, &mut info);
        if hr < 0 {
            Err(hr)
        } else if info.is_null() {
            Err(E_NOINTERFACE)
        } else {
            Ok(Info(info))
        }
    }

    pub fn set_events(self, mask: u32) -> Hr {
        unsafe { call!(self.0, 16, (u32) -> Hr, mask) }
    }

    /// Sets who decides for each method whether its calls are reported, and under which number.
    pub fn set_chooser(self, chooser: unsafe extern "system" fn(usize, *const c_void, *mut i32) -> usize) -> Hr {
        unsafe { call!(self.0, 59, (*const c_void, *const c_void) -> Hr, chooser as *const c_void, null()) }
    }

    pub fn set_hooks(self, hooks: super::hooks::Hooks) -> Hr {
        unsafe {
            call!(self.0, 61, (*const c_void, *const c_void, *const c_void) -> Hr, hooks.enter as *const c_void, hooks.leave as *const c_void, hooks.tail as *const c_void)
        }
    }

    /// 1 for .NET Framework, 2 for modern .NET, and the version.
    pub fn version(self) -> Option<(u32, [u16; 4])> {
        let (mut instance, mut kind, mut v) = (0u16, 0u32, [0u16; 4]);
        let [a, b, c, d] = &mut v;
        let hr = unsafe {
            call!(self.0, 67, (*mut u16, *mut u32, *mut u16, *mut u16, *mut u16, *mut u16, u32, *mut u32, *mut u16) -> Hr,
                &mut instance, &mut kind, a, b, c, d, 0, null_mut(), null_mut())
        };
        (hr >= 0).then_some((kind, v))
    }

    /// An object's size on the heap: .NET names the bare size, and the heap rounds up to whole words.
    pub fn object_bytes(self, object: usize) -> Option<u32> {
        const WORD: u32 = size_of::<usize>() as u32;
        let mut bytes = 0;
        let hr = unsafe { call!(self.0, 10, (usize, *mut u32) -> Hr, object, &mut bytes) };
        (hr >= 0).then(|| bytes.saturating_add(WORD - 1) / WORD * WORD)
    }

    /// For an array its element: the built-in type's code, the class (0 for a built-in one) and the dimensions.
    pub fn array(self, class: usize) -> Option<(u32, usize, u32)> {
        let (mut code, mut element, mut rank) = (0, 0, 0);
        let hr = unsafe { call!(self.0, 11, (usize, *mut u32, *mut usize, *mut u32) -> Hr, class, &mut code, &mut element, &mut rank) };
        (hr == S_OK).then_some((code, element, rank))
    }

    pub fn class(self, class: usize) -> Option<Class> {
        let (mut module, mut token, mut parent) = (0, 0, 0);
        let arguments = list(8, limits::PARAMETERS, |room, count, to| unsafe {
            call!(self.0, 41, (usize, *mut usize, *mut u32, *mut usize, u32, *mut u32, *mut usize) -> Hr,
                class, &mut module, &mut token, &mut parent, room, count, to)
        })?;
        Some(Class {
            module,
            token,
            parent,
            arguments,
        })
    }

    pub fn function(self, function: usize) -> Option<Function> {
        let (mut class, mut module, mut token) = (0, 0, 0);
        let arguments = list(8, limits::PARAMETERS, |room, count, to| unsafe {
            call!(self.0, 38, (usize, usize, *mut usize, *mut usize, *mut u32, u32, *mut u32, *mut usize) -> Hr,
                function, 0, &mut class, &mut module, &mut token, room, count, to)
        })?;
        Some(Function {
            class,
            module,
            token,
            arguments,
        })
    }

    /// The path of a module; empty for one that the program made in memory.
    pub fn module_path(self, module: usize) -> Option<String> {
        let (mut base, mut assembly) = (null(), 0);
        text(|to, room, length| unsafe {
            call!(self.0, 20, (usize, *mut *const u8, u32, *mut u32, *mut u16, *mut usize) -> Hr, module, &mut base, room, length, to, &mut assembly)
        })
    }

    /// The tables of a module.
    pub fn tables(self, module: usize) -> Option<Tables> {
        let mut tables = null_mut();
        let hr = unsafe { call!(self.0, 21, (usize, u32, *const Guid, *mut Object) -> Hr, module, 0, &IID_IMPORT, &mut tables) };
        // 1 means "this module has none": a success without an object.
        (hr == S_OK && !tables.is_null()).then_some(Tables(tables))
    }

    /// Where the fields that a class adds to its base class stand in an object: number and place.
    pub fn fields(self, class: usize) -> Option<Vec<[u32; 2]>> {
        let mut bytes = 0;
        list(64, 65_536, |room, count, to: *mut [u32; 2]| unsafe {
            call!(self.0, 40, (usize, *mut [u32; 2], u32, *mut u32, *mut u32) -> Hr, class, to, room, count, &mut bytes)
        })
    }

    /// The heap's memory now.
    pub fn ranges(self) -> Option<Vec<Range>> {
        list(256, 1 << 20, |room, count, to| unsafe {
            call!(self.0, 54, (u32, *mut u32, *mut Range) -> Hr, room, count, to)
        })
    }

    /// Collects everything, so that .NET lists what is alive. Never from a thread of the program.
    pub fn collect(self) -> Hr {
        unsafe { call!(self.0, 28, () -> Hr,) }
    }
}

/// The tables of one module: names of types, methods and fields.
#[derive(Debug)]
pub struct Tables(Object);

impl Drop for Tables {
    fn drop(&mut self) {
        // The count that is left says nothing to us.
        let _left = unsafe { call!(self.0, 2, () -> u32,) };
    }
}

impl Tables {
    /// The module's own name, for one without a file.
    pub fn module_name(&self) -> Option<String> {
        text(|to, room, length| unsafe { call!(self.0, 10, (*mut u16, u32, *mut u32, *mut Guid) -> Hr, to, room, length, null_mut()) })
    }

    pub fn type_name(&self, token: u32) -> Option<String> {
        text(|to, room, length| unsafe {
            call!(self.0, 12, (u32, *mut u16, u32, *mut u32, *mut u32, *mut u32) -> Hr, token, to, room, length, null_mut(), null_mut())
        })
    }

    /// The name of a type of another module.
    pub fn foreign_type_name(&self, token: u32) -> Option<String> {
        text(|to, room, length| unsafe {
            call!(self.0, 14, (u32, *mut u32, *mut u16, u32, *mut u32) -> Hr, token, null_mut(), to, room, length)
        })
    }

    /// The type around a type.
    pub fn outer_type(&self, token: u32) -> Option<u32> {
        let mut outer = 0;
        let hr = unsafe { call!(self.0, 62, (u32, *mut u32) -> Hr, token, &mut outer) };
        (hr >= 0 && outer != 0).then_some(outer)
    }

    /// A method's type, name and signature.
    pub fn method(&self, token: u32) -> Option<(u32, String, Vec<u8>)> {
        let (mut of, mut signature, mut bytes) = (0, null::<u8>(), 0);
        let name = text(|to, room, length| unsafe {
            call!(self.0, 30, (u32, *mut u32, *mut u16, u32, *mut u32, *mut u32, *mut *const u8, *mut u32, *mut u32, *mut u32) -> Hr,
                token, &mut of, to, room, length, null_mut(), &mut signature, &mut bytes, null_mut(), null_mut())
        })?;
        let signature = if signature.is_null() {
            Vec::new()
        } else {
            // SAFETY: .NET names `bytes` bytes inside the module's tables, which live as long as this object.
            unsafe { std::slice::from_raw_parts(signature, bytes as usize) }.to_vec()
        };
        Some((of, name, signature))
    }

    pub fn field_name(&self, token: u32) -> Option<String> {
        let n = null_mut;
        text(|to, room, length| unsafe {
            call!(self.0, 57, (u32, *mut u32, *mut u16, u32, *mut u32, *mut u32, *mut *const u8, *mut u32, *mut u32, *mut *const c_void, *mut u32) -> Hr,
                token, null_mut(), to, room, length, n(), null_mut(), n(), n(), null_mut(), n())
        })
    }
}
