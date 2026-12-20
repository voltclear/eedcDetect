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

/** One-line summary for the table. Add a case for every new heartbeat type. */
function detailsOf(hb: Heartbeat): string {
  switch (hb.kind) {
    case "eedclogger":
      return [
        `${hb.ipAddress || "no address"}${hb.interface ? ` (${hb.interface})` : ""}`,
        [hb.description, hb.location].filter(Boolean).join(" @ "),
        hb.version && `v${hb.version}`,
      ]
        .filter(Boolean)
        .join(" · ");
  }
}

/** Extra derived values shown in the expanded view, per heartbeat type. */
function derivedOf(hb: Heartbeat, s: Service): [string, string][] {
  switch (hb.kind) {
    case "eedclogger":
      return [["Web UI (Open)", s.webUiUrl ?? "none"]];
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

/** Opens the service's web UI (eedcLogger: its login page) in the browser. */
function openButton(s: Service): HTMLButtonElement {
  const button = el("button", {
    type: "button",
    className: "open",
    disabled: !s.webUiUrl,
    title: s.webUiUrl ? `Open ${s.webUiUrl} in the browser to log in` : "No web UI",
  }, "Open");
  button.addEventListener("click", async (e) => {
    e.stopPropagation(); // not a click on the row (expand)
    try {
      await api.openWebUi(s);
    } catch (err) {
      count.textContent = `Open: ${err instanceof Error ? err.message : String(err)}`;
    }
  });
  return button;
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
    el("td", {}, detailsOf(s.heartbeat)),
    el("td", {}, s.missedCount ? `${s.heartbeatCount} (${s.missedCount} missed)` : String(s.heartbeatCount)),
    el("td", {}, ago(s.lastSeenMs)),
    el("td", {}, openButton(s)),
  );
  tr.addEventListener("click", () => {
    if (!expanded.delete(s.id)) expanded.add(s.id);
    renderServices(lastServices);
  });
  if (!open) return [tr];
  const detail = el("tr", { className: "detail" }, el("td", { colSpan: 9 }, fieldList(s)));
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
          (l.ignored ? ` · ${l.ignored} from other services` : "") +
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
