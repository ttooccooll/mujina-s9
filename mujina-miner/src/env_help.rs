//! Registry of environment variables that control the daemon, plus the
//! help text shown by `mujina-minerd --help`.
//!
//! Each variable is read in its own module; this registry is the single
//! place that documents them for users. Keep it in sync when adding or
//! changing a control variable.

use std::fmt::Write;

/// Render the grouped environment-variable reference for `--help`.
pub fn help_text() -> String {
    let mut out = String::from("Configuration is read from environment variables:\n");

    for group in GROUPS {
        write!(out, "\n{}:\n", group.title).unwrap();
        for var in group.vars {
            writeln!(out, "  {}", var.name).unwrap();
            out.push_str(&wrap(var.summary, INDENT, WIDTH));
            if let Some(default) = var.default {
                writeln!(out, "{INDENT}default: {default}").unwrap();
            }
            if let Some(example) = var.example {
                writeln!(out, "{INDENT}example: {example}").unwrap();
            }
        }
    }

    out
}

/// Hanging indent applied to every line under a variable name.
const INDENT: &str = "      ";

/// Maximum rendered line width before wrapping.
const WIDTH: usize = 79;

/// Wrap `text` into `indent`-prefixed lines no wider than `width`,
/// breaking on spaces. Words longer than the available width are kept
/// whole rather than split.
fn wrap(text: &str, indent: &str, width: usize) -> String {
    let avail = width.saturating_sub(indent.len());
    let mut out = String::new();
    let mut line = String::new();

    for word in text.split_whitespace() {
        if !line.is_empty() && line.len() + 1 + word.len() > avail {
            writeln!(out, "{indent}{line}").unwrap();
            line.clear();
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        writeln!(out, "{indent}{line}").unwrap();
    }

    out
}

/// A titled group of related variables.
struct EnvGroup {
    title: &'static str,
    vars: &'static [EnvVar],
}

/// A single environment variable users can set to control the daemon.
struct EnvVar {
    /// Variable name, e.g. `MUJINA_POOL_URL`.
    name: &'static str,

    /// One-line explanation of what the variable does.
    summary: &'static str,

    /// Behavior when the variable is unset, when there is a meaningful
    /// fallback worth naming.
    default: Option<&'static str>,

    /// Example value, when one clarifies the expected format.
    example: Option<&'static str>,
}

const GROUPS: &[EnvGroup] = &[
    EnvGroup {
        title: "Pool (job source)",
        vars: &[
            EnvVar {
                name: "MUJINA_POOL_URL",
                summary: "Stratum v1 pool URL. When unset, the daemon runs a \
                          built-in dummy job source instead.",
                default: None,
                example: Some("stratum+tcp://pool.example.com:3333"),
            },
            EnvVar {
                name: "MUJINA_POOL_USER",
                summary: "Worker username sent to the pool.",
                default: Some("mujina-testing"),
                example: Some("myworker.1"),
            },
            EnvVar {
                name: "MUJINA_POOL_PASS",
                summary: "Worker password sent to the pool.",
                default: Some("x"),
                example: None,
            },
            EnvVar {
                name: "MUJINA_POOL_FORCED_RATE",
                summary: "Override the share target so the source receives \
                          roughly this many shares per minute regardless of \
                          pool difficulty, for testing share submission at low \
                          hashrate. Requires MUJINA_POOL_URL.",
                default: Some("18 when set to an invalid value"),
                example: None,
            },
        ],
    },
    EnvGroup {
        title: "CPU miner",
        vars: &[
            EnvVar {
                name: "MUJINA_CPUMINER_THREADS",
                summary: "Number of CPU mining threads. Setting this enables the \
                          CPU mining backend, which needs no ASIC hardware.",
                default: Some("unset disables CPU mining"),
                example: Some("4"),
            },
            EnvVar {
                name: "MUJINA_CPUMINER_DUTY",
                summary: "CPU duty cycle percent (1-100). Each thread hashes this \
                          fraction of every second and sleeps the rest, capping \
                          sustained CPU load.",
                default: Some("50"),
                example: None,
            },
            EnvVar {
                name: "MUJINA_CPUMINER_START_NONCE",
                summary: "Initial nonce for each CPU mining task (decimal or 0x hex). \
                          Useful for replaying known blocks without sweeping from zero.",
                default: Some("0"),
                example: Some("0xd69f0000"),
            },
        ],
    },
    EnvGroup {
        title: "API server",
        vars: &[EnvVar {
            name: "MUJINA_API_LISTEN",
            summary: "Address the REST API listens on. A bare host or IP gets the \
                      default port :7785 appended.",
            default: Some("127.0.0.1:7785"),
            example: Some("0.0.0.0:7785"),
        }],
    },
    EnvGroup {
        title: "Hardware",
        vars: &[EnvVar {
            name: "MUJINA_USB_DISABLE",
            summary: "Set to any value to skip USB board discovery, useful for \
                      CPU-only runs.",
            default: Some("unset enables USB discovery"),
            example: None,
        }],
    },
    EnvGroup {
        title: "Antminer S9",
        vars: &[
            EnvVar {
                name: "MUJINA_S9",
                summary: "Run the Antminer S9 hashboards wired to this control board. Set to 0 to leave them alone.",
                default: Some("detected from the S9's FPGA core"),
                example: Some("1"),
            },
            EnvVar {
                name: "MUJINA_S9_CHAINS",
                summary: "Hashboard connectors to use, comma separated. Connectors with no board plugged in are skipped.",
                default: Some("6,7,8"),
                example: Some("6,8"),
            },
            EnvVar {
                name: "MUJINA_S9_FREQ_MHZ",
                summary: "Chip clock in MHz, the same for every chip.",
                default: Some("650"),
                example: Some("700"),
            },
            EnvVar {
                name: "MUJINA_S9_VOLTAGE",
                summary: "Hashboard voltage while mining, 7.95 to 9.43.",
                default: Some("8.8"),
                example: Some("8.9"),
            },
            EnvVar {
                name: "MUJINA_S9_OPEN_CORE_VOLTAGE",
                summary: "Hashboard voltage while the cores are first opened.",
                default: Some("9.4"),
                example: None,
            },
            EnvVar {
                name: "MUJINA_S9_MIDSTATES",
                summary: "Midstates per job: 4 uses AsicBoost, 1 turns it off.",
                default: Some("4"),
                example: Some("1"),
            },
            EnvVar {
                name: "MUJINA_S9_TICKET_DIFF",
                summary: "Difficulty of the shares the chips report, a power of two. Higher means fewer, slower-to-show shares.",
                default: Some("64"),
                example: None,
            },
            EnvVar {
                name: "MUJINA_S9_QUEUE_JOBS",
                summary: "Jobs kept waiting in the FPGA. Fewer means less stale work after a new block.",
                default: Some("8"),
                example: None,
            },
            EnvVar {
                name: "MUJINA_S9_ACCEPT_FEWER_CHIPS",
                summary: "Set to 1 to mine on a hashboard that answers with fewer than 63 chips.",
                default: Some("unset fails such a board"),
                example: None,
            },
            EnvVar {
                name: "MUJINA_S9_HOT_GAP_C",
                summary: "Bring a chain up again when, shortly after bring-up, its sensor chip reads this many C or more above the board. 10 to 50, or 0 to turn the check off.",
                default: Some("18 at a mean clock of up to 575 MHz, no check above"),
                example: None,
            },
            EnvVar {
                name: "MUJINA_S9_HOT_BRINGUP_TRIES",
                summary: "Most times each chain is brought up again for running hot, 0 to 10. After that it is left up. 0 only logs a hot chain.",
                default: Some("3"),
                example: None,
            },
            EnvVar {
                name: "MUJINA_S9_TARGET_TEMP",
                summary: "Hottest chip temperature in C the fans aim for.",
                default: Some("80"),
                example: None,
            },
            EnvVar {
                name: "MUJINA_S9_HOT_TEMP",
                summary: "At this chip temperature the fans run at full speed.",
                default: Some("95"),
                example: None,
            },
            EnvVar {
                name: "MUJINA_S9_DANGEROUS_TEMP",
                summary: "At this chip temperature the hashboards are switched off.",
                default: Some("105"),
                example: None,
            },
            EnvVar {
                name: "MUJINA_S9_FAN_PERCENT",
                summary: "Run the fans at this fixed duty instead of following temperature. Safety shutdowns still apply.",
                default: Some("unset follows temperature"),
                example: Some("70"),
            },
            EnvVar {
                name: "MUJINA_S9_FAN_MIN_PERCENT",
                summary: "Lowest fan duty the temperature loop may choose.",
                default: Some("10"),
                example: None,
            },
            EnvVar {
                name: "MUJINA_S9_MIN_FANS",
                summary: "Fans that must be spinning; fewer switches the hashboards off.",
                default: Some("1"),
                example: None,
            },
            EnvVar {
                name: "MUJINA_S9_TUNE",
                summary: "Set to 1 to tune each chip's clock: clean chips step up, failing ones step down.",
                default: Some("off"),
                example: Some("1"),
            },
            EnvVar {
                name: "MUJINA_S9_TUNE_MIN_MHZ",
                summary: "Lowest clock the tuner gives a chip.",
                default: Some("500"),
                example: None,
            },
            EnvVar {
                name: "MUJINA_S9_TUNE_MAX_MHZ",
                summary: "Highest clock the tuner gives a chip.",
                default: Some("750"),
                example: Some("725"),
            },
            EnvVar {
                name: "MUJINA_S9_TUNE_STEP_MHZ",
                summary: "One tuning step. The PLL makes 6.25 MHz steps up to 800 MHz.",
                default: Some("12.5"),
                example: None,
            },
            EnvVar {
                name: "MUJINA_S9_TUNE_FILE",
                summary: "File that keeps tuned clocks between runs. Put it on storage that survives a reboot to skip retuning.",
                default: Some("not kept"),
                example: Some("/tmp/mujina-clocks"),
            },
            EnvVar {
                name: "MUJINA_S9_TUNE_FACTORY",
                summary: "Start each chip from the clock its factory test stored in the hashboard, when there are no saved clocks. 0 starts every chip at MUJINA_S9_FREQ_MHZ.",
                default: Some("1"),
                example: None,
            },
            EnvVar {
                name: "MUJINA_S9_I2C",
                summary: "I2C bus of the hashboards' voltage controllers.",
                default: Some("/dev/i2c-0"),
                example: None,
            },
            EnvVar {
                name: "MUJINA_S9_GPIO_ROOT",
                summary: "Root of the sysfs GPIO tree.",
                default: Some("/sys/class/gpio"),
                example: None,
            },
        ],
    },
    EnvGroup {
        title: "Logging",
        vars: &[
            EnvVar {
                name: "MUJINA_LOG",
                summary: "Log filter for Mujina's own modules, overriding \
                          RUST_LOG. Module names are written as the log output \
                          shows them, without a crate prefix. A bare level like \
                          'debug' applies to all of Mujina.",
                default: None,
                example: Some("asic::bm13xx=trace"),
            },
            EnvVar {
                name: "RUST_LOG",
                summary: "Log filter in tracing-subscriber EnvFilter syntax. \
                          A directive that names a crate adds to the built-in \
                          defaults; a bare level like 'debug' replaces them, \
                          as in any Rust program.",
                default: Some("warn,mujina_miner=info"),
                example: Some("nusb=debug"),
            },
        ],
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_text_wraps_within_width() {
        for line in help_text().lines() {
            assert!(
                line.len() <= WIDTH,
                "line exceeds {WIDTH} columns ({}): {line:?}",
                line.len()
            );
        }
    }

    #[test]
    fn help_text_lists_every_registered_variable() {
        let text = help_text();
        for group in GROUPS {
            assert!(
                text.contains(group.title),
                "missing group title: {}",
                group.title
            );
            for var in group.vars {
                assert!(text.contains(var.name), "missing variable: {}", var.name);
                if let Some(example) = var.example {
                    assert!(text.contains(example), "missing example for: {}", var.name);
                }
            }
        }
    }
}
