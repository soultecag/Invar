// Totals and group-by for the sheet table.
//
// Pure functions over the table the backend returned. Each column carries a
// `total` rule decided once in Rust (`data::total_for`): sum, mean, ratio,
// count or none. The totals row and the per-group rows both go through
// `aggregate`, so they cannot disagree about how a column adds up.
//
// No DOM here, so this file can be exercised outside the webview.

/** What a group of rows with no value in the grouping column is called. */
export const NOT_REPORTED = "(not reported)";

const round2 = (v) => Math.round(v * 100) / 100;

function text(value) {
  if (value === null || value === undefined) return "";
  if (typeof value === "boolean") return value ? "True" : "False";
  return String(value);
}

function rowsWord(n) {
  return `${n.toLocaleString()} ${n === 1 ? "row" : "rows"}`;
}

/**
 * Combine column `index` over `rows` by its rule.
 *
 * @returns {{value: number|null, note: string, kind: string} | null}
 *   `null` when the column is not totalled at all; `value: null` when it is
 *   totalled but no row reports it, which is shown as "not reported" rather
 *   than as a zero.
 */
export function aggregate(columns, rows, index) {
  const rule = columns[index].total || { kind: "none" };
  const numbers = () => rows.map((r) => r[index]).filter((v) => typeof v === "number");

  switch (rule.kind) {
    case "sum": {
      const vals = numbers();
      if (!vals.length) return { kind: "sum", value: null, note: "No row reports this column" };
      return {
        kind: "sum",
        value: round2(vals.reduce((a, b) => a + b, 0)),
        note: `Sum of ${vals.length === rows.length ? rowsWord(rows.length) : `the ${rowsWord(vals.length)} that report it`}`,
      };
    }
    case "mean": {
      const vals = numbers();
      if (!vals.length) return { kind: "mean", value: null, note: "No row reports this column" };
      return {
        kind: "mean",
        value: round2(vals.reduce((a, b) => a + b, 0) / vals.length),
        note: `Average of the ${rowsWord(vals.length)} that report it`,
      };
    }
    case "count": {
      const reported = rows.filter((r) => typeof r[index] === "boolean");
      const yes = reported.filter((r) => r[index] === true).length;
      return { kind: "count", value: yes, note: `True in ${yes} of ${rowsWord(reported.length)}` };
    }
    case "ratio": {
      const ni = columns.findIndex((c) => c.label === rule.numerator);
      const di = columns.findIndex((c) => c.label === rule.denominator);
      if (ni < 0 || di < 0) return { kind: "ratio", value: null, note: "Its inputs are not on this table" };
      // Only rows reporting both halves, so a missing capacity cannot inflate
      // a free percentage.
      let n = 0;
      let d = 0;
      for (const r of rows) {
        if (typeof r[ni] === "number" && typeof r[di] === "number") {
          n += r[ni];
          d += r[di];
        }
      }
      return {
        kind: "ratio",
        value: d > 0 ? round2((n / d) * rule.scale) : null,
        note: `${rule.numerator} over ${rule.denominator}, recomputed from the totals rather than averaged`,
      };
    }
    default:
      return null;
  }
}

/** One aggregate per column, `null` where the column is not totalled. */
export function totals(columns, rows) {
  return columns.map((_, i) => aggregate(columns, rows, i));
}

/**
 * Columns worth grouping by: anything that is not an amount. Text and yes/no
 * columns, plus numbers that are settings or identifiers (VLAN, MTU, speed),
 * which are exactly the numbers whose rule is `none`.
 *
 * Left out: columns no row reports, which would make one empty group, and
 * columns where every row differs (a name, a UUID, a serial), which would
 * make one group per row. Both are judged on `rows` as fetched.
 */
export function groupCandidates(columns, rows = []) {
  return columns
    .map((column, index) => ({ column, index }))
    .filter(({ column }) => column.kind !== "number" || (column.total?.kind ?? "none") === "none")
    .filter(({ index }) => {
      const values = rows.map((r) => text(r[index])).filter((v) => v !== "");
      if (rows.length && !values.length) return false;
      const distinct = new Set(values).size;
      return !(rows.length >= 3 && distinct === rows.length);
    });
}

/**
 * One row per distinct value of column `gi`, with a count and every totalled
 * column combined by its rule.
 *
 * Returns the grouped table plus `source`, which says how each grouped
 * column's grand total is computed from the underlying rows: `null` for the
 * group label, `"count"` for the row count, or the original column index. The
 * grand total is computed from the rows, never from the group rows, so a mean
 * stays a mean of rows rather than becoming a mean of means.
 */
export function groupBy(columns, rows, gi) {
  const groups = new Map();
  for (const row of rows) {
    const key = text(row[gi]);
    if (!groups.has(key)) groups.set(key, []);
    groups.get(key).push(row);
  }

  const totalled = columns
    .map((column, index) => ({ column, index }))
    .filter(({ column, index }) => index !== gi && (column.total?.kind ?? "none") !== "none");

  const outColumns = [
    { label: columns[gi].label, kind: "text", total: { kind: "none" } },
    { label: "Count", kind: "number", total: { kind: "sum" } },
    ...totalled.map(({ column }) => ({
      // A yes/no column becomes a count of True per group, and says so.
      label: column.total.kind === "count" ? `${column.label} (True)` : column.label,
      kind: "number",
      // A per-group count of True is itself an amount.
      total: column.total.kind === "count" ? { kind: "sum" } : column.total,
    })),
  ];

  const outRows = [];
  for (const [key, members] of groups) {
    outRows.push([
      key === "" ? NOT_REPORTED : key,
      members.length,
      ...totalled.map(({ index }) => aggregate(columns, members, index)?.value ?? null),
    ]);
  }

  return {
    columns: outColumns,
    rows: outRows,
    source: [null, "count", ...totalled.map(({ index }) => index)],
  };
}

/** Grand totals for a grouped table, computed from the underlying rows. */
export function groupedTotals(rawColumns, rawRows, source) {
  return source.map((s) => {
    if (s === null) return null;
    if (s === "count") return { kind: "sum", value: rawRows.length, note: `${rowsWord(rawRows.length)} in these groups` };
    return aggregate(rawColumns, rawRows, s);
  });
}

/** Page sizes offered, smallest first. `0` puts every row on one page. */
export const PAGE_SIZES = [5, 10, 25, 50, 100, 250, 500, 0];
export const DEFAULT_PAGE_SIZE = 25;

/**
 * Which slice of `length` rows page `page` shows, with `size` rows a page
 * (`0` for all of them).
 *
 * The page is clamped, so a filter that shrinks the table cannot leave the
 * view on a page that no longer exists.
 *
 * @returns {{page: number, pages: number, start: number, end: number}}
 *   zero-based; `start` inclusive, `end` exclusive.
 */
export function paginate(length, size, page) {
  if (!size || size <= 0 || length <= size) return { page: 0, pages: 1, start: 0, end: length };
  const pages = Math.ceil(length / size);
  const p = Math.min(Math.max(0, Math.trunc(page) || 0), pages - 1);
  return { page: p, pages, start: p * size, end: Math.min(length, (p + 1) * size) };
}
