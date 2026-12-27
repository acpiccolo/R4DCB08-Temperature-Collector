use crate::protocol::Temperatures;
use device_daemon_core::TelemetryEnvelope;

pub const DEVICE_TYPE: &str = "r4dcb08";

/// Complete MQTT telemetry envelope containing an R4DCB08 snapshot.
pub type R4dcb08TelemetryEnvelope = TelemetryEnvelope<R4dcb08Snapshot>;

/// Device-specific payload published in `TelemetryEnvelope::values`.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct R4dcb08Snapshot {
    pub temperatures_c: Temperatures,
}

impl From<Temperatures> for R4dcb08Snapshot {
    fn from(temperatures: Temperatures) -> Self {
        Self {
            temperatures_c: temperatures,
        }
    }
}

#[cfg(all(test, feature = "serde"))]
mod tests {
    use super::*;

    #[test]
    fn deserializes_r4dcb08_payload_in_shared_envelope() {
        let payload = r#"{
            "device":"r4dcb08",
            "timestamp_unix_ms":1730000000000,
            "values":{
                "temperatures_c":[21.5,22.0,-3.5,0.0,100.0,21.4,21.6,21.7]
            }
        }"#;

        let envelope: R4dcb08TelemetryEnvelope = serde_json::from_str(payload).unwrap();
        assert_eq!(envelope.device, DEVICE_TYPE);
        assert_eq!(envelope.timestamp_unix_ms, 1_730_000_000_000);
        let temperatures = envelope.values.temperatures_c.as_array();
        assert_eq!(*temperatures[0], 21.5);
        assert_eq!(*temperatures[2], -3.5);
        assert_eq!(temperatures.len(), 8);
    }
}
