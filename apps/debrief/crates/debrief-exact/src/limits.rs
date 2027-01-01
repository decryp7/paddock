//! How much the library keeps. It runs inside somebody's program, so everything that can grow has an end here, and whatever goes over an end is
//! counted and shown as "not recorded".
//!
//! A program with 32 bits has 2 GB of addresses for everything, so there the large tables are smaller.

const fn by_width(with_64: usize, with_32: usize) -> usize {
    if cfg!(target_pointer_width = "32") {
        with_32
    } else {
        with_64
    }
}

/// Methods that can be counted.
pub const METHODS: u32 = 16_384;
/// Methods that are known to be left out. Beyond that, .NET's question is answered anew each time, which is slower and not wrong.
pub const LEFT_OUT: usize = 65_536;
/// Calls inside each other on one thread.
pub const DEPTH: usize = 4_096;
/// Different pairs of caller and method on one thread.
pub const CALLERS: usize = 4_096;
/// Different pairs of type and method that made it, on one thread.
pub const ALLOCATIONS: usize = 8_192;
/// Threads at the same time. The table of a thread that has ended goes to the next one.
pub const THREADS: usize = by_width(256, 128);
/// Different types.
pub const CLASSES: usize = 65_536;
/// Collections that are listed one by one.
pub const COLLECTIONS: usize = 4_096;
/// Pictures of memory that are kept.
pub const PICTURES: usize = 64;
/// Objects in one picture.
pub const OBJECTS: usize = by_width(4_000_000, 1_000_000);
/// References between them.
pub const REFERENCES: usize = by_width(32_000_000, 4_000_000);
/// Roots in one picture.
pub const ROOTS: usize = by_width(8_000_000, 1_000_000);
/// Types that a picture lists, the largest first. It also says how many there are in all.
pub const PICTURE_TYPES: usize = 2_000;
/// Links in the chain that holds an object.
pub const CHAIN: usize = 256;
/// Types whose holders one picture looks for.
pub const WANTED: usize = 32;
/// Objects whose moves are followed.
pub const FOLLOWED: usize = by_width(1_000_000, 250_000);
/// Ranges of moved or surviving memory in one collection.
pub const RANGES: usize = by_width(4_000_000, 500_000);
/// Letters in a name.
pub const NAME: usize = 1_024;
/// Parameters or type arguments in one list.
pub const PARAMETERS: usize = 256;
/// Types inside each other, such as an array of lists of arrays.
pub const NESTED_TYPES: usize = 16;
/// Types that stand inside each other in the source.
pub const OUTER_TYPES: usize = 16;
/// Bytes of a request for a picture.
pub const REQUEST: u64 = 65_536;
