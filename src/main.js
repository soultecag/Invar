// Invar frontend.
//
// Every value rendered here comes from vCenter and is free text (VM names,
// annotations). Nothing is ever written with innerHTML: with withGlobalTauri
// enabled, injected script could reach window.__TAURI__ and invoke backend
// commands. Cells are built with createElement/textContent throughout.

import { barRow, cellText, el, emptyState, kindClass, kpi, make, num, size, statLine } from "./ui.js";
import {
  DEFAULT_PAGE_SIZE,
  PAGE_SIZES,
  groupBy,
  groupCandidates,
  groupedTotals,
  paginate,
  totals,
} from "./table-tools.js";
import { renderTopology } from "./views/topology.js";
import { describe as describeImpact, keyOf, renderImpact } from "./views/impact.js";
import { describe as describeExplorer, renderExplorer } from "./views/explorer.js";

const invoke = window.__TAURI__.core.invoke;

// ---- navigation ----

/** Views that are not sheets: they have no table and are not exported. */
const OVERVIEW = "Environment Overview";
const TOPOLOGY = "Topology";
const IMPACT = "Impact";
const EXPLORER = "API Explorer";

/** How each view fetches its data. Sheets all go through `fetch_sheet`. */
const VIEW_COMMANDS = {
  [OVERVIEW]: "fetch_insights",
  [TOPOLOGY]: "fetch_topology",
  [IMPACT]: "fetch_impact",
};

/** Sidebar sections, in order. The backend says which section a sheet is in. */
const GROUP_ORDER = [
  "Overview",
  "Virtual machines",
  "Compute",
  "Storage",
  "Networking",
  "Performance",
  "Health",
  "System",
  "Tools",
  "Other",
];

/**
 * Everything in the sidebar: `{name, group, kind}`. A "view" fetches and
 * draws, a "sheet" is a table, and a "tool" fetches nothing until asked.
 */
let entries = [
  { name: OVERVIEW, group: "Overview", kind: "view" },
  { name: TOPOLOGY, group: "Overview", kind: "view" },
  { name: IMPACT, group: "Overview", kind: "view" },
  { name: EXPLORER, group: "Tools", kind: "tool" },
];

let current = OVERVIEW;

// ---- vCenter scope ----

/** The configured vCenters, by label, as `list_servers` returns them. */
let servers = [];

/**
 * The vCenter chosen in the sidebar, or null for all of them. Every fetch and
 * export passes it, so what is drawn and what is written agree.
 */
let scope = null;

const SCOPE_KEY = "invar.scope";

/** Cache and row-count key: the same sheet under two scopes is two results. */
function keyFor(name) {
  return `${scope ?? ""}|${name}`;
}

function fillScope() {
  const wrap = el("scope-wrap");
  const select = el("scope");
  select.replaceChildren();
  // One vCenter has nothing to choose between.
  wrap.hidden = servers.length < 2;
  const all = make("option", "", `All vCenters (${servers.length})`);
  all.value = "";
  select.append(all);
  for (const s of servers) {
    const option = make("option", "", s);
    option.value = s;
    option.selected = s === scope;
    select.append(option);
  }
}

/** Load the vCenter list, keeping the remembered scope only if it still exists. */
async function loadServers() {
  servers = await invoke("list_servers").catch(() => []);
  let stored = null;
  try {
    stored = localStorage.getItem(SCOPE_KEY);
  } catch {
    // No storage, no memory of the last choice.
  }
  scope = stored && servers.includes(stored) && servers.length > 1 ? stored : null;
  fillScope();
}

/**
 * What each view or sheet last returned, and when.
 *
 * Switching back to something already opened shows it again without querying
 * vCenter; Refresh fetches it fresh. The time is on screen, so a cached view
 * never passes for a live one.
 */
const cache = new Map();

/** Row count per sheet once fetched, shown beside its sidebar entry. */
const rowCounts = new Map();

/**
 * Bumped on every load. A slow fetch that finishes after the user has moved on
 * is cached but not drawn, so it cannot paint over the view now on screen.
 */
let ticket = 0;

/** The Impact pick, kept across refreshes and visits. */
let impactSelection = null;

/** " · as of 14:02" when the sheet on screen came from the cache. */
let asOfNote = "";

function entry(name) {
  return entries.find((e) => e.name === name);
}

function setStatus(message) {
  el("status").textContent = message;
}

function renderWarnings(warnings) {
  const box = el("warnings");
  box.replaceChildren();
  if (!warnings || warnings.length === 0) {
    box.hidden = true;
    return;
  }
  box.hidden = false;
  // Not always an unreachable vCenter any more: a VM with no performance
  // sample or a datastore walk that overran lands here too.
  const heading = document.createElement("strong");
  heading.textContent =
    warnings.length === 1
      ? "Results below are incomplete. One thing could not be read:"
      : `Results below are incomplete. ${warnings.length} things could not be read:`;
  const list = document.createElement("ul");
  for (const w of warnings) {
    const li = document.createElement("li");
    li.textContent = w;
    list.append(li);
  }
  box.append(heading, list);
}

