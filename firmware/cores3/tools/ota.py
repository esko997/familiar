"""Prepare a CoreS3 build with a public key, or sign an image locally."""

import argparse
import hashlib
import re
import struct
import subprocess
from pathlib import Path

MAGIC = b"FAM3OTA1"
MARKER = b"Familiar/CoreS3/"
PUBLIC_PREFIX = bytes.fromhex("3059301306072a8648ce3d020106082a8648ce3d03010703420004")
LIMIT = 2 * 1024 * 1024


def public_key(key: Path) -> bytes:
    der = subprocess.check_output(
        ["openssl", "pkey", "-in", key, "-pubout", "-outform", "DER"]
    )
    if len(der) != 91 or not der.startswith(PUBLIC_PREFIX):
        raise ValueError("Expected a P-256 signing key")
    return der


def prepare(key: Path, dest: Path) -> None:
    values = ", ".join(f"0x{v:02x}" for v in public_key(key))
    dest.write_text(f"#pragma once\nconstexpr unsigned char otaKey[] = {{{values}}};\n")


def package(key: Path, image: bytes) -> bytes:
    if not 256 <= len(image) <= LIMIT or image[0] != 0xE9 or image[12:14] != b"\t\x00":
        raise ValueError("Expected an ESP32-S3 application up to 2 MiB")
    if public_key(key) not in image:
        raise ValueError("Firmware must contain the matching update public key")
    matches = re.findall(MARKER + rb"(\d+)\.(\d+)\.(\d+)\x00", image)
    if len(matches) != 1:
        raise ValueError("Expected one Familiar CoreS3 version marker")
    version = bytes([0, *map(int, matches[0])])
    signed = (
        MAGIC + version + struct.pack(">I", len(image)) + hashlib.sha256(image).digest()
    )
    sig = subprocess.check_output(
        ["openssl", "dgst", "-sha256", "-sign", key], input=signed
    )
    if not 8 <= len(sig) <= 72:
        raise ValueError("Invalid signature length")
    return (signed + bytes([len(sig)]) + sig).ljust(128, b"\0") + image


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    cmds = parser.add_subparsers(dest="cmd", required=True)
    prep = cmds.add_parser("prepare", help="Embed the public key for a build")
    prep.add_argument("key", type=Path)
    sign = cmds.add_parser("sign", help="Sign an application for the update feed")
    sign.add_argument("key", type=Path)
    sign.add_argument("image", type=Path)
    sign.add_argument("output", type=Path)
    args = parser.parse_args()
    if args.cmd == "prepare":
        prepare(args.key, Path(__file__).resolve().parents[1] / "src/ota_key.h")
    else:
        data = package(args.key, args.image.read_bytes())
        with args.output.open("xb") as out:
            out.write(data)
        print("CoreS3", ".".join(map(str, data[9:12])), data[16:48].hex())


if __name__ == "__main__":
    main()
