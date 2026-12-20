# Protect: Sign a document (certificate from the Windows store, visible signature)

## What

Sign the active document with a certificate of the Windows store (a smart card / token works through the system PIN
prompt), optionally with a visible signature on a page, optionally certifying the document. The result is a PDF that
verifies as valid here (#109) and in PDF-XChange / Acrobat Reader, and that shows a change made after signing.

## Acceptance criteria

- A document signed by the program: *Protect → Signatures…* shows it (*Valid* when Windows trusts the certificate,
  *Unknown signer* for a self-signed one), PDF-XChange Editor and Acrobat Reader show it as intact.
- One changed byte inside the signed range → *Modified after signing*; an appended update → *Extended later*.
- Signing a signed document keeps the first signature intact (it becomes *Extended later*, as the rules of #109 say);
  the second covers the file to its last byte.
- Nothing the program does afterwards (Save, recovery, autosave) changes a signed file behind the owner's back.

## Design (approved by the owner, 2026-12-20)

Facts checked in the code before writing this (so the plan does not rest on guesses):

- The incremental writer (`IncrementalDocument::save_to`, lopdf 0.48) writes **plain, uncompressed indirect objects**
  (no object streams in an update), takes the cross-reference type (table or stream) **from the file it extends**, prints
  integers without padding and a hex string as `<` + upper-case hex + `>`. So `/Contents` has a byte offset to patch.
- `signature::locate` (#109) accepts exactly `/ByteRange [0 a b c]` with integers, `a` > 0 and the gap `bytes[a..b]` =
  `<hex>` including both brackets. The writer must produce exactly that; the verifier is acceptance test number 1.
- The same writer **encrypts every appended object** of an encrypted file – `/Contents` too, which would break the
  signature. Hence encrypted files are refused in the first version (decision 4).
- The sample script `scripts/make_signature_samples.py` (`sig_dict`, `fill`) is a working reference of the sequence
  placeholder → set the range at fixed width → hash → put the blob in.

### Principles

1. **Sign the file on disk, never the edit session.** The tab must have no unsaved changes (the command offers *Save
   first*), and the file on disk must still be what the tab opened (SHA-256 of the bytes against the base of the
   session; otherwise: "the file was changed by another program, reload").
2. **The signature update ends the file.** The second range of `/ByteRange` ends at the last byte. Afterwards the tab is
   **reloaded from the signed bytes**; a Save with no new change writes nothing (`tail()` is empty → no write). Recovery
   and autosave write into their own folder and never into the document – to be proven by a test, not assumed.
3. **Fail closed.** A CMS larger than the reservation is an error, never a truncation; anything not understood (encrypted
   file, a damaged file, an existing field with `/SV` or `/Lock`, a document certified with *no changes allowed*) is
   refused with a reason the user can read.
4. **Always a new file.** *Sign…* ends in a Save As dialog (default: the same name, as PDF-XChange does), the write is
   atomic (temporary file, then rename) through `save::write`; the target must not be an open tab (the check of the
   cleaned copy). The original is never overwritten by accident.
5. **The result is checked by the program itself** before it is announced: the written file is read by `signature::scan`
   (the signature is there, covers the whole file) and by `sigverify::verify_file` (not *Modified* / *Invalid*), and
   opens in PDFium with the same page count. If not: the file is deleted and the error shown.

### Part A – the core (`src/pdf/edit/sign.rs`, pure, builds and is tested on Linux)

Interface (names may change, the split may not):

- `trait Signer { fn reserve(&self) -> usize; fn sign(&self, ranges: [&[u8]; 2]) -> Result<Vec<u8>, SignError>; }` – the core
  never sees a certificate. Tests use a fake signer; Windows uses `sign_win.rs`.
- `prepare(bytes, &SignSpec, reserve) -> Result<Prepared, SignError>` builds the update and returns the whole file with
  placeholders plus the two offsets. `SignSpec`: target (a new field on a page with a rectangle, an invisible one, or an
  existing empty field), name / reason / location / contact, time of signing, subfilter, certify level, appearance.
- `seal(Prepared, &dyn Signer) -> Result<Vec<u8>, SignError>`: sets `/ByteRange` **first** (it is part of the signed
  bytes), hashes, signs, puts the hex into the gap; `SignError::TooSmall` if it does not fit.

What `prepare` writes (one update, on top of the file):

- The signature dictionary: `/Type /Sig /Filter /Adobe.PPKLite /SubFilter … /ByteRange [0 a b c] /Contents <zeros> /M
  /Name /Reason /Location /ContactInfo`. `/ByteRange` is written with four **ten-digit sentinels** (`1000000001` …) and
  `/Contents` as a hex string of `2 × reserve` zeros; both are found in the output (each exactly once, else error) and
  the numbers are overwritten **with the same width** (`%-10d`, spaces are allowed inside the array and `locate` reads
  it). The gap is never moved after hashing, so no second layout pass exists.
- The field: a merged field + widget (`/FT /Sig /T /Subtype /Widget /Rect /F 132 /P /V`), `/Rect [0 0 0 0]` when
  invisible. `/T` is unique among the existing field names (`Signature1`, `Signature2` …, checked against the whole
  field tree). The page's `/Annots` (direct or indirect array) gets the reference.
- `/AcroForm` in the catalog: created, or extended (direct dictionary inside the catalog **or** an indirect one), `/Fields`
  gets the field, `/SigFlags` becomes 3 (signatures exist, append-only). `/NeedAppearances` is left as the file has it.
  The catalog is rewritten only when something in it changed.
- **Certify** (DocMDP): `/Reference [<< /Type /SigRef /TransformMethod /DocMDP /TransformParams << /Type /TransformParams
  /P n /V /1.2 >> /DigestMethod /SHA256 >>]` and `/Perms << /DocMDP sig >>` in the catalog. Offered **only when the
  document has no signature yet**; levels 1 (no changes), 2 (forms and signing), 3 (+ comments). A document that is
  certified with P = 1 is refused, P = 2 and 3 allow another signature.
- **Existing empty field** (Sign into a field of the form): `/V` is set on it, the field is not duplicated. A field with
  `/SV` (seed value: required reasons, filters, digest methods) or `/Lock` is refused for now – both would have to be
  honoured to be correct, and a wrong signature is worse than none.
- **Appearance** (`/AP /N`, a Form XObject, built like the other appearances of the program): a name line, the date
  (**equal to `/M`**, same instant, shown in the local zone), reason and location lines, optional picture on the left
  (PNG / JPEG file; `pictures.rs`), text fitted into the rectangle. Text uses the embedded Type0 / Identity-H font of the
  FreeText work – the name of a Slovak signer has diacritics. A page with `/Rotate` gets the matrix of the stamps
  (`stamp_turn_tests`) so the signature is upright. The rectangle comes in **unrotated user space** like the redaction
  areas.
- Not written: `/Prop_Build`, a revocation / DSS dictionary, optional content.

Rules the tests pin down:

- The prefix of the output up to the old end is **byte-identical** to the input (an update, nothing rewritten).
- `/ByteRange` covers the whole file: `b + c == len`; the gap is `<` + hex + `>`; the hex beyond the CMS is zeros.
- A forged / overlong CMS is `TooSmall` and leaves nothing; two signatures one after another verify as (extended, valid).
- A document with `/Perms`, an indirect `/AcroForm`, a direct one, a missing one, `/Annots` direct / indirect / missing,
  a hybrid file and a file with a cross-reference **stream** all get the field; the old signatures are untouched.

### Part B – the signer of Windows (`src/sign_win.rs`, crypt32 / ncrypt declared by hand, guards for every handle as in `sigverify_win.rs`)

- **Certificates.** `CertOpenSystemStoreW("MY")` (current user). Listed are certificates with a private key
  (`CERT_KEY_PROV_INFO_PROP_ID`), that fit `signs_documents` (the pure function of #109) and are valid now (expired ones
  greyed out, not selectable). A chain that Windows does not trust is shown with a warning ("the signature will show
  *Unknown signer* for others unless they trust it"), not hidden – a self-signed certificate is a legitimate use. The
  list shows subject, issuer, valid to, "smart card" when the key lives on one. The last choice (SHA-1 thumbprint) is
  remembered in `Config`; no secret is stored.
- **The key** is opened with `CryptAcquireCertificatePrivateKey` (prefer CNG, *not* silent), on the signing thread, with
  the window handle of the main window so the PIN prompt of a smart card belongs to it. The program never sees or stores
  a PIN. A cancelled PIN is `Cancelled`, not an error message.
- **The CMS** (route (a), decision 1): `CryptMsgOpenToEncode` with `CMSG_DETACHED_FLAG`, one signer
  (`CMSG_SIGNER_ENCODE_INFO` with the NCrypt key handle and `CERT_NCRYPT_KEY_SPEC`), SHA-256, the certificate and its
  chain **without the root** in the message, `CryptMsgUpdate` called over the two ranges, `CMSG_CONTENT_PARAM` = the blob.
  crypt32 writes the DER; we add one signed attribute. Alternative (b) is a hand-built SignedData plus `NCryptSignHash`
  (as the issue text says): more DER to own and to get wrong, no advantage for the owner. **Step 0 of the work is a
  spike that proves (a)** with an ephemeral key (NCrypt handle accepted, RSA and ECDSA, the result read by our own
  verifier and by an independent one); only then is the rest built on it.
- **Attributes (PAdES B-B).** Subfilter `ETSI.CAdES.detached` (decision 2): signed attributes = content
  type, message digest and **signing-certificate-v2** (ESS, SHA-256 of the signer certificate) – the one thing crypt32
  does not add. Before the list is fixed the code reads ETSI EN 319 142-1 for what must / must not be present –
  specifically whether `signing-time` is allowed next to `/M` (the standard prefers `/M` only; crypt32 may add
  `signing-time` by itself, which has to be switched off or proven harmless). The time is claimed by the signer in either
  case (the docs say so, as in #109); a trusted time needs a time stamp (decision 3).
- **Reservation.** Computed, not guessed: DER size of the chain without root + the signature size of the key
  (`NCRYPT_..._LENGTH` / the public key) + 2 KB for the attributes and the envelope, rounded up to 1 KB. A signature
  that still does not fit would mean a **second PIN prompt**, so the margin is generous (a file of 4–8 KB reserved costs
  nothing) and `TooSmall` shows "try again" only as the last resort.
- **Time stamp** (if the owner wants it in this issue): `TimeStampReq` (SHA-256 of the signature value, nonce,
  `certReq`) posted by `http.rs` on the signing thread; the answer is checked (status granted, imprint equal, nonce equal)
  and added as the unsigned attribute `id-aa-signatureTimeStampToken` with `CMSG_CTRL_ADD_SIGNER_UNAUTH_ATTR` on the
  decoded message; the reservation grows by 8 KB. A failed TSA never silently drops the stamp: the user chooses
  *sign without* (the signed CMS is kept, so no second PIN) or *cancel*. The verifier of #109 does not read stamps yet
  (#173), so the window cannot confirm one – another reason to defer (decision 3).

### Part C – the flow and the window

```
Protect → Sign Document…  (or: Place Signature tool, or a click on an empty signature field)
  1  checks (cheap, on the UI thread): no unsaved changes (else "Save first" → Save, then continue),
     not encrypted, not certified with no changes allowed, file on disk = file of the tab
  2  window "Sign Document" (ToolWindow): certificate list, appearance (invisible / visible), reason, location,
     contact, certify level (only when no signature exists), preview of the appearance
  3  visible: the user drags a rectangle on the page (tool `tools/sign.rs`, like `tools/redact.rs`) – or picks an empty field
  4  Sign… → Save As dialog → the thread:  load → prepare → [PIN prompt] seal → write → read back and verify
  5  result in the window: what the verifier says (Valid / Unknown signer …), "Open signed file", "Show in folder"
```

- The thread works on the **bytes read from the disk** and is not a job of the PDF worker (PDFium is not involved except
  for the final open check, which goes through `pdf/inmemory.rs`). The network (time stamp) and the PIN prompt are on this
  thread, never on the UI thread; the window shows *Waiting for the smart card / time stamp server…* and a Cancel.
- A command in the registry (`Cmd::SignDocument`, Protect tab, enabled when a document with no unsaved changes is
  active), a button in the Signatures window, the status bar *Signed* click stays as it is.
- Keys in both `lang/*.lang` files, window state in `ToolWindowState` (`Config::sign_window`), settings in `Config`
  with defaults: last thumbprint, reason, location, contact, appearance picture path, certify level (default: none),
  TSA URL (default empty, if time stamps are in).
- **Clear Signature:** the issue text asks for "clear a signature for an unsigned field only". Proposal: **not in this
  issue** – removing a value from a signed file is an edit of a signed document, and the only safe meaning ("remove an
  empty field") already belongs to the form tools. A follow-up issue is created with the sign work.

### Risks and traps

| Risk | Handling |
|------|----------|
| `/Contents` encrypted by the writer | encrypted files refused; a test makes sure the refusal comes before anything is written |
| Hash over bytes that change afterwards (ByteRange digits, second layout pass) | the range is set first at fixed width; a test that re-hashes the output from `/ByteRange` |
| The program edits a signed file later without asking | Save of a signed document keeps the existing warning of #109 / cleaned copy; the signed file is only extended through the normal edit path, never rewritten |
| Hybrid file, cross-reference stream, linearized, `/Prev` chains | the update follows the previous type (writer); a sample of each in the tests; linearization is lost, which is allowed |
| Page with `/Rotate`, `/CropBox` ≠ media box, `UserUnit` | rectangle in unrotated user space as in redaction; one test per case, rendered and compared with PDFium |
| PIN prompt behind the window / hanging smart card | the key is opened on the thread, the window handle is given, Cancel works at all times |
| Smart card cannot be tested by the agent | the owner tries it once with a real token; everything else uses ephemeral keys |
| Verifier and signer agree with each other but not with the world | a second, independent verifier (pyhanko or the Python stack of the sample script) and PDF-XChange are part of the checks |

### Work steps (each ends with the tests and a commit)

0. **Spike** (not committed as a feature): CMS by `CryptMsgOpenToEncode` with an ephemeral NCrypt key, detached; RSA and
   ECDSA; read by `sigverify_win` and by an independent verifier. *Checkpoint: the owner sees the result, the route
   (a) is kept or changed.*
1. Core: `prepare` / `seal` with the fake signer, all the structure rules and file shapes above, on Linux too.
2. `sign_win.rs`: certificate list, key, CMS, reservation; round trip with `sigverify` (self-signed ephemeral key →
   *Unknown signer*; with the in-memory root as in #109 tests → *Valid*; one changed byte → *Modified*; appended
   update → *Extended*; two signatures in a row).
3. Appearance and the placement tool; the checks of the file (rotation, crop box).
4. The window and the flow, registry command, Save As, reload of the tab, i18n, config.
5. ~~Time stamp~~ – not in this issue (decision 3); a follow-up with #173.
6. Documents (`docs/signatures.md` section *Signing*, `architecture.md` → Digital signatures, `history.md`, `source-layout.md`,
   README line), the checks in PDF-XChange (driven, as in the memory note) and in Acrobat Reader if available.
7. **Independent review** of the finished code by a separate Opus agent with a clean context (CLAUDE.md: signatures are a
   risky change): it gets this issue, the diff and the acceptance criteria and **tries to forge** – a signature over a
   range that does not reach the end, a gap in a wrong place, a second `/ByteRange`, a certify level that was not
   asked for. Its forgeries become regression tests, as in #109.

### Decisions of the owner (2026-12-20)

1. **CMS:** (a) crypt32 builds the message (`CryptMsgOpenToEncode`), we add one attribute – **chosen**, after the spike of step 0 proves it; (b) own DER plus `NCryptSignHash` was rejected.
2. **Subfilter / level:** `ETSI.CAdES.detached` (PAdES B-B, the European standard) – **chosen**; `adbe.pkcs7.detached` was not. Both are read by #109. No B-T / B-LT / B-LTA (needs revocation data and the network, #173).
3. **Time stamps in this issue?** **No**: a follow-up together with #173 (reading and showing them), because
   the verifier cannot confirm them yet.
4. **Encrypted files in this issue?** **Refused** with a clear message; a follow-up writes the signature
   dictionary without encrypting `/Contents`.