function renderNav() {
  const nav = el("sheet-nav");
  nav.replaceChildren();
  for (const group of GROUP_ORDER) {
    const members = entries.filter((e) => e.group === group);
    if (!members.length) continue;
    nav.append(make("p", "nav-heading", group));
    for (const item of members) {
      const button = make("button", "nav-item" + (item.name === current ? " active" : ""));
      button.type = "button";
      button.append(make("span", "", item.name));
      // Row counts appear once a sheet has been fetched; an unvisited sheet
      // shows nothing rather than a misleading zero.
      if (rowCounts.has(keyFor(item.name))) {
        button.append(make("span", "count", rowCounts.get(keyFor(item.name)).toLocaleString()));
      }
      button.addEventListener("click", () => navigate(item.name));
      nav.append(button);
    }
  }
}

function navigate(name) {
  if (name === current) return;
  current = name;
  renderNav();
  loadCurrent();
}

/** Show either a view or the table, never both, and the controls that apply. */
function setMode(kind) {
  const isSheet = kind === "sheet";
  const view = el("view");
  view.hidden = isSheet;
  // Drop the old view's DOM when leaving it, so stale numbers can never be
  // shown again by a later toggle.
  if (isSheet) view.replaceChildren();
  el("table-wrap").hidden = !isSheet;
  if (!isSheet) el("pager").hidden = true;
  // The filter and grouping only apply to table rows.
  for (const id of ["filter", "group-by"]) {
    el(id).disabled = !isSheet;
    el(id).style.visibility = isSheet ? "visible" : "hidden";
  }
  el("download-html").hidden = !(current === OVERVIEW || current === TOPOLOGY);
  // A tool sends its own requests; there is nothing for Refresh to refetch.
  el("refresh").hidden = kind === "tool";
}

function timeOf(date) {
  return date.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
}

/**
 * Show the current view or sheet, from the cache unless `force` is set.
 */
async function loadCurrent({ force = false } = {}) {
  const name = current;
  const item = entry(name);
  const isSheet = item?.kind === "sheet";
  setMode(item?.kind ?? "view");
  el("sheet-title").textContent = name;
  el("warnings").hidden = true;

  if (item?.kind === "tool") {
    ++ticket;
    renderExplorer(el("view"), { servers, server: scope, invoke });
    setStatus(describeExplorer());
    return;
  }

  const key = keyFor(name);
  const cached = cache.get(key);
  if (cached && !force) {
    draw(name, cached.data, cached.at);
    return;
  }

  const mine = ++ticket;
  const button = el("refresh");
  button.disabled = true;
  if (isSheet) {
    table = null;
    el("head-row").replaceChildren();
    el("body").replaceChildren();
    el("foot").replaceChildren();
    el("group-by").replaceChildren();
  } else {
    el("view").replaceChildren();
  }
  setStatus(isSheet ? `Querying vCenter for ${name}…` : `Building ${name}…`);
  try {
    const data = isSheet
      ? await invoke("fetch_sheet", { sheet: name, server: scope })
      : await invoke(VIEW_COMMANDS[name], { server: scope });
    const at = new Date();
    cache.set(key, { data, at });
    if (isSheet) rowCounts.set(key, data.rows.length);
    if (mine !== ticket) {
      renderNav();
      return;
    }
    renderNav();
    draw(name, data, null);
  } catch (e) {
    if (mine === ticket) setStatus(String(e));
  } finally {
    if (mine === ticket) button.disabled = false;
  }
}

/** Draw fetched data. `cachedAt` is set when it came from the cache. */
function draw(name, data, cachedAt) {
  renderWarnings(data.warnings);
  const asOf = cachedAt ? ` · as of ${timeOf(cachedAt)}, Refresh to update` : "";
  const view = el("view");

  if (name === OVERVIEW) {
    renderDashboard(view, data);
    const servers = data.servers.length;
    setStatus(
      `${data.hosts} hosts · ${data.cores} cores · ${size(data.storage_capacity_gib)} across ${servers} vCenter${servers === 1 ? "" : "s"}${asOf}`,
    );
  } else if (name === TOPOLOGY) {
    renderTopology(view, data, {
      // A click in the diagram opens what that host or datastore carries.
      onPick: (pick) => {
        impactSelection = keyOf(pick);
        navigate(IMPACT);
      },
    });
    const hosts = data.servers.reduce(
      (n, s) => n + s.standalone_hosts.length + s.clusters.reduce((m, [, h]) => m + h.length, 0),
      0,
    );
    const stores = data.servers.reduce((n, s) => n + s.datastores.length, 0);
    setStatus(`${hosts} hosts · ${stores} datastores${asOf}`);
  } else if (name === IMPACT) {
    const redraw = () =>
      renderImpact(view, data, {
        selected: impactSelection,
        onSelect: (key) => {
          impactSelection = key;
          redraw();
          view.scrollTop = 0;
        },
      });
    redraw();
    setStatus(`${describeImpact(data)}${asOf}`);
  } else {
    table = data;
    sort = { index: null, ascending: true };
    page = 0;
    asOfNote = asOf;
    fillGroupBy();
    // renderBody draws the header too, because the coverage meters describe
    // the rows currently on screen and therefore follow the filter.
    renderBody();
  }
}

