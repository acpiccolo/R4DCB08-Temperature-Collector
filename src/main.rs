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
use device_daemon_core::{effective_serial_delay, modbus, SerialFraming};
use log::*;
use r4dcb08_lib::{protocol as proto, tokio_async_safe_client::SafeClient};
use std::io::{stdout, Write};
use std::{future::Future, time::Duration};

mod commandline;
mod config;
mod daemon;
mod mqtt;
mod scan;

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

fn effective_rtu_delay(delay: Duration, baud_rate: proto::BaudRate) -> Result<Duration> {
    effective_serial_delay(delay, u16::from(baud_rate) as u32, SerialFraming::ModbusRtu)
}

async fn await_modbus<T>(
    timeout: Duration,
    operation: impl Future<Output = std::result::Result<T, r4dcb08_lib::tokio_common::Error>>,
) -> Result<T> {
    modbus::with_operation_timeout(timeout, operation)
        .await
        .context("Modbus operation failed")
}

/// Prompts the user for confirmation when an operation requires only one module on the bus.
async fn confirm_only_one_module_connected() -> Result<bool> {
    println!(
        "WARNING: This operation should only be performed if a SINGLE R4DCB08 module \
         is connected to the Modbus RTU bus segment."
    );
    println!("Multiple devices may lead to unpredictable behavior or communication errors.");
    device_daemon_core::prompt::confirm_yes_no(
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
        config::ResolvedConnection::Tcp { address, slave } => {
            modbus::connect_tcp(*address, **slave, timeout).await
        }
        config::ResolvedConnection::Serial {
            device,
            baud_rate,
            address,
            ..
        } => {
            info!(
                "Attempting to connect via RTU to device {device} (Address: {address}, Baud: {baud_rate})..."
            );
            modbus::connect_rtu(
                device,
                scan::serial_settings(*baud_rate),
                **address,
                timeout,
            )
            .await
        }
    }
}

async fn create_safe_client(
    connection: &config::ResolvedConnection,
    delay: &mut Duration,
    timeout: Duration,
) -> Result<SafeClient> {
    if let config::ResolvedConnection::Serial { baud_rate, .. } = connection {
        *delay = effective_rtu_delay(*delay, *baud_rate)?;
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

    if !device_daemon_core::prompt::confirm_yes_no(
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
    let mut args = commandline::Args::parse();

    // 1. Initialize logging as early as possible
    let _log_handle =
        device_daemon_core::logging::init_flexi_logger(args.verbose.log_level_filter())?;
    info!(
        "R4DCB08 CLI started. Log level: {}",
        args.verbose.log_level_filter()
    );
    let config_path = args.config.clone();

    if let Some(commandline::Connection::Service { action }) = &args.connection {
        return device_daemon_core::service_cli::handle_service_command(
            action,
            "tempcol",
            &config_path,
            &["serial", "daemon", "--output-mode", "mqtt"],
            |path| {
                config::Config::load(path)?;
                Ok(())
            },
        );
    }

    let config = config::Config::load(&config_path)?;
    let timeout = args.timeout.unwrap_or(config.connection.timeout);
    let delay = args.delay.unwrap_or(config.connection.delay);

    let (mut connection, command) = config.resolve_connection(args.connection.take())?;
    let command = command.unwrap_or(commandline::Commands::Daemon {
        poll_interval: None,
        format: None,
        output_mode: None,
    });
    let effective_delay = match &connection {
        config::ResolvedConnection::Serial { baud_rate, .. } => {
            effective_rtu_delay(delay, *baud_rate)?
        }
        config::ResolvedConnection::Tcp { .. } => delay,
    };

    if let commandline::Commands::Scan { max_address, force } = command {
        scan::run(&connection, max_address, force, timeout, effective_delay).await?;
        return Ok(());
    }

    if let commandline::Commands::Daemon {
        poll_interval,
        format,
        output_mode,
    } = command
    {
        let interval = poll_interval.unwrap_or(config.daemon.poll_interval);
        let output_mode = output_mode.unwrap_or(config.output.mode);
        let format = format.unwrap_or(
            if args.no_json && output_mode == commandline::OutputMode::Console {
                commandline::OutputFormat::Individual
            } else {
                config.output.format
            },
        );
        daemon::run(&connection, &config, output_mode, interval, timeout, format).await?;
        return Ok(());
    }

    // 3. Setup for regular TCP/RTU commands
    if matches!(&command, commandline::Commands::QueryAddress) {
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
        commandline::Commands::Daemon { .. } | commandline::Commands::Scan { .. } => {
            unreachable!()
        }
        commandline::Commands::Read => {
            info!("Executing: Read Temperatures");
            print_temperature!(&client, timeout);
        }
        commandline::Commands::ReadCorrection => {
            info!("Executing: Read Temperature Corrections");
            print_temperature_correction!(&client, timeout);
        }
        commandline::Commands::ReadBaudRate => {
            info!("Executing: Read Baud Rate");
            print_baud_rate!(&client, timeout);
        }
        commandline::Commands::ReadAutomaticReport => {
            info!("Executing: Read Automatic Report Interval");
            print_automatic_report!(&client, timeout);
        }
        commandline::Commands::ReadAll => {
            info!("Executing: Read All Device Values");
            print_temperature!(&client, timeout);
            tokio::time::sleep(delay).await;
            print_temperature_correction!(&client, timeout);
            tokio::time::sleep(delay).await;
            print_baud_rate!(&client, timeout);
            tokio::time::sleep(delay).await;
            print_automatic_report!(&client, timeout);
        }
        commandline::Commands::QueryAddress => {
            info!("Executing: Query Device Address (Broadcast)");
            let address = await_modbus(timeout, client.read_address())
                .await
                .with_context(|| "Cannot read RS485 address")?;
            println!("RS485 address: {address}");
        }
        commandline::Commands::SetCorrection { channel, value } => {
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
        commandline::Commands::SetBaudRate { new_baud_rate } => {
            info!("Executing: Set Baud Rate to {new_baud_rate}");
            await_modbus(timeout, client.set_baud_rate(new_baud_rate))
                .await
                .with_context(|| format!("Failed to set baud rate to {new_baud_rate}"))?;
            println!(
                "Baud rate set to {new_baud_rate}. Important: Power cycle the device for this change to take effect!"
            );
        }
        commandline::Commands::SetAddress {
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
        commandline::Commands::SetAutomaticReport { report_time } => {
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
        commandline::Commands::FactoryReset => {
            handle_factory_reset(&client, delay, timeout).await?;
        }
    }

    Ok(())
}
