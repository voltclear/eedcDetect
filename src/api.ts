// Backend API. Inside Tauri, calls go to the Rust commands in src-tauri/src/lib.rs.
// In a plain browser (`npm run dev`), a mock implementation is used so the UI
// can be developed without building any Rust.
import { invoke, isTauri } from "@tauri-apps/api/core";

/**
 * eedclogger.v1.Heartbeat from proto/eedclogger.proto, as serialized by the
 * backend (camelCase, plus the `kind` tag).
 */
export interface EedcLoggerHeartbeat {
  kind: "eedclogger";
  serviceName: string;
  serialNumber: number;
  sequenceNumber: number;
  /** IPv4 address of the DHCP port the heartbeat was sent from. */
  ipAddress: string;
  /** That port, e.g. "br-eth1". */
  interface: string;
  /** Web UI at that address, e.g. "http://192.168.1.20:8000/". */
  webUrl: string;
  /** Device serial as provisioned, e.g. "EL-000123"; empty if not provisioned. */
  serial: string;
  version: string;
  description: string;
  location: string;
}

/**
 * Mirrors the `Heartbeat` enum in src-tauri/src/service.rs.
 * Add new heartbeat types to this union.
 */
export type Heartbeat = EedcLoggerHeartbeat;

/** Mirrors `Service` in src-tauri/src/service.rs. */
export interface Service {
  id: string;
  /** Common to every heartbeat type; filled in by the backend. */
  serviceName: string;
  /** Instance identifier (e.g. serial number); may be empty. */
  instanceId: string;
  sourceAddr: string;
  firstSeenMs: number;
  lastSeenMs: number;
  heartbeatCount: number;
  missedCount: number;
  /** Web UI to open (built and checked by the backend); null if none. */
  webUiUrl: string | null;
  /** No heartbeat within the timeout; still listed, but can't be opened. */
  lost: boolean;
  heartbeat: Heartbeat;
}

/** Mirrors `ListenerStatus` in src-tauri/src/listener.rs. */
export interface ListenerStatus {
  name: string;
  endpoint: string;
  listening: boolean;
  error: string | null;
  interfaces: string[];
  packets: number;
  decodeErrors: number;
  /** Heartbeats of EEDC services eedcDetect doesn't show. */
  ignored: number;
}

export interface Api {
  version(): Promise<string>;
  listServices(): Promise<Service[]>;
  listenerStatus(): Promise<ListenerStatus[]>;
  /** Open the service's web UI in the default browser; returns the URL. */
  openWebUi(service: Service): Promise<string>;
}

const tauriApi: Api = {
  version: () => invoke<string>("version"),
  listServices: () => invoke<Service[]>("list_services"),
  listenerStatus: () => invoke<ListenerStatus[]>("listener_status"),
  openWebUi: (service) => invoke<string>("open_web_ui", { id: service.id }),
};

const mockStart = Date.now();

const mockApi: Api = {
  async version() {
    return "0.0.0-mock";
  },
  async listServices() {
    const now = Date.now();
    const ticks = Math.floor((now - mockStart) / 1000);
    const logger = (
      ip: string,
      serial: string,
      description: string,
      location: string,
      seq: number,
      lastSeenAgoMs: number,
      missedCount = 0,
      lost = false,
    ): Service => ({
      id: `eedclogger/${ip}/eedcLogger/${serial}`,
      serviceName: "eedcLogger",
      instanceId: serial,
      sourceAddr: `${ip}:${40000 + (seq % 1000)}`,
      firstSeenMs: mockStart,
      lastSeenMs: now - lastSeenAgoMs,
      heartbeatCount: ticks + 1,
      missedCount,
      webUiUrl: `http://${ip}:8000/`,
      lost,
      heartbeat: {
        kind: "eedclogger",
        serviceName: "eedcLogger",
        serialNumber: 0,
        sequenceNumber: seq + ticks,
        ipAddress: ip,
        interface: "br-eth1",
        webUrl: `http://${ip}:8000/`,
        serial,
        version: "0.1.0",
        description,
        location,
      },
    });
    return [
      logger("192.168.1.20", "EL-000123", "Inverter 3", "Cabinet B", 4211, 400),
      logger("192.168.1.31", "EL-000124", "", "", 87, 2600, 3),
      logger("192.168.1.42", "EL-000125", "Meter 1", "Roof", 12, 42_000, 0, true),
    ];
  },
  async openWebUi(service) {
    const url = service.webUiUrl ?? "";
    window.open(url, "_blank", "noopener");
    return url;
  },
  async listenerStatus() {
    const ticks = Math.floor((Date.now() - mockStart) / 1000);
    return [
      {
        name: "eedc",
        endpoint: "239.255.238.220:61148",
        listening: true,
        error: null,
        interfaces: ["eth0 (#2, 192.168.1.5)"],
        packets: 3 * (ticks + 1),
        decodeErrors: 0,
        ignored: ticks + 1,
      },
    ];
  },
};

export const inTauri = isTauri();
export const api: Api = inTauri ? tauriApi : mockApi;
