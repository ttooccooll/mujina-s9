# Antminer S19j Pro Board Support

This document describes mujina-miner's support for an Antminer S19j
Pro hashboard on the machine's own Amlogic A113D control board.

## Overview

The S19j Pro's BHB42601 hashboard carries 126 BM1362 chips in 42
voltage domains of three. The hashboard plugs into the control board,
which reaches it through its own peripherals:

| What             | Where                            |
|------------------|----------------------------------|
| Chain UART       | `/dev/ttyS2`, 115200 baud        |
| Chain reset      | sysfs GPIO 455, low in reset     |
| Power controller | PIC at 0x21 on `/dev/i2c-1`      |
| Board sensors    | four LM75A, read through the PIC |
| Fans             | `pwmchip0` channels 0 and 1      |

Those are the wires of slot 2, the middle connector, the only slot
verified so far. Nothing on these buses announces itself, so the board
is declared with `MUJINA_PLATFORM_BOARD=s19jpro-amlogic`. Its systree
key is `antminer-s19jpro-slot-2`.

## Running on the control board

Mujina runs on the control board in place of the stock miner. It has
been run under Braiins OS, whose miner is stopped first so that the
two do not share the UART and the I2C bus:

```bash
/etc/init.d/S99bosminer stop
MUJINA_PLATFORM_BOARD=s19jpro-amlogic \
MUJINA_USB_DISABLE=1 \
MUJINA_POOL_URL=stratum+tcp://pool.example.com:3333 \
MUJINA_POOL_USER=myworker \
    ./mujina-minerd
```

The control board's userspace is musl, so build a static binary:

```bash
cargo zigbuild --release --target aarch64-unknown-linux-musl \
    -p mujina-miner --bin mujina-minerd --bin mujina-cli
```

## Power

The PIC switches the chips' power but cannot set its voltage. The
rail is the power supply's output, so the board registers a regulator
fixed at the input voltage the PIC measures at startup, published as
`input_voltage_v`.

On a fixed rail the hash thread's power fraction picks the clock
alone, and the clock stops where the chips' voltage curve needs more
than the supply gives. On a 12.06 V supply that is 281.25 MHz, which
the thread reaches at a power fraction of 1.0. That is the very edge
of a curve measured on another board, so pick a clock with the
thread's `target_power_fraction` rather than run at 1.0:

| `target_power_fraction` | Clock on 12.06 V |
|-------------------------|------------------|
| 0.307                   | 200 MHz          |
| 0.345                   | 225 MHz          |
| 0.383                   | 250 MHz          |
| 0.422                   | 275 MHz          |

```bash
curl -X PUT -H 'content-type: application/json' -d '0.383' \
  http://127.0.0.1:7785/api/v0/boards/antminer-s19jpro-slot-2/threads/0/target_power_fraction
```

A single voltage leaves no room for the thread's
`chip_voltage_offset_v`, which refuses any value but zero.

## Cooling

The four board sensors read the PCB, which runs about 17 C cooler
than the chips. The board's settings:

| Setting                      | Default | Range  |
|------------------------------|---------|--------|
| `target_pcb_temperature_c`   | 48      | 30--50 |
| `pcb_temperature_throttle_c` | 52      | 35--52 |
| `pcb_temperature_fault_c`    | 55      | 0--55  |
| `fans/0/target_duty_percent` | unset   | 0--100 |

While `fans/0/target_duty_percent` is unset, the fans hold the hottest
sensor at `target_pcb_temperature_c`. The loop moves the duty at most
2% per 5 s pass, never below 30%, and speeds up by 10% per pass when
the board is more than 6 C over. A client's duty stands instead, but
not below 30% while the chips are powered. The monitor reads the duty
back from the PWM outputs on every pass and writes it again if another
program, such as the stock miner on its way out, has changed it.

Above `pcb_temperature_throttle_c` the board caps the thread's power.
The cap starts from the share the thread runs at and drops by half a
percent of full power per pass for each degree over, about one 6.25
MHz step of the clock per pass at 2 C over. It rises again as the
board cools.

At `pcb_temperature_fault_c`, or when fewer than two sensors answer
while the chips are powered, for three passes in a row, the board
stops the chain, switches the chips off, stops the PIC's heartbeat,
and runs the fans at full until a client clears the fault. A clear is
refused while any sensor still reads at or above the fault
temperature. The board applies the fans' target at least 2 C under
the throttle temperature, and the throttle at least 3 C under the
fault temperature, whatever the settings say.

## Power controller protocol

The protocol was recorded from stock control-board firmware talking
to PIC firmware 0x89. Every byte is its own I2C transfer. A host frame
is `55 AA len cmd data... sum_hi sum_lo`, where `len` is 4 plus the
data length and `sum` is the 16-bit sum of `len`, `cmd`, and the data.
The reply is read one byte at a time about 50 ms later.

| Cmd  | Meaning            | Data              | Reply                                  |
|------|--------------------|-------------------|----------------------------------------|
| none | flush              | eight `00`        | none                                   |
| `07` | reset PIC          | none              | `07 01`                                |
| `06` | start application  | none              | `06 01`                                |
| `17` | firmware version   | none              | `05 17 ver sum_hi sum_lo`              |
| `15` | chip power         | `01` on, `00` off | `15 01`                                |
| `16` | heartbeat          | none              | `06 16 01 00 sum_hi sum_lo`            |
| `3A` | input voltage      | none              | `07 3A 01 raw_hi raw_lo sum_hi sum_lo` |
| `3B` | write to a sensor  | address, byte     | `3B 01`                                |
| `3C` | read from a sensor | address, count    | `07 3C 01 hi lo sum_hi sum_lo`         |

The input voltage is about 0.02448 V per count less 0.35 V. The four
LM75A sensors sit at 0x48 to 0x4B. The stock firmware's start order is
flush, reset, a 0.5 s wait, start application, a 0.5 s wait, and
version; it powers the chips about 50 s later, after its fan and
supply checks, and sends a heartbeat every 10 s while they are
powered. The driver can build only the commands above. The PIC's
bootloader commands, which erase or rewrite its firmware, cannot be
sent.

## Results

One hashboard in slot 2 on a fixed 12.06 V supply, with the long-run
rate computed from accepted shares:

| Clock   | Fans hold the PCB at | Rate            |
|---------|----------------------|-----------------|
| 200 MHz | 42 C                 | 13.1 TH/s       |
| 228 MHz | 46 C                 | 14.9 TH/s       |
| 250 MHz | 48 C                 | 15.9--16.1 TH/s |

The 228 MHz run used an earlier driver; the current one moves the
clock in 6.25 MHz steps and runs at 225 or 231.25 MHz instead. Power
at the wall has not been measured yet.

## References

- [BM13xx Chip Reference](../asic/bm13xx/REFERENCE.md)
- [Systree](../systree/README.md)
- [REST API](../../../docs/api.md)
