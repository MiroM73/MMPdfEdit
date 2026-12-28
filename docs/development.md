# Development

Tests, checks and build details for contributors.

[← Back to README](../README.md)

Tests: `cargo test`

Checks before a commit / pull request (the same ones the CI runs): `cargo fmt --check`,
`cargo clippy --all-targets --locked -- -D warnings`, `cargo test --locked`.
The workflow `.github/workflows/ci.yml` runs them on every push to `master` and on every pull
request – on Windows (plus a release build, downloadable as the `mmpdfedit-windows-<commit>`
artifact of the run) and on Linux (clippy and tests, so the build keeps working there).
Formatting-only commits are listed in `.git-blame-ignore-revs`
(`git config blame.ignoreRevsFile .git-blame-ignore-revs` makes a local `git blame` skip them).

Tests must not touch the user's settings (`%APPDATA%\MMPdfEdit\config.json`): test pure
functions, not `Config::load` / `save`.

The C runtime is linked statically (`.cargo/config.toml`), so the exe runs without the
Visual C++ Redistributable. `build.rs` embeds the program icon (drawn in code by `src/icon.rs`) and
the version information into the exe; this uses the resource compiler `rc.exe` of the Windows SDK
(installed with the Visual Studio C++ build tools).

Renderer: OpenGL (glow) by default, wgpu (DX12 preferred) when OpenGL cannot start;
`MMPDFEDIT_RENDERER=wgpu` forces wgpu.

PDFium runs in helper processes (`mmpdfedit --pdf-engine`, one per open document);
`MMPDFEDIT_ENGINE=inprocess` runs it inside the program, e.g. for a debugger.

**CodeQL** (`.github/workflows/codeql.yml`) looks for security problems in the Rust and Python code and in the
workflows: on every push to `master`, on pull requests and once a week. The findings are private (*Security → Code
scanning*). The rule `rust/hard-coded-cryptographic-value` is off, because it reports the passwords in the tests.

## PDFium for development

Quickest: `scripts\get-pdfium.ps1 -Dest target\spike` downloads the pinned build (checksum verified, the same
one the release archive and CI use) and copies `pdfium.dll` to `target\spike`. Manually:

The program loads `pdfium.dll` at run time (`src/pdf/pdfium.rs`). For development download
`pdfium-win-x64.tgz` from a release of <https://github.com/bblanchon/pdfium-binaries> (the spike used
`chromium/8193`), unpack it and copy `bin/pdfium.dll` to **`target/spike/`** (searched in debug builds,
and the current directory too) or next to `target/debug/mmpdfedit.exe` (the only place searched in release
builds). `target/` is ignored by git.

Without the DLL the program still starts (the status bar says the PDF engine is not available) and the one
test that uses the real engine (`pdf::pdfium::tests::open_and_render_a_minimal_file`) skips itself, which
is what happens on Linux CI (the Windows CI job and the release workflow run `get-pdfium.ps1 -Dest target/spike`,
so the real-engine tests run there;
CI unpacks outside `target/`, because `rust-cache` would keep the folder without the script's marker). Everything else is tested with the mock engine (`src/pdf/mock.rs`).

## Drag and drop

Dropping a file on the window needs `with_drag_and_drop(true)` (set in `main.rs`) and works only when
the program and the file manager run at the **same privilege level**: Windows (UIPI) does not deliver a
drop from a normal Explorer window to a program that was started elevated – e.g. from a file manager or
a shell running as administrator. Start the program normally (double click, or from a non-elevated
shell) when you try it. Confirmed by the owner. When the program runs elevated, the status bar says so
(`src/elevation.rs`, `GetTokenInformation(TokenElevation)`).
