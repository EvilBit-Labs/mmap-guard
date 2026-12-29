# Rust Patterns — mmap-guard

> Crate-specific delta only. **Authoritative source: `AGENTS.md` + `GOTCHAS.md`.**

This is a thin, four-file library (`lib.rs`, `file_data.rs`, `map.rs`, `load.rs`).
Do **not** introduce repository/service-layer/API-envelope/builder scaffolding from
the generic ECC patterns — none of it applies to a mmap file-I/O boundary.

## The `FileData` type (the one real domain type)

- An opaque struct over a private enum: a memory map with its lock-holding `File`,
  or a `Vec<u8>`. The fields are private on purpose — never add an accessor that
  hands out the `Mmap` or the `File`, and never make the inner enum public.
- Construct with the crate-private `FileData::mapped(..)` / `FileData::loaded(..)`;
  query with `is_mapped()`. There are no public variants to match on.
- Keep the compile-time `Send + Sync` const assertion in `file_data.rs` — it guards
  against regressions if the backing-store types change. Do not remove it.
- Implements `Debug`, `Deref<Target=[u8]>`, and `AsRef<[u8]>`. See
  **GOTCHAS.md § FileData**.

## Unsafe boundary

The single `unsafe` block lives in `src/map.rs`. Treat it as the crate's whole
reason to exist — see `security.md` and **GOTCHAS.md § Unsafe Code**.
