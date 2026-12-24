#!/usr/bin/env python3
"""Makes the signed sample files of tests/signatures/ (issue #109).

Needs `openssl` (Git for Windows ships it) on the PATH. A fresh self-signed certificate and key are
made in a temporary folder every run; the key is thrown away, the certificate (public) is kept as
tests/signatures/signer.der, so the trusted-chain test can put it into an in-memory root store.
Nothing here touches a certificate store of the system, and no key of a real identity is used.

Usage: python scripts/make_signature_samples.py [output folder]
       python scripts/make_signature_samples.py --locks [output folder]
       python scripts/make_signature_samples.py --stamps [output folder]

`--locks` makes only the samples of a signature that locks form fields (#188), with a key of their own
(tests/signatures/attacks/lock.der), and leaves all other files as they are.
`--stamps` does the same for the samples with time stamps (#173), made by `openssl ts` with throw-away keys:
stamped.pdf (a signature with a time stamp), stamped_document.pdf (a document time stamp) and the two certificates
stamped_signer.der and stamped_server.der.
"""

import hashlib
import os
import subprocess
import sys
import tempfile

LOCKS = "--locks" in sys.argv[1:]
STAMPS = "--stamps" in sys.argv[1:]
FOLDERS = [a for a in sys.argv[1:] if a not in ("--locks", "--stamps")]
OUT = FOLDERS[0] if FOLDERS else os.path.join("tests", "signatures")
SLOT = 8192  # bytes reserved for the CMS blob (hex: twice as many characters)
WIDTH = 10


def run(*args, **kw):
    return subprocess.run(args, check=True, capture_output=True, **kw)


class Pdf:
    """A classic file with a cross-reference table and incremental updates."""

    def __init__(self):
        self.data = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n"
        self.offsets = {}
        self.last_xref = None

    def obj(self, num, body):
        self.offsets[num] = len(self.data)
        if isinstance(body, str):
            body = body.encode("latin-1")
        self.data += b"%d 0 obj\n" % num + body + b"\nendobj\n"

    def stream(self, num, dict_text, content):
        body = (
            b"<<" + dict_text.encode() + b"/Length %d>>\nstream\n" % len(content)
            + content + b"\nendstream"
        )
        self.obj(num, body)

    def finish(self, root, size, entries=None, encrypt=""):
        """Writes the cross-reference table of `entries` (all objects when None)."""
        entries = sorted(self.offsets if entries is None else entries)
        start = len(self.data)
        out = b"xref\n"
        if self.last_xref is None:
            out += b"0 %d\n0000000000 65535 f \n" % (size)
            for n in range(1, size):
                out += b"%010d 00000 n \n" % self.offsets[n]
        else:
            # Runs of consecutive numbers.
            runs, run_ = [], []
            for n in entries:
                if run_ and n != run_[-1] + 1:
                    runs.append(run_)
                    run_ = []
                run_.append(n)
            if run_:
                runs.append(run_)
            for r in runs:
                out += b"%d %d\n" % (r[0], len(r))
                for n in r:
                    out += b"%010d 00000 n \n" % self.offsets[n]
        out += b"trailer\n<</Size %d/Root %d 0 R%s%s>>\n" % (
            size,
            root,
            b"" if self.last_xref is None else b"/Prev %d" % self.last_xref,
            encrypt.encode(),
        )
        out += b"startxref\n%d\n%%%%EOF\n" % start
        self.data += out
        self.last_xref = start


def base_pdf(sub_filter="adbe.pkcs7.detached", reason="Sample"):
    """A one page file with one signature field whose value is a placeholder."""
    pdf = Pdf()
    pdf.obj(1, "<</Type/Catalog/Pages 2 0 R/AcroForm 6 0 R>>")
    pdf.obj(2, "<</Type/Pages/Kids[3 0 R]/Count 1>>")
    pdf.obj(
        3,
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Contents 4 0 R"
        "/Resources<</Font<</F1 5 0 R>>>>/Annots[7 0 R]>>",
    )
    pdf.stream(4, "", b"BT /F1 24 Tf 72 700 Td (Signed sample) Tj ET")
    pdf.obj(5, "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>")
    pdf.obj(6, "<</Fields[7 0 R]/SigFlags 3>>")
    pdf.obj(
        7,
        "<</Type/Annot/Subtype/Widget/FT/Sig/T(Signature1)/V 8 0 R/Rect[72 600 272 650]"
        "/P 3 0 R/F 132>>",
    )
    pdf.obj(8, sig_dict(sub_filter, reason))
    pdf.finish(1, 9)
    return pdf


