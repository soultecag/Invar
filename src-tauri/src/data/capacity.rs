//! Cluster Capacity: one row per cluster, its hosts' cores and DRAM against
//! the VMs on them, and whether it could lose its largest host.
//!
//! Not an RVTools sheet. It answers the question people export RVTools to
//! work out in Excel: how committed is each cluster, and does it still have
//! N+1 headroom.
//!
//! Memory figures are *assigned* VM memory against host DRAM. That is what an
//! HA restart has to fit into, not what the VMs happen to be touching right
//! now, so the N+1 check is an estimate on the safe side of live usage. It
//! does not model HA admission control policies or reservations.

use super::fabric::{round2, Fabric, CLUSTER_PROPS, DATASTORE_PROPS, HOST_PROPS, VM_PROPS};
use super::snapshot::{InventorySnapshot, RowSource, SheetSpec};
use super::{Cell, Column, CLUSTER_CAPACITY};

pub fn columns() -> Vec<Column> {
    vec![
        Column::text("Cluster"),
        Column::text("Datacenter"),
        Column::bool("HA enabled"),
        Column::bool("DRS enabled"),
        Column::number("Hosts"),
        // Connected and not in maintenance: the hosts that can take load.
        Column::number("Hosts available"),
        Column::number("Cores"),
        Column::number("DRAM GiB"),
        Column::number("VMs"),
        Column::number("VMs powered on"),
        Column::number("vCPUs"),
        Column::number("vCPUs per Core"),
        Column::number("vRAM GiB"),
        Column::number("Running vRAM GiB"),
        Column::number("Running vRAM % of DRAM"),
        Column::number("Largest host DRAM GiB"),
        // DRAM of the available hosts, less the largest of them, less the
        // running VMs' memory. Negative means the cluster is short.
        Column::number("Spare after host loss GiB"),
        Column::bool("Survives host loss"),
        Column::number("Datastores"),
        Column::number("Storage capacity GiB"),
        Column::number("Storage free GiB"),
        Column::number("Storage free %"),
    ]
}

pub fn rows(snap: &InventorySnapshot) -> Result<Vec<(String, Vec<Cell>)>, String> {
    let fabric = Fabric::build(snap)?;
    let mut rows = Vec::with_capacity(fabric.clusters.len());

    for cluster in &fabric.clusters {
        let hosts: Vec<usize> = cluster.hosts.clone();
        let available: Vec<usize> =
            hosts.iter().copied().filter(|&h| fabric.hosts[h].available()).collect();

        let cores: i64 = hosts.iter().filter_map(|&h| fabric.hosts[h].cores).sum();
        let dram: f64 = hosts.iter().filter_map(|&h| fabric.hosts[h].dram_gib).sum();

        let vms: Vec<usize> = hosts.iter().flat_map(|&h| fabric.hosts[h].vms.clone()).collect();
        let vcpus: i64 = vms.iter().map(|&v| fabric.vms[v].vcpus).sum();
        let vram: f64 = vms.iter().map(|&v| fabric.vms[v].memory_gib).sum();
        let running = vms.iter().filter(|&&v| fabric.vms[v].running()).count();
        let running_vram: f64 = hosts.iter().map(|&h| fabric.running_vram_gib(h)).sum();

        // N+1 against the hosts that are actually up. A host already in
        // maintenance is capacity the cluster has lost before the failure.
        let available_dram: Vec<f64> =
            available.iter().filter_map(|&h| fabric.hosts[h].dram_gib).collect();
        let largest = available_dram.iter().copied().fold(None, |m: Option<f64>, d| {
            Some(m.map_or(d, |m| m.max(d)))
        });
        let spare = largest.map(|l| round2(available_dram.iter().sum::<f64>() - l - running_vram));

        // Storage is every datastore any member host mounts. A shared
        // datastore therefore appears under each cluster that mounts it,
        // which is why these columns are never totalled across rows.
        let mut stores: Vec<usize> =
            hosts.iter().flat_map(|&h| fabric.hosts[h].datastores.clone()).collect();
        stores.sort_unstable();
        stores.dedup();
        let capacity: Option<f64> = stores
            .iter()
            .map(|&d| fabric.datastores[d].capacity_gib)
            .sum::<Option<f64>>();
        let free: Option<f64> =
            stores.iter().map(|&d| fabric.datastores[d].free_gib).sum::<Option<f64>>();

        let ratio = |num: f64, den: f64, scale: f64| {
            (den > 0.0).then(|| round2(num / den * scale))
        };

        rows.push((
            cluster.moref.clone(),
            vec![
                Cell::Text(cluster.name.clone()),
                Cell::opt_text(snap.paths.datacenter_of(&cluster.moref)),
                Cell::opt_bool(cluster.ha_enabled),
                Cell::opt_bool(cluster.drs_enabled),
                Cell::Number(hosts.len() as f64),
                Cell::Number(available.len() as f64),
                Cell::Number(cores as f64),
                Cell::Number(round2(dram)),
                Cell::Number(vms.len() as f64),
                Cell::Number(running as f64),
                Cell::Number(vcpus as f64),
                Cell::opt_num(ratio(vcpus as f64, cores as f64, 1.0)),
                Cell::Number(round2(vram)),
                Cell::Number(round2(running_vram)),
                Cell::opt_num(ratio(running_vram, dram, 100.0)),
                Cell::opt_num(largest),
                Cell::opt_num(spare),
                // No available host means there is no N+1 question to answer;
                // empty, not False, so it does not count as a failed check.
                Cell::opt_bool(spare.map(|s| s >= 0.0)),
                Cell::Number(stores.len() as f64),
                Cell::opt_num(capacity.map(round2)),
                Cell::opt_num(free.map(round2)),
                Cell::opt_num(match (capacity, free) {
                    (Some(c), Some(f)) => ratio(f, c, 100.0),
                    _ => None,
                }),
            ],
        ));
    }

    Ok(rows)
}

