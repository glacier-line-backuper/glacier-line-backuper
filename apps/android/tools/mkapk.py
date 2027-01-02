#!/usr/bin/env python3
"""Puts the app together as an APK without Android's build tools.

What Android's `aapt2`, `zipalign` and `apksigner` do for a larger app is little for this one,
and it is done here: the manifest and the XML resources are turned into the binary form
Android reads, the table of resources (`resources.arsc`) is written for the few names the app
has, the parts are zipped, and the file is signed (APK Signature Scheme v2).

    mkapk.py build <manifest> <res dir> <classes.dex> <key.pem> <cert.der> <out.apk> [<name in the app>=<file or folder> ...]

Needs Python 3 with the `cryptography` package.
"""
import hashlib
import os
import re
import struct
import sys
import xml.etree.ElementTree as ET
import zlib

ANDROID = "http://schemas.android.com/apk/res/android"
PACKAGE = "app.glacier.linebackuper"

# The attributes of Android that are used, with the numbers Android knows them by.
ATTRIBUTES = {
    "theme": 0x01010000, "label": 0x01010001, "icon": 0x01010002, "name": 0x01010003, "permission": 0x01010006,
    "exported": 0x01010010, "debuggable": 0x0101000F, "allowBackup": 0x01010280, "description": 0x01010020, "resource": 0x01010025,
    "minSdkVersion": 0x0101020C, "versionCode": 0x0101021B, "versionName": 0x0101021C,
    "targetSdkVersion": 0x01010270, "accessibilityEventTypes": 0x01010380,
    "packageNames": 0x01010381, "accessibilityFeedbackType": 0x01010382,
    "notificationTimeout": 0x01010383, "accessibilityFlags": 0x01010384,
    "canRetrieveWindowContent": 0x01010385, "canPerformGestures": 0x0101050D, "canTakeScreenshot": 0x0101060F,
    "launchMode": 0x0101001D, "configChanges": 0x0101001F,
    "extractNativeLibs": 0x010104EA, "usesCleartextTraffic": 0x010104EC,
    # Of drawings.
    "height": 0x01010155, "width": 0x01010159, "drawable": 0x01010199,
    "viewportWidth": 0x01010402, "viewportHeight": 0x01010403, "fillColor": 0x01010404,
    "pathData": 0x01010405, "strokeColor": 0x01010406, "strokeWidth": 0x01010407,
    "strokeLineCap": 0x0101040B, "strokeLineJoin": 0x0101040C, "fillAlpha": 0x010104CC,
}
# Words that stand for numbers, and what this app's and Android's own names point to.
WORDS = {
    "typeAllMask": 0xFFFFFFFF, "feedbackGeneric": 0x10,
    "flagIncludeNotImportantViews": 0x2, "flagReportViewIds": 0x10,
    "singleTask": 2, "keyboardHidden": 0x20, "orientation": 0x80, "screenLayout": 0x100,
    "uiMode": 0x200, "screenSize": 0x400, "smallestScreenSize": 0x800,
}
REFERENCES = {
    "@android:style/Theme.DeviceDefault.Light.NoActionBar": 0x0103012C,
    "@xml/reader": 0x7F020000,
    "@drawable/logo": 0x7F030000, "@drawable/icon_front": 0x7F030001, "@drawable/icon": 0x7F030002,
}
NUMBERS = {"minSdkVersion", "targetSdkVersion", "versionCode", "notificationTimeout",
           "strokeLineCap", "strokeLineJoin"}
FLOATS = {"viewportWidth", "viewportHeight", "strokeWidth", "fillAlpha"}
ENUMS = {"launchMode"}
FLAGS = {"configChanges", "accessibilityEventTypes", "accessibilityFeedbackType", "accessibilityFlags"}
XML_FILES = ["reader"]
DRAWABLES = ["logo.png", "icon_front.png", "icon.xml"]


def chunk(kind, header, body):
    """One part of Android's binary files: what it is, how long its head and the whole are."""
    return struct.pack("<HHI", kind, 8 + len(header), 8 + len(header) + len(body)) + header + body


def string_pool(strings):
    data = b""
    offsets = []
    for text in strings:
        offsets.append(len(data))
        units = text.encode("utf-16-le")
        count = len(units) // 2
        length = struct.pack("<H", count) if count < 0x8000 else struct.pack(
            "<HH", 0x8000 | (count >> 16), count & 0xFFFF)
        data += length + units + b"\0\0"
    data += b"\0" * (-len(data) % 4)
    table = b"".join(struct.pack("<I", at) for at in offsets)
    header = struct.pack("<IIIII", len(strings), 0, 0, 28 + len(table), 0)
    return chunk(0x0001, header, table + data)


