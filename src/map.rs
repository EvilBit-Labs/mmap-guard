//! Memory-mapped file construction with pre-flight checks.
//!
//! # Safety argument
//!
//! The single `unsafe` block in this module calls [`memmap2::Mmap::map()`].
//! The safety invariants are upheld as follows:
//!
//! - The file is opened **read-only** — no mutable aliasing is possible through
//!   this crate.
//! - The [`std::fs::File`] handle is kept alive for the lifetime of the
//!   [`Mmap`] (both are moved into the returned [`FileData`]).
//! - Callers receive `&[u8]` with a lifetime tied to [`FileData`], preventing
//!   use-after-unmap.
//!
//! An input whose size is zero at the pre-flight check is not mapped at all.
//!
//! See [`map_file`] for error kinds and known limitations.

use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, Read};
use std::path::Path;

use fs4::FileExt;
use memmap2::Mmap;

use crate::FileData;

/// Memory-map a file for read-only access.
///
/// Opens the file at `path`, takes a shared advisory lock, then memory-maps it
/// read-only. Returns memory-mapped [`FileData`] for a non-empty file and an
/// empty heap buffer for an empty one.
///
/// # Empty files
///
/// An empty regular file is not mapped. It returns a [`FileData`] holding an
/// empty heap buffer, so the result always dereferences to a valid (possibly
/// empty) slice. Lock contention on an empty file still returns `WouldBlock`,
/// but the returned value does not retain a lock.
///
/// # Errors
///
/// Returns [`io::Error`] with the following kinds:
///
/// | Condition | `io::ErrorKind` |
/// |---|---|
/// | File not found | `NotFound` (OS-native) |
/// | Permission denied | `PermissionDenied` (OS-native) |
/// | File metadata unreadable | OS-native kind |
/// | Advisory lock not immediately available | `WouldBlock` |
/// | Lock cannot be taken for another reason (I/O failure, or an input without advisory-lock support such as a pipe on macOS) | OS-native kind |
/// | Size is zero but the input is not an empty regular file (device, pseudo-file, a file written to during the call, or a zero-size file that cannot be read) | `InvalidInput` |
/// | `mmap` syscall failure | OS-native kind from `memmap2` |
///
/// # Known Limitations
///
/// Advisory locks acquired by this function are **cooperative** — they are
/// only effective when all processes accessing the file honour the same
/// locking protocol. If another process truncates the file without
/// acquiring an advisory lock first, the OS may still deliver `SIGBUS`
/// (Unix) or an access violation (Windows) when the memory-mapped region
/// is read. This is an inherent limitation of memory-mapped I/O and cannot
/// be fully prevented by this crate.
///
/// On Unix the file is opened with `O_NONBLOCK`, so a FIFO with no writer or
/// a streaming pseudo-file (for example Linux `/proc/kmsg`) is rejected
/// instead of making the call wait. The flag has no effect on regular files.
///
/// # Examples
///
/// ```no_run
/// use mmap_guard::map_file;
///
/// let data = map_file("/usr/share/dict/words")?;
/// println!("file size: {} bytes", data.len());
/// # Ok::<(), std::io::Error>(())
/// ```
#[must_use = "the returned FileData owns the data and, for a mapped file, the advisory lock"]
pub fn map_file(path: impl AsRef<Path>) -> io::Result<FileData> {
    let path = path.as_ref();
    let file = open_read_only(path)?;

    // Lock before looking at the size, so a file that a writer locked before
    // truncating it for a rewrite reports contention, not "empty".
    match FileExt::try_lock_shared(&file) {
        Ok(()) => {} // Lock acquired successfully.
        Err(fs4::TryLockError::WouldBlock) => {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                format!("file is locked by another process: {}", path.display()),
            ));
        }
        Err(fs4::TryLockError::Error(e)) => {
            return Err(io::Error::new(
                e.kind(),
                format!("failed to acquire shared lock on {}: {e}", path.display()),
            ));
        }
    }

    let metadata = file.metadata()?;
    if metadata.len() == 0 {
        if let Some(empty) = load_zero_size(&file, &metadata, path)? {
            return Ok(empty);
        }
    }

    // SAFETY: The file is opened read-only, so this crate creates no mutable
    // alias of the mapping. A shared advisory lock is acquired before mapping;
    // it stops cooperating writers from truncating or rewriting the file, but
    // a process that ignores the lock can still do either (SIGBUS on
    // truncation, changed bytes on overwrite). That residual risk is
    // documented and accepted. Both the `Mmap` and the lock-owning `File` are
    // moved into the returned `FileData`, ensuring the lock and mapping live
    // and die together. Callers receive `&[u8]` with a lifetime tied to
    // `FileData`, preventing use-after-unmap.
    let mmap = unsafe { Mmap::map(&file)? };

    Ok(FileData::mapped(mmap, file))
}

