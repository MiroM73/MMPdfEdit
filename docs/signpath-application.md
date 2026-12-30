# Application to the SignPath Foundation (#248)

Working notes for the application: the state of the [conditions](https://signpath.org/terms) (read on 2026-12-30) and texts for the
[form](https://signpath.org/apply). The owner sends it. The fields of the form could not be read in advance, so the texts are by topic.

## Conditions

| Condition | State |
|---|---|
| No malware | Yes. To be mentioned openly: heuristic detections of the unsigned setup of v0.17.2 on VirusTotal (4 of the 68 engines that gave a result); the ZIP with the same program has none |
| OSI-approved licence, no dual licensing | Yes, the Unlicense |
| All components open source | Yes. PDFium: BSD-3-Clause / Apache-2.0. Rust crates: MIT, Apache-2.0, BSD, ISC, Zlib, BSL-1.0, MPL-2.0, Unicode-3.0. **To mention:** the font Ubuntu Light in the interface has the Ubuntu Font Licence, a free licence that is not on the OSI list. All licence texts are in the folder `licenses` of a release (#251) |
| Maintained, released in the form to be signed, documented | Yes |
| **Reputation** (judged by SignPath) | **The weak point:** the repository exists since 2026-12-06, no stars, few users |
| Only own binaries are signed | Yes; `pdfium.dll` stays unsigned, which is allowed inside a package |
| No hacking tools | Yes |
| Privacy | [Privacy](privacy.md). Open: whether the check for updates at start needs a choice in the setup |
| System changes are announced, uninstaller | Yes: `.pdf` files only when ticked; the uninstaller removes everything |
| Multi-factor authentication | On for GitHub (confirmed by the owner on 2026-12-30); the owner turns it on at SignPath too |
| Roles, code signing policy on the home page | [Code signing policy](code-signing-policy.md), linked from the README |
| Product name and version in the signed files | Yes, in `mmpdfedit.exe` and the setup |
| Verifiable automated build, approval by hand | Release workflow on GitHub runners; the step for SignPath is added after the approval |

## Texts

**Project name:** MM PdfEdit

**Repository and home page:** https://github.com/MiroM73/MMPdfEdit

**Download page:** https://github.com/MiroM73/MMPdfEdit/releases/latest

**Code signing policy:** https://github.com/MiroM73/MMPdfEdit/blob/master/docs/code-signing-policy.md

**Privacy policy:** https://github.com/MiroM73/MMPdfEdit/blob/master/docs/privacy.md

**Licence:** Unlicense

**Short description:** Free PDF reader and editor for Windows, written in Rust.

**Description:**
> MM PdfEdit is a free, open source PDF reader and editor for Windows. It comments on documents, fills in and creates forms, organizes
> pages, redacts, signs and checks signatures, scans, recognises text and exports to Word. Documents stay on the computer of the user:
> there is no account, no advertising and no telemetry. The only automatic connection is a check for a new version, which can be turned off.

**Why signing:**
> The setup is not signed, so Windows warns about an unknown publisher and some antivirus programs report it heuristically (4 of 68 on
> VirusTotal for v0.17.2), although the ZIP with the same program has no detections. A signature would let users verify where the program
> comes from.

**Build:**
> Releases are built by GitHub Actions on GitHub-hosted runners from a version tag (.github/workflows/release.yml), with actions pinned to
> commits. Releases are immutable and carry SHA-256 sums and build attestations. To be signed: mmpdfedit.exe and the Inno Setup installer
> with its uninstaller. pdfium.dll is an unmodified upstream build pinned by hash and would not be signed.

**Maintainer and reputation:**
> I am the only maintainer. The project is new: the first public version is from December 2026. The code is written by an AI (Claude by
> Anthropic) to my requirements, which the README states at the top. I am responsible for the project and approve every release for signing.

Add when they are true: the package in winget (pull request microsoft/winget-pkgs#521088), articles or reviews by others.

## After the approval

1. The owner creates the project at SignPath and stores its token as a secret of the repository.
2. The release workflow sends `mmpdfedit.exe` to be signed, packs the signed file into the ZIP and the setup, and has the setup signed. The
   uninstaller is made by Inno Setup inside the build, so how it gets signed has to be solved. Sums and attestation come last.
3. Tests: `Get-AuthenticodeSignature` is `Valid`; an update from an unsigned version; winget.
4. The policy, [installing](installing.md), [releasing](releasing.md) and the README say that releases are signed, with the sentence required by SignPath.
