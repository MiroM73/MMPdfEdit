#!/usr/bin/env python3
"""Makes the signed sample files of tests/signatures/ (issue #109).

Needs `openssl` (Git for Windows ships it) on the PATH. A fresh self-signed certificate and key are
made in a temporary folder every run; the key is thrown away, the certificate (public) is kept as
tests/signatures/signer.der, so the trusted-chain test can put it into an in-memory root store.
Nothing here touches a certificate store of the system, and no key of a real identity is used.

Usage: python scripts/make_signature_samples.py [output folder]
"""

import hashlib
import os
import subprocess
import sys
import tempfile

OUT = sys.argv[1] if len(sys.argv) > 1 else os.path.join("tests", "signatures")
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


def sig_dict(sub_filter, reason):
    return (
        "<</Type/Sig/Filter/Adobe.PPKLite/SubFilter/%s"
        "/ByteRange[0 %s %s %s]/Contents<%s>"
        "/Name(MM PdfEdit test signer)/Reason(%s)/Location(Bratislava)"
        "/M(D:20261218120000+01'00')>>"
        % (
            sub_filter,
            " " * WIDTH,
            " " * WIDTH,
            " " * WIDTH,
            "0" * (SLOT * 2),
            reason,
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


def main():
    os.makedirs(OUT, exist_ok=True)
    tmp = tempfile.mkdtemp(prefix="mmpdfedit-sig-")
    key, cert = os.path.join(tmp, "key.pem"), os.path.join(tmp, "cert.pem")
    run(
        "openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", key,
        "-out", cert, "-days", "36500",
        "-subj", "/CN=MM PdfEdit Test Signer/O=MM PdfEdit tests (not a real identity)",
        "-addext", "keyUsage=digitalSignature,nonRepudiation",
    )
    run("openssl", "x509", "-in", cert, "-outform", "DER", "-out", os.path.join(OUT, "signer.der"))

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
