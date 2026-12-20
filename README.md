# ui-ha-v2 test build (Antminer S9, armv7 static)

Built from branch `ui-ha-v2` at 88e6aab, which is the challenge
branch `s9` at fcf9bd9 plus the three commits proposed upstream:

- per-pool `accepted_shares`, `rejected_shares` and `connected` in
  `/api/v0/miner`
- a `system` section with version, host name and MAC address
- a read-only status page at `http://<miner>:7785/` (needs
  `MUJINA_API_LISTEN=0.0.0.0`), with no pause button; it reads the S9's
  per-chain sensors

`mujina-minerd` runs exactly like the s9-build binary (same environment
variables and scripts). Nothing about hashing or safety changed.

`mujina-probe` reads a miner the way Home Assistant's hass-miner
integration does, using asic-rs branch `mujina-extras` at 7dd0be0
(`mujina` plus reading pool shares and the system section). It only
reads:

    ./mujina-probe 127.0.0.1 3      # three rounds, 30 s apart, prints JSON at the end

Run it on the S9 itself while Mujina is running with its API open. It
sends a few small GET requests and nothing else.

    sha256sum -c SHA256SUMS