// ---- sheet table ----

/** Currently displayed sheet, as returned by the backend. */
let table = null;
let sort = { index: null, ascending: true };

// ---- paging ----

/** Zero-based page of the table on screen. Reset whenever its rows change. */
let page = 0;

const PAGE_KEY = "invar.pageSize";

function storedPageSize() {
  try {
    const v = Number(localStorage.getItem(PAGE_KEY));
    return PAGE_SIZES.includes(v) && localStorage.getItem(PAGE_KEY) !== null ? v : DEFAULT_PAGE_SIZE;
  } catch {
    return DEFAULT_PAGE_SIZE;
  }
}

let pageSize = storedPageSize();

function pagerButton(label, title, target, enabled) {
  const b = make("button", "ghost small", label);
  b.type = "button";
  b.title = title;
  b.setAttribute("aria-label", title);
  b.disabled = !enabled;
  b.addEventListener("click", () => {
    page = target;
    renderBody();
    el("table-wrap").scrollTop = 0;
  });
  return b;
}

/**
 * Where the table is: which rows are on screen, the page size, and the way
 * to the others. The totals row covers every page, so it says nothing here.
 */
function renderPager(slice, count, [one, many]) {
  const pager = el("pager");
  pager.replaceChildren();
  pager.hidden = count === 0;
  if (count === 0) return;

  const Many = many[0].toUpperCase() + many.slice(1);
  const info =
    slice.pages === 1
      ? `${count.toLocaleString()} ${count === 1 ? one : many}`
      : `${Many} ${(slice.start + 1).toLocaleString()} to ${slice.end.toLocaleString()} of ${count.toLocaleString()}`;
  pager.append(make("span", "pager-info", info), make("span", "spacer"));

  const sizeLabel = make("label", "pager-size");
  const select = make("select");
  for (const n of PAGE_SIZES) {
    const option = make("option", "", n === 0 ? "All" : String(n));
    option.value = String(n);
    option.selected = n === pageSize;
    select.append(option);
  }
  select.addEventListener("change", () => {
    pageSize = Number(select.value);
    try {
      localStorage.setItem(PAGE_KEY, String(pageSize));
    } catch {
      // Not remembering a page size is no reason to refuse it.
    }
    page = 0;
    renderBody();
  });
  sizeLabel.append(make("span", "", "Rows per page"), select);
  pager.append(sizeLabel);

  const last = slice.pages - 1;
  const nav = make("div", "pager-nav");
  nav.append(
    pagerButton("«", "First page", 0, slice.page > 0),
    pagerButton("‹", "Previous page", slice.page - 1, slice.page > 0),
    make("span", "pager-page", `Page ${slice.page + 1} of ${slice.pages}`),
    pagerButton("›", "Next page", slice.page + 1, slice.page < last),
    pagerButton("»", "Last page", last, slice.page < last),
  );
  pager.append(nav);
}

/** Columns whose values are identifiers rather than prose, set in the data face
 * so that a stray character in a UUID or moref is visible. */
const ID_COLUMNS = new Set([
  "VM ID", "VM UUID", "SMBIOS UUID", "UUID", "Disk UUID", "Disk Path", "Path",
  "Log directory", "Snapshot directory", "Suspend directory", "Mac Address",
  "MAC", "Primary IP Address", "IPv4 Address", "IP Address", "Subnet mask",
  "Gateway", "WWN", "Serial number", "Service tag", "Switch", "URL",
  "Change Version", "Key", "Pci", "PCI",
]);

// The grouping chosen per sheet. A per-machine display preference, so it
// lives in localStorage beside the theme rather than in config.json.
const GROUP_KEY = "invar.groupBy";

function storedGroups() {
  try {
    return JSON.parse(localStorage.getItem(GROUP_KEY) || "{}");
  } catch {
    return {};
  }
}

function groupFor(sheet) {
  return storedGroups()[sheet] ?? null;
}

