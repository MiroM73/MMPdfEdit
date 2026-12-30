# Licence texts missing in the packages

Some crates name their licence but do not carry its text. The texts here come from their repositories (2026-12-30) and
`scripts/licenses.ps1` uses them for the file `licenses\Rust-crates.txt` of a release. When the script reports a crate without a text,
add the text here and a line to `$missingTexts` in the script.
