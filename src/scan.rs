use anyhow::{bail, Context, Result};
use async_trait::async_trait;
use device_daemon_core::{
    minimum_modbus_rtu_delay, modbus,
    scan::{
        self, AddressPlan, ConfigureResult, FlowControl, Parity, ScanProfile, SerialProbe,
        SerialSettings,
    },
    tcp_scan::{self, TcpProbe, TcpScanProfile},
};
use r4dcb08_lib::{protocol as proto, tokio_async::R4DCB08};
use std::time::Duration;
use tokio_modbus::{client::Context as ModbusContext, prelude::SlaveContext, Slave};

use crate::config::ResolvedConnection;

pub async fn run(
    connection: &ResolvedConnection,
    max_address: u8,
    force: bool,
    timeout: Duration,
    delay: Duration,
) -> Result<()> {
    if !(proto::Address::MIN..=proto::Address::MAX).contains(&max_address) {
        bail!(
            "Maximum scan address must be in range {}..={}, got {max_address}",
            proto::Address::MIN,
            proto::Address::MAX
        );
    }

    match connection {
        ResolvedConnection::Tcp { address, slave } => {
            if !confirm_single_device(force, "TCP endpoint").await? {
                println!("TCP scan aborted.");
                return Ok(());
            }
            scan_tcp(*address, *slave, max_address, timeout, delay).await
        }
        ResolvedConnection::Serial {
            device,
            baud_rate,
            address,
            ..
        } => {
            if !confirm_single_device(force, "RS485 bus").await? {
                println!("Serial scan aborted.");
                return Ok(());
            }
            scan_serial(device, *baud_rate, *address, max_address, timeout, delay).await
        }
    }
}

async fn confirm_single_device(force: bool, target: &str) -> Result<bool> {
    if force {
        return Ok(true);
    }
    println!("Address scanning sends read requests to multiple Modbus addresses.");
    println!("Ensure only ONE R4DCB08 module is connected to this {target}.");
    scan::confirm_yes_no(
        "Do you want to continue? [y/N] ",
        Some("Please answer y or n. "),
    )
    .await
}

async fn scan_tcp(
    socket_addr: std::net::SocketAddr,
    default_address: proto::Address,
    max_address: u8,
    timeout: Duration,
    delay: Duration,
) -> Result<()> {
    let context = modbus::connect_tcp(socket_addr, *default_address, timeout).await?;
    let profile = TcpScanProfile {
        default_address: Some(*default_address),
        broadcast_address: None,
        addresses: (proto::Address::MIN..=max_address).collect(),
        operation_timeout: timeout,
        delay_between_probes: delay,
        stop_after_first_match: true,
    };
    let mut probe = R4TcpProbe { context };
    let (shutdown, signal_task) = scan::ctrl_c_shutdown();
    let result = tcp_scan::scan(&profile, &mut probe, shutdown).await;
    scan::stop_signal_task(signal_task).await;
    let report = result?;
    if report.cancelled {
        println!("TCP scan cancelled.");
    } else if let Some(found) = report.matches.first() {
        println!(
            "R4DCB08 module found at Modbus address {} ({} addresses checked).",
            found.details, report.probes_attempted
        );
    } else {
        bail!(
            "No R4DCB08 module responded at TCP addresses {}..={max_address}.",
            proto::Address::MIN
        );
    }
    Ok(())
}

