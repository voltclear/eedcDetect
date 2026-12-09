# eedcDetect

Desktop app (Tauri v2, TypeScript frontend) that finds **EEDC** (Electrical Equipment Data Converter) services on the local network. It finds them by listening for the multicast heartbeat each service sends.

The app joins the heartbeat multicast group on every network interface, decodes each heartbeat with types generated from `proto/*.proto`, and lists the services it hears. Click a row to see every field of its latest heartbeat. In the browser (`npm run dev`) the UI shows fake services instead.

## How detection works

Every running EEDC service sends a heartbeat once per second:

| | |
| --- | --- |
| Transport | UDP, IPv4 multicast |
| Group / port | `239.255.238.220:61148` |
| Payload | protobuf `Heartbeat` message |

Every service type sends its own `Heartbeat` message, but all of them start with `service_name` (field 1), `serial_number` (2) and `sequence_number` (3). The other fields depend on the type:

- can2modbus: `modbus_addr` (empty while the Modbus server is stopped), `can_interface`, `modbus_bind`, `dbc_filename`.
- ModbusRTU2TCP (a Modbus TCP / RTU gateway): `rs485_port`, the RS-485 port of its Modbus RTU master (e.g. `/dev/ttyS1` or `COM4`), `modbus_addr` (empty while its Modbus TCP server is stopped) and `modbus_bind`, like can2modbus.

The types share one group and port and have no type field. eedcDetect tells them apart by `service_name`: `ModbusRTU2TCP` (any case) is decoded as ModbusRTU2TCP, and anything else as can2modbus.

To find a service, connect to its `modbus_addr` (both types). Each service sends a copy of its heartbeat on every network interface, and each copy's `modbus_addr` is that interface's own address, e.g. `192.168.1.20:502` from a DHCP-assigned eth0, even though the server listens on `0.0.0.0:502` (`modbus_bind`). If `modbus_addr` is still `0.0.0.0` / `::` (an interface without a usable address, or an older version of the service), use the heartbeat's source IP with that port.

## Heartbeat types

The `.proto` files in `proto/` are the single source of truth. At build time, `src-tauri/build.rs` turns them into Rust types with prost. It uses protox, a pure-Rust protobuf compiler, so you don't need `protoc` installed. Generated messages are sent to the frontend as camelCase JSON.

Each service type is one variant of the `Heartbeat` enum in `src-tauri/src/service.rs`, sent to the frontend with a `kind` tag. Each multicast group and port to listen on is a `HeartbeatEndpoint` in `ENDPOINTS`.

`src-tauri/src/listener.rs` runs one thread per endpoint. Each thread binds `0.0.0.0:<port>` with address reuse, so it can share the port with `can2modbus --listen`. It joins the group on every interface that has an IPv4 address, checking for new interfaces and addresses every 10 s, then decodes datagrams into `ServiceRegistry`. The registry tracks each instance by kind, source IP, service name and instance id. It counts heartbeats and missed sequence numbers, and drops services that go quiet for 5 s.

To add a new heartbeat type:

1. Drop its `.proto` into `proto/` and add its package module to `src-tauri/src/proto.rs`.
2. In `service.rs`, add a `Heartbeat` variant wrapping the generated message, fill in the `match` arms the compiler points to, and add a `HeartbeatEndpoint` to `ENDPOINTS`. If it uses the shared `239.255.238.220:61148`, add it to `decode_eedc` instead, matched by `service_name`.
3. In `src/api.ts`, add the matching interface to the `Heartbeat` union.
4. In `src/main.ts`, add cases to `detailsOf` and `derivedOf`. The expanded view already lists every field without changes.

## Known EEDC services

- **ModbusRTU2TCP**: <https://github.com/voltclear/ModbusRTU2TCP>. A Modbus TCP to Modbus RTU (RS-485) gateway. Its heartbeat schema is copied here as `proto/modbusrtu2tcp.proto`. To test, run `modbus-rtu2tcp run` (or its desktop app) on the same network segment.
- **can2modbus**: <https://github.com/voltclear/can2modbus>. A CAN-to-Modbus TCP bridge (SocketCAN/SLCAN, DBC-based register map, default Modbus port 502). Its heartbeat schema is copied here as `proto/can2modbus.proto`. To test eedcDetect, run `can2modbus --can-interface sim` (no CAN hardware needed) on a machine on the same network segment.

## Layout

```
proto/                     heartbeat .proto files (source of truth)
src-tauri/                 Rust / Tauri app
  build.rs                 generates Rust types from proto/*.proto
  src/lib.rs               Tauri commands (`version`, `list_services`, `listener_status`)
  src/proto.rs             includes the generated protobuf types
  src/service.rs           Heartbeat enum, endpoints, service registry
  src/listener.rs          IPv4 multicast listener threads
src/                       TypeScript frontend
  api.ts                   Tauri bridge + browser mock
  main.ts                  service table UI
```

The minimum Rust version is **1.89**, set by `rust-version` in the root `Cargo.toml`. Resolver 3 uses it to pick dependency versions that build on 1.89. Build with `cargo +1.89.0 ...` to check you stay compatible.
Keep `@tauri-apps/api` / `@tauri-apps/cli` on the same minor version as the `tauri` crate in `Cargo.lock` (currently 2.11).

## Commands

| Task | Command |
| --- | --- |
| Frontend only, in a browser (mock data, no Rust) | `npm run dev` → http://localhost:1420 |
| Desktop app with hot reload | `npm run tauri dev` |
| Desktop app release bundle | `npm run tauri build` |
| Test / lint Rust | `cargo test` / `cargo clippy --all-targets` |
| Also test real multicast (needs a multicast-capable interface) | `cargo test -- --include-ignored` |

## Adding a backend feature

1. Implement it in `src-tauri/src/` and expose it as a `#[tauri::command]` in `lib.rs`.
2. Add it to the `Api` interface in `src/api.ts` with both a Tauri and a mock implementation.

## Linux prerequisites for Tauri

`libwebkit2gtk-4.1-dev`, `build-essential`, `libssl-dev`, `libayatana-appindicator3-dev`, `librsvg2-dev`.
