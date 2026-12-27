use crate::config::DEFAULT_CONFIG_FILE;
use anyhow::Result;
use clap::{Parser, Subcommand};
use clap_verbosity_flag::{Verbosity, WarnLevel};
pub use device_daemon_core::service_cli::ServiceAction;
pub use device_daemon_core::{OutputFormat, OutputMode};
use fundu::{CustomDurationParser, CustomTimeUnit, Multiplier, TimeUnit::*};
use r4dcb08_lib::protocol as proto;
use std::time::Duration;

static DURATION_PARSER: std::sync::LazyLock<CustomDurationParser<'static>> =
    std::sync::LazyLock::new(|| {
        CustomDurationParser::builder()
            .time_units(&[
                CustomTimeUnit::with_default(NanoSecond, &["ns", "nsec", "nanos"]),
                CustomTimeUnit::with_default(MicroSecond, &["us", "µs", "usec"]),
                CustomTimeUnit::with_default(MilliSecond, &["ms", "msec", "millis"]),
                CustomTimeUnit::with_default(Second, &["s", "sec", "secs", "second", "seconds"]),
                CustomTimeUnit::with_default(Minute, &["m", "min", "mins", "minute", "minutes"]),
                CustomTimeUnit::with_default(Hour, &["h", "hr", "hrs", "hour", "hours"]),
                CustomTimeUnit::with_default(Day, &["d", "day", "days"]),
                CustomTimeUnit::with_default(Week, &["w", "week", "weeks", "wk", "wks"]),
                CustomTimeUnit::new(
                    Second,
                    &["months", "month", "M"],
                    Some(Multiplier(2_630_016, 0)),
                ),
                CustomTimeUnit::new(
                    Second,
                    &["years", "year", "yr", "yrs", "y"],
                    Some(Multiplier(31_557_600, 0)),
                ),
            ])
            .allow_time_unit_delimiter()
            .parse_multiple(None)
            .build()
    });

fn parse_duration(s: &str) -> Result<Duration, String> {
    let parsed = DURATION_PARSER
        .parse(s)
        .map_err(|error| error.to_string())?;
    Duration::try_from(parsed).map_err(|error| error.to_string())
}

fn parse_channel(s: &str) -> Result<proto::Channel, String> {
    let channel_num =
        clap_num::maybe_hex::<u8>(s).map_err(|e| format!("Invalid channel number format: {e}"))?;
    proto::Channel::try_from(channel_num).map_err(|e| e.to_string())
}

fn parse_address(s: &str) -> Result<proto::Address, String> {
    let address_val =
        clap_num::maybe_hex::<u8>(s).map_err(|e| format!("Invalid address format: {e}"))?;
    proto::Address::try_from(address_val).map_err(|e| e.to_string())
}

fn parse_automatic_report(s: &str) -> Result<proto::AutomaticReport, String> {
    let report_time_val = clap_num::maybe_hex::<u8>(s)
        .map_err(|e| format!("Invalid automatic report time format: {e}"))?;
    // proto::AutomaticReport::from() does not validate range (0-255), but u8 ensures this.
    Ok(proto::AutomaticReport::from(report_time_val))
}

fn parse_baud_rate(s: &str) -> Result<proto::BaudRate, String> {
    let rate_val = s
        .parse::<u16>()
        .map_err(|e| format!("Invalid baud rate number format: {e}"))?;
    proto::BaudRate::try_from(rate_val).map_err(|e| e.to_string())
}

fn parse_degree_celsius(s: &str) -> Result<proto::Temperature, String> {
    let temp_val = s
        .parse::<f32>()
        .map_err(|e| format!("Invalid temperature value format: {e}"))?;
    proto::Temperature::try_from(temp_val).map_err(|e| e.to_string())
}

