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
  - the second reading that looks for a lost page tree gets only what is left, and passes `TooManyValues` on (both documents are in
    memory then, so a file that needs it may hold half as much; a stream read for a `/Length` counts twice for the same reason),
  - `load_encrypted_document` moves the objects out of the object stream instead of copying them.
- **Not patched on purpose:** `Document::decrypt_raw` (`src/document.rs`) takes object streams apart without any limit. It is not reached while
  a file is loaded, and the program must not call it nor `decrypt`.
- `src/lib.rs`: `mod value_budget`, and `#![allow(warnings, clippy::all)]` instead of `#![deny(clippy::all)]`, so the build output only shows our own warnings.

`git diff --no-index <unpacked crate>/src vendor/lopdf/src` shows all of it.

## The `Crypt` filter of a stream

The parameters of a stream's `Crypt` filter are read from a `/DecodeParms` dictionary or from the entry of an array at
the place of `Crypt`; without parameters the filter is Identity (ISO 32000), in files of version 4 and later.

- `src/encryption.rs`: `crypt_override`, called by `transform_object` for both directions. References are not followed
  (the function has no document); the program does not take content from a protected file that writes `Crypt` that way
  (`src/pdf/stream_filters.rs`).
- Tests: `src/pdf/edit_security_tests.rs` of the program.

Also in `src/encryption.rs`, for the program:

- `crypt_override` does nothing below version 4.
- `is_signature_dictionary`: an annotation (`/Type /Annot`, or `/Subtype` with `/Rect`) counts as a signature only when
  `/Type` is `Sig` or `DocTimeStamp`, in both directions.
- `EncryptionState` has `/EFF` (`embedded_file_filter`), the streams whose content could not be decrypted while
  loading (`undecrypted_streams`, with `decrypt_object_parts`, filled in `src/reader.rs` `load_encrypted_document`) and `set_default_string_filter`.

On a new version: check how upstream reads these parameters, and that `transform_object` still treats `/Type /XRef`,
`/Type /Metadata` and signature dictionaries as the program expects.

## Stricter reading of lengths and of encrypted files

- `src/parser/mod.rs`: `stream` asks `Reader::length_object` for an indirect `/Length`. New: `object_header` (taken out of
  `_indirect_object`), `indirect_number` and `indirect_dictionary`.
- `src/reader.rs`:
  - `length_object`: of an object with an offset only the header and a number are read, not a dictionary or a stream,
  - `object_stream`: a container listed inside an object stream is not read; at most `MAX_CONTAINER_CHAIN` object streams may be needed
    one for another (`container_chain_fits`, which looks only at the file, so the answer is the same in every order of loading, and remembers
    what it found, `length_containers`). A circle of more streams than that is refused too.
    Beyond that the whole load fails with `Error::ReferenceLimit` (`chain_too_long`, checked in `read`, also for the second reading),
  - `raw_objects` of an encrypted file holds slices of the file instead of copies; `endobj_starts` finds every `endobj` once.
- `src/object_stream.rs`: `new_with_budget` takes `parallel`; a stream read for a length is taken apart on the calling thread.

At an upgrade: every new way that reads one object in order to read another has to end in a loop or at a fixed depth, and a document
that lacks objects for that reason must not be returned. Upstream master (after 0.48.0) has its own `MAX_RESOLUTION_DEPTH` and ranges
in place of the copies; its limit follows the path of the caller and leaves objects out, so compare before dropping ours. The tests
are in `src/pdf/load_*_tests.rs` of the program.

## Limits for the objects and the tables

Damaged files are checked more strictly. All limits are off by default (`None`); the program sets them in `src/pdf/bounded_load.rs`.

- `src/value_budget.rs`: `ByteBudget`, what the objects of the file itself may take. A place (the address of the header) pays once for its value and
  once for its stream data; the price is the bytes, or two for each value when there are more values than that. A value whose end cannot be found is
  parsed alone and paid by its length. `RowBudget`: the rows of all cross-reference streams together, and what they unpack to.
- `src/load_options.rs`: `max_object_bytes`, `max_xref_rows`. `src/error.rs`: `Error::ObjectsOverlap`, `Error::TooManyRows`.
- `src/parser/mod.rs`: `_indirect_object`, `indirect_dictionary` and `stream` pay before they make anything.
- `src/parser_aux.rs`: `decode_xref_stream_with_budget` checks the dictionary before it unpacks; a wrong offset may lead to a large picture, which
  must not refuse the file.
- `src/reader.rs`: `read` asks after the table and after the objects, and the second reading that looks for a lost page tree gets what is left.
  `pay_header`: a header behind more than 256 bytes of white space, comments and digits pays for them. `merge_hybrid_xref_stream` reads each second
  table once (`hybrid_sections`, `sections_fitting`), and a section beside a wrong offset is tried once (`sections_tried`).

Decided on purpose: a refusal refuses the whole file, because a document that lacks objects for that reason must not be returned. The price does not
depend on the order of reading **without the feature `rayon`**, which the program keeps off.

At an upgrade: every place that parses a value of the file itself, copies stream data, decodes a cross-reference stream or goes to an offset the file
names has to pay.

## Operations of a content, with a limit

- `src/parser_aux.rs`: `Content::decode_iter_limited`; `src/parser/mod.rs`: `ContentOperations` has `max_values` and asks before each
  operation.
- `src/value_budget.rs`: `operands_fit` counts the operands before they are made; `values` also says how long the object is.

The program reads contents only with it (`edit_parse::operations`). At an upgrade check that `operands_fit` still knows everything
`operation` of the parser takes as an operand.

## Upgrading lopdf

Do this for **every** new version, also a small one:

1. Replace the copied files with those of the new version, strip `Cargo.toml` as described above.
2. Apply the patch again. Search `src/` for `ObjectStream::new`: **every** place that is reached while a document is loaded has to pay
   from the budget, also new ones. Look for other new ways to read object streams, and check that `price` and `values` still
   count what the parser makes (`parser/mod.rs`, `ObjectStream::new_with_budget`).
3. The limit is off by default: only `src/pdf/bounded_load.rs` of the program may load a file with lopdf
   (`nothing_else_in_the_program_loads_a_file_with_lopdf` checks it; add new functions of lopdf that load to that test).
4. Set the new version in this file, in `Cargo.toml` of the program (`lopdf = "=…"`) and in `docs/`.
5. `cargo tree -i lopdf` has to show `vendor/lopdf`. Run the whole test suite; `bounded_load` holds the attacks.

If upstream gets a limit of its own that does the same, drop the copy.
