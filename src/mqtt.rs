use anyhow::{bail, Context, Result};
use device_daemon_core::mqtt::state_envelope;
use device_daemon_core::MqttConfig;
use r4dcb08_lib::telemetry::{R4dcb08Snapshot, DEVICE_TYPE};
use rumqttc::{AsyncClient, EventLoop, LastWill, MqttOptions, PublishOptions, QoS, Transport};

pub fn create_client(config: &MqttConfig) -> Result<(MqttPublisher, EventLoop)> {
    let qos = match config.qos {
        0 => QoS::AtMostOnce,
        1 => QoS::AtLeastOnce,
        2 => QoS::ExactlyOnce,
        _ => bail!("MQTT QoS must be 0, 1, or 2"),
    };
    let availability_topic = format!("{}/availability", config.topic);
    let mut options = MqttOptions::new(&config.client_id, (config.host.as_str(), config.port));
    let keep_alive_secs = u16::try_from(config.keep_alive.as_secs())
        .context("MQTT keep-alive must fit in whole seconds")?;
    options.set_keep_alive(keep_alive_secs);
    options.set_last_will(LastWill::new(
        availability_topic,
        "offline",
        QoS::AtLeastOnce,
        true,
    ));
    if config.username.is_some() || config.password.is_some() {
        options.set_credentials(
            config.username.clone().unwrap_or_default(),
            config.password.clone().unwrap_or_default(),
        );
    }
    if config.tls {
        options.set_transport(Transport::tls_with_default_config());
    }

    let (client, event_loop) = AsyncClient::builder(options)
        .capacity(100)
        .try_build()
        .context("Failed to create MQTT client")?;
    Ok((
        MqttPublisher {
            client,
            topic: config.topic.clone(),
            qos,
        },
        event_loop,
    ))
}

#[derive(Clone)]
pub struct MqttPublisher {
    client: AsyncClient,
    topic: String,
    qos: QoS,
}

impl MqttPublisher {
    pub async fn disconnect(&self) -> Result<()> {
        self.client
            .disconnect()
            .await
            .context("Failed to disconnect from MQTT broker")
    }

    pub fn availability_topic(&self) -> String {
        format!("{}/availability", self.topic)
    }

    pub async fn publish_daemon_availability(&self, status: &str) -> Result<()> {
        self.client
            .publish(
                self.availability_topic(),
                status,
                PublishOptions::new(QoS::AtLeastOnce).retained(),
            )
            .await
            .context("Failed to publish daemon availability")
    }

    pub fn hardware_availability_topic(&self) -> String {
        format!("{}/device/availability", self.topic)
    }

    pub async fn publish_hardware_availability(&self, status: &str) -> Result<()> {
        self.client
            .publish(
                self.hardware_availability_topic(),
                status,
                PublishOptions::new(QoS::AtLeastOnce).retained(),
            )
            .await
            .context("Failed to publish hardware availability")
    }

    pub async fn publish_temperatures(
        &self,
        temperatures: &r4dcb08_lib::protocol::Temperatures,
        individual: bool,
    ) -> Result<()> {
        if individual {
            for (index, temperature) in temperatures.iter().enumerate() {
                self.client
                    .publish(
                        format!("{}/CH{index}", self.topic),
                        temperature.to_string(),
                        PublishOptions::new(self.qos).retained(),
                    )
                    .await
                    .with_context(|| format!("Failed to publish temperature channel {index}"))?;
            }
            return Ok(());
        }
        let values = R4dcb08Snapshot::from(*temperatures);
        let payload = state_envelope(DEVICE_TYPE, &values)?;
        self.client
            .publish(
                format!("{}/state", self.topic),
                payload,
                PublishOptions::new(self.qos).retained(),
            )
            .await
            .context("Failed to publish R4DCB08 state")
    }

    pub fn temperature_values(
        temperatures: &r4dcb08_lib::protocol::Temperatures,
    ) -> R4dcb08Snapshot {
        R4dcb08Snapshot::from(*temperatures)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_state_shape_is_stable() {
        let snapshot: R4dcb08Snapshot = serde_json::from_value(serde_json::json!({
            "temperatures_c": [21.5, 22.0, -3.5, 0.0, 100.0, 21.4, 21.6, 21.7]
        }))
        .unwrap();
        let payload = state_envelope(DEVICE_TYPE, &snapshot).unwrap();
        let value: serde_json::Value = serde_json::from_str(&payload).unwrap();
        assert_eq!(value["device"], DEVICE_TYPE);
        assert!(value["timestamp_unix_ms"].is_u64());
        assert_eq!(value["values"]["temperatures_c"][0], 21.5);
    }
}
