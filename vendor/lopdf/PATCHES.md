# Changes to lopdf 0.48.0

Upstream: https://github.com/J-F-Liu/lopdf (MIT, see `LICENSE`).
Only `src/`, `Cargo.toml`, `README.md` and the licence were copied. `Cargo.toml` has no examples, tests, benches and
dev-dependencies, so the tests inside `src/` do not run here (they need files that were not copied).

**The patch protects the program from a crash. A new version of lopdf must not be used without it** – see below.

## The patch (issue #240)

A file of a few KB can make lopdf ask for gigabytes of memory for its object streams, and an allocation that fails ends
the program. Now the values are counted before they are made.

- `src/value_budget.rs` (new): `ValueBudget`, what the object streams of one `Reader` may still hold, and the counting.
- `src/load_options.rs`: `LoadOptions::max_object_stream_values` (`None`, the default, is no limit as before).
- `src/error.rs`: `Error::TooManyValues`.
- `src/object_stream.rs`: `ObjectStream::new_with_budget`, called by `new_with_limit`; it pays before anything is parsed.
- `src/reader.rs`:
  - all **three** places that take an object stream apart use it (`load_encrypted_document`, `load_objects_raw`, `object_stream`),
    and the first two pass `TooManyValues` on, as they do `MemoryLimitExceeded`,
  - `read` asks the budget again at the end: a stream read for a `/Length` may have been refused and left out,
  - the second reading that looks for a lost page tree gets only what is left, and passes `TooManyValues` on,
  - `load_encrypted_document` moves the objects out of the object stream instead of copying them.
- `src/lib.rs`: `mod value_budget`, and `#![allow(warnings, clippy::all)]` instead of `#![deny(clippy::all)]`, so the build output only shows our own warnings.

`git diff --no-index <unpacked crate>/src vendor/lopdf/src` shows all of it.

## Upgrading lopdf

Do this for **every** new version, also a small one:

1. Replace the copied files with those of the new version, strip `Cargo.toml` as described above.
2. Apply the patch again. Search `src/` for `ObjectStream::new`: **every** place that is reached while a document is loaded has to pay
   from the budget, also new ones. Look for other new ways to read object streams, and check that `price` and `values` still
   count what the parser makes (`parser/mod.rs`, `ObjectStream::new_with_budget`).
3. Set the new version in this file, in `Cargo.toml` of the program (`lopdf = "=…"`) and in `docs/`.
4. `cargo tree -i lopdf` has to show `vendor/lopdf`. Run the whole test suite; `bounded_load` holds the attacks.

If upstream gets a limit of its own that does the same, drop the copy.
