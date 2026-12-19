"""Small, deterministic RGB test vector with provider metadata."""

import struct
import zlib


def fixture_png():
    def chunk(name, data):
        return (
            struct.pack(">I", len(data))
            + name
            + data
            + struct.pack(">I", zlib.crc32(name + data))
        )

    scanlines = (b"\0" + bytes([255, 0, 0, 0, 255, 255]) * 256) * 512
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">2I5B", 512, 512, 8, 2, 0, 0, 0))
        + chunk(b"tEXt", b"provider\0sensitive")
        + chunk(b"IDAT", zlib.compress(scanlines))
        + chunk(b"IEND", b"")
    )
