//! R4DCB08 Temperature Collector CLI
//!
//! A command-line interface (CLI) application for interacting with R4DCB08
//! 8-channel temperature collector modules using Modbus RTU (serial) or Modbus TCP.
//!
//! This tool allows users to:
//! - Read current temperatures from all sensor channels.
//! - Read and set temperature correction offsets for sensor calibration.
//! - Read and set the Modbus communication baud rate.
//! - Read and set the Modbus device address.
//! - Configure automatic temperature reporting.
//! - Perform a factory reset of the device.
//! - Run in a continuous daemon mode to poll temperatures and either print them
//!   to the console or publish them to an MQTT broker.
//! - Scan an RTU bus for connected R4DCB08 devices.
//!
//! The CLI leverages the `r4dcb08_lib` crate for protocol definitions and client operations.

use anyhow::{Context, Result};
use clap::Parser;
use device_daemon_core::service::ServiceAction as CoreServiceAction;
use log::*;
use r4dcb08_lib::{protocol as proto, tokio_async_safe_client::SafeClient};
use std::io::{stdout, Write};
use std::{future::Future, panic, time::Duration};

mod commandline;
mod config;
mod daemon;
mod mqtt;
mod scan;

fn install_panic_hook() {
    panic::set_hook(Box::new(|panic_info| {
        let (filename, line, column) = panic_info
            .location()
            .map(|loc| (loc.file(), loc.line(), loc.column()))
            .unwrap_or(("<unknown_file>", 0, 0)); // Provide defaults

        let cause_str = if let Some(s) = panic_info.payload().downcast_ref::<&str>() {
            *s
        } else if let Some(s) = panic_info.payload().downcast_ref::<String>() {
            s.as_str()
        } else {
            "<unknown_panic_cause>"
        };

        error!(
            target: "panic", // Optional target for filtering
            "Thread '{}' panicked at '{}': {}:{} - Cause: {}",
            std::thread::current().name().unwrap_or("<unnamed>"),
            filename,
            line,
            column,
            cause_str
        );
    }));
}

macro_rules! print_temperature {
    ($client:expr, $timeout:expr) => {
        let temperatures = await_modbus($timeout, $client.read_temperatures())
            .await
            .with_context(|| "Cannot read temperatures")?;
        println!("Temperatures (°C): {}", temperatures)
    };
}

macro_rules! print_temperature_correction {
    ($client:expr, $timeout:expr) => {
        let corrections = await_modbus($timeout, $client.read_temperature_correction())
            .await
            .with_context(|| "Cannot read temperature corrections")?;
        println!("Temperature corrections (°C): {}", corrections);
    };
}
macro_rules! print_baud_rate {
    ($client:expr, $timeout:expr) => {
        let baud_rate = await_modbus($timeout, $client.read_baud_rate())
            .await
            .with_context(|| "Cannot read baud rate")?;
        println!("Baud rate: {}", baud_rate);
    };
}
macro_rules! print_automatic_report {
    ($client:expr, $timeout:expr) => {
        let rsp = await_modbus($timeout, $client.read_automatic_report())
            .await
            .with_context(|| "Cannot read automatic report")?;
        println!("Automatic report in seconds (0 means disabled): {}", *rsp);
    };
}

/// Calculates the minimum recommended delay for Modbus RTU based on baud rate.
/// This is typically 3.5 character times.
fn minimum_rtu_delay(baud_rate: &proto::BaudRate) -> Duration {
    // 1 start bit + 8 data bits + 1 parity bit (optional, assumed none or 1 for char time) + 1 stop bit = 10 bits
    // Or 1 start bit + 8 data bits + 2 stop bits = 11 bits if no parity
    // The protocol document implies "N, 8, 1" (No parity, 8 data, 1 stop) -> 10 bits per char for data part.
    // Modbus standard often assumes 11 bits for character time calculation in silence intervals.
    let bits_per_char = 11.0; // Common assumption for Modbus character time (start + 8 data + parity/stop + stop)
    let rate = *baud_rate as u16 as f64;
    if rate == 0.0 {
        // Avoid division by zero, default to a safe delay
        return Duration::from_millis(16);
    }

    let char_time_secs = bits_per_char / rate;
    let inter_frame_delay_secs = 3.5 * char_time_secs;
    let delay_micros = (inter_frame_delay_secs * 1_000_000.0) as u64;

    // Modbus spec minimum silence is 1.75ms for baud rates > 19200, but this device max is 19200.
    // For robustness, especially with converters, a slightly higher practical minimum might be good.
    const PRACTICAL_MIN_INTER_FRAME_DELAY_MICROS: u64 = 1_750; // 1.75 ms
    Duration::from_micros(delay_micros.max(PRACTICAL_MIN_INTER_FRAME_DELAY_MICROS))
}