async fn scan_serial(
    device: &str,
    default_baud_rate: proto::BaudRate,
    default_address: proto::Address,
    max_address: u8,
    timeout: Duration,
    delay: Duration,
) -> Result<()> {
    let default_serial = serial_settings(default_baud_rate);
    let supported_serial = [
        proto::BaudRate::B19200,
        proto::BaudRate::B9600,
        proto::BaudRate::B4800,
        proto::BaudRate::B2400,
        proto::BaudRate::B1200,
    ]
    .into_iter()
    .map(serial_settings)
    .collect();
    let minimum_delay = minimum_modbus_rtu_delay(u16::from(proto::BaudRate::B1200) as u32)?;
    let profile = ScanProfile {
        default_serial,
        supported_serial,
        addresses: AddressPlan::from_range(
            proto::Address::MIN,
            max_address,
            Some(*default_address),
            Some(*proto::Address::BROADCAST),
            &[],
        ),
        operation_timeout: timeout,
        delay_between_probes: delay.max(minimum_delay),
        stop_after_first_match: true,
    };
    let mut probe = R4SerialProbe {
        device: device.to_owned(),
        context: None,
    };
    let (shutdown, signal_task) = scan::ctrl_c_shutdown();
    let result = scan::scan(&profile, &mut probe, shutdown).await;
    scan::stop_signal_task(signal_task).await;
    let report = result?;
    if report.cancelled {
        println!("Serial scan cancelled.");
    } else if let Some(found) = report.matches.first() {
        println!(
            "R4DCB08 module found at Modbus address {} ({} addresses checked; {} baud, {:?} parity/stop bits).",
            found.details,
            report.probes_attempted,
            found.serial.baud_rate,
            found.serial.parity
        );
    } else {
        bail!(
            "No R4DCB08 module responded on {device} at addresses {}..={max_address}.",
            proto::Address::MIN
        );
    }
    Ok(())
}

struct R4TcpProbe {
    context: ModbusContext,
}

#[async_trait]
impl TcpProbe for R4TcpProbe {
    type Match = proto::Address;

    async fn probe(&mut self, address: u8) -> Result<Option<Self::Match>> {
        scan::print_probe_progress(format_args!("Checking Modbus address {address} ... "))?;
        self.context.set_slave(Slave(address));
        match R4DCB08::read_address(&mut self.context).await {
            Ok(device_address) => {
                println!("found module at address {device_address}.");
                Ok(Some(device_address))
            }
            Err(error) => {
                log::debug!("No R4DCB08 response at TCP address {address}: {error}");
                scan::print_no_response();
                Ok(None)
            }
        }
    }
}

struct R4SerialProbe {
    device: String,
    context: Option<ModbusContext>,
}

#[async_trait]
impl SerialProbe for R4SerialProbe {
    type Match = proto::Address;

    async fn configure(&mut self, settings: SerialSettings) -> Result<ConfigureResult> {
        self.context = None;
        if !supported_serial_settings(settings) {
            return Ok(ConfigureResult::Unsupported);
        }
        let Some(serial) = scan::open_serial_port(&self.device, settings).await? else {
            return Ok(ConfigureResult::Unsupported);
        };
        self.context = Some(tokio_modbus::client::rtu::attach_slave(
            serial,
            Slave(*proto::Address::BROADCAST),
        ));
        Ok(ConfigureResult::Ready)
    }

    async fn probe(&mut self, address: u8) -> Result<Option<Self::Match>> {
        scan::print_probe_progress(format_args!("Checking Modbus address {address} ... "))?;
        let context = self
            .context
            .as_mut()
            .context("Serial scan transport is not configured")?;
        context.set_slave(Slave(address));
        match R4DCB08::read_address(context).await {
            Ok(device_address) => {
                println!("found module at address {device_address}.");
                Ok(Some(device_address))
            }
            Err(error) => {
                log::debug!("No R4DCB08 response at serial address {address}: {error}");
                scan::print_no_response();
                Ok(None)
            }
        }
    }
}

fn supported_serial_settings(settings: SerialSettings) -> bool {
    settings.data_bits == 8
        && settings.parity == Parity::None
        && settings.stop_bits == 1
        && settings.flow_control == FlowControl::None
        && proto::BaudRate::try_from(settings.baud_rate as u16).is_ok()
}

pub(crate) fn serial_settings(baud_rate: proto::BaudRate) -> SerialSettings {
    SerialSettings::new(baud_rate as u32, Parity::None, 1)
}
