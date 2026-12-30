# Code signing policy

[← Back to README](../README.md)

**Status: releases are not signed yet.** The project prepares an application to the [SignPath Foundation](https://signpath.org), which signs
open source programs. This page says how signing will work when it is approved. Until then nothing here means that SignPath knows,
checks or supports the program.

After the approval this sentence applies: *Free code signing provided by [SignPath.io](https://signpath.io), certificate by
[SignPath Foundation](https://signpath.org).*

## Roles

| Role | Who |
|---|---|
| Authors and reviewers | [MiroM73](https://github.com/MiroM73) |
| Approver of every signing | [MiroM73](https://github.com/MiroM73) |

- The code is written by Claude, an AI by Anthropic, on behalf of the owner, who is responsible for it (see the [README](../README.md)).
  An AI is not a member of the team and cannot approve a signing: **the owner approves every one by hand**.
- Changes proposed by others are reviewed before they are accepted ([contributing](../CONTRIBUTING.md)).
- The accounts on GitHub and SignPath are protected by multi-factor authentication.

## What is signed

- `mmpdfedit.exe`, the setup and its uninstaller, when they were built from a tag `v*` of [this repository](https://github.com/MiroM73/MMPdfEdit)
  by its [release workflow](../.github/workflows/release.yml) on a computer of GitHub. Nothing built elsewhere is signed.
- Libraries of others are **not** signed with this certificate. `pdfium.dll` is an unchanged build of
  [pdfium-binaries](https://github.com/bblanchon/pdfium-binaries), pinned by its SHA-256 in [`scripts/get-pdfium.ps1`](../scripts/get-pdfium.ps1).
- Published releases cannot be changed. Each has SHA-256 sums and an attestation of its origin ([details](releasing.md#protection-of-published-releases)).

## Privacy

This program will not transfer any information to other networked systems unless specifically requested by the user or the person
installing or operating it, except for the check for a new version at start, which can be turned off. It sends nothing about the user or
the documents. Everything about it, also the services of others that are used: [Privacy](privacy.md).

## Reporting a problem

A signed file that behaves suspiciously, or a file with the name of this program from another source: report it
[privately](../SECURITY.md). A signature can be revoked.
