// Backend API. Inside Tauri, calls go to the Rust commands in src-tauri/src/lib.rs.
// In a plain browser (`npm run dev`), a mock implementation is used so the UI
// can be developed without building any Rust.
import { invoke, isTauri } from "@tauri-apps/api/core";

/**
 * can2modbus.v1.Heartbeat from proto/can2modbus.proto, as serialized by
 * the backend (camelCase, plus the `kind` tag).
 */
export interface Can2ModbusHeartbeat {
  kind: "can2modbus";
  serviceName: string;
  serialNumber: number;
  sequenceNumber: number;
  /** Empty while the service's Modbus server is not running. */
  modbusAddr: string;
  canInterface: string;
  modbusBind: string;
  dbc: string;
}

/**
 * Mirrors the `Heartbeat` enum in src-tauri/src/service.rs.
 * Add new heartbeat types to this union.
 */
export type Heartbeat = Can2ModbusHeartbeat;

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
}

export interface Api {
  version(): Promise<string>;
  listServices(): Promise<Service[]>;
  listenerStatus(): Promise<ListenerStatus[]>;
}

const tauriApi: Api = {
  version: () => invoke<string>("version"),
  listServices: () => invoke<Service[]>("list_services"),
  listenerStatus: () => invoke<ListenerStatus[]>("listener_status"),
};

const mockStart = Date.now();

const mockApi: Api = {
  async version() {
    return "0.0.0-mock";
  },
  async listServices() {
    const now = Date.now();
    const ticks = Math.floor((now - mockStart) / 1000);
    return [
      {
        id: "can2modbus/fe80::a00:27ff:fe4e:66a1/can2modbus/1001",
        serviceName: "can2modbus",
        instanceId: "1001",
        sourceAddr: "[fe80::a00:27ff:fe4e:66a1%2]:50211",
        firstSeenMs: mockStart,
        lastSeenMs: now - 400,
        heartbeatCount: ticks + 1,
        missedCount: 0,
        heartbeat: {
          kind: "can2modbus",
          serviceName: "can2modbus",
          serialNumber: 1001,
          sequenceNumber: 4211 + ticks,
          modbusAddr: "0.0.0.0:502",
          canInterface: "can0",
          modbusBind: "0.0.0.0:502",
          dbc: "SimpBMS.dbc",
        },
      },
      {
        id: "can2modbus/fe80::a00:27ff:fe4e:66b2/inverter-sim/1002",
        serviceName: "inverter-sim",
        instanceId: "1002",
        sourceAddr: "[fe80::a00:27ff:fe4e:66b2%2]:41877",
        firstSeenMs: mockStart,
        lastSeenMs: now - 2600,
        heartbeatCount: ticks + 1,
        missedCount: 3,
        heartbeat: {
          kind: "can2modbus",
          serviceName: "inverter-sim",
          serialNumber: 1002,
          sequenceNumber: 87 + ticks,
          modbusAddr: "",
          canInterface: "sim",
          modbusBind: "0.0.0.0:1502",
          dbc: "DTI_HV500.dbc",
        },
      },
    ];
  },
  async listenerStatus() {
    const ticks = Math.floor((Date.now() - mockStart) / 1000);
    return [
      {
        name: "can2modbus",
        endpoint: "[ff02::eedc:1]:61148",
        listening: true,
        error: null,
        interfaces: ["eth0 (#2)"],
        packets: 2 * (ticks + 1),
        decodeErrors: 0,
      },
    ];
  },
};

export const inTauri = isTauri();
export const api: Api = inTauri ? tauriApi : mockApi;
