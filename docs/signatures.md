# Digital signatures

[← Back to README](../README.md)

*Protect → Signatures…* lists the digital signatures of the active document and checks them (issue #109). A document
with at least one signature that holds a value shows *Signed* in the status bar (empty signature fields do not count); a
click opens the same window, which also lists empty fields as *Not signed*. *Signed* only says that there is
a signature: nothing is verified when a file is opened.

| Result | Meaning |
|--------|---------|
| **Valid** | intact, covers the **whole file**, and Windows trusts the certificate of the signer |
| **Intact, with reservations** | the same, but the certificate has expired since (the signing time is only claimed by the signer), the signature uses SHA-1, or it does not say for certain which certificate it was made with (below) |
| **Intact, but the file was extended later** | the signed part is intact, something was added after it. The signature does not cover the addition, which can change what the pages show. The window lists what it found; the list may be incomplete |
| **Unknown signer** | intact, but Windows does not trust the certificate (self-signed, unknown issuer, not meant for signing documents) |
| **Modified after signing** | the signed bytes were changed |
| **Invalid** | damaged, made wrongly, or the certificate was revoked |
| **Not verified / Cannot be verified** | a kind of signature the program does not check (document time stamps, old formats, several signers), or a system without the Windows functions (Linux) |

- With two signatures the first one is always *extended later*: the second one was added after it.
- The check reads the file **on disk** (unsaved changes are not part of it) and **never uses the network**. Whether a
  certificate was revoked is known only when Windows has the information already; otherwise the remarks say so.
- **Which certificate the signature was made with** (issue #173): a signature names its certificate in a place that is not
  signed, so the certificate could be exchanged for another one with the same key. Signatures therefore state it once
  more in their signed part (*signing certificate*). When that states another certificate, the signature is
  *Invalid*. When the hash of the certificate is right and only its issuer or serial number is given wrongly, or what
  follows it cannot be read, the result is at best *Intact, with reservations*. When it uses a hash the program does not
  know, the signature *cannot be verified*. When it is missing in a PAdES signature (`ETSI.CAdES.detached`, where it is
  mandatory), the result is at best *Intact, with reservations*. Older kinds (`adbe.*`) need not have it, and nothing is
  said then. A signature whose signed part lacks the type of the content or the digest, or has one of them
  twice, is *Invalid*, and so is one with content of its own inside.
- A signature with more than 256 attributes (real ones have about ten) or 8 digest algorithms (real ones have one) is
  not checked: it could block the check for minutes.
- *Copy Report* copies the result as text.
- An empty field (*Not signed*) has a **Sign…** button (Windows only, issue #190): it opens *Sign Document* with that
  field chosen. A field that cannot be signed is said so there. The button is off when the checked file is no longer
  the open one.
- Open parts of the check are in #173.

## Signatures that lock form fields

A signature can close form fields for good (issue #188): the `/Lock` of its field and the *FieldMDP* reference of the
signature say which. That is how a form is signed by several people one after the other: each signature locks the part
its signer filled in, the rest stays open for the next one.

- The *Signatures* window (and *Copy Report*) has a line **Locks** for such a signature: all form fields, these fields,
  or all except these. A named field always stands for itself and everything below it, so *all except* a group leaves
  the whole group open. A rule for the whole document that the lock (PDF 2.0) or the reference (Acrobat) can add
  (no changes / filling and signing / also comments) holds from that signature on; the tightest one counts.
- When a locked field was filled in or signed **after** the signature, or a signature field with a locked name was added,
  the list of later changes says *changes of form fields this signature locks* with the names of the fields: such a change
  is never allowed. What is locked is read from the signed part of the file, so a lock that was loosened later does not
  count.
- For a signature with a lock the same is said of a later `/NeedAppearances true`, `/DR` or `/DA` of the form (programs
  would draw the locked fields anew with it) and of a new document **time stamp** that can be seen or is not complete. A
  time stamp in a new field that shows nowhere stays allowed.
- **Filling in** a locked field is refused ([forms](forms.md)), **signing** one too; both say why. After any signature that
  allows no changes at all (DocMDP level 1, with or without the entry in the catalog) nothing can be filled in or signed.
- Whatever cannot be worked out counts as **all fields locked**: a rule that is not complete or not known, a field name
  that cannot be decoded for certain, a lock that belongs to no signature of the form (but not one that is only left
  over in the file, unreachable), a form whose fields cannot all be read when a lock is anywhere in the file, and a file
  with so many different rules that checking them would take too long.
- What this does **not** promise: the comparison knows the changes described here and may miss others (issue #173). A new
  *visible signature* placed over a locked field, for example, is still reported as an allowed further signature, and
  a comment over it as a comment. Look at the page, not only at the report.

## Removing an empty signature field

A signature field that was added by mistake and never signed can be taken out (issue #187): in *Protect → Sign
Document…* choose it in the list of the place of the signature and press **Remove Field**. It is a change of the open
document like any other: *Undo* brings the field back, *Save* writes it, and the window reads the fields again.

- Only a plain, empty field is offered (the message that it was removed appears once the change is done): an indirect object with `/FT /Sig`, without a value (own or inherited),
  without `/Kids`, `/SV` or `/Lock` (such a field can be signed, but not removed), not read-only, listed once by one page and once by the form. Anything else stays.
- **Signed fields are never touched.** A document with any signature, time stamp or certification (`/Perms`) offers
  nothing: taking a field out after signing is a change no signature allows.
- The field goes out of the page (`/Annots`), of `/AcroForm /Fields` or the `/Kids` of its parent (a parent that is left
  with nothing and is no widget goes as well) and of `/CO`; with no signature field left `/SigFlags` becomes 0. The
  field object itself stays in the file unreferenced, until the document is optimised.
- A form with `/AcroForm /XFA` offers nothing (the XFA data would still hold the field), nor does a field tree that is
  too deep or large or not made of objects.
- The document permissions have to allow changing form fields (annotations and modifying the contents); filling in
  forms alone is not enough.
- A page turned in the session does not block it. The removal is one step of the history; it is not a comment (the
  Comments pane does not list it, Delete All Comments and Select All leave it alone).

## Signing a document

*Protect → Sign Document…* (issue #110, Windows only) signs the file with a certificate of your Windows certificate
store (*Personal*). A smart card or token works too: Windows asks for its PIN, the program never sees it.

1. **Certificate:** certificates with a private key are listed. One that is expired or not meant for signing is greyed
   out; one that Windows does not trust can be used, others will then see *Unknown signer*.
2. **Signature:** invisible, or visible (*Draw rectangle on page*, then drag on the page), or in an empty signature field
   of the form. A visible signature shows the name, the date, the reason and the location, optionally with a picture
   (PNG or JPEG).
3. **Certify** (only for the first signature): no changes afterwards, filling forms and signing, or also comments.
4. **Sign…** asks where to save. The open file is never overwritten: the signed document is a **new file** (by default
   *name signed.pdf*), which the window offers to open. Before it is written, the program checks it with its own
   verifier; if the check fails, nothing is written.

- The signature is PAdES baseline B-B (`ETSI.CAdES.detached`, SHA-256). The signing time is the clock of your computer;
  trusted time stamps are not added.
- The document has to be saved first, and the file on disk has to be the one that is open.
- Damaged files, documents certified with *no changes allowed* and signature fields that
  prescribe how they are to be signed (`/SV`) or are read-only are refused. So are files whose pages programs would count
  differently, and a signature that would break an earlier one.
- **Fields an earlier signature locks** (above) stay in the list of the window; when one is chosen the window says which
  signature locks it and *Sign…* is off. A **new** signature field cannot be added when an earlier signature locks
  all fields or all except some; it can when only named fields are locked. After a signature that allows no further
  changes nothing can be signed.
- **A signature field with a lock of its own** can be signed: the window lists what your signature will lock, and the
  signature carries the same rule. A lock that is not understood, or that stands above the field, is refused.
- Before signing a field that shows nowhere (hidden, on no page, or of no size) with *Visible on the page* chosen, the
  window warns; the field can be signed all the same.
- The form's `/NeedAppearances` flag is left as the file has it: removing it could blank other fields.
- **Encrypted documents** can be signed too, see [below](#signing-an-encrypted-document).
- Signing with a real smart card and the look of the result in Adobe Acrobat have not been tried.
- A second signature leaves the first one intact (it is then shown as *extended later*).
- *Cancel* (or closing the window, switching to another tab, choosing the command again) asks the signing to stop. A
  signing that is past its last check finishes anyway; the program then says in the status line that the signed file was
  written after all, with its path (issue #189). A cancelled or failed signing writes nothing and says nothing.

## Signing an encrypted document

A document protected with a password or with restrictions (RC4, AES-128, AES-256) is signed like any other (issue #186).
The signed file keeps its passwords, permissions and encryption. Everything the signature adds (name, reason, location,
date, the look) is encrypted; only the signature value itself is not, as the PDF standard asks. The program checks the
result with the password the document was opened with before it writes the file.

The **permissions** of the document decide what can be signed:

| What | Needs the permission |
|------|----------------------|
| an empty signature field of the document | *fill in form fields* **or** *add and change comments* |
| a new signature, visible or invisible | *add and change comments* **and** *change the content* |
| certifying the document, in addition to the above | *change the content* |

- What is not allowed is switched off in the window, with the reason. The **owner password** lifts it: *Protect → Enter
  Owner Password…*; the window then reads the document again by itself.
- In old files with 40-bit RC4 (security handler revision 2) only the comments permission counts for the fields: the
  one for filling forms did not exist yet.
- Still refused: an encryption the program cannot write for certain (an unknown security handler or crypt filter,
  different filters for texts and streams, or a file that encrypts only its attachments), and a file in which a text
  that would have to be written again cannot be decrypted for certain.
- A later change of the passwords or permissions is never an allowed change after a signature: *Signatures…* lists it
  with the other changes, whichever password the document was opened with.
