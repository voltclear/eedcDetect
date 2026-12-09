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
  dbcFilename: string;
}

/**
 * modbustcp2tcp.v1.Heartbeat from proto/modbustcp2tcp.proto, as serialized by
 * the backend (camelCase, plus the `kind` tag).
 */
export interface ModbusTcp2TcpHeartbeat {
  kind: "modbustcp2tcp";
  serviceName: string;
  serialNumber: number;
  sequenceNumber: number;
  /** RS-485 port of its Modbus RTU master, e.g. "/dev/ttyS1" or "COM4". */
  rs485Port: string;
  /**
   * Address its Modbus TCP server listens on, for clients; empty while it
   * isn't listening.
   */
  modbusAddr: string;
  /** Address its Modbus TCP server is configured to listen on, e.g. "eth0:502". */
  modbusBind: string;
}

/**
 * Mirrors the `Heartbeat` enum in src-tauri/src/service.rs.
 * Add new heartbeat types to this union.
 */
export type Heartbeat = Can2ModbusHeartbeat | ModbusTcp2TcpHeartbeat;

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
          dbcFilename: "SimpBMS.dbc",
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
          dbcFilename: "DTI_HV500.dbc",
        },
      },
      {
        id: "modbustcp2tcp/fe80::a00:27ff:fe4e:66c3/ModbusTCP2TCP/0",
        serviceName: "ModbusTCP2TCP",
        instanceId: "0",
        sourceAddr: "[fe80::a00:27ff:fe4e:66c3%2]:37853",
        firstSeenMs: mockStart,
        lastSeenMs: now - 700,
        heartbeatCount: ticks + 1,
        missedCount: 0,
        heartbeat: {
          kind: "modbustcp2tcp",
          serviceName: "ModbusTCP2TCP",
          serialNumber: 0,
          sequenceNumber: 12 + ticks,
          rs485Port: "/dev/ttyUSB0",
          modbusAddr: "0.0.0.0:502",
          modbusBind: "0.0.0.0:502",
        },
      },
    ];
  },
  async listenerStatus() {
    const ticks = Math.floor((Date.now() - mockStart) / 1000);
    return [
      {
        name: "eedc",
        endpoint: "[ff02::eedc:1]:61148",
        listening: true,
        error: null,
        interfaces: ["eth0 (#2)"],
        packets: 3 * (ticks + 1),
        decodeErrors: 0,
      },
    ];
  },
};

export const inTauri = isTauri();
export const api: Api = inTauri ? tauriApi : mockApi;
