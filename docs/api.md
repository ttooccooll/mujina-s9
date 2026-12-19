# REST API

Mujina exposes an HTTP API on port 7785 (ASCII "MU") for
monitoring and control. It binds to localhost by default. Set
`MUJINA_API_LISTEN` to override the listen address:

```bash
MUJINA_API_LISTEN="0.0.0.0" cargo run
```

The port defaults to 7785 if not specified, or you can
override it with `MUJINA_API_LISTEN="0.0.0.0:9000"`.

The API currently has no authentication or encryption, so
binding to a non-localhost address exposes it to the network
without access control. These will be addressed later.

A status page is served at `/`: open `http://<miner>:7785/` in a
browser to see hashrate, chips, temperatures, fans and pools, and to
pause or resume mining. The page is one static file built into the
miner. It reads `/api/v0/miner` every 5 seconds while it is open and
stops while its tab is hidden, so it costs the miner nothing when no
one is looking.

An OpenAPI spec is served at `/api/v0/openapi.json`. A Swagger
UI is available at `/swagger-ui` for interactive browsing.

## Versioning

All endpoints live under `/api/v0/`. The v0 prefix signals an
unstable API: breaking changes are expected until Mujina
matures. Once the API stabilizes it will move to v1, and
backwards-incompatible changes will increment the version
number from there.

## Data model

The API models the miner as a single state tree. `GET /miner`
returns the complete snapshot; endpoints like `/boards` and
`/boards/{name}` return subtrees of the same structure.
Writable fields are typically updated with PATCH, which applies
a partial update to the relevant part of the tree.

## Conventions

### Null values

Sensor readings (`rpm`, `temperature_c`, `voltage_v`, etc.) are
nullable. A null value means the hardware read failed or the
sensor is not present. Clients should treat null as "unknown,"
not zero.

Target fields (`target_percent`) are also nullable. Null means
no override has been set through the API; the miner is managing
the value on its own (e.g. a startup default or a control
algorithm). Once a client sets a value, the field reflects that
value until changed again.

### Units

All values are in raw SI-ish units. Clients are responsible for
formatting and unit conversion.

| Field suffix | Unit                   |
|--------------|------------------------|
| `_secs`      | seconds                |
| `_c`         | degrees Celsius        |
| `_v`         | volts                  |
| `_a`         | amperes                |
| `_w`         | watts                  |
| `rpm`        | revolutions per minute |
| `hashrate`   | hashes per second      |

Percentage fields (`percent`, `target_percent`) are integers
0--100.

### Per-thread detail

Each thread in a board's `threads` list may report, beside its
`hashrate` and `is_active`:

| Field                 | Meaning                                          |
|-----------------------|--------------------------------------------------|
| `expected_hashrate`   | hashrate the chips should give at their clocks   |
| `expected_chips`      | chips the board was built with                   |
| `active_chips`        | chips that returned work in the last few minutes |
| `frequency_mhz`       | mean chip clock, 0 while the chain is off        |
| `hardware_errors`     | results that failed the chips' own check         |
| `chip_temperature_c`  | hottest chip on the chain                        |
| `board_temperature_c` | board temperature next to the chips              |
| `voltage_v`           | chain supply voltage                             |

Boards that cannot tell report zero or leave the optional fields out.
On multi-chain machines such as the Antminer S9 each thread is one
hashboard, so these are the per-hashboard values monitoring tools
show.

### Pools and identity

Each source reports `accepted_shares`, `rejected_shares` and, for
sources with a connection, `connected`. The miner snapshot's
`system` section gives Mujina's `version`, the machine's `hostname`,
and the `mac` address of its main network interface.

### Naming

Boards and sources are identified by a URL-friendly `name` field
(e.g. `bitaxe-e2f56f9b`). These names appear in URL paths for
single-resource endpoints like `/api/v0/boards/{name}`.

## Endpoints

The OpenAPI spec is the authoritative endpoint reference. This
table is a summary and may not be exhaustive.

### Miner (aggregate)

| Method | Path         | Description                    |
|--------|--------------|--------------------------------|
| GET    | `/miner`     | Full state snapshot            |
| PATCH  | `/miner`     | Update miner config (e.g. pause) |

### Boards

| Method | Path              | Description           |
|--------|-------------------|-----------------------|
| GET    | `/boards`         | List connected boards |
| GET    | `/boards/{name}`  | Single board detail   |

### Sources

| Method | Path              | Description          |
|--------|-------------------|----------------------|
| GET    | `/sources`        | List job sources     |
| GET    | `/sources/{name}` | Single source detail |

### Health

| Method | Path      | Description          |
|--------|-----------|----------------------|
| GET    | `/health` | Returns "OK"         |

All paths are relative to `/api/v0`.

## Types

The request and response types are defined in Rust in the
`api_client::types` module
(`mujina-miner/src/api_client/types.rs`). These types are the
shared contract between the server and its clients (CLI, TUI).
The OpenAPI schema is derived from them automatically.
