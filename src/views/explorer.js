// API Explorer: send one read-only request to a vCenter and read the raw
// response.
//
// It exists for the first ground rule in CLAUDE.md: look at what vCenter
// actually returns before writing a parser for it. The backend decides what
// may be sent (`explorer.rs`): REST GET under /api/ and /rest/, property reads,
// and a fixed list of read-only SOAP operations. This file only builds the
// request and shows the answer. Responses are vCenter's free text, so they go
// into the page with textContent, never as markup.

import { card, make } from "../ui.js";

const MODES = [
  { id: "rest", label: "REST GET" },
  { id: "properties", label: "Properties" },
  { id: "soap", label: "SOAP operation" },
];

const REST_EXAMPLES = [
  "/api/vcenter/host",
  "/api/vcenter/vm",
  "/api/vcenter/cluster",
  "/api/vcenter/datastore",
  "/api/vcenter/network",
  "/api/appliance/system/version",
];

/** Types offered in the Properties form. Any type name can be typed. */
const OBJECT_TYPES = [
  "VirtualMachine",
  "HostSystem",
  "ClusterComputeResource",
  "Datastore",
  "ResourcePool",
  "Network",
  "DistributedVirtualPortgroup",
  "DistributedVirtualSwitch",
  "Folder",
  "Datacenter",
  "PerformanceManager",
  "LicenseManager",
];

/** Must match `explorer::READ_ONLY_OPERATIONS`; the backend is what enforces it. */
const READ_ONLY = [
  "RetrieveServiceContent",
  "RetrievePropertiesEx",
  "ContinueRetrievePropertiesEx",
  "CurrentTime",
  "QueryPerf",
  "QueryPerfCounter",
  "QueryPerfCounterByLevel",
  "QueryAvailablePerfMetric",
  "QueryPerfProviderSummary",
];

const SOAP_TEMPLATES = [
  {
    label: "Service content",
    body: `<vim25:RetrieveServiceContent>
  <vim25:_this type="ServiceInstance">ServiceInstance</vim25:_this>
</vim25:RetrieveServiceContent>`,
  },
  {
    label: "Server time",
    body: `<vim25:CurrentTime>
  <vim25:_this type="ServiceInstance">ServiceInstance</vim25:_this>
</vim25:CurrentTime>`,
  },
  {
    label: "Performance counters, level 1",
    body: `<vim25:QueryPerfCounterByLevel>
  <vim25:_this type="PerformanceManager">PerfMgr</vim25:_this>
  <vim25:level>1</vim25:level>
</vim25:QueryPerfCounterByLevel>`,
  },
  {
    label: "Newest sample for one host",
    body: `<vim25:QueryPerf>
  <vim25:_this type="PerformanceManager">PerfMgr</vim25:_this>
  <vim25:querySpec>
    <vim25:entity type="HostSystem">host-12</vim25:entity>
    <vim25:maxSample>1</vim25:maxSample>
    <vim25:intervalId>20</vim25:intervalId>
  </vim25:querySpec>
</vim25:QueryPerf>`,
  },
];

/**
 * What the form holds, kept across visits so leaving the view does not throw
 * away a half-written request or the last answer.
 */
const state = {
  mode: "rest",
  server: null,
  path: REST_EXAMPLES[0],
  objectType: "HostSystem",
  paths: "name, runtime.connectionState, summary.hardware.numCpuCores",
  moref: "",
  maxObjects: 25,
  soap: SOAP_TEMPLATES[0].body,
  response: null,
  error: null,
  busy: false,
};

/** One line for the status bar. */
export function describe() {
  return "Read-only: REST GET, property reads and read-only SOAP operations";
}

/**
 * @param {HTMLElement} container
 * @param {{servers: string[], server: string|null, invoke: Function}} options
 *   `server` is the vCenter chosen in the sidebar, or null for all of them.
 */
