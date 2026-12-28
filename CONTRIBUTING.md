# Contributing

Thank you for your interest in MM PdfEdit. **Bug reports and ideas are welcome. Please do not send a pull
request without agreeing on it in an issue first.**

The code, design, translations and documentation of this project are created by Claude (Anthropic); the
owner specifies the requirements (see the [README](README.md)). Most changes are therefore made from an issue,
not from a pull request, and an unexpected pull request may be closed without a review.

## Bugs and ideas

- [Open an issue](https://github.com/MiroM73/MMPdfEdit/issues/new/choose), in English or Slovak. Look first
  whether it is already reported.
- Issues are public: do not attach documents with private data.
- **Security problems** are reported privately, never as an issue: see [SECURITY.md](SECURITY.md).

## Pull requests agreed in an issue

- Keep it to the one agreed change and link the issue.
- These must pass (CI checks them on Windows; clippy and the tests also on Linux):
  `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo test --locked`.
- Every text the user sees goes through `t!("key")`, with the key in both `lang/en.lang` and `lang/sk.lang`.
- Code, comments and commit messages are in English.
- More: [development](docs/development.md), [source layout and conventions](docs/source-layout.md).

## License

The project is in the public domain ([the Unlicense](LICENSE)). By contributing you agree that your
contribution is released under the same terms, and you confirm that you have the right to do so.
