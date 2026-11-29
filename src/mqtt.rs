use anyhow::{bail, Context, Result};
use rumqttc::{AsyncClient, EventLoop, LastWill, MqttOptions, PublishOptions, QoS, Transport};
use serde::Deserialize;
use std::fmt;

const HARDWARE_NAME: &str = "r4dcb08";

#[derive(Deserialize, Clone)]
pub struct MqttConfig {
    host: String,
    #[serde(default = "default_port")]
    port: u16,
    #[serde(default)]
    tls: bool,
    username: Option<String>,
    password: Option<String>,
    #[serde(default = "default_topic")]
    topic: String,
    #[serde(default = "default_client_id")]
    client_id: String,
    #[serde(default)]
    qos: u8,
    #[serde(default = "default_keep_alive_secs")]
    keep_alive_secs: u16,
}

impl fmt::Debug for MqttConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MqttConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("tls", &self.tls)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "********"))
            .field("topic", &self.topic)
            .field("client_id", &self.client_id)
            .field("qos", &self.qos)
            .field("keep_alive_secs", &self.keep_alive_secs)
            .finish()
    }
}

fn default_port() -> u16 {
    1883
}

fn default_topic() -> String {
    "r4dcb08".into()
}

fn default_client_id() -> String {
    "r4dcb08-temperature-collector".into()
}

fn default_keep_alive_secs() -> u16 {
    30
}

fn override_from_env<T>(name: &str, value: &mut T) -> Result<()>
where
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    if let Ok(env_value) = std::env::var(name) {
        *value = env_value
            .parse()
            .map_err(|error| anyhow::anyhow!("Invalid value for {name}: {error}"))?;
    }
    Ok(())
}

impl MqttConfig {
    pub const DEFAULT_CONFIG_FILE: &str = "mqtt.yaml";

    pub async fn load(config_file_path: &str) -> Result<Self> {
        log::debug!("Loading config file from {config_file_path:?}");
        let contents = tokio::fs::read_to_string(config_file_path)
            .await
            .with_context(|| format!("Cannot open MQTT config file {config_file_path:?}"))?;
        let mut config: Self = yaml_serde::from_str(&contents)
            .with_context(|| format!("Cannot read MQTT config from file: {config_file_path:?}"))?;

        if let Ok(host) = std::env::var("MQTT_HOST") {
            config.host = host;
        }
        override_from_env("MQTT_PORT", &mut config.port)?;
        override_from_env("MQTT_TLS", &mut config.tls)?;
        if let Ok(username) = std::env::var("MQTT_USERNAME") {
            config.username = Some(username);
        }
        if let Ok(password) = std::env::var("MQTT_PASSWORD") {
            config.password = Some(password);
        }
        if let Ok(topic) = std::env::var("MQTT_TOPIC") {
            config.topic = topic;
        }
        if let Ok(client_id) = std::env::var("MQTT_CLIENT_ID") {
            config.client_id = client_id;
        }
        override_from_env("MQTT_QOS", &mut config.qos)?;
        override_from_env("MQTT_KEEP_ALIVE_SECS", &mut config.keep_alive_secs)?;

        if config.qos > 2 {
            bail!("MQTT QoS must be 0, 1, or 2");
        }
        Ok(config)
    }

    fn qos(&self) -> QoS {
        match self.qos {
            0 => QoS::AtMostOnce,
            1 => QoS::AtLeastOnce,
            _ => QoS::ExactlyOnce,
        }
    }

    pub fn create_client(&self) -> Result<(MqttPublisher, EventLoop)> {
        let availability_topic = format!("{}/availability", self.topic);
        let mut options = MqttOptions::new(&self.client_id, (self.host.as_str(), self.port));
        options.set_keep_alive(self.keep_alive_secs);
        options.set_last_will(LastWill::new(
            availability_topic,
            "offline",
            QoS::AtLeastOnce,
            true,
        ));
        if self.username.is_some() || self.password.is_some() {
            options.set_credentials(
                self.username.clone().unwrap_or_default(),
                self.password.clone().unwrap_or_default(),
            );
        }
        if self.tls {
            options.set_transport(Transport::tls_with_default_config());
        }

        let (client, event_loop) = AsyncClient::builder(options)
            .capacity(100)
            .try_build()
            .context("Failed to create MQTT client")?;
        Ok((
            MqttPublisher {
                client,
                topic: self.topic.clone(),
                qos: self.qos(),
            },
            event_loop,
        ))
    }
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
        format!("{}/{}_availability", self.topic, HARDWARE_NAME)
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
    ) -> Result<()> {
        for (channel, temperature) in temperatures.iter().enumerate() {
            let topic = format!("{}/CH{channel}", self.topic);
            self.client
                .publish(
                    topic,
                    temperature.to_string(),
                    PublishOptions::new(self.qos).retained(),
                )
                .await
                .with_context(|| format!("Failed to publish temperature for channel {channel}"))?;
        }
        Ok(())
    }
}
