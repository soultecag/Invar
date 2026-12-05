// Impact: what stops if one host or one datastore fails.
//
// The backend assesses every host and datastore up front (`data::impact`) and
// returns them worst first, so this view only picks and renders: choosing a
// different host costs no vCenter query. All verdict text is written in Rust,
// where it is tested.

import { card, emptyState, kpi, make, miniTable, num, statLine } from "../ui.js";

const SEVERITY = {
  crit: { label: "Critical", order: 2 },
  warn: { label: "Warning", order: 1 },
  low: { label: "Low", order: 0 },
};

const KIND_LABEL = { host: "Host", datastore: "Datastore" };

/** Identifies an assessment across refreshes: morefs are unique per vCenter. */
export function keyOf(a) {
  return `${a.server}|${a.kind}|${a.moref}`;
}

/**
 * @param {HTMLElement} container
 * @param {object} impact  `data::impact::Impact` as JSON
 * @param {{selected: string|null, onSelect: (key: string|null) => void}} options
 */
export function renderImpact(container, impact, options) {
  container.replaceChildren();
  const list = impact.assessments;
  if (!list.length) {
    container.append(emptyState("Nothing to assess", "No vCenter returned any hosts or datastores."));
    return;
  }
  const multiServer = new Set(list.map((a) => a.server)).size > 1;

  container.append(picker(list, options, multiServer));

  const selected = options.selected ? list.find((a) => keyOf(a) === options.selected) : null;
  if (selected) {
    container.append(detail(selected, options, multiServer));
  } else {
    container.append(ranking(list, options, multiServer));
  }

  container.append(
    make(
      "p",
      "impact-footnote",
      "Estimates compare assigned VM memory with host DRAM, which is what an HA restart has to fit. " +
        "HA admission control, restart priorities and reservations are not modelled.",
    ),
  );
}

/** Summary line for the status bar. */
export function describe(impact) {
  const hosts = impact.assessments.filter((a) => a.kind === "host").length;
  const stores = impact.assessments.length - hosts;
  const crit = impact.assessments.filter((a) => a.severity === "crit").length;
  return `${num(hosts)} hosts and ${num(stores)} datastores assessed · ${num(crit)} critical`;
}

function pill(severity) {
  return make("span", `pill ${severity === "low" ? "" : severity}`, SEVERITY[severity].label);
}

// ---- picker ----

function haystack(a) {
  return [a.name, a.cluster, a.datastore_type, a.server, KIND_LABEL[a.kind]]
    .filter(Boolean)
    .join(" ")
    .toLowerCase();
}

function picker(list, options, multiServer) {
  const wrap = make("div", "impact-picker");
  const label = make("label", "impact-picker-label", "Host or datastore");
  const input = make("input");
  input.type = "search";
  input.id = "impact-search";
  input.placeholder = "Type a name, cluster or datastore type…";
  input.autocomplete = "off";
  input.setAttribute("role", "combobox");
  input.setAttribute("aria-expanded", "false");
  input.setAttribute("aria-controls", "impact-results");
  label.htmlFor = input.id;

  const results = make("ul", "impact-results");
  results.id = "impact-results";
  results.setAttribute("role", "listbox");
  results.hidden = true;

  const sorted = [...list].sort((a, b) => a.name.localeCompare(b.name, undefined, { numeric: true }));
  let matches = [];
  let active = -1;

  function show() {
    const terms = input.value.trim().toLowerCase().split(/\s+/).filter(Boolean);
    matches = sorted.filter((a) => terms.every((t) => haystack(a).includes(t))).slice(0, 60);
    active = matches.length ? 0 : -1;
    results.replaceChildren();
    if (!matches.length) {
      results.append(make("li", "impact-none", "Nothing matches."));
    }
    matches.forEach((a, i) => {
      const li = make("li", "impact-option");
      li.setAttribute("role", "option");
      li.append(
        make("span", `impact-kind ${a.kind}`, KIND_LABEL[a.kind]),
        make("span", "impact-option-name", a.name),
        make("span", "impact-option-where", multiServer ? `${a.subtitle} · ${a.server}` : a.subtitle),
        pill(a.severity),
      );
      // mousedown rather than click: click fires after the input's blur has
      // already hidden the list.
      li.addEventListener("mousedown", (e) => {
        e.preventDefault();
        options.onSelect(keyOf(a));
      });
      li.addEventListener("mousemove", () => highlight(i));
      results.append(li);
    });
    highlight(active);
    results.hidden = false;
    input.setAttribute("aria-expanded", "true");
  }

  function highlight(i) {
    active = i;
    [...results.querySelectorAll(".impact-option")].forEach((li, j) => {
      li.classList.toggle("active", j === i);
      if (j === i) li.scrollIntoView({ block: "nearest" });
    });
  }

  function hide() {
    results.hidden = true;
    input.setAttribute("aria-expanded", "false");
  }

  input.addEventListener("input", show);
  input.addEventListener("focus", show);
  input.addEventListener("blur", hide);
  input.addEventListener("keydown", (e) => {
    if (results.hidden && (e.key === "ArrowDown" || e.key === "ArrowUp")) show();
    if (e.key === "ArrowDown" && matches.length) {
      e.preventDefault();
      highlight((active + 1) % matches.length);
    } else if (e.key === "ArrowUp" && matches.length) {
      e.preventDefault();
      highlight((active - 1 + matches.length) % matches.length);
    } else if (e.key === "Enter" && active >= 0) {
      e.preventDefault();
      options.onSelect(keyOf(matches[active]));
    } else if (e.key === "Escape") {
      hide();
    }
  });

  wrap.append(label, input, results);
  return wrap;
}

