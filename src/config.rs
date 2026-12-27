use anyhow::{bail, Result};
pub use device_daemon_core::config::{
    ConnectionMode, DaemonConfig, OutputConfig, ResolvedConnection as CoreResolvedConnection,
    TcpConfig,
};
pub use device_daemon_core::validate_poll_interval;
use device_daemon_core::{
    config::{
        load_yaml_config, resolve_connection, validate_modbus_address, ConnectionOverrides,
        SerialDefaults,
    },
    duration::deserialize_duration,
    MqttConfig,
};
use r4dcb08_lib::protocol as proto;
use serde::Deserialize;
use std::{path::Path, time::Duration};

pub const DEFAULT_CONFIG_FILE: &str = "config.yml";

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub connection: ConnectionConfig,
    pub daemon: DaemonConfig,
    pub output: OutputConfig,
    pub mqtt: MqttConfig,
}

impl Config {
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let mut config: Self = load_yaml_config(path)?;
        config.mqtt.apply_env_overrides()?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<()> {
        self.connection.validate()?;
        validate_poll_interval(self.daemon.poll_interval, "daemon.poll_interval")?;
        self.mqtt.validate()?;
        if self.mqtt.allow_control {
            bail!("MQTT device control is not supported for R4DCB08");
        }
        Ok(())
    }

    pub fn resolve_connection(
        &self,
        cli_connection: Option<crate::commandline::Connection>,
    ) -> Result<(ResolvedConnection, Option<crate::commandline::Commands>)> {
        use crate::commandline::Connection;

        let serial = SerialDefaults {
            device: &self.connection.serial.device,
            baud_rate: self.connection.serial.baud_rate,
            address: self.connection.serial.address,
        };

        match cli_connection {
            Some(Connection::Tcp {
                address,
                slave,
                command,
            }) => {
                let overrides =
                    ConnectionOverrides::from_tcp(address.as_deref(), slave.map(|value| *value));
                let resolved = resolve_connection(
                    ConnectionMode::Tcp,
                    &self.connection.tcp,
                    serial,
                    overrides,
                    (),
                    |address| Ok(proto::Address::try_from(address)?),
                    |baud_rate| Ok(proto::BaudRate::try_from(baud_rate)?),
                )?;
                Ok((resolved, command))
            }
            Some(Connection::Serial {
                device,
                baud_rate,
                address,
                command,
            }) => {
                let overrides = ConnectionOverrides::from_serial(
                    device.as_deref(),
                    baud_rate.map(|value| u16::from(value)),
                    address.map(|value| *value),
                );
                let resolved = resolve_connection(
                    ConnectionMode::Serial,
                    &self.connection.tcp,
                    serial,
                    overrides,
                    (),
                    |address| Ok(proto::Address::try_from(address)?),
                    |baud_rate| Ok(proto::BaudRate::try_from(baud_rate)?),
                )?;
                Ok((resolved, command))
            }
            Some(Connection::Service { .. }) => {
                bail!("Service commands do not open a Modbus connection")
            }
            None => {
                let resolved = resolve_connection(
                    self.connection.mode,
                    &self.connection.tcp,
                    serial,
                    ConnectionOverrides::default(),
                    (),
                    |address| Ok(proto::Address::try_from(address)?),
                    |baud_rate| Ok(proto::BaudRate::try_from(baud_rate)?),
                )?;
                Ok((resolved, None))
            }
        }
    }
}

pub type ResolvedConnection = CoreResolvedConnection<proto::Address, proto::BaudRate>;

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ConnectionConfig {
    pub mode: ConnectionMode,
    #[serde(deserialize_with = "deserialize_duration")]
    pub timeout: Duration,
    #[serde(deserialize_with = "deserialize_duration")]
    pub delay: Duration,
    pub tcp: TcpConfig,
    pub serial: SerialConfig,
}

