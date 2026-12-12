"""Recheck the offline ABI fixture with an unmodified PCjs WIN31SDK-DISK03.json."""
import argparse
import csv
import hashlib
import json
import re
import struct
from pathlib import Path

FIXTURE = Path(__file__).resolve().parents[1] / "crates/build-tools/tests/fixtures/win31-sdk-abi.tsv"
ARCHIVE = "898b908d9f3a9d13a8c37040ffd00b28e76fd977da452243c51b89a4d19b8e8b"
DISK = "f7014a3f993efb348ff0ab32a3948523b53b4218d8179fcf1a2286e7e0f85637"
HEADER = "0e26530e07a6b6d6e6c6442d4a5092a186ca94520ddcf43f95387712c1330738"
LIBRARY = "234101bae0f50884a6e2f5f932ac2a53dd79c017ce174772b449a9d98e049c06"


def verified(data, expected):
    if hashlib.sha256(data).hexdigest() != expected:
        raise ValueError(f"SHA-256 mismatch, expected {expected}")
    return data


def expand_szdd(data):
    # The pinned SDK files use SZDD A, with a 4 KiB history and overlapping copies.
    if data[:9] != b"SZDD\x88\xf0\x27\x33A":
        raise ValueError("unsupported SZDD format")
    length = int.from_bytes(data[10:14], "little")
    stream = iter(data[14:])
    cursor = 4096 - 16
    history = bytearray(b" " * 4096)
    output = bytearray()
    while len(output) < length:
        flags = next(stream)
        for bit in range(8):
            if len(output) >= length:
                break
            first = next(stream)
            if flags & (1 << bit):
                start, count = None, 1
            else:
                second = next(stream)
                start = first | ((second & 0xf0) << 4)
                count = (second & 15) + 3
            for i in range(count):
                value = first if start is None else history[(start + i) % 4096]
                history[cursor] = value
                cursor = (cursor + 1) % 4096
                output.append(value)
    if len(output) != length:
        raise ValueError("invalid expanded length")
    return bytes(output)


def load_sdk(path):
    disk = json.loads(verified(path.read_bytes(), ARCHIVE))
    sectors = [s for cyl in disk["diskData"] for track in cyl for s in track]

    def sector_bytes(sector):
        words = sector["d"]
        return struct.pack("<128i", *(words + [words[-1]] * (128 - len(words))))

    verified(b"".join(map(sector_bytes, sectors)), DISK)

    def read_file(name, digest):
        index, entry = next((i, f) for i, f in enumerate(disk["fileTable"]) if f["path"] == name)
        chunks = sorted((s["o"], sector_bytes(s)) for s in sectors if s.get("f") == index)
        data = b"".join(chunk for _, chunk in chunks)[:entry["size"]]
        return verified(expand_szdd(data), digest)

    header = read_file("/INC/WINDOWS.H_", HEADER).decode("latin1").split("\r\n")
    if header[123].split() != ["#define", "WINAPI", "_far", "_pascal"]:
        raise ValueError("unexpected SDK calling convention")
    return header, read_file("/WLIB/LIBW.LI_", LIBRARY)


def import_identity(library, offset):
    # OMF COMENT, class A0, subtype IMPDEF, import by ordinal.
    size = struct.unpack_from("<H", library, offset + 1)[0]
    record = library[offset + 3:offset + 3 + size]
    if library[offset] != 0x88 or record[1:4] != b"\xa0\x01\x01":
        raise ValueError(f"expected ordinal IMPDEF at {offset:#x}")
    cursor = 4
    names = []
    for _ in range(2):
        length = record[cursor]
        names.append(record[cursor + 1:cursor + 1 + length].decode("ascii"))
        cursor += 1 + length
    ordinal, _checksum = struct.unpack("<HB", record[cursor:])
    return names[1], names[0], ordinal


# Only the SDK types used by the selected declarations. Unknown types fail closed.
WORDS = set("int BOOL UINT WORD HDC HWND HGLOBAL HMETAFILE HRGN HDWP HMENU HINSTANCE".split())
DWORDS = set("LPARAM LRESULT LONG DWORD".split())
FAR_TYPES = set("LPCSTR LINEDDAPROC GOBJENUMPROC MFENUMPROC".split())


def slot(param):
    if param in WORDS:
        return 2
    if param in DWORDS | FAR_TYPES | {"POINT"} or param.endswith(" FAR*"):
        return 4
    raise ValueError(f"unclassified SDK argument {param!r}")


def signature(header, row):
    start = int(row["header_line"]) - 1
    text = " ".join(" ".join(header[start:start + 4]).split(";", 1)[0].split())
    match = re.fullmatch(r"(.+?) WINAPI " + re.escape(row["name"]) + r"\((.*)\)", text)
    if not match:
        raise ValueError(f"missing declaration of {row['name']} at line {start + 1}")
    result, args = match.groups()
    kinds = {**dict.fromkeys(WORDS, "Word"), **dict.fromkeys(DWORDS, "Dword"),
             "void": "Void", "void FAR*": "FarPointer"}
    widths = [] if args == "void" else [slot(p.strip()) for p in args.split(",")]
    return "Pascal", "Stack", ",".join(map(str, widths)) or "-", kinds[result], str(sum(widths)), "0"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    header, library = load_sdk(parser.parse_args().archive)
    fields = ("calling_convention", "abi_kind", "source_order_slot_bytes",
              "return_kind", "callee_pop_bytes", "caller_pop_bytes")
    with FIXTURE.open(encoding="utf-8", newline="") as source:
        rows = list(csv.DictReader(source, delimiter="\t"))
    if not rows:
        raise ValueError("empty fixture")
    for row in rows:
        key = row["module"], row["name"].upper(), int(row["ordinal"])
        if import_identity(library, int(row["import_record_offset"], 16)) != key:
            raise ValueError(f"import identity mismatch for {key}")
        actual = signature(header, row)
        if actual != tuple(row[field] for field in fields):
            raise ValueError(f"signature mismatch for {key}, expected {actual}")
    print(f"Verified {len(rows)} SDK declarations and ordinal imports.")


if __name__ == "__main__":
    main()