function setGroupFor(sheet, label) {
  const all = storedGroups();
  if (label) all[sheet] = label;
  else delete all[sheet];
  try {
    localStorage.setItem(GROUP_KEY, JSON.stringify(all));
  } catch {
    // Not remembering a grouping is no reason to refuse to apply it.
  }
}

function fillGroupBy() {
  const select = el("group-by");
  select.replaceChildren();
  const none = make("option", "", "No grouping");
  none.value = "";
  select.append(none);
  const chosen = groupFor(current);
  for (const { column } of groupCandidates(table.columns, table.rows)) {
    const option = make("option", "", `Group by ${column.label}`);
    option.value = column.label;
    if (column.label === chosen) option.selected = true;
    select.append(option);
  }
}

/** The grouping column's index, or -1. A stored label that is no longer on
 * the sheet is ignored rather than producing an empty table. */
function groupIndex() {
  const label = groupFor(current);
  if (!label || !table) return -1;
  return table.columns.findIndex((c) => c.label === label);
}

/** How many of these rows actually carry a value for column `i`. */
function coverage(rows, i) {
  let filled = 0;
  for (const row of rows) {
    const v = row[i];
    if (v !== null && v !== undefined && v !== "") filled += 1;
  }
  return { filled, total: rows.length };
}

function renderHead(columns, visible) {
  const row = el("head-row");
  row.replaceChildren();

  columns.forEach((col, i) => {
    const th = document.createElement("th");

    const label = document.createElement("span");
    label.className = "th-label";
    label.textContent = col.label;
    if (sort.index === i) {
      th.classList.add("sorted");
      const arrow = document.createElement("span");
      arrow.className = "arrow";
      arrow.textContent = sort.ascending ? "▲" : "▼";
      label.append(arrow);
    }
    th.append(label);

    // The coverage meter. A column that is entirely empty is the failure this
    // whole codebase guards against, so it is shown rather than left to be
    // noticed by someone scrolling.
    const { filled, total } = coverage(visible, i);
    const meter = document.createElement("div");
    meter.className = "coverage";
    const fill = document.createElement("span");
    const pct = total ? Math.round((filled / total) * 100) : 0;
    fill.style.width = `${pct}%`;
    if (total && filled === 0) meter.classList.add("none");
    else if (filled < total) meter.classList.add("partial");
    meter.append(fill);
    th.append(meter);

    th.title =
      total === 0
        ? col.label
        : filled === total
          ? `${col.label}: all ${total} rows reported`
          : filled === 0
            ? `${col.label}: not reported by any of the ${total} rows`
            : `${col.label}: ${filled} of ${total} rows reported (${pct}%)`;

    th.addEventListener("click", () => {
      sort = { index: i, ascending: sort.index === i ? !sort.ascending : true };
      page = 0;
      renderBody();
    });
    row.append(th);
  });
}

function sortedRows(columns, rows) {
  if (sort.index === null || sort.index >= columns.length) return rows;
  const i = sort.index;
  const numeric = columns[i].kind === "number";
  const dir = sort.ascending ? 1 : -1;

  return [...rows].sort((a, b) => {
    const x = a[i];
    const y = b[i];
    // Empty values sort last in both directions — a blank is "not reported",
    // not a small value.
    const xEmpty = x === null || x === undefined || x === "";
    const yEmpty = y === null || y === undefined || y === "";
    if (xEmpty || yEmpty) return xEmpty && yEmpty ? 0 : xEmpty ? 1 : -1;
    if (numeric) return (Number(x) - Number(y)) * dir;
    return String(x).localeCompare(String(y), undefined, { numeric: true }) * dir;
  });
}

function filteredRows(rows) {
  const needle = el("filter").value.trim().toLowerCase();
  if (!needle) return rows;
  return rows.filter((row) => row.some((v) => cellText(v).toLowerCase().includes(needle)));
}

/**
 * The totals row. It follows the filter, and in a grouped table it is
 * computed from the underlying rows, never from the group rows.
 */
function renderFoot(columns, aggregates) {
  const foot = el("foot");
  foot.replaceChildren();
  // A sheet with nothing to add up (vHealth, say) gets no totals row, rather
  // than one that only says "Total".
  if (!aggregates.some(Boolean)) return;
  const tr = make("tr", "totals");
  columns.forEach((col, i) => {
    const t = aggregates[i];
    const td = document.createElement("td");
    if (!t) {
      if (i === 0) {
        td.textContent = "Total";
        td.className = "total-label";
      }
      td.title = `${col.label} is not totalled: added up, it would mean nothing.`;
    } else if (t.value === null) {
      td.className = "empty";
      td.title = `${col.label}: ${t.note}`;
    } else if (t.kind === "count" && col.kind === "bool") {
      // Yes/no columns: how many rows say True.
      td.textContent = `${t.value.toLocaleString()} True`;
      td.title = `${col.label}: ${t.note}`;
    } else {
      td.textContent = cellText(t.value);
      td.className = "num";
      td.title = `${col.label}: ${t.note}`;
    }
    tr.append(td);
  });
  foot.append(tr);
}

