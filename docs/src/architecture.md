# Architecture Overview

mmap-guard is intentionally thin. The entire crate consists of four source files.

## Module Structure

```mermaid
graph TD
    A[lib.rs] -->|re-exports| B[file_data.rs]
    A -->|re-exports| C[map.rs]
    A -->|re-exports| D[load.rs]
    C -->|uses| B
    D -->|delegates to| C
    D -->|uses| B
    C -->|unsafe| E[memmap2::Mmap]
```

### `lib.rs`

Crate root. Sets `#![deny(clippy::undocumented_unsafe_blocks)]` and re-exports the public API:

- `FileData`
- `map_file`
- `load`, `load_stdin`

### `file_data.rs`

Defines `FileData` — the opaque type returned by all public functions. It wraps a private enum holding either a memory map with its lock-holding file, or a heap buffer. Both deref to `&[u8]`, and `is_mapped()` reports which is in use.

### `map.rs`

Contains `map_file()` and the **single `unsafe` block** in the crate. Acquires a shared advisory lock (via `fs4`) before mapping, which mitigates SIGBUS from concurrent truncation when cooperating processes also use advisory locks. An empty regular file skips the mapping and is returned as an empty heap-backed `FileData`; any other input that reports a size of zero is rejected.

### `load.rs`

Convenience layer. `load()` routes `"-"` to `load_stdin(Some(1 GiB))` for stdin, and delegates all other paths to `map_file()`. `load_stdin(max_bytes)` reads stdin into a heap buffer and returns it as a `FileData`; passing `None` removes the cap.

## Dependency Graph

```mermaid
graph LR
    A[mmap-guard] -->|runtime| B[memmap2]
    A -->|runtime| E[fs4]
    A -->|dev| C[tempfile]
    B --> D[libc]
```

The crate has two runtime dependencies (`memmap2` and `fs4`), plus `libc` on Unix for one open flag, and two dev-dependencies (`tempfile` and `proptest`).
