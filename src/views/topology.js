// Topology: hosts grouped by cluster on the left, datastores on the right, a
// line for every mount.
//
// The geometry comes from the backend (`report::layout`), the same layout the
// exported HTML report draws, so the two cannot show different diagrams. This
// file only turns it into SVG nodes. Names are set with textContent.

import { card, emptyState, kindClass, make, miniTable, num, plural, size, svg } from "../ui.js";

const KINDS = [
  ["vmfs", "VMFS"],
  ["nfs", "NFS"],
  ["vsan", "vSAN"],
  ["vvol", "vVol"],
  ["other", "Other"],
];

/**
 * @param {HTMLElement} container
 * @param {object} view  `report::TopologyView` as JSON
 * @param {{onPick?: (pick: {kind: string, moref: string, server: string}) => void}} options
 */
export function renderTopology(container, view, options = {}) {
  container.replaceChildren();
  if (!view.servers.length) {
    container.append(emptyState("No topology to show", "No vCenter returned any hosts or datastores."));
    return;
  }
  for (const server of view.servers) container.append(serverSection(server, options));
}

function allHosts(s) {
  return [...s.clusters.flatMap(([, hosts]) => hosts), ...s.standalone_hosts];
}

function serverSection(s, options) {
  const section = make("section", "topo-server");
  const hosts = allHosts(s);
  const capacity = s.datastores.reduce((n, d) => n + (d.capacity_gib ?? 0), 0);
  const free = s.datastores.reduce((n, d) => n + (d.free_gib ?? 0), 0);

  const head = make("div", "topo-head");
  head.append(make("h2", "topo-title", s.server));
  head.append(
    make(
      "p",
      "topo-meta",
      [
        s.datacenters.length ? s.datacenters.join(", ") : "No datacenter",
        plural(s.clusters.length, "cluster", "clusters"),
        plural(hosts.length, "host", "hosts"),
        plural(s.datastores.length, "datastore", "datastores"),
        `${size(capacity)} capacity, ${size(free)} free`,
      ].join(" · "),
    ),
  );
  section.append(head);

  const legend = make("div", "topo-legend");
  for (const [cls, label] of KINDS) {
    const item = make("span");
    item.append(make("i", `swatch ${cls}`), document.createTextNode(label));
    legend.append(item);
  }
  legend.append(make("span", "topo-hint", "Hover to isolate a host or datastore. Click one to see what depends on it."));
  section.append(legend);

  const frame = make("div", "topo-diagram");
  frame.append(diagram(s, options));
  section.append(frame);

  const row = make("div", "panel-row topo-tables");
  row.append(card("Datastores", datastoreTable(s, hosts)), card("Hosts", hostTable(s, hosts)));
  section.append(row);
  return section;
}

function diagram(s, options) {
  const l = s.layout;
  const root = svg("svg", {
    class: "topology",
    viewBox: `0 0 ${Math.round(l.width)} ${Math.round(l.height)}`,
    width: Math.round(l.width),
    role: "img",
    "aria-label": `Host and storage topology of ${s.server}`,
  });
  root.append(
    svg("text", { class: "col-head", x: l.host_x, y: 18 }, "HOSTS"),
    svg("text", { class: "col-head", x: l.ds_x, y: 18 }, "DATASTORES"),
  );

  // Links first, so nodes paint over them.
  const links = svg("g", { class: "links" });
  const linksByHost = new Map();
  const linksByDs = new Map();
  for (const k of l.links) {
    const path = svg("path", { class: `link ${k.kind}`, d: k.path });
    links.append(path);
    if (!linksByHost.has(k.host)) linksByHost.set(k.host, []);
    if (!linksByDs.has(k.datastore)) linksByDs.set(k.datastore, []);
    linksByHost.get(k.host).push({ path, peer: k.datastore });
    linksByDs.get(k.datastore).push({ path, peer: k.host });
  }
  root.append(links);

  const hostNodes = new Map();
  const dsNodes = new Map();

  for (const c of l.clusters) {
    const g = svg("g", { class: "cluster" });
    g.append(
      svg("rect", { x: c.x, y: c.y, width: c.w, height: c.h, rx: 8 }),
      svg("text", { class: "cluster-label", x: c.label_x, y: c.label_y }, c.label),
    );
    root.append(g);
  }

  for (const h of l.hosts) {
    const g = svg("g", { class: `node host ${h.state}`, tabindex: 0 });
    g.append(
      svg("title", {}, `${h.name}\n${h.detail}`),
      svg("rect", { x: h.x, y: h.y, width: h.w, height: h.h, rx: 6 }),
      svg("circle", { class: "dot", cx: h.x + 16, cy: h.y + h.h / 2, r: 4 }),
      svg("text", { class: "node-title", x: h.x + 30, y: h.y + 21 }, clip(h.name, 30)),
      svg("text", { class: "node-sub", x: h.x + 30, y: h.y + 38 }, h.detail),
    );
    hostNodes.set(h.moref, g);
    wire(g, () => focus(root, g, linksByHost.get(h.moref), dsNodes), () => options.onPick?.({ kind: "host", moref: h.moref, server: s.server }));
    root.append(g);
  }

  for (const d of l.datastores) {
    const g = svg("g", { class: `node ds ${d.kind}`, tabindex: 0 });
    const track = d.w - 32;
    g.append(
      svg("title", {}, `${d.name}\n${d.detail}`),
      svg("rect", { x: d.x, y: d.y, width: d.w, height: d.h, rx: 6 }),
      svg("rect", { class: "kind-bar", x: d.x, y: d.y, width: 5, height: d.h }),
      svg("text", { class: "node-title", x: d.x + 16, y: d.y + 20 }, clip(d.name, 32)),
      svg("text", { class: "node-sub", x: d.x + 16, y: d.y + 36 }, d.detail),
      svg("rect", { class: "cap-track", x: d.x + 16, y: d.y + 46, width: track, height: 5, rx: 2.5 }),
      svg("rect", { class: "cap-fill", x: d.x + 16, y: d.y + 46, width: track * d.used_fraction, height: 5, rx: 2.5 }),
    );
    dsNodes.set(d.moref, g);
    wire(g, () => focus(root, g, linksByDs.get(d.moref), hostNodes), () => options.onPick?.({ kind: "datastore", moref: d.moref, server: s.server }));
    root.append(g);
  }

  return root;
}

