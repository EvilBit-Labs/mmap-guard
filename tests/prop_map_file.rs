//! Property tests for `map_file` round-trip integrity.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::Write;

use proptest::prelude::*;
use tempfile::NamedTempFile;

use mmap_guard::map_file;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Writing arbitrary bytes to a temp file and mapping it back must
    /// produce identical contents (round-trip integrity).
    #[test]
    fn prop_map_file_roundtrip(data in proptest::collection::vec(any::<u8>(), 0..65_536)) {
        let mut tmp = NamedTempFile::new().expect("failed to create temp file");
        tmp.write_all(&data).expect("failed to write");
        tmp.flush().expect("failed to flush");

        let mapped = map_file(tmp.path()).expect("map_file failed");
        prop_assert_eq!(&*mapped, &data[..]);
    }

}

/// Empty files load successfully as zero bytes.
#[test]
fn map_file_returns_empty_for_empty_file() {
    let tmp = NamedTempFile::new().expect("failed to create temp file");
    let data = map_file(tmp.path()).expect("empty file should succeed");
    assert!(data.is_empty(), "expected zero bytes");
}
