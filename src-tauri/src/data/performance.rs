//! vHost Performance and vInfo Performance: the newest realtime sample of
//! CPU, memory, network and disk, per host and per VM.
//!
//! Not RVTools sheets. They answer "what is busy right now", which the
//! inventory sheets cannot: `summary.quickStats` carries CPU and memory but no
//! network or disk. Every value is one 20-second sample, not an average over a
//! longer period, and `Sampled` says when it was taken.
//!
//! The samples come from `data::perf`, fetched into the snapshot only when one
//! of these sheets is asked for. Rows stay for every host and VM: one that has
//! no sample (powered off, disconnected, or failed and named in a warning)
//! keeps its row with empty cells rather than dropping out of the count.

use super::common::{VmContext, VM_CONTEXT_PROPS};
use super::perf::{self, Sample, Targets};
use super::snapshot::{InventorySnapshot, RowSource, SheetSpec};
use super::{Cell, Column};

pub const VHOST_PERFORMANCE: &str = "vHost Performance";
pub const VINFO_PERFORMANCE: &str = "vInfo Performance";

const KIB_PER_MIB: f64 = 1024.0;
const KIB_PER_GIB: f64 = 1024.0 * 1024.0;

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// One counter off a sample, converted.
fn value(sample: Option<&Sample>, counter: &str, convert: fn(f64) -> f64) -> Cell {
    Cell::opt_num(sample.and_then(|s| s.get(counter)).map(convert))
}

/// vSphere reports every percentage in hundredths of a percent.
fn percent(v: f64) -> f64 {
    round2(v / 100.0)
}

fn as_is(v: f64) -> f64 {
    v
}

fn kib_to_mib(v: f64) -> f64 {
    round2(v / KIB_PER_MIB)
}

fn kib_to_gib(v: f64) -> f64 {
    round2(v / KIB_PER_GIB)
}

fn sampled(sample: Option<&Sample>) -> Cell {
    Cell::opt_text(sample.and_then(|s| s.at.clone()))
}

// ---- vHost Performance ----

fn host_columns() -> Vec<Column> {
    vec![
        Column::text("Host"),
        Column::text("Connection state"),
        Column::number("CPU Usage (%)"),
        Column::number("CPU Usage MHz"),
        Column::number("Memory Usage (%)"),
        Column::number("Memory Consumed GiB"),
        Column::number("Network KBps"),
        Column::number("Disk KBps"),
        Column::text("Sampled"),
    ]
}

fn host_rows(snap: &InventorySnapshot) -> Result<Vec<(String, Vec<Cell>)>, String> {
    let mut rows = Vec::with_capacity(snap.hosts.len());
    for host in &snap.hosts {
        let name = host
            .str_prop("name")
            .ok_or_else(|| format!("HostSystem {} returned no name property", host.moref))?;
        let s = snap.perf.sample(&host.moref);
        rows.push((
            host.moref.clone(),
            vec![
                Cell::Text(name),
                Cell::opt_text(host.str_prop("runtime.connectionState")),
                value(s, perf::CPU_USAGE, percent),
                value(s, perf::CPU_MHZ, as_is),
                value(s, perf::MEM_USAGE, percent),
                value(s, perf::MEM_CONSUMED, kib_to_gib),
                value(s, perf::NET_USAGE, as_is),
                value(s, perf::DISK_USAGE, as_is),
                sampled(s),
            ],
        ));
    }
    Ok(rows)
}

pub const VHOST_SPEC: SheetSpec = SheetSpec {
    name: VHOST_PERFORMANCE,
    columns: host_columns,
    vm_props: &[],
    host_props: &[perf::HOST_PROPS],
    dvs_props: &[],
    dvpg_props: &[],
    cluster_props: &[],
    datastore_props: &[],
    rp_props: &[],
    wants_licenses: false,
    wants_about: false,
    wants_files: false,
    perf: Targets::HOSTS,
    source: RowSource::Host,
    rows: host_rows,
};

// ---- vInfo Performance ----

fn vm_columns() -> Vec<Column> {
    vec![
        Column::text("VM"),
        Column::text("Powerstate"),
        Column::number("CPU Usage (%)"),
        Column::number("CPU Usage MHz"),
        Column::number("Memory Usage (%)"),
        Column::number("Memory Active MiB"),
        Column::number("Memory Consumed MiB"),
        Column::number("Network KBps"),
        Column::number("Disk KBps"),
        Column::text("Host"),
        Column::text("Sampled"),
    ]
}

/// Every VM except templates, which can never run and so never have a
/// sample, and vCLS VMs, which `VmContext` excludes everywhere.
fn vm_rows(snap: &InventorySnapshot) -> Result<Vec<(String, Vec<Cell>)>, String> {
    let mut rows = Vec::with_capacity(snap.vms.len());
    for vm in &snap.vms {
        let Some(ctx) = VmContext::from(vm, &snap.host_names)? else {
            continue;
        };
        if ctx.template == Some(true) {
            continue;
        }
        let s = snap.perf.sample(&vm.moref);
        rows.push((
            vm.moref.clone(),
            vec![
                Cell::Text(ctx.name),
                Cell::opt_text(ctx.power_state),
                value(s, perf::CPU_USAGE, percent),
                value(s, perf::CPU_MHZ, as_is),
                value(s, perf::MEM_USAGE, percent),
                value(s, perf::MEM_ACTIVE, kib_to_mib),
                value(s, perf::MEM_CONSUMED, kib_to_mib),
                value(s, perf::NET_USAGE, as_is),
                value(s, perf::DISK_USAGE, as_is),
                Cell::opt_text(ctx.host),
                sampled(s),
            ],
        ));
    }
    Ok(rows)
}

