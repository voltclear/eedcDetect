# eedcDetect

Desktop app (Tauri v2, TypeScript frontend) that finds **eedcLogger** devices (EEDC, Electrical Equipment Data Converter) on the local network. It finds them by listening for the heartbeat each eedcLogger broadcasts.

The app listens for heartbeat broadcasts on every network interface, decodes each heartbeat with types generated from `proto/*.proto`, and lists the eedcLoggers it hears. Click a row to see every field of its latest heartbeat. **Open** opens the logger's web UI in the default browser, where you log in. In the browser (`npm run dev`) the UI shows fake devices instead.

## How detection works

eedcLogger sends a heartbeat once per second:

| | |
| --- | --- |
| Transport | UDP, IPv4 broadcast |
| Address / port | the subnet's broadcast address, e.g. `10.1.1.255:61148` |
| Payload | protobuf `eedclogger.v1.Heartbeat` (`proto/eedclogger.proto`) |

It sends one copy out of each network port configured for DHCP (on the device `br-eth1`, the eth1 port), from that port's address. eedcLogger also sends a multicast copy to `239.255.238.220:61148`, which eedcDetect doesn't listen for. A logger running with `EEDC_HEARTBEAT_BROADCAST=0` sends only that copy, so it isn't detected. Fields:

- `service_name` (1, `eedcLogger`), `serial_number` (2) and `sequence_number` (3), the fields every EEDC heartbeat starts with.
- `ip_address`: the port's DHCP address, e.g. `192.168.1.20`, and `interface`, e.g. `br-eth1`.
- `web_url`: the web UI at that address, e.g. `http://192.168.1.20:8000/`.
- `serial` (as provisioned, e.g. `EL-000123`), `version`, `description`, `location`.

eedcDetect detects eedcLogger only. Other EEDC services can use the same port; eedcDetect tells them apart by `service_name` and ignores everything that isn't `eedcLogger` (counted as "from other services" in the listener line).

**Open** opens `web_url` only if it is `http(s)://` on the heartbeat's own `ip_address`; otherwise, or if it is missing, `http://<ip_address>:8000/`. If `ip_address` is missing or `0.0.0.0`, the heartbeat's source IP is used. The backend builds and checks the URL (`Service::web_ui_url`), and the frontend only passes the service id to `open_web_ui`, so a heartbeat can't make eedcDetect open anything else. The browser is opened with `tauri-plugin-opener`; under WSL that is the Windows default browser.

One exception, for eedcLogger's test container: Windows can't reach a container's `172.17.x.x` address inside WSL, so the container announces the port Docker publishes, `web_url` `http://localhost:18000/`. A `localhost` / `127.0.0.1` `web_url` is opened as given only if the heartbeat comes from a local Docker bridge (the subnet of this machine's `docker0` or a `br-<id>` Docker network); from anywhere else it gets the rule above.

## Heartbeat types

The `.proto` files in `proto/` are the single source of truth. `proto/eedclogger.proto` is a copy of eedcLogger's `proto/heartbeat.proto`; copy it again when that changes. At build time, `src-tauri/build.rs` turns them into Rust types with prost. It uses protox, a pure-Rust protobuf compiler, so you don't need `protoc` installed. Generated messages are sent to the frontend as camelCase JSON.

Each service type is one variant of the `Heartbeat` enum in `src-tauri/src/service.rs`, sent to the frontend with a `kind` tag. Each UDP port to listen on is a `HeartbeatEndpoint` in `ENDPOINTS`.

`src-tauri/src/listener.rs` runs one thread per endpoint. Each thread binds `0.0.0.0:<port>` with address reuse, so it can share the port with other listeners. It receives broadcasts on every interface, including ones that come up later, joins no multicast group, and decodes datagrams into `ServiceRegistry`. The registry tracks each instance by kind, source IP, service name and instance id (the `serial`, else `serial_number`). It counts heartbeats and missed sequence numbers, and marks devices that go quiet for 5 s as lost: they stay listed, greyed out, with Open disabled, until their next heartbeat.

To add a new heartbeat type:

1. Drop its `.proto` into `proto/` and add its package module to `src-tauri/src/proto.rs`.
2. In `service.rs`, add a `Heartbeat` variant wrapping the generated message and fill in the `match` arms the compiler points to. If it uses the shared port 61148, match it by `service_name` in `decode_eedc`; otherwise add a `HeartbeatEndpoint` to `ENDPOINTS`.
3. In `src/api.ts`, add the matching interface to the `Heartbeat` union.
4. In `src/main.ts`, add cases to `columnsOf` and `derivedOf`. The expanded view already lists every field without changes.

## Known EEDC services

- **eedcLogger** (`../eedcLogger`): the eedc Logger device's web service. Its heartbeat schema is copied here as `proto/eedclogger.proto`. To test, run its test container (`npm run docker:up` in eedcLogger); it sends the heartbeat on the container's `eth0`, which WSL/Linux reaches through `docker0`.

## Layout

```
proto/                     heartbeat .proto files (source of truth)
src-tauri/                 Rust / Tauri app
  build.rs                 generates Rust types from proto/*.proto
  src/lib.rs               Tauri commands (`version`, `list_services`, `listener_status`, `open_web_ui`)
  src/proto.rs             includes the generated protobuf types
  src/service.rs           Heartbeat enum, endpoints, service registry
  src/listener.rs          IPv4 broadcast listener threads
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
| Desktop app with hot reload | `npm run app:dev` |
| Desktop app release bundle | `npm run app:build` |
| Test / lint Rust | `cargo test` / `cargo clippy --all-targets` |
| Also test with real broadcast and multicast traffic (needs a network interface) | `cargo test -- --include-ignored` |

## Adding a backend feature

1. Implement it in `src-tauri/src/` and expose it as a `#[tauri::command]` in `lib.rs`.
2. Add it to the `Api` interface in `src/api.ts` with both a Tauri and a mock implementation.

## Linux prerequisites for Tauri

`libwebkit2gtk-4.1-dev`, `build-essential`, `libssl-dev`, `libayatana-appindicator3-dev`, `librsvg2-dev`.
