import "./styles.css";
import { api, inTauri, type Heartbeat, type ListenerStatus, type Service } from "./api";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

const runtime = $<HTMLSpanElement>("runtime");
const url = $<HTMLElement>("url");
const listeners = $<HTMLDivElement>("listeners");
const tbody = $<HTMLTableSectionElement>("services");
const empty = $<HTMLParagraphElement>("empty");
const count = $<HTMLSpanElement>("count");
const refresh = $<HTMLButtonElement>("refresh");

/** Ids of services whose heartbeat details are expanded (kept across refreshes). */
const expanded = new Set<string>();
let lastServices: Service[] = [];

url.textContent = window.location.href;

api.version().then((v) => {
  runtime.textContent = `${inTauri ? "Tauri" : "Browser (mock)"} · v${v}`;
});

function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  props: Partial<HTMLElementTagNameMap[K]> = {},
  ...children: (string | Node)[]
): HTMLElementTagNameMap[K] {
  const e = Object.assign(document.createElement(tag), props);
  e.append(...children);
  return e;
}

function ago(ms: number): string {
  const s = Math.max(0, Math.round((Date.now() - ms) / 1000));
  return s < 60 ? `${s}s ago` : `${Math.round(s / 60)}m ago`;
}

/** Host part of "host:port": "10.0.0.1" from "10.0.0.1:502", "::" from "[::]:502". */
function hostOf(addr: string): string {
  const v6 = addr.match(/^\[(.+)\]:\d+$/);
  return v6 ? v6[1] : addr.replace(/:\d+$/, "");
}

/**
 * Where a Modbus client should connect, per can2modbus.proto and
 * modbusrtu2tcp.proto: `modbus_addr` itself, which each service fills with
 * the address of the interface the heartbeat was sent on (e.g. its DHCP
 * address). Only if it is still unspecified (0.0.0.0 / ::, an interface
 * without a usable address, or an older service) use the heartbeat's
 * source IP with its port.
 */
function modbusEndpoint(modbusAddr: string, sourceAddr: string): string {
  if (!modbusAddr) return "";
  const host = hostOf(modbusAddr);
  const port = modbusAddr.slice(modbusAddr.lastIndexOf(":") + 1);
  if (host !== "0.0.0.0" && host !== "::") return modbusAddr;
  const src = hostOf(sourceAddr);
  return src.includes(":") ? `[${src}]:${port}` : `${src}:${port}`;
}

/** One-line summary for the table. Add a case for every new heartbeat type. */
function detailsOf(hb: Heartbeat, s: Service): string {
  switch (hb.kind) {
    case "can2modbus":
      return [
        `modbus ${modbusEndpoint(hb.modbusAddr, s.sourceAddr) || "stopped"}`,
        `can ${hb.canInterface}`,
        hb.dbcFilename,
      ]
        .filter(Boolean)
        .join(" · ");
    case "modbusrtu2tcp":
      return [
        `modbus ${modbusEndpoint(hb.modbusAddr, s.sourceAddr) || "not listening"}`,
        `rs485 ${hb.rs485Port || "—"}`,
      ].join(" · ");
  }
}

/** Extra derived values shown in the expanded view, per heartbeat type. */
function derivedOf(hb: Heartbeat, s: Service): [string, string][] {
  switch (hb.kind) {
    case "can2modbus":
      return [["Modbus endpoint", modbusEndpoint(hb.modbusAddr, s.sourceAddr) || "not running"]];
    case "modbusrtu2tcp":
      return [
        ["Modbus endpoint", modbusEndpoint(hb.modbusAddr, s.sourceAddr) || "not listening"],
        ["RS-485 port", hb.rs485Port || "—"],
      ];
  }
}

/** "serialNumber" -> "serial_number" (the field name in the .proto file). */
const protoName = (key: string) => key.replace(/[A-Z]/g, (c) => `_${c.toLowerCase()}`);

function fieldList(s: Service): HTMLDListElement {
  const dl = el("dl", { className: "fields" });
  const section = (title: string) => dl.append(el("dt", { className: "section" }, title));
  const field = (name: string, value: unknown) => {
    const text = value === "" || value === null || value === undefined ? "" : String(value);
    dl.append(
      el("dt", {}, name),
      text ? el("dd", {}, text) : el("dd", { className: "empty-value" }, "(empty)"),
    );
  };

  // Every field of the heartbeat message, generically, so new fields and new
  // heartbeat types show up without UI changes.
  section(`Heartbeat · ${s.heartbeat.kind}`);
  for (const [key, value] of Object.entries(s.heartbeat)) {
    if (key !== "kind") field(protoName(key), value);
  }

  section("Derived");
  for (const [name, value] of derivedOf(s.heartbeat, s)) field(name, value);

  section("Reception");
  field("source", s.sourceAddr);
  field("first seen", new Date(s.firstSeenMs).toLocaleString());
  field("last seen", `${new Date(s.lastSeenMs).toLocaleString()} (${ago(s.lastSeenMs)})`);
  field("heartbeats received", s.heartbeatCount);
  field("heartbeats missed", s.missedCount);
  return dl;
}

function rows(s: Service): HTMLTableRowElement[] {
  const open = expanded.has(s.id);
  const tr = el(
    "tr",
    { className: `service${open ? " open" : ""}`, title: "Show heartbeat contents" },
    el("td", {}, el("span", { className: "chevron" }, "›")),
    el("td", {}, el("span", { className: "kind" }, s.heartbeat.kind)),
    el("td", {}, s.serviceName || "(unnamed)"),
    el("td", {}, s.instanceId),
    el("td", {}, s.sourceAddr),
    el("td", {}, detailsOf(s.heartbeat, s)),
    el("td", {}, s.missedCount ? `${s.heartbeatCount} (${s.missedCount} missed)` : String(s.heartbeatCount)),
    el("td", {}, ago(s.lastSeenMs)),
  );
  tr.addEventListener("click", () => {
    if (!expanded.delete(s.id)) expanded.add(s.id);
    renderServices(lastServices);
  });
  if (!open) return [tr];
  const detail = el("tr", { className: "detail" }, el("td", { colSpan: 8 }, fieldList(s)));
  return [tr, detail];
}

function renderServices(services: Service[]) {
  lastServices = services;
  tbody.replaceChildren(...services.flatMap(rows));
  empty.hidden = services.length > 0;
  count.textContent = `${services.length} found`;
}

function renderListeners(status: ListenerStatus[]) {
  listeners.replaceChildren(
    ...status.map((l) => {
      const ok = l.listening && !l.error;
      const text = ok
        ? `${l.name} ${l.endpoint} on ${l.interfaces.join(", ")} · ${l.packets} packets` +
          (l.decodeErrors ? ` · ${l.decodeErrors} undecodable` : "")
        : `${l.name} ${l.endpoint}: ${l.error ?? "starting…"}`;
      return el("span", { className: `listener ${ok ? "ok" : "err"}` }, text);
    }),
  );
}

async function load() {
  try {
    const [services, status] = await Promise.all([api.listServices(), api.listenerStatus()]);
    renderServices(services);
    renderListeners(status);
  } catch (err) {
    count.textContent = `Error: ${err instanceof Error ? err.message : String(err)}`;
  }
}

refresh.addEventListener("click", load);
load();
setInterval(load, 1000);
