# Relay administration

Administration is local to this relay. The relay's event LMDB, indexes and signing identity retain their existing locations. Administration uses `administration.sqlite` in the configured data directory.

## Enable administration

Generate a separate 256-bit credential with `openssl rand -hex 32`. Put the credential in the operator secret manager. Save its SHA-256 digest as a single 64-character hexadecimal line in an operator-owned, read-only file mounted in the relay container. Hash the credential's 64 text characters with no newline. Set `admin_bootstrap_hash_file` to the mounted path. Define `public_url` as the HTTPS URL for the admin interface and set `url` to the public relay WebSocket address used by NIP-42.

Restart the relay and sign in at `/admin` with the credential. The browser receives an eight-hour Secure, HttpOnly, SameSite=Strict cookie. Sign-out revokes the session. Replace the digest file and restart to rotate the bootstrap credential. Existing scoped credentials and sessions have independent lifetimes. Protect the administration database and the secret file with service-local filesystem permissions.

For two-factor login, save a separate randomly generated 20-byte key as Base32 in a protected file, set `admin_totp_secret_file`, and register the key in an authenticator with SHA-1, six digits, and a 30-second interval. Use a distinct key for each service. The browser will request the current code and the relay records the last accepted interval to prevent reuse across restarts.

The administration feature defaults to Hybrid mode, public reading, and an empty publishing membership. Keep any existing write policy plugin in place during initial verification. The relay enforces both native and plugin policies. With the shipping read-only plugin, publication remains blocked until the operator removes that plugin from the relay's configuration and restarts the service. Set the site mode and register the initial publishers before enabling production writes.

## Access and memberships

- Hybrid requires an approved author with publishing permission. Public accepts unknown authors within the normal protocol limits and denies registered accounts with a blocking status or expired membership. Private requires NIP-42 authentication in addition to membership and the applicable permissions. Publishing in Private mode requires authentication as the signed event author.
- Roles define a maximum set of protocol privileges. Each member also has individual permissions. Use the API to assign built-in or custom roles. Administrative authority comes from a separately issued credential.
- Approved accounts can receive individual permissions for reading, subscriptions, publishing, search, synchronization, and event kinds. The relay checks membership for new requests and when returning subsequent results. The existing NIP-42 protected-kind rules still apply.
- When `auth_kinds` includes kind 1059, an approved member can publish a NIP-59 envelope signed with a temporary key. The connection must authenticate one membership key using NIP-42. The relay applies that member's kind permissions and publishing limits, and keeps the recipient's read authorization in force.
- Administrators can register a hex key or `npub`. Registered members begin pending. Manage the public request policy under **Relay settings** and direct applicants to `/membership`. A NIP-07 browser signer signs a five-minute, relay-specific challenge for each request. An invitation can be bound to a public key and redeemed once before expiry. The signed request remains pending until an administrator approves it.
- The API can list and inspect events and queue administrative removals by signed event ID using the relay's native writer. Removal requires a reason. A 202 response carries the deletion job ID. Removal applies to this relay's copy.
- The Reports page lists locally stored NIP-56 events and lets an operator dismiss them or record a completed action with a reason. To remove the reported content or suspend its author, use the Events or Members page.
- Configure retention by age and explicit kind in Relay settings or the `/retention` API. A policy runs within a minute of activation and then once a day. Deletions, vanish requests, and reports are excluded. Disabling a policy prevents new jobs. Already queued jobs continue through the native writer.
- Tor preserves the relay protocol and its access policy. The browser administration panel is served from the configured HTTPS origin.

## Monitoring

The dashboard shows current service counters and SQLite-backed membership totals. A private authenticated history endpoint at `/api/v1/admin/statistics/history` samples relay activity once per minute and retains 14 days. The existing separate Prometheus listener continues to serve operational metrics. Bind it to a trusted network.

Update the public relay name, description, contact, operator key, icon, and banner under **Relay settings**. The relay publishes the changes immediately. A blank profile field uses the service configuration value. The relay's signing identity remains independent of the displayed operator key.

## Publishing limits

Set publishing limits through `/rate-limits` or override individual fields at `/users/{pubkey}/rate-limits`. Values apply to events per minute, hour, or UTC day and to the incoming message size in bytes. Counters are per signed public key. They count admissible attempts before the external policy plugin and use fixed intervals. Counters are process-local and reset on restart. An omitted member limit inherits the service limit.

Set `connections_per_ip` on the service policy to cap concurrent WebSocket connections per socket address. Set `requests_per_minute` on the service policy for the socket address budget and the default authenticated-key budget. A member override applies to that key. The address check uses the transport peer, so traffic via a reverse proxy shares the proxy's budget. Tor has the authenticated-key budget only. The relay closes connections that exceed the request budget. Native `max_subscriptions`, `max_filters`, and `max_limit` settings continue to limit query resources.

## External API

The OpenAPI 3.1 document is at `/api/v1/admin/openapi.json`. Sign in to use Swagger UI at `/admin/docs`. The UI loads integrity-pinned Swagger assets from unpkg.

Use the bootstrap credential on `POST /api/v1/admin/api-tokens` to mint a scoped token for the first integration. The bootstrap credential is accepted for that operation and browser sign-in. Use the scoped token on subsequent calls. Tokens have finite lifetimes and are returned once on creation or rotation. Rotation preserves the deadline and invalidates the old token. Use a password manager or a service secret store to hold it.

When two-factor login is configured, provide a fresh `X-Admin-TOTP` header on requests using the bootstrap credential. Scoped API tokens and established browser sessions have their own expiration and revocation controls.

```sh
curl --fail-with-body -sS https://relay.nostr.buzz/api/v1/admin/statistics \
  -H "Authorization: Bearer ${RELAY_API_TOKEN}"
```

```ts
const response = await fetch("https://relay.nostr.buzz/api/v1/admin/statistics", {
  headers: { Authorization: `Bearer ${process.env.RELAY_API_TOKEN}` },
});
if (!response.ok) throw new Error(`Relay API returned ${response.status}`);
const stats = await response.json();
```

```python
import json
import os
from urllib.request import Request, urlopen

request = Request(
    "https://relay.nostr.buzz/api/v1/admin/statistics",
    headers={"Authorization": f"Bearer {os.environ['RELAY_API_TOKEN']}"},
)
with urlopen(request, timeout=10) as response:
    stats = json.load(response)
```

These examples require `statistics:read`. API responses include an `X-Request-Id` for correlation. List operations use `limit` and `offset`; event listing uses `limit`, `author`, `kind`, `since`, and `until`.

## Back up and restore

Stop this Compose project and take a consistent archive of its entire data volume, including LMDB, the relay signing key, search data, and administration SQLite. Back up the deployment configuration and bootstrap digest separately with the same access controls. Restart the project after the archive is complete.

Rehearse restore in a new volume with an isolated Compose project and no public proxy. Confirm LMDB opens, the relay's NIP-11 public key matches the backup, SQLite reports `ok` for `PRAGMA integrity_check`, and a known member and event can be read. Validate authentication against the restored hash file and rehearse approved and denied writes with test memberships. Keep the previous digest and volume snapshot available for rollback. Use the infrastructure repository's independent service operator script to switch digests. An older image can ignore the administration file and its settings, so a rollback to an older binary needs the previous write-policy configuration before accepting traffic.
