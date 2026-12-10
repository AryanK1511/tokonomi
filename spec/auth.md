# Tokonomi Specification — Agent-to-Hub Authentication & Enrollment

> Scope: how a **Machine** joins the **Hub**, how its **Agent** authenticates, and how access is revoked. Covers `tokonomi-hub` (Hub Store auth tables, `/api/v1` auth routes, audit log), the `tokonomi-cli` Agent side (enroll, credentials file, transport guard, stop on `401`), the `tokonomi hub` admin commands, and the secret redactor in `tokonomi-core`.
>
> Deferred to later specs: ingest and trace payload semantics, sync retry/backoff on network errors and `5xx`, rate limiting, and Hub data-directory defaults. **Hub Config** (`hub.json`) and **Collection Policy** live in `spec/config.md`.

## Formats

- **Join Token**: `tkj_` followed by 43 base64url characters (32 CSPRNG bytes, no padding).
- **Machine Secret**: `tks_` followed by 43 base64url characters (32 CSPRNG bytes, no padding).
- **Machine** ID: `m_` followed by 22 base64url characters (16 CSPRNG bytes, no padding).

## Route Split

Agent-facing routes live under `/api/v1/agent/` so a reverse proxy can expose exactly that prefix. The web UI and admin routes (`POST /api/v1/join-tokens`, `DELETE /api/v1/machines/:id`) have no built-in login and must stay behind Tailscale or the proxy.

---

## Join Tokens (`AUTH`)

- `R-AUTH-1` [golden, proptest]: When a **Join Token** is created via `POST /api/v1/join-tokens` or `tokonomi hub token create`, the **Hub** shall return a fresh **Join Token** in the `tkj_` format with `expires_at_us` equal to the creation time plus `900_000_000` microseconds (15 minutes).
- `R-AUTH-2` [negative]: The **Hub** shall persist only the SHA-256 digest of each **Join Token** and **Machine Secret** in the **Hub Store** and shall never write their plaintext to the **Hub Store** files.
- `R-AUTH-3` [golden, negative]: Where a **Join Token** creation request names a `machine_id`, if no **Machine** has that ID, then the **Hub** shall respond `404` without creating a **Join Token**; a revoked **Machine** shall remain a valid target.

## Enrollment (`AUTH`)

- `R-AUTH-4` [golden]: When `POST /api/v1/agent/enroll` presents a valid untargeted **Join Token** and a `hostname`, the **Hub** shall consume the token, create a new **Machine** with a fresh `m_` ID and that hostname, and respond `201` with `machine_id` and a fresh **Machine Secret** in the `tks_` format.
- `R-AUTH-5` [golden, negative]: If the enroll **Join Token** is missing, malformed, unknown, expired, or already consumed, then the **Hub** shall respond `401` without creating or modifying any **Machine**.
- `R-AUTH-6` [golden]: When multiple enroll requests present the same **Join Token** concurrently, the **Hub** shall consume the token inside one SQLite transaction so exactly one request receives `201` and every other request receives `401`.
- `R-AUTH-7` [golden, negative]: If an enroll request presents a valid **Join Token** with a `hostname` that is empty or longer than 255 bytes, then the **Hub** shall respond `400` and leave the **Join Token** unconsumed.
- `R-AUTH-8` [golden]: When `POST /api/v1/agent/enroll` presents a valid **Join Token** that targets an existing **Machine**, the **Hub** shall, in one transaction, consume the token, replace that **Machine**'s secret digest, clear its `revoked_at_us`, and respond `201` with the same `machine_id` and a fresh **Machine Secret**, after which the previous **Machine Secret** shall receive `401`.
- `R-AUTH-9` [golden]: When a **Machine** is revoked, the **Hub** shall leave unconsumed **Join Tokens** that target that **Machine** valid until they expire.

## Machine Secret Authentication (`AUTH`)

