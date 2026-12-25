# Digital signatures

[← Back to README](../README.md)

*Protect → Signatures…* lists the digital signatures and time stamps of the active document and checks them (issue #109). A document
with at least one signature that holds a value shows *Signed* in the status bar (empty signature fields do not count); a
click opens the same window, which also lists empty fields as *Not signed*. *Signed* only says that there is
a signature: nothing is verified when a file is opened.

When the file holds signatures the document does not list any more, the status bar warns with *⚠ Signatures lost* shortly after
the document was opened (issue #230); the tip says how many, and a click opens the window. What that means is told below. This is
only a search for the signed parts, not a check.

| Result | Meaning |
|--------|---------|
| **Valid** | intact, covers the **whole file**, and Windows trusts the certificate of the signer |
| **Intact, with reservations** | the same, but the certificate has expired since (also when a [time stamp](#time-stamps) proves the signing time), the signature uses SHA-1, or it does not say for certain which certificate it was made with (below) |
| **Intact, but the file was extended later** | the signed part is intact, something was added after it. The signature does not cover the addition, which can change what the pages show. The window lists what it found; the list may be incomplete |
| **Unknown signer** | intact, but Windows does not trust the certificate (self-signed, unknown issuer, not meant for signing documents) |
| **Modified after signing** | the signed bytes were changed |
| **Invalid** | damaged, made wrongly, or the certificate was revoked |
| **Not verified / Cannot be verified** | a kind of signature the program does not check (old formats, several signers), or a system without the Windows functions (Linux) |

- **Signatures the document has lost** (issue #215): an update can make a signed document forget its signature (the form or
  the field is gone, or an encrypted file can no longer be decrypted). The signed bytes are still in the file, so the
  window says that the file holds signatures the document does not list any more, and how many. A program may have removed
  them on purpose. They are not checked. The window therefore opens for every document. When a file was written anew as a
  whole, nothing of the signature is left to find. Rights for Adobe Reader (*usage rights*) do not count.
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
- A signature with more than 256 attributes (real ones have about ten), 8 digest algorithms (real ones have one) or 1000
  certificates (real ones have a handful) is not checked: it could block the check for minutes.
- *Copy Report* copies the result as text.
- An empty field (*Not signed*) has a **Sign…** button (Windows only, issue #190): it opens *Sign Document* with that
  field chosen. A field that cannot be signed is said so there. The button is off when the checked file is no longer
  the open one.
- **Open Signed Version** shows what a signature covers (below).

## Time stamps

A time stamp (RFC 3161, issue #173) is a statement of a server that certain data existed at a certain time. The program
knows both kinds in a PDF. Checking them never uses the network either.

**The time stamp of a signature** is shown in the line *Time stamp* of its block: the time, the name of the server, and the
remarks.

- It proves the time when it was made for this very signature (SHA-256, SHA-384 or SHA-512), is itself signed correctly and
  names its certificate, and when that certificate is meant for time stamps **and nothing else** (*Time Stamping* is its only
  extended use), was valid at the stated time, and is trusted by Windows **now**, without a reservation. A time that is
  still to come (more than five minutes from now) proves nothing.
- What it changes: when the certificate of the signer has **expired since**, the certificate is judged at the proven time and
  not at the one the signer claims, and the remarks say so. The result is still at best *Intact, with reservations*: a
  certification authority may take a revoked certificate off its list once it has expired, so it cannot be found out for certain any
  more whether it was revoked meanwhile. Every other fault counts as before, and a certificate that is not valid yet is not
  excused by any time. A signature whose certificate has not expired is judged as without a time stamp.
- It never makes a signature worse. The time stamp is in a part of the signature that is not signed, so anybody could put
  one there. One that is damaged, was made for something else, has an expired certificate or comes from a server Windows
  does not trust is a remark, and the signature is judged as if it had none. So is more than one time stamp: none is checked.
- When the signer claims a time more than five minutes after the time stamp, the remarks say so.

**A document time stamp** (`/SubFilter /ETSI.RFC3161`) is an entry of its own, in the place of a signature. It says that the
file existed at the stated time and **nothing about who made it**: anybody can have any file stamped. The window therefore
shows no name, reason or location written beside it. *Document time stamp, valid* means that it covers the whole file, fits
it, and that the server is trusted as above; the other results correspond to those of signatures. *Open Signed Version*
shows the document as it was stamped.

A file can name a document time stamp as its *certification*. The window does not show it as one, a remark says so; what
the certification forbids is applied to later changes all the same.

What is not done: a document time stamp does not improve the result of the signatures before it (no long-term validation,
PAdES B-LT / B-LTA). A time stamp whose own certificate has expired proves nothing any more. Whether the certificate of the server
or of the signer was revoked is known only when Windows or the file has the information; otherwise the remarks say so, and
the result can still be *Valid*.

## The signed version

When something was added after a signature, its block has the button **Open Signed Version** (issue #173). It opens the
document as it was when it was signed, in a tab of its own named *contract.pdf – signed version*.

- The button is there only when the signature fits the bytes it covers. When it could not be verified (SHA-1 digests in
  old formats, a system without the Windows functions), the button is there too, and its tooltip and the tab say so.
  There is none for *Modified after signing*, for a damaged signature, and for one that covers the whole file.
- The bytes are read from the file again. When the file was changed after the check, nothing is opened and the status
  line says so: verify again.
- The tab is **read-only for good**: comments, forms, pages, redaction, signing, *Save* and *Undo* are off, also after
  the owner password was entered. A bar above the page says what the tab shows. Searching, copying, printing, comparing
  with the whole document and exporting work as the permissions of the document allow. *Save As* makes an ordinary file
  of it; no copy, export or part of a split can replace the document it was taken from while the tab is open.
- The tab is not in the recent files, the restored session, the remembered places or crash recovery. Its file is a
  temporary one in a private folder, removed when the tab is closed (after a crash, at the next start).
- The button shows a tab that is open already instead of opening the same version again. A signed version can hold
  earlier signatures: the window works for its tab too and opens their versions.

## What was added after signing

The program compares the signed version with the whole file, object by object, and lists the changes by kind: a further
signature or time stamp, validation data, filled fields, comments, document information and metadata, and *other
changes*. *Other changes* are never allowed after a signature.

- Filling in a form, saving, filling it in again and saving once more is still only filling in (issue #212); the same
  holds for a comment that is changed or deleted later. What an earlier save left behind in the file, and nothing in
  the document leads to any more, does not count.
- The document information counts as *metadata* when only what programs write on saving has changed (the program and
  the date of the change), and so does the XMP metadata. Another title, author or date of creation is an *other change*.
  A certification that allows no changes does not allow metadata either.
- A part of the file is excused only when it is that one thing and nothing else: validation data that is also a picture of
  the page, or a comment that is also the script of a button, is an *other change*. That a link, a button or the reading
  order of an accessible document names a comment, a field or a page does not count.
- A new signature field with an action (a script, a link, a file to open) is an *other change*, like a new comment
  with one. So is another order of the fields or of what is on a page.
- Some entries come along with an allowed change and belong to it (issue #215): the tab order of a page (`/Tabs`) with a
  comment on this page; with a new value of a field, that the field is printed, and how its text is written when it has a look of
  its own and the form does not ask for new looks (`/NeedAppearances`); in a tagged document the element that lets a screen
  reader find a new comment a page lists. On their own, or with anything else in them, they are *other changes*.
- A pop-up or an answer that no page lists, and the element of a comment, count as a comment too. So a new signature or
  time stamp cannot bring them into a document that allows no comments.
- What the signature allows is read from the signed part of the file as well; the tighter answer counts.
- The file behind a comment with an attachment can be exchanged; that counts as a changed comment, so open and check an
  attachment on its own.
- An object nothing in the document uses does not count when an earlier save explains it (the look of a field before it
  was filled in once more). One that no save ever used is an *other change*.
- Sometimes the program says that the changes **could not be examined**, with the reason. That is neither good nor bad
  news about the signature itself: it means that another program might show something else in this file than what was
  compared, so the list proves nothing. It appears when
  - the part added after signing is not written exactly as the standard says (something between the objects, a wrong
    length, a number or a name written in a strange way), or its list of objects does not fit the objects,
  - the same holds for the list of objects in the signed part, or for any object of the file that is in use,
  - an object cannot be read at all, or something that was deleted is still used,
  - a text of the signed part contains a line end of the kind *CR* as it is and not as `\r` (programs read it as
    different characters, so nobody can tell whether the text is the same), and it was written again later, something
    else took its place (another list of annotations, another value), or it took the place of something else. In an
    encrypted file any text can contain that byte by chance when the program that signed it does not write it as the
    standard asks; there it also matters in the name of a field and in the names a lock lists, when the signature locks
    fields. A CR in anything else, for example in a comment that stays or is deleted, does no harm,
  - objects are packed together in an unusual way (twice, for example),
  - the file is made to be slow: too many form fields, too long names, or signatures and saves that are too much work
    together (every one is compared anew, and a very large file costs more). For the last case the remarks have a
    **warning** of their own: the comparison was stopped, so there may be changes that are not allowed among those
    nobody looked at.

  Programs that write ordinary files do not run into this; a harmless file of an unusual program can. Then compare
  the page with the signed version (above), or ask the sender for the file as it was when it was signed.
- The list does not judge how the page looks: a new comment or a visible signature can cover the text. Compare the page
  with the signed version.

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
  time stamp in a new field that shows nowhere stays allowed, when the field has a name of its own (none above it) and
  it is certain that no field had that name.
- **Filling in** a locked field is refused ([forms](forms.md)), **signing** one too; both say why. After any signature that
  allows no changes at all (DocMDP level 1, with or without the entry in the catalog) nothing can be filled in or signed.
- Whatever cannot be worked out counts as **all fields locked**: a rule that is not complete or not known, a field name
  that cannot be decoded for certain (also one with a line end in it that programs read differently, or, in an
  encrypted file, one whose encrypted bytes contain such a line end), a lock that belongs to no signature of the form (but not one that is only left
  over in the file, unreachable), a form whose fields cannot all be read when a lock is anywhere in the file, and a file
  with so many different rules that checking them would take too long. The same holds for files that programs read
  differently: a signed encrypted file with a part this program cannot read, an encrypted file whose last update does
  not say that it is encrypted (issues #234, #235), and a signed file in which other programs still find a part of the form
  that was replaced or deleted in an unusual way (issue #236).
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
  a time stamp proves it to others (below).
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

## Signing with a time stamp

Tick **Add a time stamp from a server** and enter the address of a time stamp server (RFC 3161) that you or your
organisation have chosen (issue #173, Windows only). The signature is then PAdES baseline B-T.

- The program knows no server and suggests none. **Nothing is contacted** unless the time stamp is ticked and an address
  is entered. The address starts with `http://` or `https://`, a port is possible, a user name or password is not.
  Plain `http://` is usual here: the answer is signed, and it is checked.
- What is sent: the SHA-256 digest of the signature value, a random number, and the name and version of the program in the
  header of the request. Nothing of the document. The proxy settings of Windows are used; a server that asks for a log-on or
  sends the program elsewhere is refused.
- Windows asks for the PIN first and only once; then the window says *Waiting for the time stamp server…*. *Cancel* works
  there too, also when the server is silent: the server is not contacted again after it. The server is given 60 seconds
  in all, a second try after a passing failure included.
- The answer has to belong to this request and this signature and pass the same check as above. When Windows does not
  trust the server, the time stamp is added all the same and the window says that it proves nothing on this computer.
- When the server cannot be reached, refuses or answers wrongly, **nothing is written** and the window says why. To sign
  without a time stamp, untick it; the program never leaves it out by itself.
- The tick and the address are remembered on this computer, but are not part of exported settings.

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