impl Default for ConnectionConfig {
    fn default() -> Self {
        Self {
            mode: ConnectionMode::Serial,
            timeout: Duration::from_millis(200),
            delay: Duration::from_millis(50),
            tcp: TcpConfig::default(),
            serial: SerialConfig::default(),
        }
    }
}

impl ConnectionConfig {
    fn validate(&self) -> Result<()> {
        if self.timeout.is_zero() {
            bail!("connection.timeout must be greater than zero");
        }
        if self.tcp.address.trim().is_empty() {
            bail!("connection.tcp.address must not be empty");
        }
        device_daemon_core::config::parse_tcp_address(&self.tcp.address)?;
        validate_modbus_address(self.tcp.slave, false, "connection.tcp.slave")?;
        if self.serial.device.trim().is_empty() {
            bail!("connection.serial.device must not be empty");
        }
        if !matches!(self.serial.baud_rate, 1200 | 2400 | 4800 | 9600 | 19200) {
            bail!("connection.serial.baud_rate must be one of 1200, 2400, 4800, 9600, or 19200");
        }
        validate_modbus_address(self.serial.address, false, "connection.serial.address")
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SerialConfig {
    pub device: String,
    pub address: u8,
    pub baud_rate: u16,
}

impl Default for SerialConfig {
    fn default() -> Self {
        Self {
            device: if cfg!(target_os = "windows") {
                "COM1".to_owned()
            } else {
                "/dev/ttyUSB0".to_owned()
            },
            address: 1,
            baud_rate: 9600,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use device_daemon_core::{OutputFormat, OutputMode};

    #[test]
    fn parses_combined_configuration_and_defaults() {
        let config: Config = yaml_serde::from_str(
            r#"
connection:
  mode: tcp
  timeout: 500ms
  delay: 20ms
  tcp:
    address: 192.168.1.100:502
    slave: 4
daemon:
  poll_interval: 10s
output:
  mode: mqtt
  format: individual
mqtt:
  topic: r4dcb08/test
"#,
        )
        .unwrap();
        assert_eq!(config.connection.mode, ConnectionMode::Tcp);
        assert_eq!(config.connection.timeout, Duration::from_millis(500));
        assert_eq!(config.daemon.poll_interval, Duration::from_secs(10));
        assert_eq!(config.output.mode, OutputMode::Mqtt);
        assert_eq!(config.output.format, OutputFormat::Individual);
        assert_eq!(config.mqtt.topic, "r4dcb08/test");
        config.validate().unwrap();
        let (connection, command) = config.resolve_connection(None).unwrap();
        assert!(matches!(
            connection,
            ResolvedConnection::Tcp { slave, .. } if *slave == 4
        ));
        assert!(command.is_none());
    }

    #[test]
    fn applies_cli_transport_overrides() {
        let config = Config::default();
        let (connection, _) = config
            .resolve_connection(Some(crate::commandline::Connection::Serial {
                device: Some("/dev/ttyUSB1".to_owned()),
                baud_rate: Some(proto::BaudRate::B19200),
                address: Some(proto::Address::try_from(3).unwrap()),
                command: None,
            }))
            .unwrap();
        assert!(matches!(
            connection,
            ResolvedConnection::Serial {
                device,
                baud_rate: proto::BaudRate::B19200,
                address,
                ..
            } if device == "/dev/ttyUSB1" && *address == 3
        ));
    }

    #[test]
    fn rejects_invalid_runtime_settings_and_control() {
        let mut config = Config::default();
        config.connection.serial.address = 248;
        assert!(config.validate().is_err());
        config.connection.serial.address = 1;
        config.daemon.poll_interval = Duration::ZERO;
        assert!(config.validate().is_err());
        config.daemon.poll_interval = Duration::from_secs(5);
        config.mqtt.allow_control = true;
        assert!(config.validate().is_err());
    }

    #[test]
    fn bundled_configuration_is_valid() {
        let config: Config = yaml_serde::from_str(include_str!("../config.yml")).unwrap();
        config.validate().unwrap();
        assert_eq!(config.mqtt.topic, "r4dcb08/house/temperature");
    }
}