function renderBody() {
  const body = el("body");
  body.replaceChildren();
  el("foot").replaceChildren();
  if (!table) return;

  // Filter first, then group: filtering on "poweredOn" and grouping by host
  // gives the powered-on VMs per host, which is the question people ask.
  const raw = filteredRows(table.rows);
  const gi = groupIndex();
  let columns = table.columns;
  let shownRows = raw;
  let aggregates;
  if (gi >= 0) {
    const grouped = groupBy(table.columns, raw, gi);
    columns = grouped.columns;
    shownRows = grouped.rows;
    aggregates = groupedTotals(table.columns, raw, grouped.source);
  } else {
    aggregates = totals(table.columns, raw);
  }

  const rows = sortedRows(columns, shownRows);

  // The header meters describe every row that passes the filter, not just
  // the page on screen.
  renderHead(columns, rows);

  const slice = paginate(rows.length, pageSize, page);
  page = slice.page;

  const frag = document.createDocumentFragment();
  for (const row of rows.slice(slice.start, slice.end)) {
    const tr = document.createElement("tr");
    row.forEach((value, i) => {
      const td = document.createElement("td");
      const text = cellText(value);
      // textContent throughout: vCenter names and annotations are free text and
      // would be script if this were ever innerHTML.
      td.textContent = text;
      td.title = text;
      const col = columns[i];
      if (col.kind === "number") td.classList.add("num");
      else if (ID_COLUMNS.has(col.label)) td.classList.add("id");
      if (typeof value === "boolean") td.classList.add(value ? "bool-true" : "bool-false");
      if (text === "") td.classList.add("empty");
      tr.append(td);
    });
    frag.append(tr);
  }
  body.append(frag);
  if (rows.length) renderFoot(columns, aggregates);
  renderPager(slice, rows.length, gi >= 0 ? ["group", "groups"] : ["row", "rows"]);

  const shown = raw.length;
  const total = table.rows.length;
  const wrap = el("table-wrap");
  let note = wrap.querySelector(".empty-state");
  if (note) note.remove();
  if (total > 0 && shown === 0) {
    wrap.append(emptyState("No rows match this filter", `Clear the filter to see all ${total} rows.`));
  } else if (total === 0) {
    // A findings sheet supplies its own wording: on those, no rows is the good
    // result, and the generic "no objects of this kind" would report a clean
    // environment as though the query had failed.
    wrap.append(
      table.empty_note
        ? emptyState("Nothing flagged", table.empty_note)
        : emptyState(
            "Nothing to show on this sheet",
            "The vCenter reported no objects of this kind. That can be correct, so check the sheet's notes before treating it as a fault.",
          ),
    );
  }

  const counted = shown === total ? `${total} ${total === 1 ? "row" : "rows"}` : `${shown} of ${total} rows`;
  setStatus(
    gi >= 0
      ? `${rows.length} ${rows.length === 1 ? "group" : "groups"} · ${counted}${asOfNote}`
      : `${counted}${asOfNote}`,
  );
}

// ---- dashboard ----

/** Donut gauge for overall storage utilisation. */
function gauge(percent) {
  const svgNS = "http://www.w3.org/2000/svg";
  const size = 132;
  const r = 52;
  const circumference = 2 * Math.PI * r;
  const svg = document.createElementNS(svgNS, "svg");
  svg.setAttribute("class", "gauge");
  svg.setAttribute("width", size);
  svg.setAttribute("height", size);
  svg.setAttribute("viewBox", `0 0 ${size} ${size}`);

  const track = document.createElementNS(svgNS, "circle");
  track.setAttribute("class", "gauge-track");
  track.setAttribute("cx", size / 2);
  track.setAttribute("cy", size / 2);
  track.setAttribute("r", r);
  svg.append(track);

  const fill = document.createElementNS(svgNS, "circle");
  fill.setAttribute("class", "gauge-fill");
  fill.setAttribute("cx", size / 2);
  fill.setAttribute("cy", size / 2);
  fill.setAttribute("r", r);
  const clamped = Math.max(0, Math.min(100, percent));
  fill.setAttribute("stroke-dasharray", `${(clamped / 100) * circumference} ${circumference}`);
  fill.setAttribute("transform", `rotate(-90 ${size / 2} ${size / 2})`);
  if (clamped >= 90) fill.style.stroke = "var(--danger)";
  else if (clamped >= 75) fill.style.stroke = "var(--warning)";
  svg.append(fill);

  const pct = document.createElementNS(svgNS, "text");
  pct.setAttribute("class", "gauge-pct");
  pct.setAttribute("x", size / 2);
  pct.setAttribute("y", size / 2 + 4);
  pct.textContent = `${num(percent, 1)}%`;
  svg.append(pct);

  const cap = document.createElementNS(svgNS, "text");
  cap.setAttribute("class", "gauge-cap");
  cap.setAttribute("x", size / 2);
  cap.setAttribute("y", size / 2 + 20);
  cap.textContent = "USED";
  svg.append(cap);
  return svg;
}

