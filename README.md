# ui-ha test build (Antminer S9, armv7 static)

Built from branch `ui-ha` at 34d4f7c, which is the challenge
branch `s9` at 7ad083d plus:

- a status page at `http://<miner>:7785/` (needs `MUJINA_API_LISTEN=0.0.0.0`)
- per-chain chips, clock, temperatures and voltage, pool share counts and
  the miner's name and MAC address in `/api/v0/miner`

`mujina-minerd` runs exactly like the s9-build binary (same environment
variables and scripts). Nothing about hashing or safety changed.

`mujina-probe` reads a miner the way Home Assistant's hass-miner
integration does (asic-rs with the new Mujina driver). It only reads:

    ./mujina-probe 127.0.0.1 3      # three rounds, 30 s apart, prints JSON at the end

The probe here (Dec 19, second build) tries Mujina first when Braiins OS's
own page on port 80 also answers; the first build picked Braiins OS.

Run it on the S9 itself (or any armv7 Linux) while Mujina is running
with its API open. It sends a few small GET requests and nothing else.

    sha256sum -c SHA256SUMS
