//! Table model shared by every sheet.
//!
//! Each fetcher declares its columns once and emits rows against them. The
//! renderer and the xlsx writer both consume `Table`, so a cross-cutting column
//! like `VI SDK Server` is appended in two generic places rather than edited
//! into ~24 per-table definitions.

pub mod capacity;
pub mod common;
pub mod drift;
pub mod dvport;
pub mod dvswitch;
pub mod exceptions;
pub mod fabric;
pub mod hostnet;
pub mod impact;
pub mod insights;
pub mod perf;
pub mod performance;
pub mod snapshot;
pub mod topology;
pub mod vcd;
pub mod vcluster;
pub mod vcpu;
pub mod vdatastore;
pub mod vdisk;
pub mod vfileinfo;
pub mod vhba;
pub mod vhealth;
pub mod vhost;
pub mod vinfo;
pub mod vlicense;
pub mod vmemory;
pub mod vmultipath;
pub mod vnetwork;
pub mod vnic;
pub mod vpartition;
pub mod vport;
pub mod vrp;
pub mod vsc_vmk;
pub mod vsource;
pub mod vsnapshot;
pub mod vswitch;
pub mod vtools;
pub mod vusb;

use serde::Serialize;
use snapshot::SheetSpec;

/// Every sheet the app knows about, in tab order.
///
/// This is the single registry: `list_sheets`, `fetch_sheet` and the export all
/// drive off it, so adding a sheet is one module plus one line here.
/// RVTools' own sheet order, so tabs and the export line up with a real
/// RVTools workbook. `export.rs` re-orders anyway via `RVTOOLS_SHEET_ORDER`;
/// this is what the UI shows.
pub const SHEETS: &[&SheetSpec] = &[
    &vinfo::SPEC,
    &vcpu::SPEC,
    &vmemory::SPEC,
    &vdisk::SPEC,
    &vpartition::SPEC,
    &vnetwork::SPEC,
    &vcd::SPEC,
    &vusb::SPEC,
    &vsnapshot::SPEC,
    &vtools::SPEC,
    &vsource::SPEC,
    &vrp::SPEC,
    &vcluster::SPEC,
    &vhost::SPEC,
    &vhba::SPEC,
    &vnic::SPEC,
    &vswitch::SPEC,
    &vport::SPEC,
    &dvswitch::SPEC,
    &dvport::SPEC,
    &vsc_vmk::SPEC,
    &vdatastore::SPEC,
    &vmultipath::SPEC,
    &vfileinfo::SPEC,
    &vlicense::SPEC,
    &vhealth::SPEC,
    // Not RVTools sheets, so they sit after the 26 that are. `export.rs`
    // appends anything absent from `RVTOOLS_SHEET_ORDER` rather than dropping
    // it, so the workbook carries them too.
    &capacity::SPEC,
    &performance::VHOST_SPEC,
    &performance::VINFO_SPEC,
    &drift::SPEC,
    &exceptions::SPEC,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ColumnKind {
    Text,
    Number,
    Bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Column {
    /// RVTools' exact label, so exports match its sheets.
    pub label: String,
    pub kind: ColumnKind,
    /// How the UI's totals row and group-by summaries combine this column.
    /// Filled in by [`Table::new`] from [`total_for`], so no sheet states it.
    pub total: Total,
}

impl Column {
    pub fn text(label: &str) -> Self {
        Self { label: label.into(), kind: ColumnKind::Text, total: Total::None }
    }
    pub fn number(label: &str) -> Self {
        Self { label: label.into(), kind: ColumnKind::Number, total: Total::None }
    }
    pub fn bool(label: &str) -> Self {
        Self { label: label.into(), kind: ColumnKind::Bool, total: Total::None }
    }
}

/// How a column adds up, for the totals row under every sheet and for the
/// per-group rows of a group-by.
///
/// UI only. The workbook stays in RVTools' shape, which has no totals row, so
/// the xlsx and CSV writers ignore this.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Total {
    /// Added up: counts, capacities, sizes, reservations.
    Sum,
    /// Averaged over the rows that report a value. Usage percentages, where
    /// the columns needed to recompute them exactly are not on the sheet.
    Mean,
    /// Recomputed from two other columns' sums, never averaged. `Free %` over
    /// a set of datastores is their total free space over their total
    /// capacity; the mean of the per-row percentages would weight a 10 GiB
    /// datastore the same as a 10 TiB one.
    Ratio { numerator: String, denominator: String, scale: f64 },
    /// How many rows are True. Only booleans.
    Count,
    /// Not totalled: identifiers, settings, speeds and limits, which mean
    /// nothing added up. Text columns are always this.
    None,
}

/// The sheet that rolls clusters up against their hosts. Named once because
/// [`total_for`] and [`group_of`] refer to it as well as its own module.
pub const CLUSTER_CAPACITY: &str = "Cluster Capacity";

/// Number columns that mean nothing summed. Matched by label across every
/// sheet, because a `Speed` or an `MTU` is a setting wherever it appears.
///
/// `Limit` is here because vSphere reports "unlimited" as `-1`; adding those
/// up produces a number that describes nothing. Reservations, by contrast, are
/// real amounts and are summed.
const NOT_TOTALLED: &[&str] = &[
    // Identifiers and positions.
    "VLAN", "Disk Key", "Unit #", "Unit number",
    // Link and CPU speeds, frame sizes.
    "Speed", "MTU", "Max MTU",
    // Per-object shape rather than an amount.
    "Cores p/s", "Cores per CPU", "NUMA nodes", "GMT Offset", "Uptime days",
    // Shares are relative weights and limits are ceilings, often -1.
    "Shares", "CPU shares", "Mem shares", "Limit", "CPU limit", "Mem limit",
    // Settings.
    "Boot delay", "Boot retry delay", "Failover Level", "DRS vmotion rate",
    "DPM Host Power Action Rate", "SIOC Threshold", "Queue depth",
    // Traffic shaping, configured per port group rather than consumed.
    "Width", "Peak", "Burst", "In Avg", "In Peak", "In Burst", "Out Avg", "Out Peak",
    "Out Burst",
    // vLicense counts in whatever unit each licence uses (CPUs, cores,
    // instances), so a sum across rows mixes units.
    "Total", "Used",
    // Cluster Drift: per-setting counts of the same hosts, over and over.
    "Hosts agreeing", "Hosts compared",
];

/// Usage percentages that can only be averaged.
const MEAN: &[&str] = &["CPU usage %", "Memory usage %", "CPU Usage (%)", "Memory Usage (%)"];

/// How `label` on `sheet` adds up. The one place this is decided, so the
/// totals row and the group-by rows cannot disagree.
pub fn total_for(sheet: &str, column: &Column) -> Total {
    match column.kind {
        ColumnKind::Text => Total::None,
        ColumnKind::Bool => Total::Count,
        ColumnKind::Number => number_total(sheet, &column.label),
    }
}

fn number_total(sheet: &str, label: &str) -> Total {
    let ratio = |numerator: &str, denominator: &str, scale: f64| Total::Ratio {
        numerator: numerator.into(),
        denominator: denominator.into(),
        scale,
    };
    match (sheet, label) {
        // Cluster Capacity counts a datastore under every cluster that mounts
        // it, so its storage figures overlap between rows and must not be
        // added up, nor a ratio built from those sums.
        (CLUSTER_CAPACITY, l) if l.starts_with("Storage") || l == "Datastores" => Total::None,
        // A largest host and the spare left after losing it are per-cluster
        // facts; summed across clusters they describe no failure at all.
        (CLUSTER_CAPACITY, "Largest host DRAM GiB" | "Spare after host loss GiB") => Total::None,
        (CLUSTER_CAPACITY, "vCPUs per Core") => ratio("vCPUs", "Cores", 1.0),
        (CLUSTER_CAPACITY, "Running vRAM % of DRAM") => ratio("Running vRAM GiB", "DRAM GiB", 100.0),
        ("vHost", "VMs per Core") => ratio("# VMs total", "# Cores", 1.0),
        ("vHost", "vCPUs per Core") => ratio("# vCPUs", "# Cores", 1.0),
        // vDatastore and vPartition both carry the pair.
        (_, "Free %") => ratio("Free MiB", "Capacity MiB", 100.0),
        (_, l) if MEAN.contains(&l) => Total::Mean,
        (_, l) if NOT_TOTALLED.contains(&l) => Total::None,
        _ => Total::Sum,
    }
}

/// Sidebar section a sheet belongs to.
///
/// Kept here beside [`SHEETS`] rather than as a `SheetSpec` field for the same
/// reason as [`empty_note_for`]: adding a section should not mean editing every
/// spec. A test fails if a registered sheet falls through to `Other`.
pub fn group_of(sheet: &str) -> &'static str {
    match sheet {
        CLUSTER_CAPACITY => "Overview",
        "vInfo" | "vCPU" | "vMemory" | "vDisk" | "vPartition" | "vNetwork" | "vCD" | "vUSB"
        | "vSnapshot" | "vTools" => "Virtual machines",
        "vCluster" | "vHost" | "vRP" => "Compute",
        "vDatastore" | "vHBA" | "vMultiPath" | "vFileInfo" => "Storage",
        "vNIC" | "vSwitch" | "vPort" | "dvSwitch" | "dvPort" | "vSC_VMK" => "Networking",
        performance::VHOST_PERFORMANCE | performance::VINFO_PERFORMANCE => "Performance",
        "vHealth" | "Cluster Drift" | "Exceptions" => "Health",
        "vSource" | "vLicense" => "System",
        _ => "Other",
    }
}

