//! The [`FileData`] type — a unified read-only view over memory-mapped and
//! heap-allocated file data.

use std::fs::File;
use std::ops::Deref;

use memmap2::Mmap;

/// File data backed by either a memory map or a heap buffer.
///
/// Both backing stores dereference to `&[u8]`, so consumers can treat the data
/// uniformly. Use [`is_mapped`](Self::is_mapped) to find out which one is in
/// use.
///
/// # Errors
///
/// This type does not produce errors directly. Errors arise from the
/// functions that construct it — see [`map_file`](crate::map_file),
/// [`load()`](crate::load()), and [`load_stdin`](crate::load_stdin).
///
/// # Opaque by design
///
/// The backing store is private. A memory map is only as safe as the advisory
/// lock held by the file handle it was created from, so the two are kept
/// together and neither can be taken out. A value can only be obtained from
/// this crate's functions.
///
/// ```compile_fail
/// // The backing store cannot be named or built from outside the crate.
/// let data = mmap_guard::FileData::Loaded(vec![1, 2, 3]);
/// ```
///
/// # Examples
///
/// ```no_run
/// use mmap_guard::map_file;
///
/// let data = map_file("example.bin").unwrap();
/// let bytes: &[u8] = &data;
/// println!("first byte: {:?}", bytes.first());
/// println!("zero-copy: {}", data.is_mapped());
/// ```
#[derive(Debug)]
pub struct FileData(Inner);

#[derive(Debug)]
enum Inner {
    /// A read-only memory map, with the file handle that holds its advisory
    /// lock for as long as the map lives.
    Mapped(Mmap, File),
    /// A heap buffer (stdin, or an empty file, which is never mapped).
    Loaded(Vec<u8>),
}

impl FileData {
    /// Wrap a memory map together with the lock-holding file it came from.
    pub(crate) const fn mapped(mmap: Mmap, file: File) -> Self {
        Self(Inner::Mapped(mmap, file))
    }

    /// Wrap a heap buffer.
    pub(crate) const fn loaded(buf: Vec<u8>) -> Self {
        Self(Inner::Loaded(buf))
    }

    /// Returns `true` if the data is memory-mapped (zero-copy), and `false`
    /// if it lives in a heap buffer.
    ///
    /// A non-empty file is mapped. Stdin and empty files are not.
    #[must_use]
    pub const fn is_mapped(&self) -> bool {
        matches!(self.0, Inner::Mapped(..))
    }
}

impl Deref for FileData {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match &self.0 {
            Inner::Mapped(mmap, _file) => mmap,
            Inner::Loaded(vec) => vec,
        }
    }
}

impl AsRef<[u8]> for FileData {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

// Compile-time assertions: FileData must be Send + Sync so it can be shared
// across threads (Mmap and File are both Send + Sync).
// LCOV_EXCL_START — compile-time only, never called at runtime
const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    #[allow(dead_code)]
    const fn check() {
        assert_send_sync::<FileData>();
    }
};
// LCOV_EXCL_STOP

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loaded_data_derefs_to_bytes() {
        let data = FileData::loaded(vec![0xDE, 0xAD, 0xBE, 0xEF]);
        let bytes: &[u8] = &data;
        assert_eq!(bytes, &[0xDE, 0xAD, 0xBE, 0xEF]);
        assert!(!data.is_mapped());
    }

    #[test]
    fn loaded_data_as_ref() {
        let data = FileData::loaded(vec![1, 2, 3]);
        let bytes: &[u8] = data.as_ref();
        assert_eq!(bytes, &[1, 2, 3]);
    }

    #[test]
    fn empty_loaded_data() {
        let data = FileData::loaded(vec![]);
        assert!(data.is_empty());
        assert_eq!(data.len(), 0);
        assert!(!data.is_mapped());
    }
}