def sig_dict(sub_filter, reason, extra=""):
    return (
        "<</Type/Sig/Filter/Adobe.PPKLite/SubFilter/%s"
        "/ByteRange[0 %s %s %s]/Contents<%s>"
        "/Name(MM PdfEdit test signer)/Reason(%s)/Location(Bratislava)"
        "/M(D:20261218120000+01'00')%s>>"
        % (
            sub_filter,
            " " * WIDTH,
            " " * WIDTH,
            " " * WIDTH,
            "0" * (SLOT * 2),
            reason,
            extra,
        )
    )


def fill(data, sign, start=0):
    """Sets the byte range of the last placeholder after `start` and puts the CMS blob in."""
    marker = data.index(b"/ByteRange[0 ", start)
    contents = data.index(b"/Contents<", marker) + len(b"/Contents<")
    gap_start = contents - 1
    gap_end = contents + SLOT * 2 + 1
    a, b, c = gap_start, gap_end, len(data) - gap_end
    text = b"/ByteRange[0 %-*d %-*d %-*d]" % (WIDTH, a, WIDTH, b, WIDTH, c)
    old = data[marker : marker + len(text)]
    assert len(old) == len(text), (old, text)
    data = data[:marker] + text + data[marker + len(text) :]
    signed = data[:a] + data[b:]
    blob = sign(signed)
    assert len(blob) <= SLOT, len(blob)
    hex_blob = blob.hex().upper().ljust(SLOT * 2, "0").encode()
    return data[:contents] + hex_blob + data[gap_end - 1 :]


# --- RC4 128 bit encryption (V 2, R 3) with an empty user password, written by hand ------------

PAD = bytes.fromhex(
    "28BF4E5E4E758A4164004E56FFFA01082E2E00B6D0683E802F0CA9FE6453697A"
)


def rc4(key, data):
    s = list(range(256))
    j = 0
    for i in range(256):
        j = (j + s[i] + key[i % len(key)]) % 256
        s[i], s[j] = s[j], s[i]
    out, i, j = bytearray(), 0, 0
    for byte in data:
        i = (i + 1) % 256
        j = (j + s[i]) % 256
        s[i], s[j] = s[j], s[i]
        out.append(byte ^ s[(s[i] + s[j]) % 256])
    return bytes(out)


class Crypt:
    def __init__(self):
        self.id0 = bytes(range(16))
        self.perms = -4
        owner = hashlib.md5(PAD).digest()
        for _ in range(50):
            owner = hashlib.md5(owner).digest()
        o = rc4(owner[:16], PAD)
        for i in range(1, 20):
            o = rc4(bytes(b ^ i for b in owner[:16]), o)
        self.o = o
        key = hashlib.md5(
            PAD + o + (self.perms & 0xFFFFFFFF).to_bytes(4, "little") + self.id0
        ).digest()
        for _ in range(50):
            key = hashlib.md5(key[:16]).digest()
        self.key = key[:16]
        u = rc4(self.key, hashlib.md5(PAD + self.id0).digest())
        for i in range(1, 20):
            u = rc4(bytes(b ^ i for b in self.key), u)
        self.u = u + bytes(16)

    def object_key(self, num):
        raw = self.key + num.to_bytes(3, "little") + b"\x00\x00"
        return hashlib.md5(raw).digest()[:16]

    def data(self, num, content):
        return rc4(self.object_key(num), content)

    def text(self, num, text):
        """A string of object `num` as an encrypted hex string."""
        return "<" + self.data(num, text.encode("latin-1")).hex().upper() + ">"


