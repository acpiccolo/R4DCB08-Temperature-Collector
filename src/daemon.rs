use anyhow::{Context, Result};
use log::{debug, error, info, warn};
use r4dcb08_lib::tokio_async_safe_client::SafeClient;
use rumqttc::{Event, Incoming};
use std::time::Duration;

use crate::{commandline, mqtt};

const MAX_RECONNECT_DELAY: Duration = Duration::from_secs(30);

pub async fn run(
    connection: &commandline::CliConnection,
    output: commandline::DaemonOutput,
    interval: Duration,
    timeout: Duration,
) -> Result<()> {
    anyhow::ensure!(
        !interval.is_zero(),
        "Polling interval must be greater than zero"
    );
    info!("Starting daemon mode: output={output:?}, interval={interval:?}");

    let (publisher, mqtt_task) = if let commandline::DaemonOutput::Mqtt { mqtt_config } = &output {
        let config = mqtt::MqttConfig::load(mqtt_config)
            .await
            .with_context(|| format!("Failed to open MQTT config file at '{mqtt_config}'"))?;
        info!("Successfully loaded MQTT config: {config:?}");
        let (publisher, mut event_loop) = config
            .create_client()
            .context("Failed to create MQTT client")?;
        let event_publisher = publisher.clone();
        let task = tokio::spawn(async move {
            loop {
                match event_loop.poll().await {
                    Ok(Event::Incoming(Incoming::ConnAck(_))) => {
                        info!("Connected to MQTT broker");
                        if let Err(error) =
                            event_publisher.publish_daemon_availability("online").await
                        {
                            warn!("{error}");
                        }
                        if let Err(error) = event_publisher
                            .publish_hardware_availability("unknown")
                            .await
                        {
                            warn!("{error}");
                        }
                    }
                    Ok(_) => {}
                    Err(error) => {
                        warn!("MQTT connection unavailable: {error}; retrying");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
            }
        });
        (Some(publisher), Some(task))
    } else {
        (None, None)
    };

    let mut client: Option<SafeClient> = None;
    let mut reconnect_delay = Duration::from_secs(1);
    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);

    loop {
        if client.is_none() {
            match crate::connect_context(connection, timeout).await {
                Ok(context) => {
                    client = Some(SafeClient::new(context));
                }
                Err(error) => {
                    error!("Hardware connection failed: {error:#}");
                    if let Some(publisher) = &publisher {
                        if let Err(error) = publisher.publish_hardware_availability("offline").await
                        {
                            warn!("{error}");
                        }
                    }
                    tokio::select! {
                        _ = &mut ctrl_c => break,
                        _ = tokio::time::sleep(reconnect_delay) => {}
                    }
                    reconnect_delay = (reconnect_delay * 2).min(MAX_RECONNECT_DELAY);
                    continue;
                }
            }
        }

        debug!("Daemon: Reading temperatures...");
        let result = tokio::time::timeout(
            timeout,
            client
                .as_ref()
                .expect("client was just connected")
                .read_temperatures(),
        )
        .await;

        match result {
            Ok(Ok(temperatures)) => {
                reconnect_delay = Duration::from_secs(1);
                if let Some(publisher) = &publisher {
                    if let Err(error) = publisher.publish_hardware_availability("online").await {
                        warn!("{error}");
                    }
                    if let Err(error) = publisher.publish_temperatures(&temperatures).await {
                        error!("{error:#}");
                    }
                } else {
                    println!("Temperatures (°C): {temperatures}");
                }
            }
            Ok(Err(error)) => {
                error!("Daemon: Error reading temperatures: {error}");
                client = None;
                if let Some(publisher) = &publisher {
                    if let Err(error) = publisher.publish_hardware_availability("offline").await {
                        warn!("{error}");
                    }
                }
            }
            Err(_) => {
                error!("Daemon: Timed out reading temperatures");
                client = None;
                if let Some(publisher) = &publisher {
                    if let Err(error) = publisher.publish_hardware_availability("offline").await {
                        warn!("{error}");
                    }
                }
            }
        }

        let waiting = if client.is_some() {
            interval
        } else {
            let delay = reconnect_delay;
            reconnect_delay = (reconnect_delay * 2).min(MAX_RECONNECT_DELAY);
            delay
        };
        tokio::select! {
            _ = &mut ctrl_c => break,
            _ = tokio::time::sleep(waiting) => {}
        }
    }

    if let Some(publisher) = publisher {
        if let Err(error) = publisher.publish_daemon_availability("offline").await {
            warn!("{error}");
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
        if let Err(error) = publisher.disconnect().await {
            warn!("Failed to disconnect from MQTT broker cleanly: {error}");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    if let Some(task) = mqtt_task {
        task.abort();
    }

    info!("Daemon stopped cleanly.");
    Ok(())
}
