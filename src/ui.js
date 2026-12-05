// Rendering helpers shared by the views.
//
// Every value rendered through these comes from vCenter and is free text (VM,
// host, datastore and cluster names). Nodes are built with createElement and
// textContent, never innerHTML: with withGlobalTauri enabled, injected script
// could reach window.__TAURI__ and invoke backend commands.

export const el = (id) => document.getElementById(id);

const SVG_NS = "http://www.w3.org/2000/svg";

export function make(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined && text !== null) node.textContent = text;
  return node;
}

/** An SVG element with its attributes set. Text goes through textContent. */
export function svg(tag, attrs = {}, text) {
  const node = document.createElementNS(SVG_NS, tag);
  for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, v);
  if (text !== undefined) node.textContent = text;
  return node;
}

export function cellText(value) {
  if (value === null || value === undefined) return "";
  if (typeof value === "boolean") return value ? "True" : "False";
  return String(value);
}

/** Number with thousands separators, or "n/a" when absent. */
export function num(value, digits = 0) {
  if (value === null || value === undefined || Number.isNaN(value)) return "n/a";
  return value.toLocaleString(undefined, {
    minimumFractionDigits: digits,
    maximumFractionDigits: digits,
  });
}

/** GiB rendered at a sensible scale. */
export function size(gib) {
  if (gib === null || gib === undefined) return "n/a";
  if (gib >= 1024) return `${num(gib / 1024, 2)} TiB`;
  return `${num(gib, 1)} GiB`;
}

export function plural(n, one, many) {
  return `${num(n)} ${n === 1 ? one : many}`;
}

export function kpi(label, value, unit, sub, tone = "hero") {
  const card = make("div", `card kpi ${tone}`);
  card.append(make("p", "kpi-label", label));
  const line = make("div", "kpi-value", value);
  if (unit) line.append(make("span", "kpi-unit", unit));
  card.append(line);
  if (sub) card.append(make("div", "kpi-sub", sub));
  return card;
}

export function statLine(key, value) {
  const row = make("div", "stat");
  row.append(make("span", "k", key), make("span", "v", value));
  return row;
}

export function barRow(name, valueText, percent, toneClass) {
  const row = make("div", "bar-row");
  row.append(make("span", "bar-name", name), make("span", "bar-val", valueText));
  const track = make("div", "bar-track");
  const fill = make("div", `bar-fill ${toneClass || ""}`);
  fill.style.width = `${Math.max(0, Math.min(100, percent))}%`;
  track.append(fill);
  row.append(track);
  return row;
}

/** Datastore colour class by backing type, matching the topology legend. */
export function kindClass(kind) {
  const k = String(kind || "").toUpperCase();
  if (k.startsWith("NFS")) return "nfs";
  if (k.startsWith("VMFS")) return "vmfs";
  if (k.startsWith("VSAN")) return "vsan";
  if (k.startsWith("VVOL")) return "vvol";
  return "other";
}

/**
 * A small table of display strings.
 *
 * @param {string[]} columns
 * @param {string[][]} rows
 * @param {boolean[]} numeric  which columns to right-align
 */
export function miniTable(columns, rows, numeric = []) {
  const table = make("table", "mini-table");
  const head = make("tr");
  columns.forEach((c, i) => head.append(make("th", numeric[i] ? "num" : "", c)));
  const thead = make("thead");
  thead.append(head);
  const tbody = make("tbody");
  for (const row of rows) {
    const tr = make("tr");
    row.forEach((v, i) => {
      const td = make("td", numeric[i] ? "num" : "", v);
      td.title = v;
      tr.append(td);
    });
    tbody.append(tr);
  }
  table.append(thead, tbody);
  return table;
}

export function card(title, ...children) {
  const node = make("div", "card");
  if (title) node.append(make("p", "card-title", title));
  node.append(...children);
  return node;
}

export function emptyState(heading, body) {
  const note = make("div", "empty-state");
  note.append(make("strong", "", heading));
  if (body) note.append(make("span", "", body));
  return note;
}