/// Checks if the user-provided RTU delay is sufficient; if not, uses the calculated minimum.
fn check_rtu_delay(user_delay: Duration, baud_rate: &proto::BaudRate) -> Duration {
    let min_rtu_delay = minimum_rtu_delay(baud_rate);
    if user_delay < min_rtu_delay {
        warn!(
            "User-defined RTU delay of {user_delay:?} is below the recommended minimum of {min_rtu_delay:?} for {baud_rate} baud. Using minimum."
        );
        min_rtu_delay
    } else {
        user_delay
    }
}

async fn await_modbus<T>(
    timeout: Duration,
    operation: impl Future<Output = std::result::Result<T, r4dcb08_lib::tokio_common::Error>>,
) -> Result<T> {
    tokio::time::timeout(timeout, operation)
        .await
        .context("Modbus operation timed out")?
        .context("Modbus operation failed")
}

/// Prompts the user for confirmation when an operation requires only one module on the bus.
async fn confirm_only_one_module_connected() -> Result<bool> {
    println!(
        "WARNING: This operation should only be performed if a SINGLE R4DCB08 module \
         is connected to the Modbus RTU bus segment."
    );
    println!("Multiple devices may lead to unpredictable behavior or communication errors.");
    device_daemon_core::scan::confirm_yes_no(
        "Do you want to continue with this understanding? [y/N] ",
        Some("Please answer y or n. "),
    )
    .await
}

/// Creates a new R4DCB08 client based on the resolved connection.
pub(crate) async fn connect_context(
    connection: &config::ResolvedConnection,
    timeout: Duration,
) -> Result<tokio_modbus::client::Context> {
    match connection {
        config::ResolvedConnection::Tcp { address, slave } => tokio::time::timeout(
            timeout,
            tokio_modbus::client::tcp::connect_slave(*address, tokio_modbus::Slave(**slave)),
        )
        .await
        .context("Timed out connecting to Modbus TCP device")?
        .with_context(|| format!("Failed to connect to Modbus TCP device at {address}")),
        config::ResolvedConnection::Serial {
            device,
            baud_rate,
            address,
        } => {
            info!(
                "Attempting to connect via RTU to device {device} (Address: {address}, Baud: {baud_rate})..."
            );
            let builder = r4dcb08_lib::tokio_common::serial_port_builder(device, baud_rate);
            let port = tokio_serial::SerialStream::open(&builder)
                .with_context(|| format!("Failed to open RTU serial device {device}"))?;
            Ok(tokio_modbus::client::rtu::attach_slave(
                port,
                tokio_modbus::Slave(**address),
            ))
        }
    }
}

async fn create_safe_client(
    connection: &config::ResolvedConnection,
    delay: &mut Duration,
    timeout: Duration,
) -> Result<SafeClient> {
    if let config::ResolvedConnection::Serial { baud_rate, .. } = connection {
        *delay = check_rtu_delay(*delay, baud_rate);
    }
    let context = connect_context(connection, timeout).await?;
    Ok(SafeClient::new(context))
}

