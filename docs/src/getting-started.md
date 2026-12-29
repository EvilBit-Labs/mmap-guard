# Getting Started

## Installation

Add `mmap-guard` to your `Cargo.toml`:

```toml
[dependencies]
mmap-guard = "0.4"
```

## Quick Start

### Memory-map a file

```rust,no_run
use mmap_guard::map_file;

fn main() -> std::io::Result<()> {
    let data = map_file("large-file.bin")?;
    println!("file size: {} bytes", data.len());
    println!("first byte: {:?}", data.first());
    Ok(())
}
```

### Accept both files and stdin via `load`

`load` handles `"-"` internally, so no manual branching is needed:

```rust,no_run
use mmap_guard::load;

fn main() -> std::io::Result<()> {
    let path = std::env::args().nth(1).unwrap_or_else(|| "-".into());
    let data = load(&path)?;

    println!("loaded {} bytes", data.len());
    // data derefs to &[u8] — use it like any byte slice
    Ok(())
}
```

For a custom stdin cap, call `load_stdin` directly:

```rust,no_run
use mmap_guard::load_stdin;

fn main() -> std::io::Result<()> {
    // Cap stdin to 512 MiB
    let data = load_stdin(Some(512 * 1024 * 1024))?;
    println!("loaded {} bytes", data.len());
    Ok(())
}
```

## The `FileData` Type

[`FileData`](https://docs.rs/mmap-guard/latest/mmap_guard/) is an opaque type with two possible backing stores:

- **Memory-mapped** — zero-copy memory-mapped data; the original file descriptor is retained to hold a shared advisory lock for the lifetime of the mapping. The advisory lock mitigates (but does not eliminate) the risk of SIGBUS from concurrent file truncation, since non-cooperating processes may ignore advisory locks.
- **Heap buffer** — heap-allocated buffer (used for stdin, and for an empty file)

`FileData` implements `Deref<Target = [u8]>` and `AsRef<[u8]>`, so you can use it anywhere a `&[u8]` is expected without caring which backing store is in use. When you do need to know, call `is_mapped()`. The backing store itself is private, so the lock cannot be dropped while the mapping is still in use.