def encrypted_pdf():
    """A signed file of which every string and stream is encrypted (the blob is not)."""
    c = Crypt()
    pdf = Pdf()
    pdf.obj(1, "<</Type/Catalog/Pages 2 0 R/AcroForm 6 0 R>>")
    pdf.obj(2, "<</Type/Pages/Kids[3 0 R]/Count 1>>")
    pdf.obj(
        3,
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Contents 4 0 R"
        "/Resources<</Font<</F1 5 0 R>>>>/Annots[7 0 R]>>",
    )
    pdf.stream(4, "", c.data(4, b"BT /F1 24 Tf 72 700 Td (Encrypted sample) Tj ET"))
    pdf.obj(5, "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>")
    pdf.obj(6, "<</Fields[7 0 R]/SigFlags 3>>")
    pdf.obj(
        7,
        "<</Type/Annot/Subtype/Widget/FT/Sig/T%s/V 8 0 R/Rect[72 600 272 650]"
        "/P 3 0 R/F 132>>" % c.text(7, "Signature1"),
    )
    pdf.obj(
        8,
        "<</Type/Sig/Filter/Adobe.PPKLite/SubFilter/adbe.pkcs7.detached"
        "/ByteRange[0 %s %s %s]/Contents<%s>/Name%s/Reason%s/Location%s/M%s>>"
        % (
            " " * WIDTH, " " * WIDTH, " " * WIDTH, "0" * (SLOT * 2),
            c.text(8, "MM PdfEdit test signer"), c.text(8, "Encrypted"),
            c.text(8, "Bratislava"), c.text(8, "D:20261218120000+01'00'"),
        ),
    )
    pdf.obj(
        9,
        "<</Filter/Standard/V 2/R 3/Length 128/P %d/O<%s>/U<%s>>>"
        % (c.perms, c.o.hex().upper(), c.u.hex().upper()),
    )
    pdf.finish(1, 10, encrypt="/Encrypt 9 0 R/ID[<%s><%s>]" % ((c.id0.hex().upper(),) * 2))
    return pdf.data


# --- a signature that locks form fields (#188) ---------------------------------------------------

LOCK = "/Action/Include/Fields[(total)(group.sum)]"


def text_field(name, value, look, rect, parent=""):
    return (
        "<</Type/Annot/Subtype/Widget/FT/Tx/T(%s)%s%s/DA(/F1 12 Tf 0 g)/Rect[%s]/P 3 0 R/F 4"
        "/AP<</N %d 0 R>>>>" % (name, "/V(%s)" % value if value else "", parent, rect, look)
    )


def look_of(pdf, num, text):
    pdf.stream(
        num,
        "/Type/XObject/Subtype/Form/BBox[0 0 200 20]/Resources<</Font<</F1 5 0 R>>>>",
        b"/Tx BMC BT /F1 12 Tf 2 5 Td (" + text.encode("latin-1") + b") Tj ET EMC",
    )


def signature_field(name, value, lock, rect):
    return "<</Type/Annot/Subtype/Widget/FT/Sig/T(%s)%s%s/Rect[%s]/P 3 0 R/F 132>>" % (
        name,
        "/V %d 0 R" % value if value else "",
        "/Lock<</Type/SigFieldLock%s>>" % lock if lock else "",
        rect,
    )


GROUP = "<</FT/Tx/T(group)%s/Kids[10 0 R]>>"
FIRST = "72 600 272 650"


def lock_reference(lock):
    return (
        "/Reference[<</Type/SigRef/TransformMethod/FieldMDP/Data 1 0 R/DigestMethod/SHA256"
        "/TransformParams<</Type/TransformParams%s/V/1.2>>>>]" % lock
    )


