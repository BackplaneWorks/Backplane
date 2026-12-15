# Project and thread status for external tools

Give an integration a separate read-only token for the projects you choose. The local hub returns titles, IDs, state and timestamps. Titles may contain sensitive text. Responses omit transcript bodies, tool arguments and project root fields.

## Access

The hub stores a SHA-256 digest in `<home>/secrets/status-tokens-v1.json` and returns the token once. A status token works only on the three GET routes below. The hub rejects a project filter outside the token's scope with HTTP 403.

Manage tokens using a paired bearer credential on the local hub. Omit cookies and query credentials. Substitute the local hub port in these examples if necessary.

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

## Reading Live Status

All read routes require `Authorization: Bearer bpst_...` and accept `GET` only.

- `GET /api/status/v1/projects` — allowed projects with `id`, `title`, `threadCount`, `running`, `waiting`, `updatedAt`.
- `GET /api/status/v1/threads[?project=<id>&includeArchived=1]` — threads in allowed projects with `id`, `project`, `projectTitle`, `title`, `state` (`working` | `asking` | `failed` | `idle`), `status`, `waiting`, `archived`, `updatedAt`.
- `GET /api/status/v1/summary[?project=<id>&includeArchived=1]` — both `projects` and `threads` in a single request.

```bash
curl http://127.0.0.1:3787/api/status/v1/summary \
  -H "Authorization: Bearer bpst_..."
```