/** Long names are cut to fit the node; the full name is in its tooltip. */
function clip(text, max) {
  return text.length > max ? `${text.slice(0, max - 1)}…` : text;
}

function wire(node, enter, pick) {
  node.addEventListener("mouseenter", enter);
  node.addEventListener("focus", enter);
  node.addEventListener("mouseleave", () => clear(node.ownerSVGElement));
  node.addEventListener("blur", () => clear(node.ownerSVGElement));
  node.addEventListener("click", pick);
  node.addEventListener("keydown", (e) => {
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      pick();
    }
  });
}

function clear(root) {
  root.classList.remove("focus");
  root.querySelectorAll(".on").forEach((n) => n.classList.remove("on"));
}

function focus(root, node, links = [], peers) {
  clear(root);
  root.classList.add("focus");
  node.classList.add("on");
  for (const { path, peer } of links) {
    path.classList.add("on");
    peers.get(peer)?.classList.add("on");
  }
}

function datastoreTable(s, hosts) {
  const name = new Map(hosts.map((h) => [h.moref, h.name]));
  const rows = s.datastores.map((d) => {
    const used = d.capacity_gib != null && d.free_gib != null ? d.capacity_gib - d.free_gib : null;
    const pct = used != null && d.capacity_gib > 0 ? `${num((used / d.capacity_gib) * 100, 1)}%` : "";
    const mounts = d.mounted_by.map((m) => name.get(m) ?? m).sort();
    return [
      d.name,
      d.kind ?? "",
      size(d.capacity_gib),
      size(used),
      size(d.free_gib),
      pct,
      num(d.vm_count),
      mounts.join(", "),
    ];
  });
  const table = miniTable(
    ["Datastore", "Type", "Capacity", "Used", "Free", "Used %", "VMs", "Mounted by"],
    rows,
    [false, false, true, true, true, true, true, false],
  );
  // The type column carries the legend colour, so the table and the diagram
  // read the same way.
  table.querySelectorAll("tbody tr").forEach((tr, i) => {
    const cell = tr.children[1];
    const kind = s.datastores[i].kind;
    cell.replaceChildren(make("span", `tag ${kindClass(kind)}`, kind ?? "Other"));
  });
  table.classList.add("wrap-last");
  return table;
}

function hostTable(s, hosts) {
  const rows = hosts.map((h) => {
    const mounted = s.datastores.filter((d) => d.mounted_by.includes(h.moref)).length;
    return [
      h.name,
      h.cluster ?? "Standalone",
      h.in_maintenance ? "maintenance" : h.connection_state ?? "not reported",
      num(h.cpu_cores),
      size(h.dram_gib),
      size(h.memory_gib),
      num(mounted),
    ];
  });
  return miniTable(
    ["Host", "Cluster", "State", "Cores", "DRAM", "Memory incl. tiers", "Datastores"],
    rows,
    [false, false, false, true, true, true, true],
  );
}
