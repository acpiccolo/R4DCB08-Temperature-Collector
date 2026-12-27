use anyhow::Result;
use device_daemon_core::{
    mqtt::{process_daemon_command, MqttClient, MqttControlMessage, MqttOutput},
    CommandEffect, MqttConfig, OutputFormat,
};
use r4dcb08_lib::telemetry::DEVICE_TYPE;
use tokio::sync::mpsc;

pub struct MqttSetup {
    pub output: MqttOutput,
    pub client: MqttClient,
    pub commands: Option<mpsc::Receiver<MqttControlMessage>>,
}

pub fn setup(config: &MqttConfig, format: OutputFormat) -> Result<MqttSetup> {
    let mut output = MqttOutput::new(config, DEVICE_TYPE, format, None, false)?;
    let client = output.client();
    let commands = config
        .allow_daemon_control
        .then(|| output.take_control_receiver())
        .flatten();
    Ok(MqttSetup {
        output,
        client,
        commands,
    })
}

pub async fn handle_command(
    mqtt: &MqttClient,
    command: &str,
    payload: &[u8],
    allow_daemon_control: bool,
    poll_interval: &mut std::time::Duration,
) -> Result<CommandEffect> {
    let outcome = process_daemon_command(command, payload, allow_daemon_control, "", poll_interval);
    if let Some(seconds) = outcome.poll_interval_secs {
        mqtt.publish_daemon_poll_interval(seconds).await?;
    }
    mqtt.publish_command_result(&outcome.result).await?;
    Ok(outcome.effect)
}
