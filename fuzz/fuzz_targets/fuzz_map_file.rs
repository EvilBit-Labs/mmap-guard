#![no_main]

use std::io::Write;

use libfuzzer_sys::fuzz_target;
use mmap_guard::map_file;
use tempfile::NamedTempFile;

fuzz_target!(|data: &[u8]| {
    // Write fuzzer-provided bytes to a temp file, then map it.
    let mut tmp = match NamedTempFile::new() {
        Ok(f) => f,
        // If temp file creation fails, the environment is broken and
        // the entire fuzz run is useless — panic to surface the issue.
        Err(e) => panic!("temp dir is broken — fuzzing is impossible: {e}"),
    };

    if tmp.write_all(data).is_err() || tmp.flush().is_err() {
        return; // I/O failure on temp file — not interesting
    }

    match map_file(tmp.path()) {
        Ok(mapped) => {
            // Round-trip integrity: mapped bytes must equal what we wrote.
            assert_eq!(&*mapped, data, "round-trip mismatch");
        }
        // No error is expected in this context: a fresh temp file has no lock
        // contention, and an empty file loads as zero bytes. Any error
        // indicates a bug or an environmental issue worth investigating.
        Err(e) => panic!("unexpected error for {} input bytes: {e}", data.len()),
    }
});