#[derive(Subcommand, Debug, Clone, PartialEq)]
pub enum CliConnection {
    /// Connect to a temperature collector via Modbus TCP.
    Tcp {
        /// The IP address or hostname and port of the Modbus TCP device; defaults to config.yml.
        /// Example: "192.168.1.100:502" or "modbus-gateway.local:502".
        #[arg(short, long)]
        address: Option<String>,

        /// Modbus slave address from 1 to 247; defaults to config.yml.
        #[arg(short, long, value_parser = parse_address)]
        slave: Option<proto::Address>,

        /// TCP-specific commands for the connected device.
        #[command(subcommand)]
        command: Option<CliCommands>,
    },
    /// Connect via Modbus RTU over a serial port.
    Serial {
        /// Serial port device name; defaults to config.yml.
        /// Examples: "/dev/ttyUSB0" (Linux), "COM3" (Windows).
        #[arg(short, long)]
        device: Option<String>,

        /// Baud rate for serial communication; defaults to config.yml.
        /// Must match the device's configured baud rate.
        /// Supported values: 1200, 2400, 4800, 9600, 19200.
        #[arg(long, value_parser = parse_baud_rate)]
        baud_rate: Option<proto::BaudRate>,

        /// The Modbus RTU device address; defaults to config.yml.
        /// Must be unique on the RS485 bus, ranging from 1 to 247.
        #[arg(short, long, value_parser = parse_address)]
        address: Option<proto::Address>,

        /// RTU-specific commands for the connected device.
        #[command(subcommand)]
        command: Option<CliCommands>,
    },

    /// Manage an operating-system service for this configuration.
    Service {
        #[command(subcommand)]
        action: ServiceAction,
    },
}

#[derive(Subcommand, Debug, Clone, PartialEq)]
pub enum CliCommands {
    /// Run in daemon mode: continuously poll temperatures at a specified interval.
    /// Output can be directed to stdout or an MQTT broker.
    #[clap(verbatim_doc_comment)]
    Daemon {
        /// Interval for fetching temperatures (e.g., "10s", "1m"); defaults to config.yml.
        #[arg(value_parser = parse_duration, short, long, verbatim_doc_comment)]
        poll_interval: Option<Duration>,
        /// Output as a JSON document or as individual values/topics; defaults to config.yml.
        #[arg(long, value_enum)]
        format: Option<OutputFormat>,
        /// Console or MQTT output; defaults to config.yml.
        #[arg(long, value_enum)]
        output_mode: Option<OutputMode>,
    },

    /// Scan the configured serial bus or TCP endpoint for the module.
    Scan {
        /// Highest Modbus address to scan.
        #[arg(long, default_value_t = proto::Address::MAX)]
        max_address: u8,
        /// Skip the confirmation prompt.
        #[arg(short, long)]
        force: bool,
    },

    /// Read and display the current temperatures from all sensor channels.
    Read,

    /// Read and display the current temperature correction values for all sensor channels.
    ReadCorrection,

    /// Read and display the currently configured Modbus communication baud rate.
    ReadBaudRate,

    /// Read and display the current automatic temperature reporting interval.
    ReadAutomaticReport,

    /// Read and display all primary device values: temperatures, corrections, baud rate, and auto-report interval.
    ReadAll,

    /// Query the current Modbus RTU device address.
    /// This command sends a request to the broadcast address.
    /// **Warning:** Ensure only ONE R4DCB08 device is connected to the RS485 bus
    /// when using this command to avoid response collisions.
    #[clap(verbatim_doc_comment)]
    QueryAddress,

    /// Set a temperature correction offset for a specific sensor channel.
    /// This is useful for calibrating individual sensors to compensate for inaccuracies.
    /// The correction value is added to the raw sensor reading by the module.
    #[clap(verbatim_doc_comment)]
    SetCorrection {
        /// Target temperature sensor channel number (0 to 7).
        /// Can be specified in decimal or hexadecimal (e.g., "0x0" to "0x7").
        #[arg(value_parser = parse_channel, verbatim_doc_comment)]
        channel: proto::Channel,
        /// Correction value in degrees Celsius (°C).
        /// Can be positive or negative. The module typically supports 0.1°C increments.
        /// Example: "1.5" for +1.5°C, "-0.3" for -0.3°C.
        #[arg(value_parser = parse_degree_celsius, verbatim_doc_comment)]
        value: proto::Temperature,
    },

    /// Set the Modbus communication baud rate for the device.
    /// **Important:** The new baud rate setting will only take effect after the
    /// R4DCB08 module is **power cycled** (turned off and then on again).
    /// All devices on a single Modbus RTU bus segment must use the same baud rate.
    #[clap(verbatim_doc_comment)]
    SetBaudRate {
        /// The new baud rate to set.
        /// Supported values: 1200, 2400, 4800, 9600, 19200.
        #[arg(value_parser = parse_baud_rate, verbatim_doc_comment)]
        new_baud_rate: proto::BaudRate,
    },

    /// Set a new Modbus RTU device address for the device.
    /// The new address must be unique on the RS485 bus (1-247) to avoid conflicts.
    /// **Important:** After changing the address, you must use the new address
    /// for subsequent communication with this device.
    #[clap(verbatim_doc_comment)]
    SetAddress {
        /// The new Modbus RTU device address (1 to 247).
        /// Can be specified in decimal or hexadecimal (e.g., "0x01" to "0xF7").
        #[arg(value_parser = parse_address, verbatim_doc_comment)]
        address: proto::Address,
    },

