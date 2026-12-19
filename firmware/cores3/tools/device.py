"""Local USB controls for the Familiar CoreS3. Requires pyserial."""

import argparse
import getpass
import ipaddress
import json
import os
import ssl
import time
from pathlib import Path

import serial

CONFIG = Path.home() / ".config" / "familiar"


def receive(port, prefixes, timeout=4):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        line = port.readline().strip()
        if line.startswith(prefixes):
            return line.decode("ascii")
        if line in (b"REJECTED", b"BUSY"):
            raise SystemExit("CoreS3 declined this command. Wait until idle and retry.")
    raise SystemExit("No matching response from Familiar over USB")


def identify(port):
    port.reset_input_buffer()
    port.write(b"info\n")
    return receive(port, b"FAMILIAR ")


def configure(
    port, *, address, server_name, server_port, ssid, password, certificate, token_file
):
    # Send the config as a single USB command. Never echo it to stdout.
    address = str(ipaddress.IPv4Address(address))
    cert = certificate.read_text(encoding="ascii")
    ssl.PEM_cert_to_DER_cert(cert)
    token = token_file.read_text(encoding="ascii").strip()
    if not (32 <= len(token) <= 256 and token.isprintable() and " " not in token):
        raise SystemExit("Invalid bearer token file")
    if not (1 <= len(ssid.encode()) <= 32 and 8 <= len(password.encode()) <= 64):
        raise SystemExit("Invalid SSID or passphrase length")
    if not 0 < server_port < 65536 or len(server_name) > 127:
        raise SystemExit("Invalid server name or port")
    settings = {
        "address": address,
        "name": server_name,
        "port": server_port,
        "ssid": ssid,
        "password": password,
        "certificate": cert,
        "token": token,
        "epoch": int(time.time()),
    }
    payload = (
        b"setup "
        + json.dumps(settings, ensure_ascii=False, separators=(",", ":")).encode()
        + b"\n"
    )
    if len(payload) > 4096:
        raise SystemExit("Configuration too large")
    port.write(payload)
    print(receive(port, b"SAVED"))


def capture(port, path):
    port.write(b"screen\n")
    receive(port, b"RGB 320 240")
    data = bytearray()
    deadline = time.monotonic() + 12
    while len(data) < 320 * 240 * 3 and time.monotonic() < deadline:
        part = port.read(320 * 240 * 3 - len(data))
        if not part:
            break
        data.extend(part)
    if len(data) != 320 * 240 * 3:
        raise SystemExit(f"Incomplete capture, got {len(data)} bytes")
    with path.open("xb") as output:
        output.write(b"P6\n320 240\n255\n" + data)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", required=True, help="Stable USB device path")
    actions = parser.add_subparsers(dest="action", required=True)
    for name in (
        "info",
        "tap",
        "watch",
        "ack",
        "close",
        "review",
        "confirm",
        "cancel",
        "picture",
        "doze",
        "demo",
        "briefing",
        "settings",
        "bench",
        "legacy",
        "story",
        "bench-fast",
        "legacy-fast",
        "story-fast",
    ):
        actions.add_parser(name)
    pick = actions.add_parser(
        "pick", help="Tap a settings control using screen coordinates"
    )
    pick.add_argument("x", type=int)
    pick.add_argument("y", type=int)
    screen = actions.add_parser("screen")
    screen.add_argument("file", type=Path)
    change = actions.add_parser("token", help="Replace just the service credential")
    change.add_argument("--token-file", required=True, type=Path)
    setup = actions.add_parser("setup")
    setup.add_argument("--address", required=True, help="Server LAN IPv4 address")
    setup.add_argument(
        "--server-name", required=True, help="DNS SAN on the certificate"
    )
    setup.add_argument("--server-port", type=int, default=8787)
    setup.add_argument("--certificate", type=Path, default=CONFIG / "server.pem")
    setup.add_argument("--token-file", type=Path, default=CONFIG / "client.token")
    args = parser.parse_args()
    os.umask(0o077)
    with serial.Serial(
        args.port, 115200, timeout=0.5, write_timeout=5, exclusive=True
    ) as port:
        # The USB Serial/JTAG interface can miss the first command on a
        # rapid reopen, especially after a screen capture. Never replay taps.
        time.sleep(0.25)
        info = identify(port)
        if args.action == "info":
            print(info)
        elif args.action == "pick":
            port.write(f"pick {args.x} {args.y}\n".encode())
            print(receive(port, b"OK"))
        elif args.action == "screen":
            capture(port, args.file)
        elif args.action == "token":
            token = args.token_file.read_bytes().strip()
            if not (32 <= len(token) <= 256 and all(33 <= b <= 126 for b in token)):
                raise SystemExit("Invalid bearer token file")
            port.write(b"token " + token + b"\n")
            print(receive(port, b"SAVED"))
        elif args.action == "setup":
            configure(
                port,
                address=args.address,
                server_name=args.server_name,
                server_port=args.server_port,
                ssid=input("2.4 GHz SSID: "),
                password=getpass.getpass("Wi-Fi password: "),
                certificate=args.certificate,
                token_file=args.token_file,
            )
        else:
            port.write((args.action + "\n").encode())
            print(receive(port, b"OK"))


if __name__ == "__main__":
    main()