/// What the sidebar needs to know about a sheet.
#[derive(Debug, Clone, Serialize)]
pub struct SheetInfo {
    pub name: &'static str,
    pub group: &'static str,
}

/// Every registered sheet with its sidebar section, in registry order.
pub fn sheet_infos() -> Vec<SheetInfo> {
    SHEETS
        .iter()
        .map(|s| SheetInfo { name: s.name, group: group_of(s.name) })
        .collect()
}

#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum Cell {
    Text(String),
    Number(f64),
    Bool(bool),
    Empty,
}

impl Cell {
    /// A missing value stays empty rather than becoming `0` or `"unknown"` —
    /// in an inventory, "not reported" and "zero" are different facts.
    pub fn opt_text(v: Option<String>) -> Self {
        v.map(Cell::Text).unwrap_or(Cell::Empty)
    }
    pub fn opt_num<T: Into<f64>>(v: Option<T>) -> Self {
        v.map(|n| Cell::Number(n.into())).unwrap_or(Cell::Empty)
    }
    pub fn opt_bool(v: Option<bool>) -> Self {
        v.map(Cell::Bool).unwrap_or(Cell::Empty)
    }
}

impl From<String> for Cell {
    fn from(s: String) -> Self {
        Cell::Text(s)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Table {
    /// RVTools sheet name, e.g. `vInfo`.
    pub name: String,
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<Cell>>,
    /// Per-vCenter failures that did not stop the rest of the fetch. Shown in
    /// the UI: a short list that looks complete is the worst outcome for an
    /// inventory tool.
    #[serde(default)]
    pub warnings: Vec<String>,
    /// What zero rows means on this sheet, when it does not mean "no data".
    /// `None` leaves the UI's generic wording in place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub empty_note: Option<String>,
}

/// What an empty sheet means, for the sheets where no rows is the *good*
/// result.
///
/// Most sheets enumerate objects, so zero rows means the vCenter held none of
/// them. A findings sheet inverts that: zero rows is a clean bill of health,
/// and telling the reader "the vCenter reported no objects of this kind" turns
/// a verified-healthy result into something that reads like a broken query.
///
/// Kept here beside [`SHEETS`] rather than as a `SheetSpec` field so that
/// adding one does not mean editing all 26 existing specs — the same reason
/// `VI SDK Server` is appended generically rather than restated per sheet.
fn empty_note_for(sheet: &str) -> Option<&'static str> {
    match sheet {
        "Cluster Drift" => Some(
            "No drift found. Every host agrees with the rest of its cluster on all \
             the settings compared, which is the result you want. Clusters of one \
             host, and settings no host reported, are not compared. The sheet's notes \
             say why.",
        ),
        "vHealth" => Some(
            "No health findings. RVTools' checks all passed against this inventory.",
        ),
        "Exceptions" => Some(
            "No per-VM overrides. Every VM is treated the way its cluster says, which \
             is the simpler estate to reason about. DRS rules and per-VM DRS \
             automation are not covered yet. The sheet's notes say why.",
        ),
        _ => None,
    }
}

/// The source-vCenter column RVTools puts on nearly every sheet. Appended
/// generically so no fetcher has to remember it.
pub const VI_SDK_SERVER: &str = "VI SDK Server";

/// The source vCenter's instance UUID, RVTools' companion to `VI SDK Server`
/// and appended the same way.
///
/// A hostname is not a stable identity — a vCenter can be renamed, and two
/// estates can each have a `vcenter01`. The instance UUID is what says two
/// exports came from the same server. Red Hat's Migration Advisor rejects an
/// RVTools upload that lacks it.
pub const VI_SDK_UUID: &str = "VI SDK UUID";

/// Where an object sits in the inventory. RVTools carries these on nearly every
/// sheet; like `VI SDK Server` they are appended in one place rather than
/// restated by ~20 sheet modules.
pub const DATACENTER: &str = "Datacenter";
pub const CLUSTER: &str = "Cluster";
pub const FOLDER: &str = "Folder";

impl Table {
    pub fn new(name: &str, columns: Vec<Column>) -> Self {
        let columns = columns
            .into_iter()
            .map(|mut c| {
                c.total = total_for(name, &c);
                c
            })
            .collect();
        Self {
            name: name.into(),
            columns,
            rows: Vec::new(),
            warnings: Vec::new(),
            empty_note: empty_note_for(name).map(str::to_string),
        }
    }

