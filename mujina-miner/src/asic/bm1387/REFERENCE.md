# BM1387 protocol reference

The BM1387 is the chip in the Antminer S9. This page collects what the
`bm1387` module relies on, each fact with the source it came from. Anything
not confirmed from a source is marked UNCONFIRMED.

All sources are GPL-3.0 code. Facts such as register addresses and byte
layouts were taken from them; no code was copied.

| Short name | Source |
|---|---|
| BOS | Braiins OS `bosminer-am1-s9` (`open/bosminer/bosminer-am1-s9/src/`), from the `braiins/braiins` monorepo as mirrored at `github.com/developeralgo8888/braiins` |
| FPGA | Braiins `zynq-io-am1-s9` FPGA design (`open/hw/zynq-io-am1-s9/`), same mirror |
| BMM | Bitmain `bmminer-mix`, `driver-btm-c5.c` and `.h` (`github.com/bitmaintech/bmminer-mix`) |
| MUJ | Mujina, this repository |

## 1. BM1387 serial protocol

### 1.1 Differences from the newer chips in Mujina's REFERENCE.md (summary)

| Topic | BM1387 (S9) | BM1362/66/68/70 (MUJ `asic/bm13xx/REFERENCE.md`) |
|---|---|---|
| Preamble | none. Frames start directly with the type byte. | `55 AA` to chip, `AA 55` from chip |
| Command numbers (low nibble) | set address = 1, read reg = 4, chain inactive = 5, write reg = 8 | set address = 0, write = 1, read = 2, chain inactive = 3 |
| Type byte examples | `0x41` set address, `0x44/0x54` read, `0x55` inactive, `0x48/0x58` write, `0x21` job | `0x40`, `0x42/0x52`, `0x53`, `0x41/0x51`, `0x21` |
| Response length | 7 bytes (no preamble) | 11 (9 before version rolling enabled) incl. preamble |
| Job format | host-computed midstates (1, 2 or 4), 12-byte tail | full header, chip computes midstates |
| Version rolling | host side only: one midstate per rolled version, max 4 | in chip (reg 0xA4) |
| Register map | 0x00 chip addr, 0x08 hashrate, 0x0C PLL, 0x10 start nonce offset, 0x14 hash counting, 0x18 ticket mask, 0x1C misc control (holds baud divisor), 0x20 general I2C | 0x08 PLL, 0x10 hash counting, 0x14 ticket mask, 0x18 misc, 0x28 baud, ... |
| Baud | divisor field in MISC_CONTROL bits 12:8; baud = 25 MHz / (8 * (div+1)) | separate register 0x28 |
| Chip address step | 4 (63 chips: 0x00..0xF8) | 256/chip count rounded |
| Temperature | external I2C sensor behind a chip's I2C master (reg 0x20) | on-die or board sensors |
| CRC | same CRC5 (poly 0x05, init 0x1F) and CRC16-CCITT-FALSE | same |

Everything in the right column is from MUJ `mujina-miner/src/asic/bm13xx/REFERENCE.md`
sections "Frame Format", "Command Types", "Register Map".

### 1.2 Command frames (host to chip)

Source: BOS `bm1387.rs` structs `Cmd`, `CmdHeader`, `SetConfigCmd`,
`GetStatusCmd`, `SetChipAddressCmd`, `InactivateFromChainCmd` (lines ~160-306);
BMM `driver-btm-c5.h` lines 101-114 (`SET_ADDRESS 0x1`, `GET_STATUS 0x4`,
`CHAIN_INACTIVE 0x5`, `SET_CONFIG 0x8`, `VIL_COMMAND_TYPE (0x02<<5)`,
`VIL_ALL (0x01<<4)`).

Byte 0 (type): bits 7:5 = type (2 = control "VIL" command, 1 = job),
bit 4 = to-all (broadcast), bits 3:0 = command code.

| Command | Bytes on the wire (before CRC) | CRC | Total |
|---|---|---|---|
| Set chip address | `41 05 <addr> 00` | CRC5 | 5 |
| Read register (one chip) | `44 05 <addr> <reg>` | CRC5 | 5 |
| Read register (all) | `54 05 00 <reg>` | CRC5 | 5 |
| Chain inactive (all) | `55 05 00 00` | CRC5 | 5 |
| Write register (one chip) | `48 09 <addr> <reg> <v31:24> <v23:16> <v15:8> <v7:0>` | CRC5 | 9 |
| Write register (all) | `58 09 00 <reg> <value, MSB first>` | CRC5 | 9 |