function renderDashboard(board, i) {
  board.replaceChildren();

  // Headline tiles — the three the dashboard exists for, then context.
  const kpis = make("div", "kpi-row");
  kpis.append(
    kpi("Total Hosts", num(i.hosts), null,
      i.hosts_in_maintenance || i.hosts_disconnected
        ? `${i.hosts_in_maintenance} in maintenance · ${i.hosts_disconnected} disconnected`
        : `${i.clusters} clusters · all connected`),
    kpi("Total Cores", num(i.cores), null,
      `${num(i.vcpus)} vCPUs assigned`),
    kpi("Total Storage", size(i.storage_capacity_gib), null,
      `${size(i.storage_free_gib)} free across ${i.datastores} datastores`),
    kpi("Virtual Machines", num(i.vms_total), null, `${num(i.vms_powered_on)} powered on`, "muted"),
    kpi("Physical Memory", size(i.dram_gib), null,
      i.memory_total_gib > i.dram_gib ? `${size(i.memory_total_gib)} incl. memory tiers` : null, "muted"),
    kpi("vCPU : Core", i.vcpu_core_ratio ? `${num(i.vcpu_core_ratio, 2)}:1` : "n/a", null,
      `${size(i.vram_gib)} vRAM assigned`, "muted"),
  );
  board.append(kpis);

  // Storage utilisation + breakdown by backing type.
  const row = make("div", "panel-row");

  const gaugeCard = make("div", "card");
  gaugeCard.append(make("p", "card-title", "Storage utilisation"));
  const wrap = make("div", "gauge-wrap");
  wrap.append(gauge(i.storage_used_percent));
  const stats = make("div", "stat-list");
  stats.append(
    statLine("Capacity", size(i.storage_capacity_gib)),
    statLine("Used", size(i.storage_used_gib)),
    statLine("Free", size(i.storage_free_gib)),
    statLine("Datastores", num(i.datastores)),
  );
  wrap.append(stats);
  gaugeCard.append(wrap);
  row.append(gaugeCard);

  const typeCard = make("div", "card");
  typeCard.append(make("p", "card-title", "Capacity by datastore type"));
  const typeBars = make("div", "bars");
  const maxCapacity = Math.max(1, ...i.storage_by_type.map((t) => t.capacity_gib));
  for (const t of i.storage_by_type) {
    typeBars.append(
      barRow(
        `${t.kind} · ${t.datastores} datastore${t.datastores === 1 ? "" : "s"}`,
        `${size(t.used_gib)} of ${size(t.capacity_gib)}`,
        (t.capacity_gib / maxCapacity) * 100,
        kindClass(t.kind),
      ),
    );
  }
  typeCard.append(typeBars);
  row.append(typeCard);
  board.append(row);

  // Fullest datastores, then clusters.
  const row2 = make("div", "panel-row");

  const fullCard = make("div", "card");
  fullCard.append(make("p", "card-title", "Fullest datastores"));
  const fullBars = make("div", "bars");
  for (const d of i.top_datastores) {
    const tone = d.used_percent >= 90 ? "crit" : d.used_percent >= 75 ? "warn" : "";
    fullBars.append(
      barRow(d.name, `${num(d.used_percent, 1)}% · ${size(d.capacity_gib)}`, d.used_percent, tone),
    );
  }
  fullCard.append(fullBars);
  row2.append(fullCard);

  const clusterCard = make("div", "card");
  clusterCard.append(make("p", "card-title", "Clusters"));
  const table = make("table", "mini-table");
  const thead = make("thead");
  const hrow = make("tr");
  for (const [label, cls] of [["Cluster", ""], ["Hosts", "num"], ["Cores", "num"], ["DRAM", "num"]]) {
    hrow.append(make("th", cls, label));
  }
  thead.append(hrow);
  table.append(thead);
  const tbody = make("tbody");
  for (const c of i.cluster_summaries) {
    const tr = make("tr");
    tr.append(
      make("td", "", c.name),
      make("td", "num", num(c.hosts)),
      make("td", "num", num(c.cores)),
      make("td", "num", size(c.dram_gib)),
    );
    tbody.append(tr);
  }
  table.append(tbody);
  clusterCard.append(table);
  row2.append(clusterCard);
  board.append(row2);
}


// ---- export ----