- `R-AUTH-10` [golden, negative]: If a request to `/api/v1/agent/ingest`, `/api/v1/agent/traces/chunks`, or `/api/v1/agent/heartbeat` omits `Authorization: Bearer <Machine Secret>`, presents a **Machine Secret** whose SHA-256 digest matches no **Machine**, or matches a **Machine** with non-null `revoked_at_us`, then the **Hub** shall respond `401` without processing the request body.
- `R-AUTH-11` [golden]: When a request to `/api/v1/agent/heartbeat` presents the **Machine Secret** of a non-revoked **Machine**, the **Hub** shall respond `200` with a JSON body containing `collection_policy` for that **Machine**.
- `R-AUTH-12` [lint]: The **Hub** shall compare **Machine Secret** digests with a constant-time equality function after the digest lookup.
- `R-AUTH-13` [golden, negative]: The **Hub** shall serve **Join Token** creation and **Machine** revocation only outside the `/api/v1/agent/` prefix, and shall respond `401` to every `/api/v1/agent/` route that receives no **Join Token** or **Machine Secret**.

## Revocation (`AUTH`)

- `R-AUTH-14` [golden]: When a **Machine** is revoked via `DELETE /api/v1/machines/:id` or `tokonomi hub machine revoke <id>`, the **Hub** shall set `revoked_at_us` to the current time (keeping the original time if it is already set), keep the **Machine** row and all rows referencing it, and respond `204`.
- `R-AUTH-15` [negative]: If a revocation names a `machine_id` that matches no **Machine**, then the **Hub** shall respond `404` and leave the **Hub Store** unchanged.

## Audit Log (`AUTH`)

- `R-AUTH-16` [golden]: When an enrollment, a revocation, or a **Machine Secret** or **Join Token** authentication failure occurs, the **Hub** shall write one JSON line to its audit log containing `ts_us`, `event` (`enroll`, `revoke`, or `auth_failure`), `machine_id` (null when unknown), and `outcome` (`success` or `unauthorized`).
- `R-AUTH-17` [negative, proptest]: The **Hub** shall never write a **Join Token** or **Machine Secret** in plaintext to its audit log.

## Agent (`AUTH`)

- `R-AUTH-18` [golden, proptest]: If a Hub URL does not use `https://` and is not an `http://` URL whose host is exactly `127.0.0.1`, `localhost`, or `[::1]`, then the **Agent** shall refuse to send any **Join Token** or **Machine Secret** to it, without issuing a request, unless `--allow-insecure-http` is passed.
- `R-AUTH-19` [golden]: When `tokonomi agent enroll <hub_url> <join_token>` receives `201`, the **Agent** shall write `hub_url`, `machine_id`, and `machine_secret` to `credentials.json` (default `~/.config/tokonomi/credentials.json`, separate from the config file) via a temporary file renamed into place with Unix mode `0600`.
- `R-AUTH-20` [negative]: If `tokonomi agent enroll` receives a non-`201` response or a transport failure, then the **Agent** shall return an error and leave `credentials.json` absent or byte-for-byte unchanged.
- `R-AUTH-21` [negative]: If `credentials.json` already exists and `--force` is not passed, then `tokonomi agent enroll` shall return an error without sending any request.
- `R-AUTH-22` [negative]: If `credentials.json` grants any group or other permission bits, then the **Agent** shall refuse to load it and return an error instructing the user to run `chmod 600` on that path.
- `R-AUTH-23` [golden]: When the **Agent** sends an ingest, trace chunk, or heartbeat request, the **Agent** shall send `Authorization: Bearer <machine_secret>` from the loaded credentials.
- `R-AUTH-24` [golden]: When the **Hub** responds `401` to a **Machine Secret** request, the **Agent** shall issue no further Hub requests for the rest of the process and shall return an error instructing the user to re-run `tokonomi agent enroll`.

## Secret Redactor (`AUTH`)

- `R-AUTH-25` [golden, proptest]: The secret redactor shall replace every `tkj_` or `tks_` prefix followed by one or more base64url characters with `[REDACTED]` and leave all other text unchanged.
