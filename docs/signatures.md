# Digital signatures

[← Back to README](../README.md)

*Protect → Signatures…* lists the digital signatures of the active document and checks them (issue #109). A document
with signatures shows *Signed* in the status bar; a click opens the same window. *Signed* only says that there is
a signature: nothing is verified when a file is opened.

| Result | Meaning |
|--------|---------|
| **Valid** | intact, covers the **whole file**, and Windows trusts the certificate of the signer |
| **Intact, with reservations** | the same, but the certificate has expired since (the signing time is only claimed by the signer) or the signature uses SHA-1 |
| **Intact, but the file was extended later** | the signed part is intact, something was added after it. The signature does not cover the addition, which can change what the pages show. The window lists what it found; the list may be incomplete |
| **Unknown signer** | intact, but Windows does not trust the certificate (self-signed, unknown issuer, not meant for signing documents) |
| **Modified after signing** | the signed bytes were changed |
| **Invalid** | damaged, made wrongly, or the certificate was revoked |
| **Not verified / Cannot be verified** | a kind of signature the program does not check (document time stamps, old formats, several signers), or a system without the Windows functions (Linux) |

- With two signatures the first one is always *extended later*: the second one was added after it.
- The check reads the file **on disk** (unsaved changes are not part of it) and **never uses the network**. Whether a
  certificate was revoked is known only when Windows has the information already; otherwise the remarks say so.
- *Copy Report* copies the result as text.
- Signing a document is planned (#110); open parts of the check are in #173.