def binary_xml(path):
    """A text XML file in the binary form Android reads."""
    root = ET.parse(path).getroot()
    used = []  # attributes of Android, which come first among the strings
    others = []

    def note(text, into=None):
        into = others if into is None else into
        if text not in into:
            into.append(text)

    def local(name):
        return name.split("}")[1] if name.startswith("{") else name

    def gather(element):
        note(element.tag)
        for name, value in element.attrib.items():
            if name.startswith("{" + ANDROID + "}"):
                note(local(name), used)
            else:
                note(name)
        for child in element:
            gather(child)

    gather(root)
    used.sort(key=lambda name: ATTRIBUTES[name])
    strings = list(used)
    for text in ["android", ANDROID] + others:
        if text not in strings:
            strings.append(text)

    def index(text):
        if text not in strings:
            strings.append(text)
        return strings.index(text)

    NONE = 0xFFFFFFFF
    body = []

    def write(element):
        attributes = []
        for name, value in element.attrib.items():
            mine = name.startswith("{" + ANDROID + "}")
            short = local(name)
            raw = NONE
            if value in REFERENCES:
                kind, data = 0x01, REFERENCES[value]
            elif mine and short in NUMBERS:
                kind, data = 0x10, int(value)
            elif mine and short in ENUMS:
                kind, data = 0x10, WORDS[value]
            elif mine and short in FLAGS:
                kind, data = 0x11, 0
                for word in value.split("|"):
                    data |= WORDS[word]
            elif mine and short in FLOATS:
                kind, data = 0x04, struct.unpack("<I", struct.pack("<f", float(value)))[0]
            elif mine and value.startswith("#"):
                kind, data = 0x1C, 0xFF000000 | int(value[1:], 16)
            elif mine and re.fullmatch(r"\d+dp", value):
                kind, data = 0x05, int(value[:-2]) << 8 | 1
            elif mine and value in ("true", "false"):
                kind, data = 0x12, 0xFFFFFFFF if value == "true" else 0
            else:
                kind, data = 0x03, index(value)
                raw = data
            order = ATTRIBUTES[short] if mine else 0xFFFFFFFF
            attributes.append((order, struct.pack(
                "<IIIHBBI", index(ANDROID) if mine else NONE, index(short), raw, 8, 0, kind, data)))
        attributes.sort(key=lambda one: one[0])
        head = struct.pack("<II", 1, NONE)
        body.append(chunk(0x0102, head, struct.pack(
            "<IIHHHHHH", NONE, index(element.tag), 20, 20, len(attributes), 0, 0, 0)
            + b"".join(one[1] for one in attributes)))
        for child in element:
            write(child)
        body.append(chunk(0x0103, head, struct.pack("<II", NONE, index(element.tag))))

    space = struct.pack("<II", 1, NONE)
    names = struct.pack("<II", index("android"), index(ANDROID))
    write(root)
    parts = [string_pool(strings),
             chunk(0x0180, b"", b"".join(struct.pack("<I", ATTRIBUTES[name]) for name in used)),
             chunk(0x0100, space, names)] + body + [chunk(0x0101, space, names)]
    return chunk(0x0003, b"", b"".join(parts))


def resource_files():
    return ["res/xml/%s.xml" % name for name in XML_FILES] + [
        "res/drawable/%s" % name for name in DRAWABLES]


def resource_table():
    """The table of the app's resources: where each of its files is."""
    files = resource_files()
    keys = XML_FILES + [name.split(".")[0] for name in DRAWABLES]

    def kind(number, entries):
        """One kind of resource: (index of its name, type of value, value) for each."""
        spec = chunk(0x0202, struct.pack("<BBHI", number, 0, 0, len(entries)),
                     b"\0\0\0\0" * len(entries))
        values = b"".join(struct.pack("<HHIHBBI", 8, 0, key, 8, 0, sort, data)
                          for key, sort, data in entries)
        offsets = b"".join(struct.pack("<I", 16 * at) for at in range(len(entries)))
        config = struct.pack("<I", 64) + b"\0" * 60
        head = struct.pack("<BBHII", number, 0, 0, len(entries), 84 + len(offsets)) + config
        return spec + chunk(0x0201, head, offsets + values)

    types = string_pool(["id", "xml", "drawable"])
    names = string_pool(keys)
    body = types + names
    body += kind(2, [(at, 0x03, at) for at in range(len(XML_FILES))])
    before = len(XML_FILES)
    body += kind(3, [(before + at, 0x03, len(XML_FILES) + at) for at in range(len(DRAWABLES))])
    name = PACKAGE.encode("utf-16-le").ljust(256, b"\0")
    head = struct.pack("<I", 0x7F) + name + struct.pack(
        "<IIIII", 288, 2, 288 + len(types), len(keys), 0)
    package = chunk(0x0200, head, body)
    return chunk(0x0002, struct.pack("<I", 1), string_pool(files) + package)


