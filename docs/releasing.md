# Making a release

How the Windows release archives are built and published (maintainer information).

[← Back to README](../README.md)

- Locally: `cargo build --release`, then `scripts\package.ps1` (needs 7-Zip) →
  `dist\MMPdfEdit-v<version>-windows-x64.exe` (self-extracting) and `.zip`, each with a `.sha256`.
- On GitHub, in one step: `scripts\release.ps1 0.2.0` (add `-Publish` to publish right after the
  build, `-DryRun` to only run the checks and tests, `-SkipTests` when the local tests cannot pass
  for a reason outside the code). It checks the repository (master, clean, not behind, tag not used
  yet), sets the version in `Cargo.toml`, runs the tests (backing up
  `%APPDATA%\MMPdfEdit\config.json`), asks for confirmation, commits, pushes, tags, waits for the
  workflow and shows the draft. Runs under PowerShell 7 (`pwsh`) and Windows PowerShell 5.1. Run
  `Get-Help scripts\release.ps1 -Full` for the details.
- On GitHub by hand: bump `version` in `Cargo.toml`, commit, then push a tag, e.g.
  `git tag v0.1.0 && git push origin v0.1.0`. The workflow `.github/workflows/release.yml` runs the
  tests, builds, packages and creates a **draft** release with the archives attached; review it and
  publish. A manual run of the workflow (Actions → Release → Run workflow) only builds the archives as
  a downloadable artifact.
- **Release notes** are written by hand for every release (sections *What's new*, *What's changed*,
  *What's fixed*, *Removed*, then the *Full Changelog* link) from `docs/history.md` and
  `git log v<prev>..v<new>`: `gh release edit v<version> --notes-file <file>`.

The archives contain `mmpdfedit.exe`, `pdfium.dll`, `lang\`, `licenses\` (PDFium and the libraries inside
it, the icon set), `LICENSE` and `THIRD-PARTY-NOTICES.txt`. `package.ps1` downloads PDFium on its first run (network needed, cached in `target\pdfium`). `pdfium.dll` comes from
`scripts\get-pdfium.ps1`: a **pinned** `bblanchon/pdfium-binaries` release verified by SHA-256 (the build must
match the `pdfium_latest` API feature of the vendored `pdfium-render`). To upgrade PDFium change `$Tag` and
`$Sha256` there, run the tests and update `docs/development.md`.

When the program ships more files than the exe (language files, data files), add them to
`scripts\package.ps1`; the updater writes every file of the ZIP.

**Installed copies rely on the package layout** (updater, #42): the names
`MMPdfEdit-v<version>-windows-x64.zip` and `.zip.sha256`, the top folder `MMPdfEdit\` in the ZIP and
`mmpdfedit.exe` + `pdfium.dll` in it. Renaming any of them breaks the update of older versions. The same goes for the restart: an installed
version starts the new one with `--after-update <pid> -- [files]`, which every later version must accept.
