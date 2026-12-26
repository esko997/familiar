# Running Familiar

## Self-signed HTTPS

Generate the key on the server. Set `ADDRESS` to the IP clients will actually
use and `DATA_DIR` to the private data directory. For a hostname, change the
subject alternative name to `DNS:assistant.example` with your actual name.
Use OpenSSL 3. This example refuses to replace an existing TLS directory.

```sh
(
  set -eu
  umask 077
  cd "${DATA_DIR:?}"
  mkdir tls
  openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 \
    -noenc -days 365 -sha256 -subj /CN=Familiar \
    -addext "subjectAltName=IP:${ADDRESS:?}" \
    -addext 'basicConstraints=critical,CA:FALSE' \
    -addext 'keyUsage=critical,digitalSignature' \
    -addext 'extendedKeyUsage=serverAuth' \
    -keyout tls/key.pem -out tls/cert.pem
  openssl x509 -in tls/cert.pem -noout -dates -fingerprint -sha256
)
```

For a native server, supply both `--tls-cert "$DATA_DIR/tls/cert.pem"` and
`--tls-key "$DATA_DIR/tls/key.pem"` to `familiar serve`. The corresponding
environment variables are `FAMILIAR_TLS_CERT` and `FAMILIAR_TLS_KEY`. The
listener serves HTTPS exclusively when configured. Missing one file or
supplying an invalid key pair prevents startup. Omitting both enables HTTP.

Keep `key.pem` private on the server. Deliver only the public `cert.pem` and
the separate bearer token to authorized clients through a secure channel.
Check the certificate's SHA-256 fingerprint, then set `FAMILIAR_URL` to the
HTTPS address and `FAMILIAR_CA_CERT` to the local copy of the certificate.
Before expiry or an address change, generate a new pair in a separate directory,
switch the server files during a restart and update all client copies.

## Standalone Podman image

Build the release first on an amd64 Debian bookworm-compatible toolchain and run
the offline smoke test. The Containerfile packages just the tested executable.
The example uses host-local speech providers and a separate chat server.
Set LLM_URL to a reachable API base including /v1. Use a fresh directory for
this standalone instance. The example publishes only on the host's loopback
address. For HTTPS, generate the pair above in `$PWD/data` and add
`-e FAMILIAR_TLS_CERT=/data/tls/cert.pem -e FAMILIAR_TLS_KEY=/data/tls/key.pem`
to the Podman run options.

```sh
podman build -t localhost/familiar:0.25.0 .
target/release/familiar init --token-file "$PWD/data/familiar.token"
podman run --rm --cap-drop all --security-opt no-new-privileges \
  -p 127.0.0.1:8787:8787 -v "$PWD/data:/data:Z" \
  -e FAMILIAR_LLM_URL="$LLM_URL" \
  -e FAMILIAR_STT_URL=http://host.containers.internal:8881/v1 \
  -e FAMILIAR_TTS_URL=http://host.containers.internal:8880/v1 \
  localhost/familiar:0.25.0
```

## Switchyard

The managed template uses the same digest-pinned runtime with a read-only
release directory. It checks the executable against the deployment SHA-256
before starting it. This avoids publishing a custom image. Switchyard supplies
the application configuration and a separate writable dataset. The container
runs as root in a rootless user namespace, maps to the operator account and
drops all Linux capabilities.