    /// Append rows from one vCenter, tagging each with its inventory location
    /// and its source server.
    ///
    /// `rows` carries the moref of the object each row describes, so the
    /// location columns can be resolved here rather than in every sheet.
    pub fn extend_from(
        &mut self,
        server: &str,
        instance_uuid: Option<&str>,
        rows: Vec<(String, Vec<Cell>)>,
        source: snapshot::RowSource,
        paths: &snapshot::PathIndex,
    ) {
        for (moref, mut row) in rows {
            match source {
                snapshot::RowSource::Vm => {
                    row.push(Cell::opt_text(paths.datacenter_of(&moref)));
                    row.push(Cell::opt_text(paths.cluster_of_vm(&moref)));
                    row.push(Cell::opt_text(paths.folder_of(&moref)));
                }
                snapshot::RowSource::Host => {
                    row.push(Cell::opt_text(paths.datacenter_of(&moref)));
                    row.push(Cell::opt_text(paths.cluster_of_host(&moref)));
                }
                snapshot::RowSource::None => {}
            }
            row.push(Cell::Text(server.to_string()));
            row.push(Cell::opt_text(instance_uuid.map(str::to_string)));
            self.rows.push(row);
        }
    }

    /// Call once after construction so the appended columns line up with the
    /// values `extend_from` pushes. Order matters and mirrors RVTools: the
    /// location columns sit before `VI SDK Server`, which is always last.
    ///
    /// vHost carries `Datacenter` and `Cluster` but no `Folder` — a host's
    /// folder is the datacenter's `host` folder, which RVTools does not show.
    /// vHealth carries none of them: its sheet is three columns wide.
    pub fn with_location_columns(mut self, source: snapshot::RowSource) -> Self {
        match source {
            snapshot::RowSource::Vm => {
                self.columns.push(Column::text(DATACENTER));
                self.columns.push(Column::text(CLUSTER));
                self.columns.push(Column::text(FOLDER));
            }
            snapshot::RowSource::Host => {
                self.columns.push(Column::text(DATACENTER));
                self.columns.push(Column::text(CLUSTER));
            }
            snapshot::RowSource::None => {}
        }
        self
    }