// The backend asks where to save before it fetches anything, then reports which
// vCenter it is reading. An export of a real estate takes minutes, and a window
// that shows nothing for that long is indistinguishable from a hung one.
//
// Optional-chained rather than called straight: this runs at module scope, and
// a progress nicety must not be able to take the whole UI down with it if the
// event API is ever absent.
window.__TAURI__?.event
  ?.listen("export-progress", (event) => {
    const p = event.payload;
    setStatus(`${p.stage} (${p.done}/${p.total})`);
  })
  ?.catch(() => {});

/** Every button that starts a long fetch, so one run disables all of them. */
const EXPORT_BUTTONS = ["export", "export-csv", "download-html"];

/**
 * Shared shape of the export buttons: disable, run, report, re-enable.
 *
 * @param {string} command  backend command to invoke
 * @param {(r: object) => string} describe  success line for the status bar
 */
async function runExport(command, describe) {
  const buttons = EXPORT_BUTTONS.map(el);
  buttons.forEach((b) => (b.disabled = true));
  const previous = el("status").textContent;
  setStatus("Waiting for a destination…");
  try {
    const result = await invoke(command, { server: scope });
    if (!result.path) {
      setStatus(previous);
      return;
    }
    // Warnings ride along with the export: a workbook missing a vCenter's rows
    // must say so, not just report a row count.
    renderWarnings(result.warnings);
    setStatus(describe(result));
  } catch (e) {
    setStatus(String(e));
  } finally {
    buttons.forEach((b) => (b.disabled = false));
  }
}

/** " from vc01" when one vCenter is chosen, so a scoped export says so. */
function fromScope() {
  return scope ? ` from ${scope}` : "";
}

async function exportXlsx() {
  await runExport("export_xlsx", (r) => {
    const sheets = `${r.sheets} sheet${r.sheets === 1 ? "" : "s"}`;
    return `Exported ${sheets}, ${r.rows.toLocaleString()} rows${fromScope()} to ${r.path}`;
  });
}

async function exportCsv() {
  await runExport("export_csv", (r) => {
    const files = `${r.sheets} file${r.sheets === 1 ? "" : "s"}`;
    return `Exported ${files}, ${r.rows.toLocaleString()} rows${fromScope()} to ${r.path}`;
  });
}

/** The view on screen as a standalone HTML file: the overview or the topology. */
async function downloadHtml() {
  if (current === OVERVIEW) {
    await runExport("export_insights_report", (r) => {
      return `Overview report: ${r.hosts} host${r.hosts === 1 ? "" : "s"} to ${r.path}`;
    });
  } else if (current === TOPOLOGY) {
    await runExport("export_topology_report", (r) => {
      const hosts = `${r.hosts} host${r.hosts === 1 ? "" : "s"}`;
      const stores = `${r.datastores} datastore${r.datastores === 1 ? "" : "s"}`;
      return `Topology report: ${hosts}, ${stores} to ${r.path}`;
    });
  }
}

// ---- settings ----

const BLANK_CONNECTION = {
  host: "",
  username: "",
  skip_cert_verify: false,
  has_stored_password: false,
};

function connectionRow(conn = BLANK_CONNECTION) {
  const wrap = document.createElement("div");
  wrap.className = "connection";

  const fields = document.createElement("div");
  fields.className = "connection-fields";

  const host = document.createElement("input");
  host.type = "text";
  host.placeholder = "vcsa.example.com";
  host.value = conn.host;
  host.dataset.field = "host";

  const user = document.createElement("input");
  user.type = "text";
  user.placeholder = "administrator@vsphere.local";
  user.value = conn.username;
  user.dataset.field = "username";

  // The backend never sends a stored password back, so this box starts empty
  // even for a connection that works. Its placeholder is the only signal that
  // a credential exists, and an empty box on save means "keep what is stored".
  const pass = document.createElement("input");
  pass.type = "password";
  pass.placeholder = conn.has_stored_password ? "Stored. Type to replace." : "Password";
  pass.value = "";
  pass.dataset.field = "password";

  const test = document.createElement("button");
  test.type = "button";
  test.className = "ghost";
  test.textContent = "Test";

  const remove = document.createElement("button");
  remove.type = "button";
  remove.className = "ghost";
  remove.textContent = "Remove";
  remove.addEventListener("click", () => wrap.remove());

  fields.append(host, user, pass, test, remove);

  const options = document.createElement("label");
  options.className = "connection-cert";
  const insecure = document.createElement("input");
  insecure.type = "checkbox";
  insecure.dataset.field = "skip_cert_verify";
  insecure.checked = Boolean(conn.skip_cert_verify);
  const optionText = document.createElement("span");
  optionText.textContent = "Trust a certificate that does not validate (self-signed lab vCenter)";
  options.append(insecure, optionText);

  const result = document.createElement("p");
  result.className = "connection-result";

  // A stored password is keyed by host *and* username. Editing either one moves
  // the connection to a key with nothing behind it, and saving would then leave
  // a connection that looks configured and cannot log in. Say so at the moment
  // the field changes, rather than letting the next fetch fail.
  if (conn.has_stored_password) {
    const warnOnRename = () => {
      const renamed = host.value.trim() !== conn.host || user.value.trim() !== conn.username;
      pass.placeholder = renamed ? "Enter the password again" : "Stored. Type to replace.";
      pass.classList.toggle("needs-value", renamed && pass.value === "");
    };
    host.addEventListener("input", warnOnRename);
    user.addEventListener("input", warnOnRename);
    pass.addEventListener("input", warnOnRename);
  }

  test.addEventListener("click", async () => {
    if (!host.value.trim()) {
      result.textContent = "Enter a hostname first.";
      return;
    }
    test.disabled = true;
    result.textContent = "Connecting…";
    try {
      const name = await invoke("test_connection", { conn: readConnection(wrap) });
      result.textContent = `Connected: ${name}`;
      result.classList.remove("bad");
    } catch (e) {
      result.textContent = String(e);
      result.classList.add("bad");
    } finally {
      test.disabled = false;
    }
  });

  wrap.append(fields, options, result);
  return wrap;
}

