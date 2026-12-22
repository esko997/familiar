# Private Familiar listener

This optional Linux user service runs on the same machine as Familiar. It
joins the tailnet as a [tsnet node](https://tailscale.com/docs/features/tsnet)
and listens for TCP on the existing Familiar port. The listener checks the
connecting node's stable ID with the local Tailscale client before forwarding
bytes to the configured private IP. Familiar still verifies the device
token, and clients still verify Familiar's TLS certificate. The listener
does not terminate TLS or require a copy of the server key.

## Install

Build on the target architecture. The service uses the directory specified
in the included unit and needs no system-wide network interface. Choose a
unique node name and keep the private state directory accessible only to
the service account. Keep the machine's existing LAN listener in place.

```sh
umask 077
go test ./...
CGO_ENABLED=0 go build -trimpath -o familiar-tailnet .
install -Dm700 familiar-tailnet ~/.local/lib/familiar-tailnet/familiar-tailnet
install -Dm600 familiar-tailnet.service ~/.config/systemd/user/familiar-tailnet.service
mkdir -p ~/.config/familiar-tailnet
```

Put the following settings in `~/.config/familiar-tailnet/config` with
mode 0600, replacing all examples. The target must be the same server's
private LAN socket. Use the allowed clients' stable node IDs from the
`ID` fields in `tailscale status --json`. Check the device and account
before granting access. A reinstalled client may have a different ID.

```sh
FAMILIAR_NAME=assistant
FAMILIAR_TARGET=192.168.10.2:18787
FAMILIAR_PEERS="phone-stable-id workstation-stable-id"
```

Run the following commands as the service account.

```sh
systemctl --user daemon-reload
systemctl --user start familiar-tailnet
```

Open the private URL in `~/.local/share/familiar-tailnet/login.url` in
your browser to approve the device. The file disappears after enrollment.
Keep it out of logs and chat. Tailnet policy must also allow each approved
client to reach the node on the Familiar TCP port. Check the service name,
port and certificate from an allowed peer. Only enable the unit at login
after testing. User lingering is required to keep the service available
when logged out.

```sh
curl --cacert server.pem --resolve "assistant:18787:$TAILNET_IP" https://assistant:18787/ready
systemctl --user enable familiar-tailnet
```

The Android client accepts an optional Tailscale IPv4 in addition to its
home URL. Use a public server certificate with a single DNS name in the
subject alternative names and coverage for the LAN URL. The app uses
the DNS name for TLS verification while dialing the Tailscale IP directly.

## Operations

Restart the user service after changing the allowed peers. A restart also
requests a new login URL if the node has expired. To remove this route,
disable and stop the unit, then remove the dedicated node in the Tailscale
admin console. The LAN service and devices remain independently usable.
