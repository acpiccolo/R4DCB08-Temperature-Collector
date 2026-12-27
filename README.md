[![CI](https://github.com/acpiccolo/R4DCB08-Temperature-Collector/actions/workflows/check.yml/badge.svg)](https://github.com/acpiccolo/R4DCB08-Temperature-Collector/actions/workflows/check.yml)
[![dependency status](https://deps.rs/repo/github/acpiccolo/R4DCB08-Temperature-Collector/status.svg)](https://deps.rs/repo/github/acpiccolo/R4DCB08-Temperature-Collector)
[![CI](https://img.shields.io/badge/License-MIT-blue.svg)](https://github.com/acpiccolo/R4DCB08-Temperature-Collector/blob/main/LICENSE-MIT)
[![CI](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](https://github.com/acpiccolo/R4DCB08-Temperature-Collector/blob/main/LICENSE-APACHE)
[![CI](https://img.shields.io/badge/Conventional%20Commits-1.0.0-yellow.svg)](https://conventionalcommits.org)

# R4DCB08 Modbus Library and Tool

This Rust project enables communication with an **R4DCB08 temperature collector** using **Modbus RTU/TCP** from the command line.

The `tempcol` CLI uses Tokio's asynchronous Modbus clients for TCP and serial/RTU operations. The library keeps synchronous clients available as optional features for existing blocking applications.

## Table of Contents
- [Hardware Requirements](#hardware-requirements)
- [Technical Documentation](#technical-documentation)
- [Technical Specifications](#technical-specifications)
- [Installation & Compilation](#installation--compilation)
- [Configuration](#configuration)
- [Command-Line Usage](#command-line-usage)
- [Operating-System Service](#operating-system-service)
- [Library Usage](#library-usage)
- [Cargo Features](#cargo-features)
- [License](#license)

## Hardware Requirements
To use this tool, you need:
- One or more **R4DCB08 Temperature Collectors**.
- Up to **8 DS18B20** Temperature Sensors.
- A **USB-to-RS485 converter** (for RTU mode).

![R4DCB08 Temperature Collector](/images/r4dcb08.png)

## Technical Documentation
For more detailed information, please refer to the official datasheets available in the [`docs/`](./docs/) directory:
- [`R4DCB08_description.pdf`](./docs/R4DCB08_description.pdf)
- [`R4DCB08_modbus_rtu_protocol.pdf`](./docs/R4DCB08_modbus_rtu_protocol.pdf)

## Technical Specifications
| Feature | Details |
|---------|---------|
| **Operating Voltage** | 6-24V DC |
| **Operating Current** | 8-13mA (depends on connected DS18B20 sensors) |
| **Temperature Range** | -55°C to +125°C |
| **Accuracy** | ±0.5°C from -10°C to +85°C |
| **Baud Rates** | 1200, 2400, 4800, 9600 (default), 19200 |
| **Data Format** | N, 8, 1 (No parity, 8 data bits, 1 stop bit) |
| **Communication Protocol** | Modbus RTU/TCP |

## Installation & Compilation

### Prerequisites
Ensure you have the following dependencies installed before proceeding:
- **Rust and Cargo**: Install via [rustup](https://rustup.rs/)
- **Git**: To clone the repository

### Building from Source
1. **Clone the repository**:
   ```sh
   git clone https://github.com/acpiccolo/R4DCB08-Temperature-Collector.git
   cd R4DCB08-Temperature-Collector
   ```
2. **Compile the project**:
   ```sh
   cargo build --release
   ```
   The compiled binary will be available at:
   ```sh
   target/release/tempcol
   ```
3. **(Optional) Install the binary system-wide**:
   ```sh
   cargo install --path .
   ```
   This installs `tempcol` to `$HOME/.cargo/bin`, making it accessible from anywhere.

## Configuration

Configuration is provided by the tracked [`config.yml`](./config.yml) and contains
`connection`, `daemon`, `output`, and `mqtt` sections. Use `--config <PATH>` or
`-c <PATH>` to select another file. CLI options override values in the file.
Invalid configuration is reported as an error. TLS uses Rustls, and the daemon
keeps running if the broker is unavailable.

### config.yml Reference

| Section | Keys | Defaults |
|---|---|---|
| `connection` | `mode`, `timeout`, `delay`, `tcp.address`, `tcp.slave`, `serial.device`, `serial.address`, `serial.baud_rate` | `mode: serial`, `timeout: 200ms`, `delay: 50ms`, `tcp.address: 127.0.0.1:502`, `tcp.slave: 1`, `/dev/ttyUSB0` (Linux) or `COM1` (Windows), `serial.address: 1`, `serial.baud_rate: 9600` |
| `daemon` | `poll_interval` | `5s` (valid range: `1s..=24h`) |
| `output` | `mode`, `format` | `mode: console`, `format: json` |
| `mqtt` | `host`, `port`, `tls`, `username`, `password`, `topic`, `client_id`, `qos`, `keep_alive`, `allow_daemon_control` | `localhost`, `1883`, `false`, none, `r4dcb08/house/temperature`, `r4dcb08-temperature-collector`, `0`, `30s`, `false` |

Supported serial baud rates are 1200, 2400, 4800, 9600, and 19200. Modbus slave
IDs range from 1 to 247. `allow_control` must remain `false` because R4DCB08
device-setting commands are not supported over MQTT.

### Environment Overrides

MQTT settings can be overridden with `MQTT_HOST`, `MQTT_PORT`, `MQTT_TLS`,
`MQTT_USERNAME`, `MQTT_PASSWORD`, `MQTT_TOPIC`, `MQTT_CLIENT_ID`, `MQTT_QOS`,
`MQTT_KEEP_ALIVE`, `MQTT_KEEP_ALIVE_SECS`, and `MQTT_ALLOW_DAEMON_CONTROL`.
`MQTT_KEEP_ALIVE_SECS` remains a backward-compatible seconds-only override.
Services use the saved config file and do not inherit the environment of the
shell that installed them.

## Command-Line Usage

This tool provides a range of commands for device discovery, configuration, and
data acquisition. It loads `config.yml` from the current directory by default.
Running `tempcol` without a connection subcommand starts the daemon using the
configured connection, output mode, and format. To list all available commands
and their options, run `tempcol --help`.

### Connection Methods
You can connect to the temperature collector via Modbus RTU (serial) or TCP.

- **RTU (Serial):**
  ```sh
  tempcol serial --device /dev/ttyUSB0 --address 1 --baud-rate 9600 <COMMAND>
  ```
- **TCP:**
  ```sh
  tempcol tcp --address 192.168.0.222:502 --slave 1 <COMMAND>
  ```

Global options:
- `--config <PATH>`: Path to the configuration file (default: `config.yml`).
- `--timeout <DURATION>`: Modbus I/O timeout (e.g., `500ms`, `1s`; default: `200ms`).
- `--delay <DURATION>`: Minimum delay between Modbus commands (default: `50ms`).
- `--no-json`: Print console output as text.
- `-v`/`-vv`/`-vvv`: Increase log verbosity.

### Available Commands

- **Scan (`scan`):** Detect connected modules on the configured serial bus or TCP endpoint (see below).
- **Query Address (`query-address`):** Find the address of a single connected device.
  ```sh
  tempcol serial query-address
  ```
- **Read Temperatures (`read`):** Read all 8 temperature sensor channels.
  ```sh
  tempcol tcp --address 192.168.0.222:502 read
  ```
- **Read Corrections (`read-correction`):** Show correction values for all channels.
  ```sh
  tempcol serial --address 1 read-correction
  ```
- **Read Baud Rate (`read-baud-rate`):** Display the configured baud rate.
  ```sh
  tempcol serial --address 1 read-baud-rate
  ```
- **Read Auto-Report (`read-automatic-report`):** Show the automatic reporting interval.
  ```sh
  tempcol serial --address 1 read-automatic-report
  ```
- **Read All (`read-all`):** Read all primary device values.
  ```sh
  tempcol serial --address 1 read-all
  ```
- **Set Correction (`set-correction <CHANNEL> <VALUE>`):** Set a calibration offset.
  ```sh
  tempcol serial --address 1 set-correction 0 -1.5
  ```
- **Set Baud Rate (`set-baud-rate <RATE>`):** Change the baud rate (requires power cycle).
  ```sh
  tempcol serial --address 1 set-baud-rate 19200
  ```
- **Set Address (`set-address <ADDRESS>`):** Assign a new Modbus RTU address (1-247).
  ```sh
  tempcol serial --address 1 set-address 2
  ```
- **Set Auto-Report (`set-automatic-report <SECONDS>`):** Configure automatic reporting (0 disables).
  ```sh
  tempcol serial --address 1 set-automatic-report 30
  ```
- **Factory Reset (`factory-reset`):** Restore factory defaults (requires power cycle).
  ```sh
  tempcol serial --address 1 factory-reset
  ```

### Scanning

The scan probes the configured serial bus or TCP endpoint, checking the
configured baud rate and address first, then the broadcast address and the
remaining address range up to `--max-address` (default: 247). Serial scans also
try all supported baud rates. Confirm that only one module is connected, or
use `--force` to skip the prompt:

```sh
tempcol serial scan --device /dev/ttyUSB0
tempcol tcp --address 192.168.0.222:502 scan --max-address 42 --force
```

### Daemon Mode and MQTT

Run continuously to poll for temperatures. Daemon defaults come from `config.yml`
and can be overridden with `--poll-interval`, `--format`, and `--output-mode`.

```sh
tempcol serial --address 1 daemon --poll-interval 5s --output-mode console
tempcol tcp --address 192.168.0.222:502 daemon --output-mode mqtt
```

Use `--format json` or `--format individual` to select JSON or individual
values. `--no-json` selects individual output for console mode. Hardware
reconnection uses exponential backoff capped at 30 seconds.

#### MQTT Topic Contract

The daemon uses the shared MQTT topics:

- `<topic>/daemon_state`: daemon status `online`/`offline`, retained at QoS 1;
  `offline` is also the MQTT Last Will.
- `<topic>/device_state`: device status `online`/`offline`/`unknown`,
  retained at QoS 1.
- `<topic>/daemon_config/poll_interval_secs`: current effective poll interval
  in seconds, retained at QoS 1.
- `<topic>/telemetry`: retained JSON envelope when `format: json` is selected.
- `<topic>/telemetry/<field>`: individual measurement when `format: individual`
  is selected; individual values are not retained.
- `<topic>/command/daemon/`: daemon controls when `allow_daemon_control` is
  enabled.
- `<topic>/command/result`: JSON command result.

The JSON envelope uses the shared `TelemetryEnvelope<T>` type and contains
device-specific readings in `values`:

```json
{
  "device": "r4dcb08",
  "timestamp_unix_ms": 1730000000000,
  "values": {
    "temperatures_c": [21.5, 22.0, -3.5, 0.0, 100.0, 21.4, 21.6, 21.7]
  }
}
```

The public library exposes `R4dcb08Snapshot` for this payload and
`R4dcb08TelemetryEnvelope` for deserializing the complete MQTT envelope.

#### Device-Specific MQTT Behavior

The `values` object contains the eight readings in `temperatures_c`. Individual
mode publishes each channel below `<topic>/telemetry/temperatures_c/`. This
read-only daemon does not support device-setting commands; `allow_control` must
remain `false`. Only shared daemon controls are available.

#### Daemon Control Commands

Daemon control is opt-in with `allow_daemon_control: true` (default: `false`).
When enabled, the daemon subscribes to `<topic>/command/daemon/#`:

- `<topic>/command/daemon/poll_interval_secs/set`: plain integer seconds or
  JSON `{"seconds": 30, "request_id": "poll-1"}`; valid values are 1 second
  through 24 hours.
- `<topic>/command/daemon/read_now`: an empty payload or JSON object such as
  `{"request_id": "read-1"}` requests an immediate read.

Results are published to `<topic>/command/result`; read requests receive
`accepted`, while interval changes receive `applied`. Retained command messages
are ignored.

## Operating-System Service

The shared service manager supports `service install`, `uninstall`, `start`,
`stop`, `status`, and `list`. For example:

```sh
tempcol --config /etc/r4dcb08/config.yml service install --run-as tempcol
tempcol service status
```

Service scope defaults to `system`; system-wide installation requires an
explicit non-root account with `--run-as`. Use `--scope user` for a user
service. Installing a service uses the selected configuration file and its
directory as the service working directory. `tempcol` services launch the
command-line tool with `serial daemon --output-mode mqtt`, so the serial
connection settings in the selected configuration file are used at startup.
`service status` without `--name` lists matching instances.

## Library Usage

This project can also be used as a library in your own Rust applications. It provides a high-level, thread-safe `SafeClient` for easy interaction with the R4DCB08 module, available in both synchronous and asynchronous versions.

### Quick Start: Synchronous Client

Here's a quick example of how to use the synchronous `SafeClient` to read temperatures over a TCP connection.

#### Dependencies

First, add the required dependencies to your project:
```sh
cargo add R4DCB08@0.4 --no-default-features --features "tokio-tcp-sync,safe-client-sync,serde"
cargo add tokio-modbus@0.16
cargo add tokio@1 --features full
```

#### Example Usage

```rust
use r4dcb08_lib::{
    protocol::Address,
    tokio_sync_safe_client::SafeClient,
};
use tokio_modbus::client::sync::tcp;
use tokio_modbus::Slave;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Connect to the device and create a stateful, safe client
    let socket_addr = "192.168.1.100:502".parse()?;
    let ctx = tcp::connect_slave(socket_addr, Slave(*Address::default()))?;
    let mut client = SafeClient::new(ctx);

    // Use the client to interact with the device
    let temperatures = client.read_temperatures()?;

    println!("Successfully read temperatures. Current values: {}", temperatures);

    Ok(())
}
```

### Quick Start: Asynchronous Client

```rust
use r4dcb08_lib::{
    protocol::Address,
    tokio_async_safe_client::SafeClient,
};
use tokio_modbus::client::tcp;
use tokio_modbus::Slave;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let socket_addr = "192.168.1.100:502".parse()?;
    let ctx = tcp::connect_slave(socket_addr, Slave(*Address::default())).await?;
    let client = SafeClient::new(ctx);

    let temperatures = client.read_temperatures().await?;
    println!("Successfully read temperatures. Current values: {}", temperatures);

    Ok(())
}
```

For more advanced use cases, the library also provides low-level, stateless functions in the `r4dcb08_lib::tokio_sync` and `r4dcb08_lib::tokio_async` modules.

## Cargo Features

This crate uses a feature-based system to minimize dependencies. When using it as a library, you should disable default features and select only the components you need.

- **`default`**: Enables `bin-dependencies`, intended for compiling the `tempcol` command-line tool.

### Client Features
- **`tokio-rtu-sync`**: Synchronous (blocking) RTU client.
- **`tokio-tcp-sync`**: Synchronous (blocking) TCP client.
- **`tokio-rtu`**: Asynchronous (non-blocking) RTU client.
- **`tokio-tcp`**: Asynchronous (non-blocking) TCP client.

### High-Level Wrappers
- **`safe-client-sync`**: A thread-safe, stateful wrapper for synchronous clients.
- **`safe-client-async`**: A thread-safe, stateful wrapper for asynchronous clients.

### Utility Features
- **`serde`**: Implements `serde::Serialize` and `serde::Deserialize` for protocol structs.
- **`telemetry`**: Exposes the public `telemetry` module with MQTT payload types without daemon dependencies.
- **`bin-dependencies`**: All features required to build the `tempcol` binary.

## License
Licensed under either of:
* **Apache License, Version 2.0** ([LICENSE-APACHE](LICENSE-APACHE) or [Apache](http://www.apache.org/licenses/LICENSE-2.0))
* **MIT License** ([LICENSE-MIT](LICENSE-MIT) or [MIT](http://opensource.org/licenses/MIT))

at your option.