def zipped(entries):
    """A zip of (name, bytes, compressed?). What is not compressed starts at a multiple of 4."""
    out = b""
    central = b""
    for name, data, compress in entries:
        name = name.encode()
        packed = data
        method = 0
        if compress:
            squeeze = zlib.compressobj(9, zlib.DEFLATED, -15)
            packed = squeeze.compress(data) + squeeze.flush()
            method = 8
        extra = b"" if compress else b"\0" * (-(len(out) + 30 + len(name)) % 4)
        crc = zlib.crc32(data) & 0xFFFFFFFF
        # The date is always the same one, so that the same parts give the same file.
        common = struct.pack("<HHHHIII", 0, method, 0, 0x2821, crc, len(packed), len(data))
        central += (b"PK\x01\x02" + struct.pack("<HH", 20, 20) + common
                    + struct.pack("<HHHHHII", len(name), 0, 0, 0, 0, 0, len(out)) + name)
        out += (b"PK\x03\x04" + struct.pack("<H", 20) + common
                + struct.pack("<HH", len(name), len(extra)) + name + extra + packed)
    end = b"PK\x05\x06" + struct.pack("<HHHHIIH", 0, 0, len(entries), len(entries),
                                      len(central), len(out), 0)
    return out, central, end


def prefixed(data):
    return struct.pack("<I", len(data)) + data


def signed(parts, key_path, certificate_path):
    """The zip with a signature of the second scheme between its files and its list of them."""
    from cryptography.hazmat.primitives import hashes, serialization
    from cryptography.hazmat.primitives.asymmetric import padding
    from cryptography import x509

    files, central, end = parts
    key = serialization.load_pem_private_key(open(key_path, "rb").read(), None)
    certificate = open(certificate_path, "rb").read()
    public = x509.load_der_x509_certificate(certificate).public_key().public_bytes(
        serialization.Encoding.DER, serialization.PublicFormat.SubjectPublicKeyInfo)
    # The digest: over each megabyte of the three parts, then over those digests.
    digests = b""
    count = 0
    for part in (files, central, end):
        for at in range(0, len(part), 1 << 20):
            piece = part[at:at + (1 << 20)]
            digests += hashlib.sha256(b"\xa5" + struct.pack("<I", len(piece)) + piece).digest()
            count += 1
    digest = hashlib.sha256(b"\x5a" + struct.pack("<I", count) + digests).digest()
    RSA_SHA256 = 0x0103
    data = (prefixed(prefixed(struct.pack("<I", RSA_SHA256) + prefixed(digest)))
            + prefixed(prefixed(certificate)) + prefixed(b""))
    signature = key.sign(data, padding.PKCS1v15(), hashes.SHA256())
    signer = (prefixed(data)
              + prefixed(prefixed(struct.pack("<I", RSA_SHA256) + prefixed(signature)))
              + prefixed(public))
    value = prefixed(prefixed(signer))
    pair = struct.pack("<QI", 4 + len(value), 0x7109871A) + value
    size = len(pair) + 8 + 16
    block = struct.pack("<Q", size) + pair + struct.pack("<Q", size) + b"APK Sig Block 42"
    moved = end[:16] + struct.pack("<I", len(files) + len(block)) + end[20:]
    return files + block + central + moved


def files_under(path):
    if os.path.isfile(path):
        return [path]
    return [os.path.join(folder, name) for folder, _, names in os.walk(path) for name in names]


def main():
    manifest, res, dex, key, certificate, out = sys.argv[2:8]
    entries = [("AndroidManifest.xml", binary_xml(manifest), True),
               ("classes.dex", open(dex, "rb").read(), True)]
    for name in resource_files():
        path = res + name[len("res"):]
        drawn = name.endswith(".xml")
        entries.append((name, binary_xml(path) if drawn else open(path, "rb").read(), drawn))
    entries.append(("resources.arsc", resource_table(), False))
    for more in sys.argv[8:]:
        name, path = more.split("=", 1)
        for file in sorted(files_under(path)):
            entries.append((name + file[len(path):].replace(os.sep, "/"), open(file, "rb").read(), True))
    open(out, "wb").write(signed(zipped(entries), key, certificate))


if __name__ == "__main__":
    main()
