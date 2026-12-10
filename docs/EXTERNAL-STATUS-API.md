# External Read-Only Status API

External tools (such as custom MCP servers for ChatGPT, status widgets, or lightweight dashboards) can poll live project and thread status without holding the hub's full pairing credential, without write access, and without reading any conversation transcripts or local filesystem paths.

## Security Model

- **Scoped tokens (`bpst_...`)**: Created per integration and pinned to an explicit list of project IDs (`scope: "status:read"`).
- **Hashed at rest**: Tokens are stored as SHA-256 digests in `<home>/secrets/status-tokens-v1.json` (`0600`). Plaintext tokens are shown once at creation time.
- **Strict isolation**:
  - A `bpst_...` token is **only** accepted on `GET /api/status/v1/*`. It cannot authenticate to `/ws`, `/auth/*`, `/files/*`, `/api/status/tokens*`, or any mutating endpoint.
  - Only `Authorization: Bearer bpst_...` is accepted; query parameters (`?token=...`) are rejected with `401`.
  - Requests filtering by an out-of-scope `?project=<id>` fail closed with `403 Forbidden`.
  - Responses include `Cache-Control: no-store`, `Referrer-Policy: no-referrer`, and `X-Content-Type-Options: nosniff`.
  - Responses return **metadata only** (`id`, `title`, `state`, `status`, `waiting`, `archived`, `updatedAt`) — never message transcripts, previews, tool arguments, or local filesystem paths.

## Managing Status Tokens

Token management requires the full hub pairing credential (`Authorization: Bearer <hub-or-device-token>` or paired `bp_token` cookie; `?token=` is refused):

### Create a scoped token

```bash
curl -X POST http://127.0.0.1:3787/api/status/tokens \
  -H "Authorization: Bearer <HUB_TOKEN>" \
  -H "Content-Type: application/json" \
  -d '{"name": "chatgpt-status", "projects": ["<PROJECT_ID>"]}'
```

Response (`200 OK`):

```json
{
  "id": "st_a1b2c3d4e5f6",
  "name": "chatgpt-status",
  "scope": "status:read",
  "projects": ["<PROJECT_ID>"],
  "createdAt": 1765340000000,
  "token": "bpst_..."
}
```

### List active tokens

```bash
curl http://127.0.0.1:3787/api/status/tokens \
  -H "Authorization: Bearer <HUB_TOKEN>"
```

### Revoke a token

```bash
curl -X POST http://127.0.0.1:3787/api/status/tokens/revoke \
  -H "Authorization: Bearer <HUB_TOKEN>" \
  -H "Content-Type: application/json" \
  -d '{"id": "st_a1b2c3d4e5f6"}'
```

Equivalent WebSocket RPCs are also available to paired clients: `status.tokens.create`, `status.tokens.list`, and `status.tokens.revoke`.

## Reading Live Status

All read routes require `Authorization: Bearer bpst_...` and accept `GET` only.

- `GET /api/status/v1/projects` — allowed projects with `id`, `title`, `threadCount`, `running`, `waiting`, `updatedAt`.
- `GET /api/status/v1/threads[?project=<id>&includeArchived=1]` — threads in allowed projects with `id`, `project`, `projectTitle`, `title`, `state` (`working` | `asking` | `failed` | `idle`), `status`, `waiting`, `archived`, `updatedAt`.
- `GET /api/status/v1/summary[?project=<id>&includeArchived=1]` — both `projects` and `threads` in a single request.

```bash
curl http://127.0.0.1:3787/api/status/v1/summary \
  -H "Authorization: Bearer bpst_..."
```
