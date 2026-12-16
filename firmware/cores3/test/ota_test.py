"""Offline signing and corruption checks, using an ephemeral key."""

import hashlib
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import ota


def keygen(path):
    subprocess.run(
        [
            "openssl",
            "genpkey",
            "-algorithm",
            "EC",
            "-pkeyopt",
            "ec_paramgen_curve:P-256",
            "-out",
            path,
        ],
        check=True,
    )


def test(directory):
    key = directory / "key.pem"
    other = directory / "other.pem"
    pub = directory / "pub.pem"
    keygen(key)
    keygen(other)
    subprocess.run(["openssl", "pkey", "-in", key, "-pubout", "-out", pub], check=True)
    ota.prepare(key, directory / "ota_key.h")
    image = b"\xe9" + bytes(11) + b"\t\x00" + bytes(250) + ota.public_key(key)
    firmware = image + ota.MARKER + b"1.2.3\0"
    data = ota.package(key, firmware)
    assert data[:12] == b"FAM3OTA1\0\1\2\3"
    assert int.from_bytes(data[12:16], "big") == len(firmware)
    assert data[128:] == firmware
    assert not any(data[49 + data[48] : 128])
    signature = directory / "sig"
    signature.write_bytes(data[49 : 49 + data[48]])

    def valid(blob):
        result = subprocess.run(
            ["openssl", "dgst", "-sha256", "-verify", pub, "-signature", signature],
            input=blob[:48],
            capture_output=True,
            check=False,
        )
        return (
            result.returncode == 0
            and hashlib.sha256(blob[128:]).digest() == blob[16:48]
        )

    assert valid(data)
    for index in (0, 10, 13, 18, 129, len(data) - 1):
        damaged = bytearray(data)
        damaged[index] ^= 1
        assert not valid(damaged)
    for k, bad in (
        (key, image),
        (key, firmware + bytes(ota.LIMIT)),
        (other, firmware),
        (key, b"X" + firmware[1:]),
    ):
        try:
            ota.package(k, bad)
        except ValueError:
            continue
        raise AssertionError("invalid signing input accepted")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as work:
        test(Path(work))
    print("PASS signing, signature, wrong key, malformed image and bit flips")