// ---- ranking: nothing picked yet ----

function ranking(list, options, multiServer) {
  const crit = list.filter((a) => a.severity === "crit").length;
  const box = card(
    crit
      ? `Highest impact first · ${num(crit)} ${crit === 1 ? "failure" : "failures"} would stop running VMs`
      : "Highest impact first",
  );
  const table = make("table", "mini-table impact-ranking");
  const head = make("tr");
  const cols = ["Severity", "Fails", "Name", "Where", ...(multiServer ? ["vCenter"] : []), "Running VMs hit", "What would happen"];
  cols.forEach((c) => head.append(make("th", c === "Running VMs hit" ? "num" : "", c)));
  const thead = make("thead");
  thead.append(head);
  const tbody = make("tbody");
  for (const a of list) {
    const tr = make("tr", "clickable");
    tr.tabIndex = 0;
    const sev = make("td");
    sev.append(pill(a.severity));
    tr.append(
      sev,
      make("td", "", KIND_LABEL[a.kind]),
      make("td", "strong", a.name),
      make("td", "dim", a.subtitle),
      ...(multiServer ? [make("td", "dim", a.server)] : []),
      make("td", "num", num(a.running_affected)),
      make("td", "", a.headline),
    );
    const pick = () => options.onSelect(keyOf(a));
    tr.addEventListener("click", pick);
    tr.addEventListener("keydown", (e) => {
      if (e.key === "Enter") pick();
    });
    tbody.append(tr);
  }
  table.append(thead, tbody);
  box.append(table);
  return box;
}

// ---- one assessment ----

function detail(a, options, multiServer) {
  const wrap = make("div", "impact-detail");

  const verdict = make("div", `verdict ${a.severity}`);
  const top = make("div", "verdict-top");
  const back = make("button", "ghost small", "All hosts and datastores");
  back.type = "button";
  back.addEventListener("click", () => options.onSelect(null));
  const titles = make("div", "verdict-titles");
  titles.append(
    make("p", "verdict-kicker", `${KIND_LABEL[a.kind]} failure · ${SEVERITY[a.severity].label}`),
    make("h2", "verdict-name", a.name),
    make("p", "verdict-sub", multiServer ? `${a.subtitle} · ${a.server}` : a.subtitle),
  );
  top.append(titles, back);
  verdict.append(top, make("p", "verdict-headline", a.headline), make("p", "verdict-detail", a.detail));
  wrap.append(verdict);

  const kpis = make("div", "kpi-row");
  a.kpis.forEach((k, i) => kpis.append(kpi(k.label, k.value, null, k.sub, i < 2 ? "hero" : "muted")));
  wrap.append(kpis);

  // The VM table is the last block and the widest, so it gets a row of its
  // own; facts and the smaller lists share the row above it.
  const blocks = [...a.blocks];
  const vmBlock = blocks.pop();

  const row = make("div", "panel-row");
  const facts = make("div", "stat-list");
  for (const [k, v] of a.facts) facts.append(statLine(k, v));
  row.append(card("Facts", facts));
  for (const b of blocks) row.append(block(b));
  wrap.append(row);

  if (vmBlock) wrap.append(block(vmBlock));
  return wrap;
}

function block(b) {
  const box = card(b.title);
  if (b.note) box.append(make("p", "block-note", b.note));
  if (b.rows.length) {
    box.append(miniTable(b.columns, b.rows, b.numeric));
  } else if (b.empty) {
    box.append(make("p", "block-note", b.empty));
  }
  return box;
}