/** One connection, read back out of its settings row. */
function readConnection(row) {
  const field = (name) => row.querySelector(`[data-field="${name}"]`).value.trim();
  return {
    host: field("host"),
    username: field("username"),
    // Not trimmed: a trailing space in a password is a valid password.
    password: row.querySelector('[data-field="password"]').value,
    skip_cert_verify: row.querySelector('[data-field="skip_cert_verify"]').checked,
  };
}

function readConnections() {
  return [...el("connections").querySelectorAll(".connection")]
    .map(readConnection)
    .filter((c) => c.host !== "");
}

async function openSettings() {
  const container = el("connections");
  container.replaceChildren();
  el("settings-status").textContent = "";
  try {
    const storage = await invoke("storage_info");
    el("config-path").textContent = storage.config_path;
    el("credential-warning").hidden = storage.credential_store;
  } catch {
    // Not knowing where the config lives is not a reason to refuse to open
    // Settings, so the hint simply stays blank.
  }
  try {
    const cfg = await invoke("get_config");
    const conns = cfg.connections.length > 0 ? cfg.connections : [undefined];
    for (const c of conns) container.append(connectionRow(c));
  } catch (e) {
    el("settings-status").textContent = String(e);
    container.append(connectionRow());
  }
  el("settings").showModal();
}

async function saveSettings() {
  const status = el("settings-status");
  status.textContent = "Saving…";
  try {
    await invoke("save_config", { cfg: { connections: readConnections() } });
    el("settings").close();
    // New connections make every cached view stale.
    cache.clear();
    rowCounts.clear();
    await loadServers();
    renderNav();
    await loadCurrent({ force: true });
  } catch (e) {
    status.textContent = String(e);
  }
}

// ---- wiring ----

el("refresh").addEventListener("click", () => loadCurrent({ force: true }));
el("filter").addEventListener("input", () => {
  page = 0;
  renderBody();
});
el("group-by").addEventListener("change", (e) => {
  setGroupFor(current, e.target.value || null);
  // Sort positions refer to the columns on screen, which grouping replaces.
  sort = { index: null, ascending: true };
  page = 0;
  renderBody();
});
el("scope").addEventListener("change", (e) => {
  scope = e.target.value || null;
  try {
    if (scope) localStorage.setItem(SCOPE_KEY, scope);
    else localStorage.removeItem(SCOPE_KEY);
  } catch {
    // The choice still applies for this session.
  }
  renderNav();
  loadCurrent();
});
el("export").addEventListener("click", exportXlsx);
el("export-csv").addEventListener("click", exportCsv);
el("download-html").addEventListener("click", downloadHtml);
el("open-settings").addEventListener("click", openSettings);
el("add-connection").addEventListener("click", () => el("connections").append(connectionRow()));
el("save-settings").addEventListener("click", saveSettings);

(async function start() {
  const sheets = await invoke("list_sheets").catch(() => [{ name: "vInfo", group: "Virtual machines" }]);
  entries = [...entries, ...sheets.map((s) => ({ name: s.name, group: s.group, kind: "sheet" }))];
  el("sheet-title").textContent = current;
  renderNav();
  setMode("view");
  // A bug report that names a version is worth several that do not.
  invoke("app_version")
    .then((v) => (el("app-version").textContent = `Invar ${v}`))
    .catch(() => {});
  await loadServers();
  if (servers.length === 0) {
    setStatus("No vCenter configured yet. Open Settings to add one.");
    return;
  }
  await loadCurrent();
})();
