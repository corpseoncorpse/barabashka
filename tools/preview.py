"""Turns target/preview-*.raw (written by the preview tests) into PNG files."""
import pathlib
import struct
import zlib


def chunk(kind, body):
    return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))


for raw in pathlib.Path(__file__).resolve().parent.parent.joinpath("target").glob("preview-*.raw"):
    data = raw.read_bytes()
    width, height = struct.unpack_from("<ii", data)
    rows = bytearray()
    for y in range(height):
        line = data[8 + y * width * 4 : 8 + (y + 1) * width * 4]
        rows.append(0)
        for x in range(width):
            rows += bytes((line[x * 4 + 2], line[x * 4 + 1], line[x * 4]))
    signature = bytes((0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A))
    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    png = signature + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(bytes(rows))) + chunk(b"IEND", b"")
    raw.with_suffix(".png").write_bytes(png)
    print(raw.with_suffix(".png"))
