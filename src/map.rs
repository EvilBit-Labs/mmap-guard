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
//!   [`Mmap`] (both are moved into [`FileData::Mapped`]).
//! - Callers receive `&[u8]` with a lifetime tied to [`FileData`], preventing
//!   use-after-unmap.
//!
//! An input whose size is zero at the pre-flight check is not mapped at all.
//!
//! See [`map_file`] for error kinds and known limitations.

use std::fs::{File, Metadata};
use std::io::{self, Read};
use std::path::Path;

use fs4::FileExt;
use memmap2::Mmap;

use crate::FileData;

/// Memory-map a file for read-only access.
///
/// Opens the file at `path`, takes a shared advisory lock, then memory-maps it
/// read-only. Returns [`FileData::Mapped`] for a non-empty file and an empty
/// [`FileData::Loaded`] for an empty one.
///
/// # Empty files
///
/// An empty regular file is not mapped. It returns [`FileData::Loaded`] with
/// an empty buffer, so the result always dereferences to a valid (possibly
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
/// A zero-size input is confirmed empty with a one-byte blocking read. A few
/// Linux pseudo-files report as regular files of size zero but stream data
/// (for example `/proc/kmsg` or tracefs `trace_pipe`, normally root-only);
/// on those the call waits until data arrives and consumes one byte before
/// returning `InvalidInput`.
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
    let file = File::open(path)?;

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
        return load_zero_size(&file, &metadata, path);
    }

    // SAFETY: The file is opened read-only — no mutable aliasing is possible.
    // A shared advisory lock is acquired before mapping to reduce (though not
    // eliminate) the SIGBUS risk from concurrent truncation. Both the `Mmap`
    // and the lock-owning `File` are moved into `FileData::Mapped`, ensuring
    // the lock and mapping live and die together. Callers receive `&[u8]` with
    // a lifetime tied to `FileData`, preventing use-after-unmap.
    let mmap = unsafe { Mmap::map(&file)? };

    Ok(FileData::Mapped(mmap, file))
}

/// Handle an input that reports a size of zero, without mapping it.
///
/// Only a regular file that is really at end-of-file counts as empty. Devices
/// and pseudo-files (such as Linux `/proc` entries) also report a
/// size of zero while holding data, and returning success for them would
/// silently drop that data.
fn load_zero_size(file: &File, metadata: &Metadata, path: &Path) -> io::Result<FileData> {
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
        Ok(0) => Ok(FileData::Loaded(probe)),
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
        assert!(
            matches!(data, FileData::Loaded(..)),
            "expected Loaded variant for an empty file"
        );
    }

    #[test]
    fn map_file_maps_one_byte_file() {
        let mut tmp = NamedTempFile::new().expect("failed to create temp file");
        tmp.write_all(b"x").expect("failed to write");
        tmp.flush().expect("failed to flush");

        let data = map_file(tmp.path()).expect("map_file failed");
        assert_eq!(&*data, b"x");
        assert!(
            matches!(data, FileData::Mapped(..)),
            "expected Mapped variant for a non-empty file"
        );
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

    /// The Windows null device must not be reported as an empty file.
    #[cfg(windows)]
    #[test]
    fn map_file_rejects_null_device() {
        let result = map_file("NUL");
        assert!(result.is_err(), "expected an error, got: {result:?}");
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
    fn map_file_returns_mapped_variant() {
        let mut tmp = NamedTempFile::new().expect("failed to create temp file");
        tmp.write_all(b"data").expect("failed to write");
        tmp.flush().expect("failed to flush");

        let data = map_file(tmp.path()).expect("map_file failed");
        assert!(
            matches!(data, FileData::Mapped(..)),
            "expected Mapped variant"
        );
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

    /// Spawn a child process that exclusively locks `path` via `flock()` and
    /// holds the lock until its stdin is closed. A separate process is
    /// required because `flock()` locks are per-open-file-description, and
    /// same-process locks on different FDs do not conflict on macOS.
    #[cfg(unix)]
    fn spawn_exclusive_lock_holder(path: &Path) -> std::process::Child {
        use std::process::{Command, Stdio};

        let mut child = Command::new("python3")
            .arg("-c")
            .arg(
                "import fcntl, os, sys; \
                 fd = os.open(sys.argv[1], os.O_RDONLY); \
                 fcntl.flock(fd, fcntl.LOCK_EX); \
                 sys.stdout.write('locked\\n'); sys.stdout.flush(); \
                 sys.stdin.readline()",
            )
            .arg(path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("failed to spawn lock holder");

        // Wait for the child to signal that it holds the lock.
        let stdout = child.stdout.as_mut().expect("missing stdout");
        let mut buf = [0_u8; 7]; // "locked\n"
        io::Read::read_exact(stdout, &mut buf).expect("child did not signal");

        child
    }

    /// An empty file that a writer holds locked may be mid-rewrite, so it must
    /// report contention, not an empty result.
    #[cfg(unix)]
    #[test]
    fn map_file_returns_would_block_when_empty_file_is_exclusively_locked() {
        let tmp = NamedTempFile::new().expect("failed to create temp file");
        let path = tmp.path().to_owned();
        let mut child = spawn_exclusive_lock_holder(&path);

        let err = map_file(&path).unwrap_err();
        assert_eq!(
            err.kind(),
            io::ErrorKind::WouldBlock,
            "expected WouldBlock, got: {err}"
        );

        drop(child.stdin.take());
        child.wait().expect("failed to reap child");
    }

    #[cfg(unix)]
    #[test]
    fn map_file_returns_would_block_when_exclusively_locked() {
        let mut tmp = NamedTempFile::new().expect("failed to create temp file");
        tmp.write_all(b"locked data").expect("failed to write");
        tmp.flush().expect("failed to flush");

        let path = tmp.path().to_owned();

        let mut child = spawn_exclusive_lock_holder(&path);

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

        // Drop stdin to let the child exit, then reap it.
        drop(child.stdin.take());
        child.wait().expect("failed to reap child");
    }
}
