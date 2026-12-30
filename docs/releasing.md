# Making a release

How the Windows release files are built and published (maintainer information).

[← Back to README](../README.md)

- Locally: `cargo build --release`, then `scripts\package.ps1` (needs 7-Zip and
  [Inno Setup 6](https://jrsoftware.org/isinfo.php)) → `dist\MMPdfEdit-v<version>-windows-x64.zip`
  and `-setup.exe`, each with a `.sha256`. `ISCC.exe` is looked for in
  `PATH`, `Program Files (x86)\Inno Setup 6`, `%LOCALAPPDATA%\Programs\Inno Setup 6` and
  `target\innosetup`; `-NoInstaller` builds only the ZIP. The workflow installs Inno Setup with
  Chocolatey when the runner has none.
- On GitHub, in one step: `scripts\release.ps1 0.2.0` (add `-Publish` to publish right after the
  build, `-DryRun` to only run the checks and tests, `-SkipTests` when the local tests cannot pass
  for a reason outside the code). It checks the repository (master, clean, not behind, tag not used
  yet), sets the version in `Cargo.toml`, runs the tests (backing up
  `%APPDATA%\MMPdfEdit\config.json`), asks for confirmation, commits, pushes, tags, waits for the
  workflow and shows the draft. Runs under PowerShell 7 (`pwsh`) and Windows PowerShell 5.1. Run
  `Get-Help scripts\release.ps1 -Full` for the details.
- On GitHub by hand: bump `version` in `Cargo.toml`, commit, then push a tag, e.g.
  `git tag v0.1.0 && git push origin v0.1.0`. The workflow `.github/workflows/release.yml` runs the
  tests, builds, packages and creates a **draft** release with the files attached; review it and
  publish. A manual run of the workflow (Actions → Release → Run workflow) only builds the files as
  a downloadable artifact.
- **Release notes** are written by hand for every release (sections *What's new*, *What's changed*,
  *What's fixed*, *Removed*, then the *Full Changelog* link) from `docs/history.md` and
  `git log v<prev>..v<new>`: `gh release edit v<version> --notes-file <file>`.

## Protection of published releases

- **Releases are immutable** (repository setting): after publishing, the files cannot be added, replaced or
  deleted and the tag cannot move; the title and the notes can still be edited. Check the draft before
  publishing it. A mistake in the files means a new version.
- Rulesets on GitHub forbid moving or deleting a tag `v*`, and force-pushing or deleting `master`.
  When the workflow of a tag fails for a reason in the code, correct it and release the next patch number (v0.17.0 → v0.17.1).
- The release workflow **attests** both files. Anyone can check that a download was built by it:
  `gh attestation verify <file> --repo MiroM73/MMPdfEdit` (releases made after 2026-12-28).
- The actions in the workflows are pinned to a commit, with the version in a comment. To upgrade one,
  change both: `gh api repos/<owner>/<action>/commits/<tag> --jq .sha`.

## The setup

`installer\mmpdfedit.iss` packs the same folder as the ZIP into a per-user setup (what it does for the
user: [installing](installing.md)). Rules:

- **Never change the `AppId`.** It is also in `src\installed.rs` and `scripts\manifests.ps1`, and the
  mutex `AppMutex` in `src\installed.rs` (a test compares them).
- The registry keys of the file association are written by `src\fileassoc.rs` alone: the setup runs
  `mmpdfedit.exe --register-files --lang <en|sk>`, the uninstaller `--unregister-files` (both without a
  window; not in `--help`).
- The updater lists what it writes into an installed copy in `update-files.txt`; the uninstaller
  removes those files. A file the program starts to create next to the exe in another way needs a line
  in `[UninstallDelete]`.
- The setup is not signed: SmartScreen warns about it (say so in the release notes when they name it).
- The release notes name the setup next to the ZIP.

## winget and Scoop

winget installs the setup, Scoop the ZIP. After a release is published:

1. `scripts\winget-submit.ps1 <version> -DryRun` checks that the version is neither in the catalogue nor in an
   open pull request, writes and validates the manifests and shows the pull request.
2. Try the manifest: `winget install --manifest target\manifests\<version>\winget`, start the program, then
   `winget uninstall --name "MM PdfEdit"`. Local manifests must be allowed once, in a terminal run as administrator:
   `winget settings --enable LocalManifestFiles`.
3. `scripts\winget-submit.ps1 <version> -Tested` sends the pull request to `microsoft/winget-pkgs` from the fork of
   the logged-in `gh` account (without a clone, no stored token). Leave `-Tested` out when step 2 was skipped.
4. Follow the pull request: automatic checks, then a moderator. With the first one a bot asks the owner to accept
   the contributor licence agreement.

`scripts\manifests.ps1 <version>` alone writes the manifests into `target\manifests\<version>` (`winget\`, and
`scoop\mmpdfedit.json`); it reads the published `.sha256` files, with `-Dist dist` those of locally built files.
The version of the manifest schema is `$schema` there; the template of the pull requests in `winget-pkgs` names the
current one. There is no Scoop bucket (owner's decision, 2026-12-29): its manifest is only generated.

The ZIP and the setup contain `mmpdfedit.exe`, `pdfium.dll`, `lang\`, `licenses\` (PDFium and the libraries inside
it, the icon set, the Rust crates and the fonts), `LICENSE` and `THIRD-PARTY-NOTICES.txt`.
`scripts\licenses.ps1` collects the texts of the crates and fonts and stops at a crate with a licence that is not allowed
there or without a text (`assets\licenses\README.md`); CI runs it too.
`package.ps1` downloads PDFium on its first run (network needed, cached in `target\pdfium`). `pdfium.dll` comes from
`scripts\get-pdfium.ps1`: a **pinned** `bblanchon/pdfium-binaries` release verified by SHA-256 (the build must
match the `pdfium_latest` API feature of the vendored `pdfium-render`). To upgrade PDFium change `$Tag` and
`$Sha256` there, run the tests and update `docs/development.md`.

When the program ships more files than the exe (language files, data files), add them to
`scripts\package.ps1`; the updater writes every file of the ZIP.

**Installed copies rely on the package layout** (updater, #42): the names
`MMPdfEdit-v<version>-windows-x64.zip` and `.zip.sha256`, the top folder `MMPdfEdit\` in the ZIP and
`mmpdfedit.exe` + `pdfium.dll` in it. Renaming any of them breaks the update of older versions. The same goes for the restart: an installed
version starts the new one with `--after-update <pid> -- [files]`, which every later version must accept.