def locked_pdf():
    """`First` signs and locks `total` and `group.sum` (its value is inherited from `group`);
    `note` and the signature field `Second` stay free."""
    pdf = Pdf()
    pdf.obj(1, "<</Type/Catalog/Pages 2 0 R/AcroForm 6 0 R>>")
    pdf.obj(2, "<</Type/Pages/Kids[3 0 R]/Count 1>>")
    pdf.obj(
        3,
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Contents 4 0 R"
        "/Resources<</Font<</F1 5 0 R>>>>/Annots[7 0 R 9 0 R 10 0 R 12 0 R 13 0 R]>>",
    )
    pdf.stream(4, "", b"BT /F1 24 Tf 72 740 Td (Form with locked fields) Tj ET")
    pdf.obj(5, "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>")
    pdf.obj(6, "<</Fields[7 0 R 9 0 R 11 0 R 12 0 R 13 0 R]/SigFlags 3"
               "/DR<</Font<</F1 5 0 R>>>>/DA(/F1 12 Tf 0 g)>>")
    pdf.obj(7, signature_field("First", 8, LOCK, FIRST))
    pdf.obj(8, sig_dict("ETSI.CAdES.detached", "Locks", lock_reference(LOCK)))
    pdf.obj(9, text_field("total", "100", 14, "72 500 272 520"))
    pdf.obj(10, text_field("sum", "", 15, "72 460 272 480", "/Parent 11 0 R"))
    pdf.obj(11, GROUP % "/V(200)")
    pdf.obj(12, text_field("note", "", 16, "72 420 272 440"))
    pdf.obj(13, signature_field("Second", 0, "/Action/Include/Fields[(note)]", "300 600 500 650"))
    look_of(pdf, 14, "100")
    look_of(pdf, 15, "200")
    look_of(pdf, 16, "")
    pdf.finish(1, 17)
    return pdf.data


def locks(write, sign):
    """The samples of #188: a form two people sign, and the forgeries after the first signature."""
    one = fill(locked_pdf(), sign)
    write("signed_locked_one.pdf", one)

    def later(name, change, size=17):
        pdf = Pdf()
        pdf.data = one
        pdf.last_xref = int(one[one.rindex(b"startxref") :].split()[1])
        change(pdf)
        pdf.finish(1, size)
        if name:
            write(name, pdf.data)
        return pdf.data

    # Another appearance object: the locked field is changed and nothing else.
    def filled(pdf):
        pdf.obj(9, text_field("total", "9999", 17, "72 500 272 520"))
        look_of(pdf, 17, "9999")

    def through_parent(pdf):
        pdf.obj(11, GROUP % "/V(9999)")

    def loosened(pdf):
        filled(pdf)
        pdf.obj(7, signature_field("First", 8, "/Action/Include/Fields[(nothing)]", FIRST))

    def removed(pdf):
        filled(pdf)
        pdf.obj(7, signature_field("First", 8, "", FIRST))

    def renamed(pdf):
        pdf.obj(9, text_field("other", "9999", 17, "72 500 272 520"))
        look_of(pdf, 17, "9999")

    # A second field "total" over the first one, claimed by the validation data of the catalog.
    def claimed(pdf):
        pdf.obj(1, "<</Type/Catalog/Pages 2 0 R/AcroForm 6 0 R/DSS<</Certs[17 0 R]>>>>")
        pdf.obj(
            3,
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Contents 4 0 R"
            "/Resources<</Font<</F1 5 0 R>>>>/Annots[7 0 R 9 0 R 10 0 R 12 0 R 13 0 R 17 0 R]>>",
        )
        pdf.obj(
            6,
            "<</Fields[7 0 R 9 0 R 11 0 R 12 0 R 13 0 R 17 0 R]/SigFlags 3"
            "/DR<</Font<</F1 5 0 R>>>>/DA(/F1 12 Tf 0 g)>>",
        )
        pdf.obj(17, text_field("total", "9999", 18, "72 500 272 520"))
        look_of(pdf, 18, "9999")

    later("attacks/40_locked_field_filled.pdf", filled, 18)
    later("attacks/41_locked_value_through_parent.pdf", through_parent)
    later("attacks/42_lock_loosened.pdf", loosened, 18)
    later("attacks/43_lock_removed.pdf", removed, 18)
    later("attacks/44_field_renamed_out_of_lock.pdf", renamed, 18)
    later("attacks/45_locked_field_doubled_through_dss.pdf", claimed, 19)

    # The second person fills in what is free and signs it.
    def second(pdf):
        pdf.obj(12, text_field("note", "agreed", 17, "72 420 272 440"))
        look_of(pdf, 17, "agreed")
        rule = "/Action/Include/Fields[(note)]"
        pdf.obj(13, signature_field("Second", 18, rule, "300 600 500 650"))
        pdf.obj(18, sig_dict("ETSI.CAdES.detached", "Second", lock_reference(rule)))

    write("signed_locked_two.pdf", fill(later("", second, 19), sign, start=len(one)))