export function renderExplorer(container, options) {
  const { servers } = options;
  if (!state.server || !servers.includes(state.server)) {
    state.server = options.server ?? servers[0] ?? null;
  }
  // A scope chosen in the sidebar since the last visit wins.
  if (options.server) state.server = options.server;

  container.replaceChildren();
  const wrap = make("div", "explorer");
  const request = card("Request");
  const response = make("div", "explorer-response");
  wrap.append(request, response);
  container.append(wrap);

  const send = async () => {
    if (state.busy || !state.server) return;
    state.busy = true;
    state.error = null;
    drawResponse(response);
    try {
      state.response = await options.invoke("explore", { server: state.server, request: buildRequest() });
    } catch (e) {
      state.response = null;
      state.error = String(e);
    } finally {
      state.busy = false;
      drawResponse(response);
    }
  };

  drawRequest(request, servers, send);
  drawResponse(response);
}

function buildRequest() {
  if (state.mode === "rest") return { kind: "rest", path: state.path };
  if (state.mode === "soap") return { kind: "soap", body: state.soap };
  const max = Number.parseInt(state.maxObjects, 10);
  return {
    kind: "properties",
    object_type: state.objectType,
    paths: state.paths.split(/[\s,]+/).filter(Boolean),
    moref: state.moref.trim() || null,
    max_objects: Number.isFinite(max) ? max : null,
  };
}

// ---- request ----

function drawRequest(box, servers, send) {
  box.replaceChildren(make("p", "card-title", "Request"));

  const head = make("div", "explorer-head");
  const modes = make("div", "segmented");
  modes.setAttribute("role", "tablist");
  for (const m of MODES) {
    const b = make("button", "", m.label);
    b.type = "button";
    b.setAttribute("role", "tab");
    b.setAttribute("aria-selected", String(state.mode === m.id));
    b.addEventListener("click", () => {
      state.mode = m.id;
      drawRequest(box, servers, send);
    });
    modes.append(b);
  }
  head.append(modes);

  if (servers.length > 1) {
    const pick = make("select");
    pick.setAttribute("aria-label", "vCenter to ask");
    for (const s of servers) {
      const o = make("option", "", s);
      o.value = s;
      o.selected = s === state.server;
      pick.append(o);
    }
    pick.addEventListener("change", () => (state.server = pick.value));
    head.append(pick);
  } else if (servers.length === 1) {
    head.append(make("span", "explorer-server", servers[0]));
  }
  box.append(head);

  const form = make("div", "explorer-form");
  const sendButton = make("button", "primary", "Send");
  sendButton.type = "button";
  sendButton.addEventListener("click", send);
  sendButton.disabled = !state.server;

  // Cmd or Ctrl + Enter sends from any field.
  form.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      send();
    } else if (e.key === "Enter" && e.target.tagName === "INPUT") {
      e.preventDefault();
      send();
    }
  });

  if (state.mode === "rest") {
    const row = make("div", "explorer-row");
    const method = make("span", "explorer-method", "GET");
    const path = textInput(state.path, "/api/vcenter/host", (v) => (state.path = v));
    path.classList.add("mono", "grow");
    path.setAttribute("aria-label", "REST path");
    row.append(method, path, sendButton);
    const chips = make("div", "chips");
    for (const ex of REST_EXAMPLES) {
      const chip = make("button", "chip", ex);
      chip.type = "button";
      chip.addEventListener("click", () => {
        state.path = ex;
        path.value = ex;
        path.focus();
      });
      chips.append(chip);
    }
    form.append(row, chips, make("p", "explorer-hint", "GET only, to a path under /api/ or /rest/ on the vCenter above."));
  } else if (state.mode === "properties") {
    const grid = make("div", "explorer-grid");
    const type = textInput(state.objectType, "HostSystem", (v) => (state.objectType = v));
    const list = make("datalist");
    list.id = "explorer-types";
    for (const t of OBJECT_TYPES) {
      const o = make("option");
      o.value = t;
      list.append(o);
    }
    type.setAttribute("list", list.id);
    const paths = textInput(state.paths, "name, runtime.powerState", (v) => (state.paths = v));
    paths.classList.add("mono");
    const moref = textInput(state.moref, "every object of the type", (v) => (state.moref = v));
    moref.classList.add("mono");
    const max = make("input");
    max.type = "number";
    max.min = "1";
    max.max = "500";
    max.value = String(state.maxObjects);
    max.addEventListener("input", () => (state.maxObjects = max.value));
    grid.append(
      field("Type", type),
      field("Properties", paths, "grow"),
      field("Moref", moref),
      field("Max objects", max),
    );
    const row = make("div", "explorer-row end");
    row.append(sendButton);
    form.append(
      grid,
      list,
      row,
      make(
        "p",
        "explorer-hint",
        "Leave Properties empty and give a moref to read every property of that one object. Array members come back named after their type, not the property.",
      ),
    );
  } else {
    const top = make("div", "explorer-row");
    const templates = make("select");
    templates.setAttribute("aria-label", "Start from a template");
    const first = make("option", "", "Start from a template");
    first.value = "";
    templates.append(first);
    SOAP_TEMPLATES.forEach((t, i) => {
      const o = make("option", "", t.label);
      o.value = String(i);
      templates.append(o);
    });
    const area = make("textarea", "mono");
    area.value = state.soap;
    area.rows = 9;
    area.spellcheck = false;
    area.setAttribute("aria-label", "SOAP operation");
    area.addEventListener("input", () => (state.soap = area.value));
    templates.addEventListener("change", () => {
      if (templates.value === "") return;
      state.soap = SOAP_TEMPLATES[Number(templates.value)].body;
      area.value = state.soap;
      templates.value = "";
    });
    top.append(templates, make("span", "spacer"), sendButton);
    form.append(
      top,
      area,
      make("p", "explorer-hint", `One operation, without the envelope. Read-only operations only: ${READ_ONLY.join(", ")}.`),
    );
  }
  box.append(form);
}