    /// Configure the automatic temperature reporting interval.
    /// When enabled (interval > 0), the module may periodically send temperature data
    /// unsolicitedly (behavior depends on module firmware and Modbus mode).
    #[clap(verbatim_doc_comment)]
    SetAutomaticReport {
        /// Reporting interval in seconds.
        /// `0` disables automatic reporting (query mode).
        /// `1` to `255` sets the interval in seconds.
        #[arg(value_parser = parse_automatic_report, verbatim_doc_comment)]
        report_time: proto::AutomaticReport,
    },

    /// Restore the R4DCB08 module to its factory default settings.
    /// This resets Modbus address, baud rate, temperature corrections, and auto-report settings.
    /// **Warning:** This is an irreversible operation.
    /// **Important:** A **power cycle** is required to complete the reset.
    #[clap(verbatim_doc_comment)]
    FactoryReset,
}

const fn about_text() -> &'static str {
    "R4DCB08 Temperature Collector CLI - Interact with R4DCB08 temperature modules via Modbus RTU/TCP."
}

#[derive(Parser, Debug)]
#[command(name="tempcol", author, version, about=about_text(), long_about = None, propagate_version = true)]
pub struct CliArgs {
    /// Path to the combined YAML configuration file.
    #[arg(short, long, global = true, default_value = DEFAULT_CONFIG_FILE)]
    pub config: String,

    /// Configure verbosity of logging output.
    /// -v for info, -vv for debug, -vvv for trace. Default is off.
    #[command(flatten)]
    pub verbose: Verbosity<WarnLevel>,

    /// Connection type and operation overrides; omitted values use config.yml.
    #[command(subcommand)]
    pub connection: Option<CliConnection>,

    /// Modbus I/O timeout for read/write operations; defaults to config.yml.
    /// Examples: "1s", "500ms".
    #[arg(global = true, long, value_parser = parse_duration, verbatim_doc_comment)]
    pub timeout: Option<Duration>,

    /// Minimum delay between multiple Modbus commands sent to the same device; defaults to config.yml.
    /// Important for Modbus RTU, especially with USB-to-RS485 converters that need time
    /// to switch between transmitting (TX) and receiving (RX) modes.
    /// Examples: "50ms", "100ms".
    #[arg(global = true, long, value_parser = parse_duration, verbatim_doc_comment)]
    pub delay: Option<Duration>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_human_duration_units_and_compounds() {
        assert_eq!(parse_duration("5sec").unwrap(), Duration::from_secs(5));
        assert_eq!(
            parse_duration("2s 500ms").unwrap(),
            Duration::from_millis(2500)
        );
        assert_eq!(parse_duration("2h30m").unwrap(), Duration::from_secs(9000));
        assert_eq!(
            parse_duration("1month").unwrap(),
            Duration::from_secs(2_630_016)
        );
        assert_eq!(
            parse_duration("1year").unwrap(),
            Duration::from_secs(31_557_600)
        );
    }

    #[test]
    fn service_status_defaults_to_system_scope_without_a_name() {
        use device_daemon_core::service_cli::ServiceScope;

        let args = CliArgs::try_parse_from(["tempcol", "service", "status"]).unwrap();
        let Some(CliConnection::Service {
            action: ServiceAction::Status(options),
        }) = args.connection
        else {
            panic!("expected service status command");
        };
        assert_eq!(options.scope, ServiceScope::System);
        assert_eq!(options.name, None);
    }

    #[test]
    fn service_actions_and_scopes_map_to_core_types() {
        use device_daemon_core::service::{
            ServiceAction as CoreServiceAction, ServiceScope as CoreServiceScope,
        };
        use device_daemon_core::service_cli::{ServiceOptions, ServiceScope};

        let options = ServiceOptions {
            name: Some("tempcol".to_owned()),
            scope: ServiceScope::User,
            run_as: None,
        };
        let cli_action = ServiceAction::Install(options.clone());
        let (action, mapped_options) = cli_action.as_core_parts();
        assert_eq!(action, CoreServiceAction::Install);
        assert_eq!(mapped_options, &options);
        assert_eq!(ServiceScope::User.into_core_scope(), CoreServiceScope::User);
        assert_eq!(
            ServiceScope::System.into_core_scope(),
            CoreServiceScope::System
        );
    }
}