pub const SPEC: SheetSpec = SheetSpec {
    name: CLUSTER_CAPACITY,
    columns,
    vm_props: &[VM_PROPS],
    host_props: &[HOST_PROPS],
    dvs_props: &[],
    dvpg_props: &[],
    cluster_props: &[CLUSTER_PROPS],
    datastore_props: &[DATASTORE_PROPS],
    rp_props: &[],
    wants_licenses: false,
    wants_about: false,
    wants_files: false,
    perf: crate::data::perf::Targets::NONE,
    // One row per cluster. Its Datacenter is a column of its own above, since
    // the generic location columns describe VMs and hosts.
    source: RowSource::None,
    rows,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::fabric::test_support::estate;
    use crate::data::snapshot::test_support::{cells, col};

    fn row(name: &str) -> Vec<Cell> {
        cells(rows(&estate()).expect("estate builds"))
            .into_iter()
            .find(|r| matches!(&r[0], Cell::Text(n) if n == name))
            .unwrap_or_else(|| panic!("no row for {name}"))
    }

    fn num(r: &[Cell], label: &str) -> f64 {
        match &r[col(&columns(), label)] {
            Cell::Number(n) => *n,
            other => panic!("{label} is {other:?}"),
        }
    }

    fn flag(r: &[Cell], label: &str) -> Option<bool> {
        match &r[col(&columns(), label)] {
            Cell::Bool(b) => Some(*b),
            Cell::Empty => None,
            other => panic!("{label} is {other:?}"),
        }
    }

    #[test]
    fn one_row_per_cluster_and_none_for_standalone_hosts() {
        assert_eq!(rows(&estate()).unwrap().len(), 2);
    }

    #[test]
    fn hosts_cores_and_dram_add_up_per_cluster() {
        let r = row("prod");
        assert_eq!(num(&r, "Hosts"), 3.0);
        assert_eq!(num(&r, "Cores"), 80.0);
        // DRAM, not the tiered total, which is five times this in the fixture.
        assert_eq!(num(&r, "DRAM GiB"), 640.0);
    }

    #[test]
    fn vms_exclude_vcls_and_running_memory_excludes_powered_off() {
        let r = row("prod");
        assert_eq!(num(&r, "VMs"), 4.0);
        assert_eq!(num(&r, "VMs powered on"), 3.0);
        assert_eq!(num(&r, "vRAM GiB"), 208.0);
        assert_eq!(num(&r, "Running vRAM GiB"), 192.0);
        assert_eq!(num(&r, "Running vRAM % of DRAM"), 30.0);
        assert_eq!(num(&r, "vCPUs per Core"), 0.38);
    }

    /// 640 GiB of DRAM, the largest host 256 GiB, 192 GiB running: 192 GiB
    /// spare after losing the largest host, so it survives.
    #[test]
    fn n_plus_one_subtracts_the_largest_available_host() {
        let r = row("prod");
        assert_eq!(num(&r, "Largest host DRAM GiB"), 256.0);
        assert_eq!(num(&r, "Spare after host loss GiB"), 192.0);
        assert_eq!(flag(&r, "Survives host loss"), Some(true));
    }

    /// A one-host cluster running anything cannot lose that host.
    #[test]
    fn a_single_host_cluster_running_vms_fails_n_plus_one() {
        let r = row("lab");
        assert_eq!(num(&r, "Spare after host loss GiB"), -16.0);
        assert_eq!(flag(&r, "Survives host loss"), Some(false));
        assert_eq!(flag(&r, "HA enabled"), Some(false));
    }

    #[test]
    fn storage_counts_each_datastore_a_member_host_mounts_once() {
        let r = row("prod");
        // shared, local1, empty.
        assert_eq!(num(&r, "Datastores"), 3.0);
        assert_eq!(num(&r, "Storage capacity GiB"), 4708.0);
        assert_eq!(num(&r, "Storage free GiB"), 1380.0);
    }

    /// With every host in maintenance there is nothing to fail over to, so
    /// the check is empty rather than a False that would count as a failure.
    #[test]
    fn no_available_host_leaves_the_check_empty() {
        use crate::data::fabric::test_support::{cluster, host};
        let snap = InventorySnapshot::from_parts(
            Vec::new(),
            vec![host("host-1", "esx1", 8, 64, "connected", true)],
        )
        .with_clusters(vec![cluster("domain-c1", "idle", Some(true), &["host-1"])]);
        let r = &cells(rows(&snap).unwrap())[0];
        assert_eq!(num(r, "Hosts available"), 0.0);
        assert_eq!(flag(r, "Survives host loss"), None);
    }
}