- Byte 1 (length) counts the whole frame including the CRC byte (5 or 9).
  BOS `CmdHeader::new_extended`: `length + checksum_size`.
- `<addr>` is the hardware address = chip index * 4 (BOS `ChipAddress::to_hw_addr`).
- Register values are big-endian on the wire (BOS `#[packed_struct(endian = "msb")]`).
- Last byte is CRC5 in the low 5 bits, upper 3 bits zero.
- Test vectors from BOS `bm1387.rs` tests and FPGA README "CMD_TX_FIFO":
  - `41 05 fc 00` + CRC `0b`
  - `48 09 00 0c 00 68 02 21` + CRC `02` (write PLL = 0x00680221 = 650 MHz to chip 0)
  - `48 09 24 0c 00 68 02 21` (chip 9), `58 09 00 18 00 00 00 fc` (ticket mask diff 64, CRC `06`),
    `58 09 00 1c 40 20 9a 80` (misc control), `54 05 00 00` (enumerate, CRC `19`),
    `55 05 00 00` (inactive, CRC `10`), `41 05 04 00` (set address of chip 1).
  CRC values without a source vector were computed with the same CRC5,
  which reproduces the two README vectors; `command.rs` tests check them.

Other command codes named in BMM `driver-btm-c5.h` lines 101-109 but not used by
BOS for BM1387: `SET_PLL_DIVIDER2 0x2`, `PATTERN_CONTROL 0x3`, `SET_BAUD_OPS 0x6`,
`SET_PLL_DIVIDER1 0x7` (these are BM1385-era, non-VIL commands).

### 1.3 CRC

- CRC5: polynomial x^5+x^2+1 (0x05), init 0x1F, MSB first, no reflection, no
  final XOR. Source: FPGA `crc5_serial.vhd` (reset value all ones, taps at
  bit 0 and bit 2); BMM `CRC5()` at `driver-btm-c5.c:439`. Identical to MUJ
  `crc.rs::crc5`.
- CRC16 (jobs): polynomial 0x1021, init 0xFFFF, MSB first (CRC-16/CCITT-FALSE).
  Source: FPGA `crc16_serial.vhd` (taps at bits 0, 5, 12; init all ones), FPGA
  README "CRC Calculation"; BMM `CRC16()` at `driver-btm-c5.c:424`. Sent high
  byte first (FPGA `bm13xx_core.vhd` state `st_work_crc16`). Identical to MUJ
  `crc.rs::crc16`.
- Response CRC5: the FPGA uses a "modified" engine with init 0x03 for command
  responses and 0x1B for nonce responses (FPGA `crc5_resp_serial.vhd`,
  `bm13xx_core.vhd` lines ~968-972). I modelled that VHDL and showed it is
  exactly the standard CRC5 (init 0x1F) over the first 51 bits of the frame,
  i.e. 6 data bytes plus the top 3 bits of byte 6. Equivalent check: standard
  CRC5 over all 7 bytes (56 bits) gives 0. Both README vectors pass
  (`13 87 90 f4 00 00 1c` and `72 03 ea 83 00 03 98`). So MUJ
  `crc5_is_valid()` works unchanged on a 7-byte BM1387 response.

### 1.4 Responses (chip to host), 7 bytes, no preamble

Source: FPGA README "CMD_RX_FIFO" and "WORK_RX_FIFO"; FPGA `bm13xx_core.vhd`
RX FSM (`st_read` ... `st_write_cmd2`); BOS `bm1387.rs::CmdResponse`, `io.rs::WorkRxResponse::from_hw`.

Byte 6 bit 7 tells the two kinds apart: 1 = nonce response, 0 = register response
(BMM names this `NONCE_INDICATOR (1 << 7)`).

Register response:

| Byte | Content |
|---|---|
| 0-3 | register value, MSB first |
| 4 | 0 on BM1387 (chip address on BM1391) |
| 5 | 0 on BM1387 (register number on BM1391) |
| 6 | bit 7 = 0, bits 4:0 = CRC5 |