pub const VINFO_SPEC: SheetSpec = SheetSpec {
    name: VINFO_PERFORMANCE,
    columns: vm_columns,
    vm_props: &[VM_CONTEXT_PROPS, perf::VM_PROPS],
    host_props: &[perf::HOST_PROPS],
    dvs_props: &[],
    dvpg_props: &[],
    cluster_props: &[],
    datastore_props: &[],
    rp_props: &[],
    wants_licenses: false,
    wants_about: false,
    wants_files: false,
    perf: Targets::VMS,
    source: RowSource::Vm,
    rows: vm_rows,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::perf::test_support::sample;
    use crate::data::perf::Perf;
    use crate::data::snapshot::test_support::{cells, col, host, vm};
    use std::collections::HashMap;

    const AT: &str = "2026-12-05T13:40:00Z";

    fn n(c: &Cell) -> Option<f64> {
        match c {
            Cell::Number(v) => Some(*v),
            _ => None,
        }
    }

    fn t(c: &Cell) -> Option<&str> {
        match c {
            Cell::Text(v) => Some(v.as_str()),
            _ => None,
        }
    }

    fn empty(c: &Cell) -> bool {
        matches!(c, Cell::Empty)
    }

    fn snap() -> InventorySnapshot {
        let mut samples = HashMap::new();
        samples.insert(
            "host-1".to_string(),
            sample(
                AT,
                &[
                    (perf::CPU_USAGE, 4250.0),
                    (perf::CPU_MHZ, 21000.0),
                    (perf::MEM_USAGE, 6125.0),
                    (perf::MEM_CONSUMED, 201_326_592.0), // 192 GiB in KiB
                    (perf::NET_USAGE, 840.0),
                    (perf::DISK_USAGE, 12_500.0),
                ],
            ),
        );
        samples.insert(
            "vm-1".to_string(),
            sample(
                AT,
                &[
                    (perf::CPU_USAGE, 1890.0),
                    (perf::MEM_ACTIVE, 2_097_152.0),   // 2048 MiB in KiB
                    (perf::MEM_CONSUMED, 8_388_608.0), // 8192 MiB
                ],
            ),
        );
        InventorySnapshot::from_parts(
            vec![
                vm("vm-1", &[("name", "app01"), ("runtime.powerState", "poweredOn"), ("runtime.host", "host-1")]),
                vm("vm-2", &[("name", "app02"), ("runtime.powerState", "poweredOff"), ("runtime.host", "host-1")]),
                vm("vm-3", &[("name", "tpl"), ("config.template", "true"), ("runtime.host", "host-1")]),
                vm("vm-4", &[("name", "vCLS-abc"), ("runtime.powerState", "poweredOn"), ("runtime.host", "host-1")]),
            ],
            vec![
                host("host-1", &[("name", "esx01"), ("runtime.connectionState", "connected")]),
                host("host-2", &[("name", "esx02"), ("runtime.connectionState", "disconnected")]),
            ],
        )
        .with_perf(Perf { samples, ..Default::default() })
    }

    #[test]
    fn host_values_are_converted_to_the_units_their_labels_name() {
        let cols = host_columns();
        let rows = cells(host_rows(&snap()).unwrap());
        let r = &rows[0];
        assert_eq!(n(&r[col(&cols, "CPU Usage (%)")]), Some(42.5));
        assert_eq!(n(&r[col(&cols, "CPU Usage MHz")]), Some(21000.0));
        assert_eq!(n(&r[col(&cols, "Memory Usage (%)")]), Some(61.25));
        assert_eq!(n(&r[col(&cols, "Memory Consumed GiB")]), Some(192.0));
        assert_eq!(n(&r[col(&cols, "Network KBps")]), Some(840.0));
        assert_eq!(t(&r[col(&cols, "Sampled")]), Some(AT));
    }

    /// A host with no sample keeps its row, and says why it has none.
    #[test]
    fn an_unsampled_host_keeps_its_row_with_empty_cells() {
        let cols = host_columns();
        let rows = cells(host_rows(&snap()).unwrap());
        assert_eq!(rows.len(), 2);
        let r = &rows[1];
        assert_eq!(t(&r[col(&cols, "Connection state")]), Some("disconnected"));
        assert!(empty(&r[col(&cols, "CPU Usage (%)")]));
        assert!(empty(&r[col(&cols, "Sampled")]));
    }

    #[test]
    fn vm_rows_skip_templates_and_vcls_but_keep_powered_off_vms() {
        let cols = vm_columns();
        let rows = cells(vm_rows(&snap()).unwrap());
        let names: Vec<Option<&str>> = rows.iter().map(|r| t(&r[col(&cols, "VM")])).collect();
        assert_eq!(names, vec![Some("app01"), Some("app02")]);
        let on = &rows[0];
        assert_eq!(n(&on[col(&cols, "CPU Usage (%)")]), Some(18.9));
        assert_eq!(n(&on[col(&cols, "Memory Active MiB")]), Some(2048.0));
        assert_eq!(n(&on[col(&cols, "Memory Consumed MiB")]), Some(8192.0));
        assert!(empty(&on[col(&cols, "Network KBps")]), "a counter not reported stays empty, not 0");
        assert_eq!(t(&on[col(&cols, "Host")]), Some("esx01"));
        assert!(empty(&rows[1][col(&cols, "CPU Usage (%)")]));
    }

    #[test]
    fn the_specs_ask_for_their_own_entity_kind_only() {
        assert_eq!(VHOST_SPEC.perf, Targets::HOSTS);
        assert_eq!(VINFO_SPEC.perf, Targets::VMS);
    }
}
