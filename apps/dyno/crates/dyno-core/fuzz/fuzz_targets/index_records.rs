//! Any bytes, with any row bounds, read as a saved disk map: a typed error or an index, never a panic or a large allocation.
#![no_main]

use dyno_core::disk::index::{DiskIndex, RecordBounds, RecordWriter, ScanLimits, Sizes, RECORD_FORMAT};
use dyno_core::disk::reason::UnreadableReason;
use dyno_core::time::Timestamp;
use libfuzzer_sys::fuzz_target;
use std::sync::OnceLock;

/// A small map as the writer saves it, and how many nodes it has.
fn saved() -> &'static (Vec<u8>, u64) {
    static SAVED: OnceLock<(Vec<u8>, u64)> = OnceLock::new();
    SAVED.get_or_init(|| {
        let limits = ScanLimits {
            max_nodes: 100,
            notable_bytes: 1000,
            max_hard_links: 10,
        };
        let mut map = DiskIndex::new("vol", limits);
        let root = map.root();
        let folder = map.add_folder(root, "a").expect("there is room");
        map.add_file(folder, "big", Sizes::same(5000), Timestamp(50));
        map.add_file(folder, "small", Sizes::same(10), Timestamp(60));
        map.finish_listing(folder);
        let locked = map.add_folder(root, "locked").expect("there is room");
        map.mark_unreadable(locked, UnreadableReason::NeedsFullDiskAccess);
        map.add_mount_point(root, "mnt");
        map.finish_listing(root);
        let bytes = RecordWriter::new(&map).next_chunk(usize::MAX).expect("a map has bytes");
        let nodes = map.len() as u64;
        // Without this the changes below would be made to something that is refused anyway.
        assert!(
            DiskIndex::from_records(&bytes, bounds(nodes, &bytes)).is_ok(),
            "a saved map reads back"
        );
        (bytes, nodes)
    })
}

fn bounds(nodes: u64, bytes: &[u8]) -> RecordBounds {
    RecordBounds {
        format: RECORD_FORMAT,
        nodes,
        stored_bytes: bytes.len() as u64,
    }
}

fuzz_target!(|data: &[u8]| {
    // The bounds claim the stream's own length and the node count its header names, the case that gets furthest.
    let nodes = data
        .get(8..12)
        .map_or(1, |b| u64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]])));
    let _ = DiskIndex::from_records(data, bounds(nodes, data));

    // Bytes at random hardly ever get past the header (run 15337). So they also change a real map: three bytes are one place and its new value.
    let (real, nodes) = saved();
    let mut changed = real.clone();
    for edit in data.chunks_exact(3).take(64) {
        let at = usize::from(u16::from_le_bytes([edit[0], edit[1]])) % changed.len();
        changed[at] = edit[2];
    }
    let _ = DiskIndex::from_records(&changed, bounds(*nodes, &changed));
});