Example: `13 87 90 f4 00 00 1c` = CHIP_ADDRESS register of the chip at address 0xF4:
chip id 0x1387, byte 2 = 0x90 (BOS calls it reserved), byte 3 = address.
Note: the response does not say which register was read. The host must
match replies to requests by order.

Nonce response:

| Byte | Content |
|---|---|
| 0-3 | nonce |
| 4 | "solution number" per the FPGA README; BOS stores it as `solution_idx`. Its exact chip meaning is UNCONFIRMED (0 in the example). |
| 5 | bits 6:0 = work id as sent in the job, with the midstate index added in the low bits |
| 6 | bit 7 = 1, bits 4:0 = CRC5 |

Example: `72 03 ea 83 00 03 98`. The FPGA presents the nonce as the 32-bit
word `0x83ea0372` (first wire byte in the low byte). BOS uses that word
directly as the Bitcoin header nonce value (`io.rs::WorkRx::recv_solution`
then `lib.rs::Solution`), so the wire order is the header's little-endian
nonce serialization, same as MUJ's rule for newer chips.

Midstate index: work id low bits. With 4 midstates the host sends work ids that
are multiples of 4 and the chip returns `work_id + midstate_idx` (FPGA README
"WORK_TX_FIFO": "The reason is that the chip communicates the midstate index via
`work_id`"; BOS `io/ext_work_id.rs`). Only 7 bits of work id exist on the wire
(FPGA `bm13xx_core.vhd` `st_work_id`: `'0' & work_tx_fifo_data_r(6 downto 0)`),
so 128 ids with 1 midstate, 64 with 2, 32 with 4.

Chip and core from the nonce (BOS `bm1387.rs::CoreAddress::new`, on the 32-bit
nonce value as above):

    chip index = (nonce >> 2) & 0x3f     # bits 7:2 of the FIRST wire byte = chip hw address >> 2
    core       = (nonce >> 24) & 0x7f    # low 7 bits of the LAST wire byte

BOS comment (`lib.rs` near `CORE_ADR_SPACE_SIZE = 128`): there are 114 cores but
core addresses are non-consecutive in a 7-bit space. In the example nonce
`0x83ea0372`: chip = (0x72 >> 2) = 28, core = 0x83 & 0x7f = 3.

### 1.5 Job frame (host to chip)

Source: FPGA `bm13xx_core.vhd` TX FSM states `st_work_cmd` ... `st_work_crc16`
(lines 440-585) and README "WORK_TX_FIFO"; BOS `io.rs::WorkTx::send_work`.

| Offset | Size | Content |
|---|---|---|
| 0 | 1 | `0x21` (type 1 = job, cmd 1) |
| 1 | 1 | length: `0x36` (1 midstate), `0x56` (2), `0x96` (4) = total frame bytes incl. CRC16 |
| 2 | 1 | work id, 7 bits (bit 7 = 0). Low log2(midstates) bits must be 0. |
| 3 | 1 | midstate count: `0x01`, `0x02` or `0x04` |
| 4 | 4 | `00 00 00 00` (starting nonce; FPGA state is named `st_work_nonce`) |
| 8 | 4 | nbits, little-endian (header order) |
| 12 | 4 | ntime, little-endian |
| 16 | 4 | last 4 bytes of the merkle root, in header order (`merkle_root_tail().to_le()` then sent low byte first) |
| 20 | 32 each | midstate 0 [, 1 [, 2, 3]]: SHA-256 state words in reverse order `State[7]..State[0]`, each word sent MSB first |
| end-2 | 2 | CRC16 over everything before it, high byte first |

Totals: 54 / 86 / 150 bytes for 1 / 2 / 4 midstates.

Compare with MUJ "Midstate Format" for BM1397: same idea, but BM1387 has no
`55 AA` preamble.

BMM builds the same thing in the FPGA: `TW_WRITE_COMMAND_LEN 52` (driver-btm-c5.h:206)
is the 1-midstate frame without CRC. See section 4.2.

### 1.6 Registers

Source for numbers: BMM `driver-btm-c5.h` lines 91-98; BOS `bm1387.rs`.

| Addr | BMM name | BOS struct | Layout / meaning |
|---|---|---|---|
| 0x00 | CHIP_ADDRESS | `GetAddressReg` | [31:16] chip id 0x1387, [15:8] reserved (0x90 seen), [7:0] chip address |
| 0x08 | GOLDEN_NONCE_COUNTER | `HashrateReg` | BOS: hashrate in units of 2^24 hashes (`hashrate24 << 24`) |
| 0x0C | PLL_PARAMETER | `PllReg` | [23:16] fbdiv, [11:8] refdiv, [7:4] postdiv1, [3:0] postdiv2. Reads back OR-ed with 0x8000_0000 (BOS `lib.rs::set_chip_pll` note) |
| 0x10 | START_NONCE_OFFSET | (unused) | not used by BOS. UNCONFIRMED semantics. |
| 0x14 | HASH_COUNTING_NUMBER | `HASH_COUNTING_REG` const only | see 1.9 |
| 0x18 | TICKET_MASK | `TicketMaskReg` | see 1.8 |
| 0x1C | MISC_CONTROL | `MiscCtrlReg` | see 1.7 |
| 0x20 | GENERAL_I2C_COMMAND | `I2cControlReg` | see 3.4 |

PLL (BOS `bm1387.rs::PllReg::calc`, `PllFrequency::precompute_pll_table`):

    f = 25 MHz * fbdiv / (refdiv * postdiv1 * postdiv2)

BOS search ranges: postdiv1 1..=7, refdiv 1..=63 (field is only 4 bits wide in
the struct, so effectively <= 15), postdiv2 1..=postdiv1, fbdiv 32..=127; valid
output 100-1200 MHz; table has one entry per whole MHz, nearest match wins.
BOS doc comment says the datasheet table always uses refdiv = 2, postdiv2 = 1.
Known-good register values (BOS test `test_pll_computation`):

| MHz | reg 0x0C value | fbdiv, refdiv, postdiv1, postdiv2 |
|---|---|---|
| 100 | 0x00200241 | 0x20, 2, 4, 1 |
| 375 | 0x00780241 | 0x78, 2, 4, 1 |
| 431.25 | 0x00450221 | 0x45, 2, 2, 1 |
| 500 | 0x00500221 | 0x50, 2, 2, 1 |
| 593.75 | 0x005f0221 | 0x5f, 2, 2, 1 |
| 650 | 0x00680221 | 0x68, 2, 2, 1 |
| 718.75 | 0x00730221 | 0x73, 2, 2, 1 |
| 1000 | 0x00500211 | 0x50, 2, 1, 1 |

With refdiv 2, postdiv 2x1 the step is 6.25 MHz per fbdiv count. Bitmain's
own table is `freq_pll_1385[]` in BMM (see section 2.1).

### 1.7 MISC_CONTROL (0x1C) and baud rate

Source: BOS `bm1387.rs::MiscCtrlReg` (bit numbering lsb0 on the 32-bit value);
BMM `driver-btm-c5.h` lines 115-122 give Bitmain's per-byte names.

| Bit(s) | BOS name | Meaning |
|---|---|---|
| 30 | not_set_baud | BOS: "exact meaning unknown; 0 when setting baud rate, 1 when initializing the chain". BOS found the baud divisor must always be correct regardless. |
| 21 | inv_clock | invert clock out (BMM `INV_CLKO`, bit 5 of byte 2). Always 1 on S9. |
| 16 | i2c_bus | 0 = "bottom", 1 = "middle" I2C bus select (the datasheet calls bits 23:16 "addr") |
| 15 | gate_block | BMM `GATEBCLK`. Blocks ignore work until a job with work bit 0 set arrives; used for staged core start. |
| 14 | rfs | RF pin: 0 = open drain, 1 = SDA0 (needed for I2C) |
| 12:8 | baud_div | "BT8D", 5 bits, max 26 |
| 7 | mmen | multi-midstate enable (AsicBoost) |
| 6:5 | tfs | TF pin: 0 = hash-doing, 1 = UART RX, 2 = UART TX, 3 = SCL0 (needed for I2C) |

Baud formula (BOS `lib.rs::calc_baud_clock_div`, `bm1387.rs::CHIP_OSC_CLK_BASE_BAUD_DIV = 8`,
`lib.rs::CHIP_OSC_CLK_HZ = 25_000_000`):

    baud = 25_000_000 / (8 * (baud_div + 1))
    baud_div = round(25_000_000 / (8 * baud)) - 1

- Reset default: baud_div = 26, so 25e6/(8*27) = 115740 baud (BOS `INIT_CHIP_BAUD_RATE = 115740`;
  BMM `DEFAULT_BAUD_DIVIDER 26`). This is the "115200" default.
- BOS production: baud_div = 1, 1,562,500 baud (`TARGET_CHIP_BAUD_RATE = 1562500`).
- Fastest: baud_div = 0, 3,125,000 baud. BMM's choice is in section 2.1.
- Example values: `0x40209a80` = not_set_baud + inv_clock + gate_block + div 26 + mmen
  (BOS test `build_set_config_misc_control`); BOS operating value after init is
  not_set_baud = 0, inv_clock = 1, gate_block = 1, div = 1, mmen = 1 = `0x00208180`
  (derived from `configure_hash_chain(TARGET_CHIP_BAUD_RATE, false, true)`;
  the BOS I2C test starts from `0x00200180` = same without gate_block);
  with I2C enabled on the sensor chip: `0x402041e0` (BOS `bm1387/i2c.rs` tests).
- After writing a new baud to all chips, switch the host UART. Do not read
  MISC_CONTROL back in between (BOS `configure_hash_chain` comment).

Why a high baud is needed: see 1.10.

### 1.8 TICKET_MASK (0x18)

Source: BOS `bm1387.rs::TicketMaskReg`.

    value = bit_reverse_32(difficulty - 1) then byte-swapped     (difficulty must be a power of 2)

i.e. each byte of (difficulty-1) is bit-reversed in place. Diff 64: 0x000000fc.
Diff 256: 0x000000ff. Diff 512: 0x000080ff (BOS test expects 0xe0ff for some
input; see `test_ticket_mask_reg_to_u32`). The chip reports a nonce only if
the hash has 32 leading zero bits and the masked next bits are zero. BOS
default ASIC difficulty: 64 (`config.rs::DEFAULT_ASIC_DIFFICULTY`).
Expected nonce rate at diff 64 and 4.7 TH/s per board:
4.7e12 / (64 * 2^32) = about 17 nonces per second per board.

### 1.9 HASH_COUNTING_NUMBER (0x14) and timeouts

BOS never writes 0x14 on the chip; it paces work from the FPGA instead
(`WORK_TIME`, section 4.1). Bitmain's FPGA has its own
`HASH_COUNTING_NUMBER_FPGA` (0x90) and `TIME_OUT_CONTROL` (0x88) registers
(section 4.2). Chip-side semantics of 0x14 on BM1387: UNCONFIRMED from these
sources.

### 1.10 Nonce space split, work rate, and why the baud must be high

Source: BOS `lib.rs::calculate_work_delay_for_pll` doc comment and code.

- The 32-bit nonce carries 6 bits of chip address and 7 bits of core address,
  so each core sweeps 2^(32-7-6) = 2^19 nonces per midstate per job. The chips
  do this by themselves from their assigned address (address step 4,
  BMM `CHIP_ADDR_INTERVAL 4`). The host does not send a per-chip nonce range.
- A core does one hash per clock, so a job is exhausted after
  2^19 / f seconds per midstate. At 650 MHz: 0.807 ms per midstate.
- BOS sends new work every `0.9 * midstates * 2^19 / f` seconds:
  650 MHz with 4 midstates = 2.90 ms per job (about 344 jobs/s per chain);
  with 1 midstate = 0.726 ms per job (about 1377 jobs/s).
- A 4-midstate job is 150 bytes = 1500 bit times on the wire (8N1). At
  115740 baud that takes 13 ms, far longer than the 2.9 ms budget. At
  1.5625 Mbaud it takes 0.96 ms. A 1-midstate job (54 bytes) takes 0.35 ms at
  1.5625 Mbaud against a 0.73 ms budget. So the UART must run at >= ~1 Mbaud
  and job timing must be hard real time (sub-millisecond jitter). This is why
  both stock firmwares use an FPGA to stream work.
- Part of the nonce space is never searched (63 of 64 chip slots, 114 of 128
  core slots). BOS comment: "the space is not divided evenly, some nonces get
  never computed".

### 1.11 Version rolling / AsicBoost

BM1387 has no internal version rolling. With `mmen` = 1 the chip hashes up to 4
midstates per job in parallel (same tail), and reports which midstate hit via
the low bits of the returned work id. The host makes each midstate from a
different block version. BOS default: AsicBoost on, 4 midstates
(`config.rs::ASIC_BOOST_MIDSTATE_COUNT = 4`, `DEFAULT_ASIC_BOOST = true`).
The gain is in power, not in hashrate: nominal hashrate is still
chips * cores * f (section 5).

Conflict to be aware of (ticket mask encoding): Bitmain writes mask 63 as wire
bytes `00 00 00 3f` (BMM `set_asic_ticket_mask`, driver-btm-c5.c:7639-7680:
`tm = Swap32(ticket_mask)`, then `buf[4] = tm & 0xff` ... `buf[7] = tm >> 24`,
called with 63 at line 6048). BOS writes `00 00 00 fc` for difficulty 64
(bit-reversed within the byte). Both mask 6 hash bits, so both give a 1-in-64
filter, but only the BOS form makes every returned nonce a true difficulty-64
share; BOS verifies each nonce against that target
(`lib.rs::solution_rx_task`, "Solution from hashchain not hitting ASIC target").
Use the BOS form.

---

## 2. Init sequence for a 63-chip chain

### 2.1 bosminer (BOS `lib.rs`, `power.rs`)

Order of calls: `HashChain::init` (lib.rs:410) -> `power::Control::init`
(power.rs:691) -> `ip_core_init` -> `reset_and_enumerate_and_init` (lib.rs:358)
-> `send_init_work` -> `set_voltage`.

1. PIC voltage controller (power.rs `reset_and_start_app`, `init`):
   1. Send 16 zero bytes after a `55 AA 00` header to resync the PIC parser, then `RESET_PIC` (0x07). Wait 500 ms.
   2. PIC is now in its bootloader. Read flash at word 0xF80 (len 0x20 words, "BADCORE", magic 0x23) and 0xFA0 (len 0x40 words, "FREQ", magic 0x7D). This only works before the jump to the app.
   3. `JUMP_FROM_LOADER_TO_APP` (0x06). Wait 100 ms.
   4. `GET_PIC_SOFTWARE_VERSION` (0x17); expect 0x03. If not, reflash from `/lib/antminer/hash_s8_app.txt` and retry.
   5. `SET_VOLTAGE` (0x10) to 9.4 V (PIC value 6, "open core voltage"). Wait 100 ms.
   6. `ENABLE_VOLTAGE` (0x15) with data 1.
   7. Start heartbeat: `SEND_HEART_BEAT` (0x16) every 1 s. BOS comment: the PIC shuts the rail down after about 10 s without it.
2. FPGA core: host UART to 115740 baud, set midstate count (`ip_core_init`).
3. Reset and power cycle (`reset_and_enumerate_and_init`):
   1. Disable FPGA core, RST pin low.
   2. `ENABLE_VOLTAGE` 0. Wait 1 s.
   3. `ENABLE_VOLTAGE` 1. Wait 2 s.
   4. RST pin high, enable FPGA core. Wait 1 s.
4. Enumerate (`enumerate_chips`, lib.rs:459):
   1. Broadcast read of register 0x00 (`54 05 00 00` + CRC). Collect replies until a 100 ms read timeout (`command.rs::COMMAND_READ_TIMEOUT`). Each reply must carry chip id 0x1387. Count = chip count (expect 63; fewer is an error unless allowed; 64 or more is an error).
   2. Send chain inactive (`55 05 00 00` + CRC) 3 times, 100 ms apart.
   3. For i in 0..count: send set address `41 05 <4*i> 00` + CRC. No delay between them (the FPGA paces commands).
5. PLL: write register 0x0C. One broadcast write if all chips share a frequency (default 650 MHz = 0x00680221), else one write per chip. Do not read it back. Then set the FPGA work time for the highest frequency.
6. Baud: broadcast write MISC_CONTROL = not_set_baud 0, inv_clock 1, baud_div 1, gate_block 1, mmen 1 (0x00208180). Then switch the FPGA UART to 1,562,500 baud.
7. Ticket mask: broadcast write 0x18 for difficulty 64 and read back from every chip (`write_register_readback`).
8. Open cores (`send_init_work`): send 114 jobs (one per core) with nbits = 0xffffffff, ntime = 0, merkle tail = ff ff ff ff, all-zero midstates. Paced by the normal work time. Nonces from these jobs are dropped.
9. Lower the voltage from 9.4 V to the working value (default 8.8 V; config range 7.95-9.4 V).
10. Start work TX, nonce RX, temperature monitor (5 s period) and hashrate monitor tasks. Temperature sensor is reached through chip 61 (hw address 0xF4), see 3.4.

Retries: enumeration is retried up to 10 times with 10 s between attempts
(`ENUM_RETRY_COUNT`, `ENUM_RETRY_DELAY`).

### 2.2 bmminer (BMM `bitmain_c5_init`, driver-btm-c5.c:9965 onward, S9_63 build)

1. FPGA reset: all hashboard resets asserted, wait 3 s (`RESET_KEEP_TIME`), released 1 s, asserted again; fans to 100 %.
2. `check_chain()`: read `HASH_ON_PLUG` (FPGA 0x08), one bit per connector.
3. Per chain PIC: `reset_iic_pic`, wait 500 ms, read FREQ and BADCORE flash areas (0x0FA0-0x0FDF and 0x0F80-0x0F9F), `jump_to_app` with version check (expects `PIC_VERSION 0x03`, reflashes if wrong).
4. Per chain: read stored voltage (`get_pic_voltage`), set the high open-core voltage (`ENABLE_HIGH_VOLTAGE_OPENCORE`, limit `HIGHEST_VOLTAGE_LIMITED_HW 940` = 9.40 V), `enable_pic_dac`. Wait about 1 s, then 5 s in some builds.
5. Hashboard reset pulse: assert 3 s, release, wait 1 s.
6. FPGA to VIL mode with 1 midstate for init (`set_dhash_acc_control(... VIL_MIDSTATE_NUMBER(1) | VIL_MODE ...)`).
7. `check_asic_reg(CHIP_ADDRESS)`: broadcast read of register 0 to count chips. If a chain is short, it is power cycled (disable DC-DC, wait 1 s, enable, wait 2 s, reset) and re-read.
8. `software_set_address()`: chain inactive 3 times with 30 ms gaps, then set address for all 64 slots (0x00, 0x04, ... 0xFC) with 30 ms after each (driver-btm-c5.c:7559).
9. `set_frequency()`: per-chip PLL writes to register 0x0C from the table `freq_pll_1385[]` (driver-btm-c5.h:783, 114 entries from 100 to 1175 MHz; `vilpll` column is the register value, e.g. 650 -> 0x680221). Per-chip frequencies come from the PIC flash FREQ area on factory-tuned boards. 10 ms after each write.
10. Timeout: `dev->timeout = 0x1000000 / 128 * 4 / freq_MHz * 90 / 100` microseconds (line ~10581; `calculate_core_number(114)` returns 128, `addrInterval` = 4). At 650 MHz: 725 us. Same number as BOS's `0.9 * 2^19 / f`.
11. `init_uart_baud()` (line 7814): `rBaudrate = 1000000 * 5/3 / timeout * (64*8)`; `bauddiv = 25000000 / rBaudrate / 8 - 1`, capped at 26. At 650 MHz this gives bauddiv 1 = 1.5625 Mbaud. (`FIX_BAUD_VALUE 1` is also defined for S9; the code as written assigns it to an unused variable, but the computed value is the same.) `set_baud()` writes MISC_CONTROL to all chips (`58 09 00 1c 00 20 <div> 00`), waits 50 ms, then changes the FPGA divisor (low 5 bits of `BC_WRITE_COMMAND`).
12. `calibration_sensor_offset(0x98, chain)`: enable I2C on the sensor chip (S9: address 0xF4) and calibrate, see 3.4.
13. Open core (`open_core_one_chain`, line 8677): broadcast write MISC_CONTROL = `40 20 <div|0x80> 80` (bit 30, INV_CLKO, GATEBCLK, MMEN), wait 10 ms, then send 114 jobs whose 12-byte tail is all 0xFF and whose midstate is all zero; then enable the FPGA's automatic "null work".
14. `set_asic_ticket_mask(63)` and FPGA `TIME_OUT_CONTROL` = timeout | bit 31. Then lower the voltage to the stored working value and start nonce, temperature, fan and heartbeat threads. PIC heartbeat every 10 s (`HEART_BEAT_TIME_GAP 10`, `pic_heart_beat_func` line 7922).

Differences worth noting: Bitmain sends set-address for all 64 slots with 30 ms
gaps (about 2 s per chain); Braiins sends only as many as were counted, with no
gaps. Bitmain heartbeats every 10 s, Braiins every 1 s.
