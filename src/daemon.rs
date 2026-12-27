use anyhow::{Context, Result};
use async_trait::async_trait;
use device_daemon_core::{
    mqtt::{MqttClient, MqttControlMessage},
    validate_poll_interval, CommandEffect, ConsoleOutput, DaemonConfig as CoreDaemonConfig, Device,
    EitherOutput, OutputFormat, OutputMode,
};
use r4dcb08_lib::{telemetry::R4dcb08Snapshot, tokio_async_safe_client::SafeClient};
use std::time::Duration;

use crate::config::{self, ResolvedConnection};

struct R4Dcb08Device {
    connection: ResolvedConnection,
    timeout: Duration,
    client: Option<SafeClient>,
    mqtt_client: Option<MqttClient>,
    allow_daemon_control: bool,
    poll_interval: Duration,
}

#[async_trait]
impl Device<MqttControlMessage> for R4Dcb08Device {
    type Snapshot = R4dcb08Snapshot;

    async fn connect(&mut self) -> Result<()> {
        self.client = Some(SafeClient::new(
            crate::connect_context(&self.connection, self.timeout).await?,
        ));
        if let Some(mqtt) = &self.mqtt_client {
            if let Err(error) = mqtt
                .publish_daemon_poll_interval(self.poll_interval.as_secs())
                .await
            {
                log::warn!("Failed to publish daemon poll interval: {error:#}");
            }
        }
        Ok(())
    }

    async fn poll(&mut self) -> Result<Self::Snapshot> {
        let temperatures = self
            .client
            .as_ref()
            .context("R4DCB08 client is not connected")?
            .read_temperatures()
            .await
            .context("Failed to read R4DCB08 temperatures")?;
        Ok(R4dcb08Snapshot::from(temperatures))
    }

    async fn handle_command(
        &mut self,
        command: MqttControlMessage,
        _connected: bool,
    ) -> Result<CommandEffect> {
        let Some(mqtt) = &self.mqtt_client else {
            return Ok(CommandEffect::Continue);
        };
        let Some(command_name) = mqtt.command_name(&command.topic, "daemon") else {
            return Ok(CommandEffect::Continue);
        };

        crate::mqtt::handle_command(
            mqtt,
            command_name,
            &command.payload,
            self.allow_daemon_control,
            &mut self.poll_interval,
        )
        .await
    }

    fn poll_interval(&self) -> Option<Duration> {
        Some(self.poll_interval)
    }
}

pub async fn run(
    connection: &ResolvedConnection,
    config: &config::Config,
    mode: OutputMode,
    interval: Duration,
    timeout: Duration,
    output_format: OutputFormat,
) -> Result<()> {
    validate_poll_interval(interval, "poll_interval")?;

    let (output, mqtt_client, commands) = match mode {
        OutputMode::Console => (
            EitherOutput::First(ConsoleOutput::new(output_format)),
            None,
            None,
        ),
        OutputMode::Mqtt => {
            let setup = crate::mqtt::setup(&config.mqtt, output_format)?;
            (
                EitherOutput::Second(setup.output),
                Some(setup.client),
                setup.commands,
            )
        }
    };

    let device = R4Dcb08Device {
        connection: connection.clone(),
        timeout,
        client: None,
        mqtt_client,
        allow_daemon_control: config.mqtt.allow_daemon_control,
        poll_interval: interval,
    };
    device_daemon_core::run(
        device,
        output,
        commands,
        CoreDaemonConfig {
            poll_interval: interval,
            operation_timeout: Some(timeout),
            ..CoreDaemonConfig::default()
        },
    )
    .await
}
