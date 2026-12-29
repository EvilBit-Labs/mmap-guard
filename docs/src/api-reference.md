# API Reference

Full rustdoc is available at [docs.rs/mmap-guard](https://docs.rs/mmap-guard) and in the [API docs](../api/mmap_guard/index.html) section of this book.

## Public API Summary

### `FileData` (opaque struct)

```rust,ignore
pub struct FileData(/* private */);

impl FileData {
    pub const fn is_mapped(&self) -> bool;
}
```

Holds either a read-only memory map together with the file handle that keeps its advisory lock, or a heap buffer. The backing store is private: it cannot be constructed, matched on or taken apart outside the crate, so the lock cannot be released while the map is in use. `is_mapped()` reports which one is in use.

Implements:

- `Deref<Target = [u8]>` — dereferences to a byte slice
- `AsRef<[u8]>` — converts to a byte slice reference
- `Debug` — debug formatting

### `map_file`

```rust,ignore
pub fn map_file(path: impl AsRef<Path>) -> io::Result<FileData>
```

Opens a file, takes a shared advisory lock, and memory-maps it read-only. Returns memory-mapped `FileData` (`is_mapped()` is `true`) for a non-empty file.

An empty regular file is not mapped: it returns an empty heap-backed `FileData` (`is_mapped()` is `false`), the same result as empty stdin. No lock is retained in that case. Check `is_empty()` before indexing.

**Errors:**

| Condition                                                        | `io::ErrorKind`    |
| ---------------------------------------------------------------- | ------------------ |
| File not found                                                   | `NotFound`         |
| Permission denied                                                | `PermissionDenied` |
| Another process holds an exclusive lock                          | `WouldBlock`       |
| Size is zero but not an empty regular file (device, pseudo-file) | `InvalidInput`     |
| Lock, metadata or mapping fails                                  | (OS-specific)      |

### `load`

```rust,ignore
pub fn load(path: impl AsRef<Path>) -> io::Result<FileData>
```

Loads data from a file path using memory mapping. If `path` is `"-"`, delegates to `load_stdin(Some(1_073_741_824))` (1 GiB cap) and returns a heap-backed `FileData`. All other paths delegate to `map_file`.

**Note:** For callers that need precise stdin control (custom cap or no cap), call `load_stdin(max_bytes)` directly rather than relying on the `"-"` shortcut.

### `load_stdin`

```rust,ignore
pub fn load_stdin(max_bytes: Option<usize>) -> io::Result<FileData>
```

Reads stdin into a heap-allocated buffer, retrying reads interrupted by a signal. If `max_bytes` is `Some(n)`, returns an `InvalidData` error if stdin exceeds `n` bytes (no partial data returned). `None` reads to EOF with no limit. Returns a heap-backed `FileData`.