For [pictures](../docs/OPERATIONS.md#pictures), set `image-url` to an existing
trusted sd-server endpoint ending in `/sdapi/v1/txt2img`. The default
is `off`. Some sd-server builds reject POST requests to the Podman
hostname with HTTP 403 even when GET succeeds. For a same-host service
use `getent hosts host.containers.internal` inside the container and set
the endpoint to `http://<mapped-ip>:8189/sdapi/v1/txt2img` using that
numeric address. Check the mapping again after relocation. Verify an
actual drawing and PNG download before enabling device access. Keep
origin restrictions enabled.

No extra listener or model is installed. Check GPU capacity
alongside the speech worker. The additive `image_jobs` table lives in
the existing private database. Keep a copy of the registry before adding
`images` or `images_for` and restore that registry before rolling back to
a version earlier than 0.11.0.

The template ID is `familiar`. Each deployed instance needs a different ID.
Revision 41 uses Familiar 0.27.1, fixing non-streaming voice delivery of longer
synthesized work summaries and up to 900-byte verbatim prompts. Revision 40
used Familiar 0.27.0 with fleet-scale keyword history search,
saved-history counts, multi-subject hints, named offline host coverage, and
actionable activity ambiguity (`docs/tool-harness.md`). Revision 39 used
Familiar 0.26.0 with the opt-in model-directed SIDE2 tool harness and bounded
adaptive thinking. Revision 38 used Familiar 0.25.0. [SIDE2 awareness](../docs/awareness.md)
is optional. Back up the device registry, the previous release digest and a
consistent SQLite snapshot first. Verify the advertised chat model and
the direct TLS trust chain before switching. The ordinary launch parameters,
data and release mounts, and network configuration stay the same.

For a trial, use a fixed `pilot_until` in UTC seconds and a dedicated
server-side read grant expiring with the trial. Confirm both trusted devices
report `awareness: true` and the same cutoff. Check a third, ungranted
client where available. Ensure private questions are excluded from chat
history and that the digest lives in the separate trial file. Validate
spoken responses with a harmless question.

To stop early, revoke only the trial's SIDE2 token, remove the awareness
connector and grant changes, and restart the service through its deployment
manager. A rollback to an older binary also needs the previous registry
because it rejects the newer scope. Keep the latest ordinary database,
including chat during the trial. Retain the isolated trial file privately
for review until the owner decides whether to discard it.

Revision 37 uses the same `search` grant for public questions and the
configured Handbook on every chat client. Verify both flags with each
client's own status request. Existing registrations carry forward.
Back up the registry before adding search to a companion.

Revision 36 adds [companion recall](../docs/OPERATIONS.md#recent-chat-between-companions).
Back up the device registry and SQLite before enabling sharing. For rollback,
restore the previous registry before starting the old binary. It rejects
unknown fields. The database schema, ports, speech bundle and Handbook
connector are unchanged.

Revision 35 adds [local Handbook lookup](../docs/OPERATIONS.md#local-generix-handbook).
Before starting with this feature, install the verified sibling executable
as `lilac-handbook-mcp` (0500) in the release directory and the matching
edition as `connectors/handbook.json` (0600) in the private data directory.
The optional integration reuses the search permission. No device update
or change to the existing network or provider settings is needed.

Revision 35 supports [agent replies](../docs/SIDE2.md#reading-agent-replies),
review corrections and grouped watches. The optional reply credentials
are independent of the observer and dispatch grants. Keep them in the
private connector directory. The signed CoreS3 0.19 image enables spoken
edits and long readings. To roll back to 0.18, restore the matching device
image too, since the older server rejects the new voice command fields.

Revision 26 added opt-in [conversational routing](../docs/OPERATIONS.md#conversational-routing).
Use `--param conversational=true` only with a trusted OpenAI-compatible
chat provider that returns native function calls. This lets the configured
provider interpret the current request, including spoken names, tasks and
dictation. The default `false` retains local command parsing. Check
`familiar status` after a restart. Try a status question, preview a launch,
then cancel it. Prior templates can be restored with their matching
executable. No speech bundle, device, connector or schema change is required.

Revision 37 uses Familiar 0.24.2 and keeps the [optional web search](../docs/OPERATIONS.md#web-search)
settings introduced in revision 6. Set `search-url` to a trusted SearXNG endpoint ending in
`/search` with JSON enabled. Use `off` (the default) to disable it. Set
`timezone` to the operator's IANA zone, default UTC. No inbound search port
is required. When moving the service, verify the new host can reach SearXNG
and test a current question. The database gains an additive `turn_sources`
table at startup. Back it up with the rest of the private dataset.

Revision 11 and later optionally read [devices.json](../docs/OPERATIONS.md#device-access)
from the private data directory. Keep it mode 0600. Back up SQLite before
starting 0.9 for the first time. It adds ownership and status columns plus
a scoped retry table in one transaction. Older binaries do not enforce
ownership. Restore an isolated pre-upgrade backup before using an older
binary, and reconcile newer turns separately. After a move, update the
Side2 daemon's HTTPS target and trust file if needed.

Revision 15 requests the shared DRM render node `/dev/dri/renderD128`. Check
its identity and Switchyard device grant for each target. The optional
[speech bundle](../speech/README.md) lives in the read-only release directory.
Set `speech-sha` to the SHA-256 of its manifest. Startup verifies that hash
and every listed file before launching Familiar. Keep the release directory
operator-owned and free of unlisted libraries. The default `off` leaves
speech with the configured providers. The Kubernetes device declaration is
static. For a host without a GPU, register a separate template with the
`devices` entry removed and omit the bundle's `gpu` directory. Regenerate
the manifest if you keep the CPU caption and Fast voice workers.

Firmware and server 0.8 and later support [one socket per spoken turn](../docs/API.md#streaming-voice-turns).
Deploy the server first. For 0.9.3, stage the new speech bundle alongside
the previous one and update `speech-sha` to enable Small English Q8 and all
five Fast voices. Keep the provider URLs for fallback and Character voices.
After a restart allow the decoder to warm up and verify HTTPS readiness
before sending voice traffic. The TCP port alone can be ready first.

The [private dashboard](../docs/OPERATIONS.md#web-dashboard) ships with the server.
The static sign-in page uses the existing HTTPS port. Add its dedicated
identity to the operator-private devices file before restart. Preserve the
previous registry for rollback. Servers older than 0.10.0 reject dashboard
entries, so restore the original registry before starting an older binary.
Keep the existing speech bundle and signed CoreS3 image during this upgrade.

The read-only feed for [signed CoreS3 updates](../firmware/cores3/README.md#firmware-updates)
is unchanged. Publish the signed file as `cores3.ota` in the existing
release mount. The service reads it on demand, so changing the package
requires no restart. The signing key stays on the build operator's workstation.

The endpoint ID remains `http` for placement compatibility. Its URL
scheme is `https`. Provider settings can be refreshed without editing managed
Quadlet or Pod files.

### New placement

1. Check existing instances and template revisions. Validate the template, then
   save it once on the controller. The expected revision must match the previous
   revision on that controller. Use 0 for the first save on a new controller.
2. On an allowed deployment host, create an operator-private data directory
   and a separate release directory. Set `SHA` to the lowercase SHA-256 of the
   tested executable and install it as `familiar-$SHA` (0500) in the release
   directory. Keep the host account and
   machine architecture consistent. Place `familiar.token` (0600) in the
   private data directory, using `familiar init` once for a new installation.
   Transfer the token over a private channel. Keep it out of service parameters,
   source control, shell arguments, and receipts. Generate the TLS pair in
   that data directory as described above.
3. Check the SHA-256 against the actual copied file. Use absolute host paths
   for RELEASE_DIR and DATA_DIR. Use an unclaimed port and a specific private
   address. The CLI below assumes a fresh placement with template revision 38
   available and both speech providers on the target machine.

```sh
switchyard spec validate - < deploy/switchyard.json
switchyard template show familiar@38
switchyard deploy plan --template familiar@38 --instance "$INSTANCE" \
  --host "$HOST" --address http="$ADDRESS" --port http="$PORT" \
  --dataset release="$RELEASE_DIR" --dataset data="$DATA_DIR" \
  --param release-sha="$SHA" --param llm-url="$LLM_URL" \
  --param speech-sha="${SPEECH_SHA:-off}" \
  --param image-url="${FAMILIAR_IMAGE_URL:-off}" \
  --param search-url="${SEARXNG_URL:-off}" --param timezone="${FAMILIAR_TIMEZONE:-UTC}" \
  --param stt-url=http://host.containers.internal:8881/v1 \
  --param tts-url=http://host.containers.internal:8880/v1
```

4. Check the plan's executable flag, digest, exposure, datasets, and ownership
   before approving it. Apply only the reviewed plan with a unique request ID.

```sh
switchyard deploy apply "$PLAN_ID" --approve --request-id "$REQUEST_ID"
switchyard deploy verify "$INSTANCE"
```

5. Switchyard checks TCP reachability. Verify certificate trust and SQLite
   readiness separately from a client. Expect 200 and 401 respectively for
   these two unauthenticated requests. Then verify a text exchange, a WAV
   round trip and the MCP tools with a client token.

```sh
curl --cacert "$FAMILIAR_CA_CERT" -sS -o /dev/null -w '%{http_code}\n' "$FAMILIAR_URL/ready"
curl --cacert "$FAMILIAR_CA_CERT" -sS -o /dev/null -w '%{http_code}\n' "$FAMILIAR_URL/v1/status"
familiar status
```

### Updating and relocating

Use `switchyard deploy refresh-plan INSTANCE --param NAME=VALUE` for
`llm-url`, `model`, `image-url`, `search-url`, `timezone`, `stt-url` or `tts-url`. Inspect the diff and restart
effect before running `refresh-apply`. Podman's host.containers.internal name
addresses services on the same host. If moving just Familiar, switch the two
speech URLs to the original host's reachable addresses and test them from
inside the new container.

For a cold move, stop accepting new work, fence the source through Switchyard
and verify the writer has stopped. Copy the complete private data directory
(including SQLite sidecars, token and TLS material) and release directory over an
authenticated channel. Protect the backup as private data. Verify hashes and
run SQLite integrity_check on the copy. Keep the original unchanged. Create a
new placement with a distinct ID, binding the copies and selecting reachable
provider URLs. If the destination uses a new address, provision a matching
certificate before startup. Update the client endpoint and trust file and
repeat the checks in step 5. Then
confirm existing history survives. Keep the old instance fenced. To roll
back before any new writes, fence the destination and restore the source.
After new writes, reconcile the data first.

Switchyard does not perform this copy for general stateful workloads.
The offline test exercises a stopped SQLite copy with a fresh process.
An actual host migration needs the additional placement checks above.

If an upgrade plan reports a foreign container label, inspect the deployment
and verify ownership before proceeding. On Podman 6.2.1 the generated service
container can carry the unit label. Check for unexpired plans before stopping
the service. A refresh plan reserves the instance until applied or expired.
For a verified Familiar instance, stop it through Switchyard, upgrade the
stopped placement, then start it again. Expect a fenced placement to stay
fenced through the upgrade. Leave unknown containers alone and investigate
any unexpected ownership or data changes.

### Switchyard Notes

The template sets `FAMILIAR_CONNECTORS=/data/connectors`. For standalone
deployments use `serve --connectors DIR`. Absence of `notes.origin` disables
Notes. For a configured server keep these files in the private directory,
owned by the service account. Use mode 0700 for directories and 0600 for
files. Keep credentials out of parameters and release artifacts.

* `notes.origin` holds the Switchyard HTTPS origin, including its port.
* `notes-ca.pem` holds the trusted issuer's public certificate.
* `notes.token` holds an independently enrolled read key with the
  `notes_write` grant. Switchyard's grant includes full note editing and
  deletion. Familiar exposes only creation and revision-checked appends.
  Revoke the key when retiring the installation and renew before expiry.

The owner has Notes access when configured. Add the `notes` scope only to
trusted chat clients. Restart after changes. Confirm the client's status
reports `notes`, then create and append to a scratch note. The dashboard
and publisher cannot perform these actions. Restore a compatible registry
before rolling back to a version that predates these scopes.

## Workspace connector upgrades

Revision 24 supports [reviewed Side2 workspace creation](../docs/SIDE2.md#side2-workspace-creation).
Back up the device registry and database. Stage the optional workspace
configuration and private token on the server. Grant `workspace` only to
approved identities that have `dispatch` and `chat`. Verify the per-client
`workspace` flag on `/v1/status` and cancel a preview on each destination.
Check that the expected harness and directory appear. Host enrollment
is explicit even if the read-only observer discovers more peers.

Older versions cannot parse the new scope. Restore the prior registry or
remove `workspace` from devices before starting an older binary. Keep the
additive receipt table for reconciliation and revoke the dedicated grant
if retiring the connector.