/// Open `path` read-only, without waiting on inputs that are not ready.
fn open_read_only(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    // Without O_NONBLOCK, `open` waits on a FIFO that has no writer and the
    // zero-size probe waits on a streaming pseudo-file. Regular files ignore it.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NONBLOCK);
    options.open(path)
}

/// Handle an input that reported a size of zero.
///
/// Only a regular file that is really at end-of-file counts as empty. Devices
/// and pseudo-files (such as Linux `/proc` entries) also report a
/// size of zero while holding data, and returning success for them would
/// silently drop that data.
///
/// Returns `Ok(None)` when the file is no longer empty and should be mapped.
fn load_zero_size(file: &File, metadata: &Metadata, path: &Path) -> io::Result<Option<FileData>> {
    let reject = |reason: &dyn std::fmt::Display| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "file reports a size of zero but is not an empty regular file: {} ({reason})",
                path.display()
            ),
        )
    };

    if !metadata.is_file() {
        return Err(reject(&"not a regular file"));
    }

    let mut probe = Vec::new();
    match file.take(1).read_to_end(&mut probe) {
        Ok(0) => Ok(Some(FileData::loaded(probe))),
        // A writer that skipped the lock filled the file after the size check.
        Ok(_) if file.metadata()?.len() > 0 => Ok(None),
        Ok(_) => Err(reject(&"it holds data")),
        Err(e) => Err(reject(&e)),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::io::Write;

    use tempfile::NamedTempFile;

    use super::*;

    #[test]
    fn map_file_reads_content() {
        let mut tmp = NamedTempFile::new().expect("failed to create temp file");
        tmp.write_all(b"hello mmap").expect("failed to write");
        tmp.flush().expect("failed to flush");

        let data = map_file(tmp.path()).expect("map_file failed");
        assert_eq!(&*data, b"hello mmap");
    }

    #[test]
    fn map_file_returns_empty_loaded_for_empty_file() {
        let tmp = NamedTempFile::new().expect("failed to create temp file");

        let data = map_file(tmp.path()).expect("empty file should succeed");
        assert!(data.is_empty(), "expected zero bytes");
        assert!(!data.is_mapped(), "an empty file must not be mapped");
    }

    #[test]
    fn map_file_maps_one_byte_file() {
        let mut tmp = NamedTempFile::new().expect("failed to create temp file");
        tmp.write_all(b"x").expect("failed to write");
        tmp.flush().expect("failed to flush");

        let data = map_file(tmp.path()).expect("map_file failed");
        assert_eq!(&*data, b"x");
        assert!(data.is_mapped(), "a non-empty file must be mapped");
    }

    /// `/dev/null` reports size 0 but is not a regular file, so it must not
    /// be reported as a successfully loaded empty file.
    #[cfg(unix)]
    #[test]
    fn map_file_rejects_zero_size_device() {
        let err = map_file("/dev/null").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert!(
            err.to_string().contains("/dev/null"),
            "error should mention the file path: {err}"
        );
    }

    /// The Windows null device must not be reported as an empty file. Windows
    /// refuses to report metadata for it (`ERROR_INVALID_FUNCTION`, code 1),
    /// so it fails with that OS error before the size check.
    #[cfg(windows)]
    #[test]
    fn map_file_rejects_null_device() {
        let err = map_file("NUL").unwrap_err();
        assert_eq!(err.raw_os_error(), Some(1), "got: {err:?}");
    }

    /// A FIFO with no writer must fail at once, not wait for one.
    #[cfg(unix)]
    #[test]
    fn map_file_rejects_fifo_without_waiting() {
        let dir = tempfile::tempdir().expect("failed to create temp dir");
        let fifo = dir.path().join("fifo");
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .expect("failed to run mkfifo");
        assert!(status.success(), "mkfifo failed");

        let err = map_file(&fifo).unwrap_err();
        // Linux can lock a FIFO, so it reaches the zero-size check. macOS
        // cannot, so the lock fails first with the OS error.
        #[cfg(target_os = "linux")]
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "got: {err}");
        assert!(
            err.to_string().contains("fifo"),
            "error should mention the file path: {err}"
        );
    }

    /// A file that gains data between the size check and the probe (a writer
    /// that skipped the lock) is handed back for mapping, not rejected.
    #[test]
    fn load_zero_size_defers_to_mapping_when_file_gained_data() {
        let empty = NamedTempFile::new().expect("failed to create temp file");
        let stale = empty.as_file().metadata().expect("failed to stat");

        let mut tmp = NamedTempFile::new().expect("failed to create temp file");
        tmp.write_all(b"late data").expect("failed to write");
        tmp.flush().expect("failed to flush");
        let file = File::open(tmp.path()).expect("failed to open");

        let result = load_zero_size(&file, &stale, tmp.path()).expect("should not fail");
        assert!(result.is_none(), "expected the file to be handed to mmap");
    }

    /// `/proc` files are regular files that report size 0 yet hold data.
    #[cfg(target_os = "linux")]
    #[test]
    fn map_file_rejects_zero_size_file_with_data() {
        let err = map_file("/proc/self/status").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }

    /// `/proc/self/mem` is a zero-size regular file whose read at offset zero
    /// fails; that failure must surface as the documented `InvalidInput`.
    #[cfg(target_os = "linux")]
    #[test]
    fn map_file_rejects_zero_size_file_that_cannot_be_read() {
        let err = map_file("/proc/self/mem").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "got: {err}");
    }

    #[test]
    fn map_file_rejects_nonexistent() {
        let err = map_file("/tmp/mmap_guard_does_not_exist_12345").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn map_file_returns_mapped_data() {
        let mut tmp = NamedTempFile::new().expect("failed to create temp file");
        tmp.write_all(b"data").expect("failed to write");
        tmp.flush().expect("failed to flush");

        let data = map_file(tmp.path()).expect("map_file failed");
        assert!(data.is_mapped(), "expected memory-mapped data");
    }

    #[cfg(unix)]
    #[test]
    fn map_file_rejects_permission_denied() {
        use std::os::unix::fs::PermissionsExt;

        let mut tmp = NamedTempFile::new().expect("failed to create temp file");
        tmp.write_all(b"secret").expect("failed to write");
        tmp.flush().expect("failed to flush");

        // Remove all permissions from the file.
        let perms = std::fs::Permissions::from_mode(0o000);
        std::fs::set_permissions(tmp.path(), perms).expect("failed to chmod");

        let err = map_file(tmp.path()).unwrap_err();
        assert_eq!(
            err.kind(),
            io::ErrorKind::PermissionDenied,
            "expected PermissionDenied, got: {err}"
        );

        // Restore permissions so NamedTempFile cleanup succeeds.
        let restore = std::fs::Permissions::from_mode(0o600);
        std::fs::set_permissions(tmp.path(), restore).expect("failed to restore permissions");
    }

    /// Take an exclusive lock on `path` through a second handle. The lock
    /// belongs to that handle, so it conflicts with the one `map_file` opens,
    /// and it is released when the returned `File` is dropped.
    fn hold_exclusive_lock(path: &Path) -> File {
        let holder = File::open(path).expect("failed to open lock holder");
        FileExt::lock(&holder).expect("failed to take exclusive lock");
        holder
    }

    /// The shared lock lives as long as the mapped data: a writer that asks
    /// for an exclusive lock is refused until the data is dropped.
    #[test]
    fn mapped_data_holds_the_shared_lock_until_dropped() {
        let mut tmp = NamedTempFile::new().expect("failed to create temp file");
        tmp.write_all(b"locked while mapped")
            .expect("failed to write");
        tmp.flush().expect("failed to flush");
        let writer = File::open(tmp.path()).expect("failed to open second handle");

        let data = map_file(tmp.path()).expect("map_file failed");
        assert!(
            matches!(
                FileExt::try_lock(&writer),
                Err(fs4::TryLockError::WouldBlock)
            ),
            "an exclusive lock must be refused while the mapped data is alive"
        );

        drop(data);
        // Another test may be spawning a child that briefly holds a copy of the
        // locked descriptor, so give the release a short time to show.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut released = FileExt::try_lock(&writer);
        while matches!(released, Err(fs4::TryLockError::WouldBlock))
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(10));
            released = FileExt::try_lock(&writer);
        }
        released.expect("the lock must be released when the data is dropped");
    }

    /// An empty file that a writer holds locked may be mid-rewrite, so it must
    /// report contention, not an empty result.
    #[test]
    fn map_file_returns_would_block_when_empty_file_is_exclusively_locked() {
        let tmp = NamedTempFile::new().expect("failed to create temp file");
        let path = tmp.path().to_owned();
        let _holder = hold_exclusive_lock(&path);

        let err = map_file(&path).unwrap_err();
        assert_eq!(
            err.kind(),
            io::ErrorKind::WouldBlock,
            "expected WouldBlock, got: {err}"
        );
    }

    #[test]
    fn map_file_returns_would_block_when_exclusively_locked() {
        let mut tmp = NamedTempFile::new().expect("failed to create temp file");
        tmp.write_all(b"locked data").expect("failed to write");
        tmp.flush().expect("failed to flush");

        let path = tmp.path().to_owned();

        let _holder = hold_exclusive_lock(&path);

        let err = map_file(&path).unwrap_err();
        assert_eq!(
            err.kind(),
            io::ErrorKind::WouldBlock,
            "expected WouldBlock, got: {err}"
        );
        assert!(
            err.to_string().contains(&path.display().to_string()),
            "error should mention the file path: {err}"
        );
    }
}