function textInput(value, placeholder, onInput) {
  const input = make("input");
  input.type = "text";
  input.value = value;
  input.placeholder = placeholder;
  input.spellcheck = false;
  input.autocomplete = "off";
  input.addEventListener("input", () => onInput(input.value));
  return input;
}

function field(label, control, extra = "") {
  const wrap = make("label", `explorer-field ${extra}`.trim());
  wrap.append(make("span", "", label), control);
  return wrap;
}

// ---- response ----

function kib(bytes) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(2)} MB`;
}

function drawResponse(box) {
  box.replaceChildren();
  if (state.busy) {
    box.append(card("Response", make("p", "explorer-hint", "Waiting for vCenter…")));
    return;
  }
  if (state.error) {
    const c = card("Response");
    c.append(make("p", "explorer-error", state.error));
    box.append(c);
    return;
  }
  const r = state.response;
  if (!r) {
    box.append(card("Response", make("p", "explorer-hint", "Send a request to see vCenter's answer here, as it was received.")));
    return;
  }

  const c = card("Response");
  const meta = make("div", "explorer-meta");
  const ok = r.status >= 200 && r.status < 300;
  meta.append(
    make("span", `pill ${ok ? "ok" : "crit"}`, `HTTP ${r.status}`),
    make("span", "", `${r.elapsed_ms} ms`),
    make("span", "", kib(r.bytes)),
    make("span", "", r.server),
    make("span", "spacer"),
  );
  const copy = make("button", "ghost small", "Copy");
  copy.type = "button";
  copy.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(r.body);
      copy.textContent = "Copied";
    } catch {
      copy.textContent = "Copy failed";
    }
    setTimeout(() => (copy.textContent = "Copy"), 1500);
  });
  meta.append(copy);
  c.append(meta);

  const sent = make("details", "explorer-sent");
  sent.append(make("summary", "", "Request sent"), make("pre", "code", r.request));
  c.append(sent);

  if (r.truncated) {
    c.append(make("p", "explorer-hint", `Cut at 2 MB of ${kib(r.bytes)}. Ask for fewer objects or properties to see it all.`));
  }
  c.append(make("pre", `code body ${r.format}`, r.body));
  box.append(c);
}