    /// Call once after construction so `VI SDK Server` lines up with the value
    /// `extend_from` appends.
    pub fn with_source_column(mut self) -> Self {
        self.columns.push(Column::text(VI_SDK_SERVER));
        self.columns.push(Column::text(VI_SDK_UUID));
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every registered sheet's columns, as `Table::new` would label them.
    fn table_of(spec: &snapshot::SheetSpec) -> Table {
        Table::new(spec.name, (spec.columns)())
            .with_location_columns(spec.source)
            .with_source_column()
    }

    #[test]
    fn every_sheet_has_a_sidebar_section() {
        for spec in SHEETS {
            assert_ne!(group_of(spec.name), "Other", "{} has no sidebar section", spec.name);
        }
    }

    /// A ratio names its inputs by label. A renamed column would leave the
    /// ratio pointing at nothing and the totals cell silently blank, which is
    /// the failure this codebase guards against everywhere else.
    #[test]
    fn every_ratio_names_columns_its_sheet_has() {
        for spec in SHEETS {
            let table = table_of(spec);
            for col in &table.columns {
                if let Total::Ratio { numerator, denominator, .. } = &col.total {
                    for input in [numerator, denominator] {
                        let found = table.columns.iter().find(|c| &c.label == input);
                        assert!(
                            found.is_some_and(|c| c.kind == ColumnKind::Number),
                            "{} / {}: ratio input {input} is not a number column on the sheet",
                            spec.name,
                            col.label
                        );
                    }
                }
            }
        }
    }

    /// Stale entries in the label lists would hide a typo that leaves a real
    /// column summed when it should not be.
    #[test]
    fn every_listed_label_is_a_number_column_somewhere() {
        let numbers: Vec<String> = SHEETS
            .iter()
            .flat_map(|s| table_of(s).columns)
            .filter(|c| c.kind == ColumnKind::Number)
            .map(|c| c.label)
            .collect();
        for label in NOT_TOTALLED.iter().chain(MEAN) {
            assert!(numbers.iter().any(|n| n == label), "{label} is listed but no sheet has it");
        }
    }

    #[test]
    fn totals_follow_the_column_meaning() {
        let find = |sheet: &str, label: &str| {
            let spec = SHEETS.iter().find(|s| s.name == sheet).expect("sheet");
            table_of(spec)
                .columns
                .into_iter()
                .find(|c| c.label == label)
                .unwrap_or_else(|| panic!("{sheet} has no {label}"))
                .total
        };
        assert_eq!(find("vInfo", "Memory"), Total::Sum);
        assert_eq!(find("vInfo", "Template"), Total::Count);
        assert_eq!(find("vInfo", "VM"), Total::None);
        assert_eq!(find("vInfo", "CPU Usage (%)"), Total::Mean);
        assert_eq!(find("vHost", "Speed"), Total::None);
        assert_eq!(find("vNIC", "Speed"), Total::None);
        assert_eq!(
            find("vDatastore", "Free %"),
            Total::Ratio {
                numerator: "Free MiB".into(),
                denominator: "Capacity MiB".into(),
                scale: 100.0
            }
        );
        // Appended columns are text and never totalled.
        assert_eq!(find("vInfo", VI_SDK_SERVER), Total::None);
    }
}