# --- time stamps (#173) ----------------------------------------------------------------------------

TS_CONFIG = """
[tsa]
default_tsa = own
[own]
serial = {tmp}/serial
crypto_device = builtin
default_policy = 1.2.3.4.1
digests = sha256
accuracy = secs:1
ordering = no
tsa_name = no
ess_cert_id_chain = no
ess_cert_id_alg = sha256
signer_digest = sha256
"""


def tlv(tag, content):
    size = len(content)
    if size < 0x80:
        return bytes([tag, size]) + content
    length = size.to_bytes((size.bit_length() + 7) // 8, "big")
    return bytes([tag, 0x80 | len(length)]) + length + content


def elements(content):
    """The elements in DER `content`, each as (tag, whole element, its content)."""
    out, at = [], 0
    while at < len(content):
        start, size = at, content[at + 1]
        at += 2
        if size & 0x80:
            n = size & 0x7F
            size = int.from_bytes(content[at : at + n], "big")
            at += n
        out.append((content[start], content[start : at + size], content[at : at + size]))
        at += size
    return out


def with_stamp(message, stamp):
    """The CMS message with a time stamp of its signature value as the unsigned attribute."""
    kind, wrapped = elements(elements(message)[0][2])
    data = elements(elements(wrapped[2])[0][2])
    signer = elements(elements(data[-1][2])[0][2])
    assert signer[-1][0] == 0x04, "the signature value is the last field"
    token = stamp(signer[-1][2])
    oid = bytes.fromhex("060B2A864886F70D010910020E")  # 1.2.840.113549.1.9.16.2.14
    unsigned = tlv(0xA1, tlv(0x30, oid + tlv(0x31, token)))
    signers = tlv(0x31, tlv(0x30, b"".join(e[1] for e in signer) + unsigned))
    data = tlv(0x30, b"".join(e[1] for e in data[:-1]) + signers)
    return tlv(0x30, kind[1] + tlv(0xA0, data))


def stamps(write, tmp, key, cert):
    """A signature with a time stamp and a document time stamp, both by OpenSSL."""
    path = lambda name: os.path.join(tmp, name).replace("\\", "/")
    run(
        "openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", path("ts.key"),
        "-out", path("ts.pem"), "-days", "36500",
        "-subj", "/CN=MM PdfEdit Test Time Server/O=MM PdfEdit tests (not a real identity)",
        "-addext", "keyUsage=critical,digitalSignature",
        "-addext", "extendedKeyUsage=critical,timeStamping",
    )
    for source, name in ((cert, "stamped_signer.der"), (path("ts.pem"), "stamped_server.der")):
        run("openssl", "x509", "-in", source, "-outform", "DER", "-out", os.path.join(OUT, name))
    with open(path("ts.cnf"), "w") as f:
        f.write(TS_CONFIG.format(tmp=tmp.replace("\\", "/")))
    with open(path("serial"), "w") as f:
        f.write("01\n")

    def stamp(data):
        with open(path("data.bin"), "wb") as f:
            f.write(data)
        run("openssl", "ts", "-query", "-data", path("data.bin"), "-sha256", "-cert",
            "-out", path("query.tsq"))
        run("openssl", "ts", "-reply", "-config", path("ts.cnf"), "-section", "own",
            "-queryfile", path("query.tsq"), "-signer", path("ts.pem"), "-inkey", path("ts.key"),
            "-token_out", "-out", path("token.der"))
        with open(path("token.der"), "rb") as f:
            return f.read()

    def signed(data):
        with open(path("data.bin"), "wb") as f:
            f.write(data)
        run("openssl", "cms", "-sign", "-binary", "-cades", "-in", path("data.bin"), "-signer",
            cert, "-inkey", key, "-outform", "DER", "-out", path("sig.der"), "-md", "sha256")
        with open(path("sig.der"), "rb") as f:
            return with_stamp(f.read(), stamp)

    write("stamped.pdf", fill(base_pdf("ETSI.CAdES.detached", "Stamped").data, signed))
    write("stamped_document.pdf", fill(base_pdf("ETSI.RFC3161", "Not a signature").data, stamp))


def main():
    os.makedirs(os.path.join(OUT, "attacks"), exist_ok=True)
    tmp = tempfile.mkdtemp(prefix="mmpdfedit-sig-")
    key, cert = os.path.join(tmp, "key.pem"), os.path.join(tmp, "cert.pem")
    run(
        "openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", key,
        "-out", cert, "-days", "36500",
        "-subj", "/CN=MM PdfEdit Test Signer/O=MM PdfEdit tests (not a real identity)",
        "-addext", "keyUsage=digitalSignature,nonRepudiation",
    )
    if STAMPS:
        def write_stamped(name, data):
            with open(os.path.join(OUT, name), "wb") as f:
                f.write(data)

        stamps(write_stamped, tmp, key, cert)
        print("samples with time stamps written to", OUT)
        return
    der = os.path.join("attacks", "lock.der") if LOCKS else "signer.der"
    run("openssl", "x509", "-in", cert, "-outform", "DER", "-out", os.path.join(OUT, der))

    def cms(md, detached=True):
        def sign(data):
            src = os.path.join(tmp, "data.bin")
            dst = os.path.join(tmp, "sig.der")
            with open(src, "wb") as f:
                f.write(data)
            args = ["openssl", "cms", "-sign", "-binary", "-in", src, "-signer", cert,
                    "-inkey", key, "-outform", "DER", "-out", dst, "-md", md]
            if not detached:
                args.append("-nodetach")
            run(*args)
            with open(dst, "rb") as f:
                return f.read()
        return sign

    def write(name, data):
        with open(os.path.join(OUT, name), "wb") as f:
            f.write(data)

    if LOCKS:
        locks(write, cms("sha256"))
        print("samples of locked fields written to", OUT)
        return

    # 1. One detached SHA-256 signature, self-signed.
    one = fill(base_pdf().data, cms("sha256"))
    write("signed_selfsigned.pdf", one)

    # 2. The same with SHA-1 as the digest (a weak algorithm).
    write("signed_sha1_digest.pdf", fill(base_pdf().data, cms("sha1")))

    # 3. adbe.pkcs7.sha1: the content of the message is the SHA-1 of the ranges.
    def sha1_message(data):
        digest = hashlib.sha1(data).digest()
        return cms("sha1", detached=False)(digest)

    write(
        "signed_pkcs7_sha1.pdf",
        fill(base_pdf("adbe.pkcs7.sha1").data, sha1_message),
    )

    # 4. Two signatures: the second signs the whole file with the first in it.
    pdf = Pdf()
    pdf.data = one
    pdf.offsets = {}
    pdf.last_xref = int(one[one.rindex(b"startxref") :].split()[1])
    pdf.obj(9, "<</Type/Annot/Subtype/Widget/FT/Sig/T(Signature2)/V 10 0 R"
               "/Rect[300 600 500 650]/P 3 0 R/F 132>>")
    pdf.obj(10, sig_dict("adbe.pkcs7.detached", "Second"))
    pdf.obj(
        3,
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Contents 4 0 R"
        "/Resources<</Font<</F1 5 0 R>>>>/Annots[7 0 R 9 0 R]>>",
    )
    pdf.obj(6, "<</Fields[7 0 R 9 0 R]/SigFlags 3>>")
    pdf.finish(1, 11, entries=[3, 6, 9, 10])
    two = fill(pdf.data, cms("sha256"), start=len(one))
    write("signed_two.pdf", two)
    # 5. The same with every string and stream encrypted (RC4, 128 bit, empty user password).
    write("signed_encrypted.pdf", fill(encrypted_pdf(), cms("sha256")))
    print("samples written to", OUT)


if __name__ == "__main__":
    main()
