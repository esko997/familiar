# Running Familiar

## Standalone Podman image

Build the release first on an amd64 Debian bookworm-compatible toolchain and run
the offline smoke test. The Containerfile packages just the tested executable.
The example uses host-local speech providers and a separate chat server.
Set LLM_URL to a reachable API base including /v1. Use a fresh directory for
this standalone instance.

```sh
podman build -t localhost/familiar:0.1.0 .
target/release/familiar init --token-file "$PWD/data/familiar.token"
podman run --rm --cap-drop all --security-opt no-new-privileges \
  -p 127.0.0.1:8787:8787 -v "$PWD/data:/data:Z" \
  -e FAMILIAR_LLM_URL="$LLM_URL" \
  -e FAMILIAR_STT_URL=http://host.containers.internal:8881/v1 \
  -e FAMILIAR_TTS_URL=http://host.containers.internal:8880/v1 \
  localhost/familiar:0.1.0
```

## Switchyard

The managed template uses the same digest-pinned runtime with a read-only
release directory. It checks the executable against the deployment SHA-256
before starting it. This avoids publishing a custom image. Switchyard supplies
the application configuration and a separate writable dataset. The container
runs as root in a rootless user namespace, maps to the operator account and
drops all Linux capabilities.

The template ID is `familiar`. Each deployed instance needs a different ID.
The first working template is revision 2. It supports refreshing provider
settings without editing managed Quadlet or Pod files.

### New placement

1. Check existing instances and template revisions. Validate the template, then
   save it once on the controller. The expected revision must match the previous
   revision on that controller. Use 0 for the first save on a new controller.
2. On an allowed deployment host, create an operator-private data directory
   and a separate release directory. Install the tested Linux executable as
   `familiar` (0500) in the release directory. Keep the host account and
   machine architecture consistent. Place `familiar.token` (0600) in the
   private data directory, using `familiar init` once for a new installation.
   Transfer the token over a private channel. Keep it out of service parameters,
   source control, shell arguments, and receipts.
3. Check the SHA-256 against the actual copied file. Use absolute host paths
   for RELEASE_DIR and DATA_DIR. Use an unclaimed port and a specific private
   address. The CLI below assumes a fresh placement with template revision 2
   available and both speech providers on the target machine.

```sh
switchyard spec validate - < deploy/switchyard.json
switchyard template show familiar@2
switchyard deploy plan --template familiar@2 --instance "$INSTANCE" \
  --host "$HOST" --address http="$ADDRESS" --port http="$PORT" \
  --dataset release="$RELEASE_DIR" --dataset data="$DATA_DIR" \
  --param release-sha="$SHA" --param llm-url="$LLM_URL" \
  --param stt-url=http://host.containers.internal:8881/v1 \
  --param tts-url=http://host.containers.internal:8880/v1
```

4. Check the plan's executable flag, digest, exposure, datasets, and ownership
   before approving it. Apply only the reviewed plan with a unique request ID.

```sh
switchyard deploy apply "$PLAN_ID" --approve --request-id "$REQUEST_ID"
switchyard deploy verify "$INSTANCE"
```

5. Check readiness and the rejection of unauthenticated access to /v1/status.
   Verify a text exchange, a WAV round trip and the MCP tools with a client
   token. The deployment health check only tests the service and SQLite.

### Updating and relocating

Use `switchyard deploy refresh-plan INSTANCE --param NAME=VALUE` for
`llm-url`, `model`, `stt-url` or `tts-url`. Inspect the diff and restart
effect before running `refresh-apply`. Podman's host.containers.internal name
addresses services on the same host. If moving just Familiar, switch the two
speech URLs to the original host's reachable addresses and test them from
inside the new container.

For a cold move, stop accepting new work, fence the source through Switchyard
and verify the writer has stopped. Copy the complete private data directory
(including SQLite sidecars and the token) and release directory over an
authenticated channel. Protect the backup as private data. Verify hashes and
run SQLite integrity_check on the copy. Keep the original unchanged. Create a
new placement with a distinct ID, binding the copies and selecting reachable
provider URLs. Update the client endpoint after the checks in step 5 and
confirm existing history survives. Keep the old instance fenced. To roll
back before any new writes, fence the destination and restore the source.
After new writes, reconcile the data first.

Switchyard does not perform this copy for general stateful workloads.
The offline test exercises a stopped SQLite copy with a fresh process.
An actual host migration needs the additional placement checks above.

If an upgrade plan reports a foreign container label, inspect the deployment
and verify ownership before proceeding. On Podman 6.2.1 the generated service
container can carry the unit label. For a verified Familiar instance, a
Switchyard stop followed by an upgrade of the staged placement and a
Switchyard start avoids replacing the active service in place. Leave unknown
containers alone and investigate any unexpected ownership or data changes.