/// Handles the factory reset command.
///
/// This function prompts the user for confirmation, verifies the connection to the device,
/// and then sends the factory reset command.
async fn handle_factory_reset(
    client: &SafeClient,
    delay: Duration,
    timeout: Duration,
) -> Result<()> {
    info!("Executing: Factory Reset");
    println!(
        "WARNING: This will reset the R4DCB08 module to its factory default settings:\n\
         - Modbus Address: {}\n\
         - Baud Rate: {}\n\
         - Temperature Corrections: All channels set to 0.0 °C\n\
         - Automatic Report Interval: Disabled (0 seconds)\n",
        proto::Address::default(),
        proto::BaudRate::default()
    );
    println!(
        "After this operation, the device may become unresponsive on the current settings.\n\
         A POWER CYCLE (disconnect and reconnect power) IS REQUIRED to complete the reset."
    );

    if !device_daemon_core::scan::confirm_yes_no(
        "Are you sure you want to proceed with the factory reset? [y/N] ",
        Some("Please answer y or n. "),
    )
    .await?
    {
        info!("Factory reset aborted by user.");
        return Ok(());
    }

    // Try a quick read to confirm current connectivity before reset.
    print!("Verifying current connection to device before reset... ");
    stdout().flush().context("Failed to flush stdout")?;

    match await_modbus(timeout, client.read_temperatures()).await {
        Ok(_) => {
            println!("connection OK.");
        }
        Err(err) => {
            println!("failed");
            return Err(err);
        }
    }

    tokio::time::sleep(delay).await;

    info!("Sending factory reset command...");
    if let Err(error) = await_modbus(timeout, client.factory_reset()).await {
        let ignore_error = matches!(
            error.downcast_ref::<r4dcb08_lib::tokio_common::Error>(),
            Some(r4dcb08_lib::tokio_common::Error::Modbus(
                tokio_modbus::Error::Transport(error)
            )) if error.kind() == std::io::ErrorKind::TimedOut
        );
        if ignore_error {
            // After a successful factory reset the device does not respond.
            debug!("Reset to factory settings returned a timeout, which can be ignored");
        }

        if !ignore_error {
            return Err(error);
        }
    }
    println!("Factory reset command sent successfully.");
    println!(
        "IMPORTANT: Please disconnect and reconnect power to the R4DCB08 module to complete the reset process."
    );
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let mut args = commandline::CliArgs::parse();

    // 1. Initialize logging as early as possible
    let _log_handle =
        device_daemon_core::logging::init_flexi_logger(args.verbose.log_level_filter())?;
    install_panic_hook();
    info!(
        "R4DCB08 CLI started. Log level: {}",
        args.verbose.log_level_filter()
    );
    let config_path = args.config.clone();

    if let Some(commandline::CliConnection::Service { action }) = &args.connection {
        let (core_action, options) = action.as_core_parts();
        if matches!(core_action, CoreServiceAction::Install) {
            config::Config::load(&config_path)?;
        }
        return device_daemon_core::service_cli::manage_configured_service(
            core_action,
            "tempcol",
            options,
            std::path::Path::new(&config_path),
            &["serial", "daemon", "--output-mode", "mqtt"],
        );
    }

    let config = config::Config::load(&config_path)?;
    let timeout = args.timeout.unwrap_or(config.connection.timeout);
    let delay = args.delay.unwrap_or(config.connection.delay);

    let (mut connection, command) = config.resolve_connection(args.connection.take())?;
    let command = command.unwrap_or(commandline::CliCommands::Daemon {
        poll_interval: None,
        format: None,
        output_mode: None,
    });
    let effective_delay = match &connection {
        config::ResolvedConnection::Serial { baud_rate, .. } => check_rtu_delay(delay, baud_rate),
        config::ResolvedConnection::Tcp { .. } => delay,
    };

    if let commandline::CliCommands::Scan { max_address, force } = command {
        scan::run(&connection, max_address, force, timeout, effective_delay).await?;
        return Ok(());
    }

    if let commandline::CliCommands::Daemon {
        poll_interval,
        format,
        output_mode,
    } = command
    {
        let interval = poll_interval.unwrap_or(config.daemon.poll_interval);
        let output_mode = output_mode.unwrap_or(config.output.mode);
        let format = format.unwrap_or(config.output.format);
        daemon::run(
            &connection,
            output_mode,
            effective_delay.max(interval),
            timeout,
            format,
            &config.mqtt,
        )
        .await?;
        return Ok(());
    }

    // 3. Setup for regular TCP/RTU commands
    if matches!(&command, commandline::CliCommands::QueryAddress) {
        if let config::ResolvedConnection::Serial { address, .. } = &mut connection {
            if !confirm_only_one_module_connected().await? {
                info!("QueryAddress command aborted by user.");
                return Ok(());
            }
            if *address != proto::Address::BROADCAST {
                info!(
                    "Overriding specified address {address} with broadcast address {} for QueryAddress command.",
                    proto::Address::BROADCAST
                );
                *address = proto::Address::BROADCAST;
            }
        }
    }
    let mut delay = delay;
    let client = create_safe_client(&connection, &mut delay, timeout).await?;

    // 4. Execute the command
    match command {
        commandline::CliCommands::Daemon { .. } | commandline::CliCommands::Scan { .. } => {
            unreachable!()
        }
        commandline::CliCommands::Read => {
            info!("Executing: Read Temperatures");
            print_temperature!(&client, timeout);
        }
        commandline::CliCommands::ReadCorrection => {
            info!("Executing: Read Temperature Corrections");
            print_temperature_correction!(&client, timeout);
        }
        commandline::CliCommands::ReadBaudRate => {
            info!("Executing: Read Baud Rate");
            print_baud_rate!(&client, timeout);
        }
        commandline::CliCommands::ReadAutomaticReport => {
            info!("Executing: Read Automatic Report Interval");
            print_automatic_report!(&client, timeout);
        }
        commandline::CliCommands::ReadAll => {
            info!("Executing: Read All Device Values");
            print_temperature!(&client, timeout);
            tokio::time::sleep(delay).await;
            print_temperature_correction!(&client, timeout);
            tokio::time::sleep(delay).await;
            print_baud_rate!(&client, timeout);
            tokio::time::sleep(delay).await;
            print_automatic_report!(&client, timeout);
        }
        commandline::CliCommands::QueryAddress => {
            info!("Executing: Query Device Address (Broadcast)");
            let address = await_modbus(timeout, client.read_address())
                .await
                .with_context(|| "Cannot read RS485 address")?;
            println!("RS485 address: {address}");
        }
        commandline::CliCommands::SetCorrection { channel, value } => {
            info!("Executing: Set Temperature Correction for Channel {channel} to {value} °C");
            await_modbus(timeout, client.set_temperature_correction(channel, value))
                .await
                .with_context(|| {
                    format!("Failed to set temperature correction for channel {channel} to {value}")
                })?;
            println!(
                "Temperature correction for channel {channel} set to {value} °C successfully."
            );
        }
        commandline::CliCommands::SetBaudRate { new_baud_rate } => {
            info!("Executing: Set Baud Rate to {new_baud_rate}");
            await_modbus(timeout, client.set_baud_rate(new_baud_rate))
                .await
                .with_context(|| format!("Failed to set baud rate to {new_baud_rate}"))?;
            println!(
                "Baud rate set to {new_baud_rate}. Important: Power cycle the device for this change to take effect!"
            );
        }
        commandline::CliCommands::SetAddress {
            address: new_address,
        } => {
            info!("Executing: Set Device Address to {new_address}");
            await_modbus(timeout, client.set_address(new_address))
                .await
                .with_context(|| format!("Failed to set new RS485 address to {new_address}"))?;
            println!(
                "Device address successfully set to {new_address}. Subsequent communication must use this new address."
            );
        }
        commandline::CliCommands::SetAutomaticReport { report_time } => {
            info!(
                "Executing: Set Automatic Report Interval to {} seconds",
                report_time.as_secs()
            );
            await_modbus(timeout, client.set_automatic_report(report_time))
                .await
                .with_context(|| {
                    format!(
                        "Failed to set automatic report interval to {}s",
                        report_time.as_secs()
                    )
                })?;
            if report_time.is_disabled() {
                println!("Automatic temperature reporting disabled successfully.");
            } else {
                println!(
                    "Automatic temperature reporting interval set to {} seconds successfully.",
                    report_time.as_secs()
                );
            }
        }
        commandline::CliCommands::FactoryReset => {
            handle_factory_reset(&client, delay, timeout).await?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_minimum_rtu_delay_calculation() {
        // Based on 11 bits per character (1 start, 8 data, 1 parity/none, 1 stop as common Modbus assumption)
        // Char time = 11 / baud
        // 3.5 char times = 3.5 * 11 / baud = 38.5 / baud
        assert_eq!(
            minimum_rtu_delay(&proto::BaudRate::B1200).as_micros(),
            32083
        ); // 38.5 / 1200 * 1e6
        assert_eq!(
            minimum_rtu_delay(&proto::BaudRate::B2400).as_micros(),
            16041
        ); // 38.5 / 2400 * 1e6
        assert_eq!(minimum_rtu_delay(&proto::BaudRate::B4800).as_micros(), 8020); // 38.5 / 4800 * 1e6
        assert_eq!(minimum_rtu_delay(&proto::BaudRate::B9600).as_micros(), 4010); // 38.5 / 9600 * 1e6
        assert_eq!(
            minimum_rtu_delay(&proto::BaudRate::B19200).as_micros(),
            2005
        ); // 38.5 / 19200 * 1e6
           // Test the practical minimum clamp
           // Assuming a hypothetical baud rate that would result in < 1750us
           // e.g., 38400 baud: 38.5 / 38400 * 1e6 = 1002.6 us, should be clamped to 1750us
           // Since our max is 19200, this clamp is mostly for future-proofing or extreme cases.
           // For 19200, 2005us > 1750us, so no clamp.
           // Let's simulate a very high baud rate to test the clamp:
           // If we had a BaudRate::B38400, it would be clamped.
           // For now, the existing rates are above the clamp threshold.
    }

    #[test]
    fn test_check_rtu_delay() {
        let br_9600 = proto::BaudRate::B9600;
        let min_delay_9600 = minimum_rtu_delay(&br_9600); // Approx 4010 us

        assert_eq!(
            check_rtu_delay(Duration::from_millis(3), &br_9600),
            min_delay_9600
        ); // 3ms < min_delay_9600
        assert_eq!(
            check_rtu_delay(Duration::from_millis(5), &br_9600),
            Duration::from_millis(5)
        ); // 5ms > min_delay_9600
        assert_eq!(check_rtu_delay(min_delay_9600, &br_9600), min_delay_9600);
    }
}
