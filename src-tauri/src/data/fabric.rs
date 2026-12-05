//! The estate as a graph: hosts in clusters, datastores mounted by hosts, and
//! VMs registered on hosts and stored on datastores.
//!
//! Cluster Capacity and Impact both answer questions that cross object types:
//! "could this cluster lose a host", "what stops if this datastore goes". They
//! share this one join so they cannot disagree about which host is in which
//! cluster, what counts as a host's memory, or which VMs are running.
//!
//! Pure, like a sheet: it reads an [`InventorySnapshot`] that already holds the
//! objects, so it is testable against XML fragments with no vCenter.
//!
//! Every property path below is one an existing sheet already reads and that
//! was verified against the live vCenter there: `ClusterComputeResource.host`
//! and `Datastore.host` / `Datastore.vm` in `topology.rs`, `configurationEx`
//! in `vcluster.rs`, the host and VM paths in `vhost.rs` and `common.rs`.

use super::common::{bytes_to_gib, dram_bytes};
use super::snapshot::InventorySnapshot;
use std::collections::HashMap;

/// `HostSystem` properties the join reads.
pub const HOST_PROPS: &[&str] = &[
    "name",
    "runtime.connectionState",
    "runtime.inMaintenanceMode",
    "summary.hardware.numCpuCores",
    "summary.hardware.memorySize",
    "hardware.memoryTierInfo",
];

/// `ClusterComputeResource` properties. `configurationEx` is fetched whole, as
/// vCluster does, rather than by guessed sub-paths into it.
pub const CLUSTER_PROPS: &[&str] = &["name", "host", "configurationEx"];

/// `Datastore` properties. `vm` lists every VM with *any* file on the
/// datastore, which is what makes a VM split across datastores visible.
pub const DATASTORE_PROPS: &[&str] = &[
    "name",
    "summary.type",
    "summary.capacity",
    "summary.freeSpace",
    "summary.accessible",
    "host",
    "vm",
];

/// `VirtualMachine` properties.
pub const VM_PROPS: &[&str] = &[
    "name",
    "runtime.host",
    "runtime.powerState",
    "config.template",
    "config.hardware.numCPU",
    "config.hardware.memoryMB",
];

#[derive(Debug, Clone)]
pub struct Host {
    pub moref: String,
    pub name: String,
    /// Index into [`Fabric::clusters`]; `None` for a standalone host.
    pub cluster: Option<usize>,
    pub connection_state: Option<String>,
    pub in_maintenance: bool,
    pub cores: Option<i64>,
    /// Physical DRAM, never the tiered total. See [`dram_bytes`].
    pub dram_gib: Option<f64>,
    /// Indices into [`Fabric::vms`] of the VMs registered here.
    pub vms: Vec<usize>,
    /// Indices into [`Fabric::datastores`] of what this host has mounted.
    pub datastores: Vec<usize>,
}

impl Host {
    /// Whether the host can take workload right now: connected and not in
    /// maintenance. A host in maintenance contributes nothing to a restart.
    pub fn available(&self) -> bool {
        self.connection_state.as_deref() == Some("connected") && !self.in_maintenance
    }
}

#[derive(Debug, Clone)]
pub struct Cluster {
    pub moref: String,
    pub name: String,
    /// `None` when `configurationEx` did not say, which is reported as
    /// unknown rather than guessed either way.
    pub ha_enabled: Option<bool>,
    pub drs_enabled: Option<bool>,
    /// Indices into [`Fabric::hosts`].
    pub hosts: Vec<usize>,
}

#[derive(Debug, Clone)]
pub struct Datastore {
    pub moref: String,
    pub name: String,
    pub kind: Option<String>,
    pub capacity_gib: Option<f64>,
    pub free_gib: Option<f64>,
    pub accessible: Option<bool>,
    /// Indices into [`Fabric::hosts`] of the hosts that have it mounted.
    pub hosts: Vec<usize>,
    /// Indices into [`Fabric::vms`] of the VMs with files here.
    pub vms: Vec<usize>,
}

impl Datastore {
    pub fn used_gib(&self) -> Option<f64> {
        Some(round2(self.capacity_gib? - self.free_gib?))
    }
}

#[derive(Debug, Clone)]
pub struct Vm {
    pub moref: String,
    pub name: String,
    pub power_state: Option<String>,
    pub template: bool,
    pub vcpus: i64,
    pub memory_gib: f64,
    /// Index into [`Fabric::hosts`]; `None` when unregistered or when the host
    /// is outside what this vCenter returned.
    pub host: Option<usize>,
    /// Indices into [`Fabric::datastores`].
    pub datastores: Vec<usize>,
}

impl Vm {
    /// Powered on and not a template: the VMs whose loss someone notices.
    pub fn running(&self) -> bool {
        self.power_state.as_deref() == Some("poweredOn") && !self.template
    }
}

#[derive(Debug, Clone, Default)]
pub struct Fabric {
    pub hosts: Vec<Host>,
    pub clusters: Vec<Cluster>,
    pub datastores: Vec<Datastore>,
    pub vms: Vec<Vm>,
}

pub fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

impl Fabric {
    /// Join the snapshot's hosts, clusters, datastores and VMs.
    ///
    /// An object without a name is an error rather than a skipped row, as on
    /// every sheet: dropping it would under-report without saying so. vCLS
    /// VMs are left out, as they are on every VM sheet; they are vSphere's own
    /// agents and HA does not restart them.
    pub fn build(snap: &InventorySnapshot) -> Result<Self, String> {
        let mut hosts = Vec::with_capacity(snap.hosts.len());
        let mut host_index: HashMap<&str, usize> = HashMap::new();
        for h in &snap.hosts {
            let name = h
                .str_prop("name")
                .ok_or_else(|| format!("HostSystem {} returned no name property", h.moref))?;
            host_index.insert(h.moref.as_str(), hosts.len());
            hosts.push(Host {
                moref: h.moref.clone(),
                name,
                cluster: None,
                connection_state: h.str_prop("runtime.connectionState"),
                in_maintenance: h.bool_prop("runtime.inMaintenanceMode").unwrap_or(false),
                cores: h.i64_prop("summary.hardware.numCpuCores"),
                dram_gib: dram_bytes(h).map(bytes_to_gib),
                vms: Vec::new(),
                datastores: Vec::new(),
            });
        }

        let mut clusters = Vec::with_capacity(snap.clusters.len());
        for c in &snap.clusters {
            let name = c.str_prop("name").ok_or_else(|| {
                format!("ClusterComputeResource {} returned no name property", c.moref)
            })?;
            let cfg = c.prop("configurationEx");
            let flag = |block: &str| {
                cfg.and_then(|e| e.child(block))
                    .and_then(|b| b.text_at("enabled"))
                    .map(|v| v == "true")
            };
            let index = clusters.len();
            // Membership from the cluster's own host list. A host's `parent`
            // also leads here, but through a ComputeResource wrapper for
            // standalone hosts that would need a second lookup to tell apart.
            let members: Vec<usize> = c
                .array_prop("host")
                .iter()
                .filter_map(|m| host_index.get(m.text.as_str()).copied())
                .collect();
            for &h in &members {
                hosts[h].cluster = Some(index);
            }
            clusters.push(Cluster {
                moref: c.moref.clone(),
                name,
                ha_enabled: flag("dasConfig"),
                drs_enabled: flag("drsConfig"),
                hosts: members,
            });
        }

        let mut vms = Vec::with_capacity(snap.vms.len());
        let mut vm_index: HashMap<&str, usize> = HashMap::new();
        for v in &snap.vms {
            let name = v
                .str_prop("name")
                .ok_or_else(|| format!("VirtualMachine {} returned no name property", v.moref))?;
            if name.starts_with("vCLS-") {
                continue;
            }
            let host = v
                .str_prop("runtime.host")
                .and_then(|h| host_index.get(h.as_str()).copied());
            let index = vms.len();
            if let Some(h) = host {
                hosts[h].vms.push(index);
            }
            vm_index.insert(v.moref.as_str(), index);
            vms.push(Vm {
                moref: v.moref.clone(),
                name,
                power_state: v.str_prop("runtime.powerState"),
                template: v.bool_prop("config.template").unwrap_or(false),
                vcpus: v.i64_prop("config.hardware.numCPU").unwrap_or(0),
                memory_gib: round2(
                    v.i64_prop("config.hardware.memoryMB").unwrap_or(0) as f64 / 1024.0,
                ),
                host,
                datastores: Vec::new(),
            });
        }

        let mut datastores = Vec::with_capacity(snap.datastores.len());
        for d in &snap.datastores {
            let name = d
                .str_prop("name")
                .ok_or_else(|| format!("Datastore {} returned no name property", d.moref))?;
            let index = datastores.len();
            // Each mount is a <DatastoreHostMount> whose <key type="HostSystem">
            // names the host.
            let mounted: Vec<usize> = d
                .array_prop("host")
                .iter()
                .filter_map(|m| m.text_at("key"))
                .filter_map(|k| host_index.get(k.as_str()).copied())
                .collect();
            for &h in &mounted {
                hosts[h].datastores.push(index);
            }
            let stored: Vec<usize> = d
                .array_prop("vm")
                .iter()
                .filter_map(|m| vm_index.get(m.text.as_str()).copied())
                .collect();
            for &v in &stored {
                vms[v].datastores.push(index);
            }
            datastores.push(Datastore {
                moref: d.moref.clone(),
                name,
                kind: d.str_prop("summary.type"),
                capacity_gib: d.i64_prop("summary.capacity").map(bytes_to_gib),
                free_gib: d.i64_prop("summary.freeSpace").map(bytes_to_gib),
                accessible: d.bool_prop("summary.accessible"),
                hosts: mounted,
                vms: stored,
            });
        }

        Ok(Self { hosts, clusters, datastores, vms })
    }

    /// Assigned memory of the running VMs registered on `host`.
    pub fn running_vram_gib(&self, host: usize) -> f64 {
        round2(
            self.hosts[host]
                .vms
                .iter()
                .map(|&v| &self.vms[v])
                .filter(|v| v.running())
                .map(|v| v.memory_gib)
                .sum(),
        )
    }
}

/// Test fixtures shaped exactly like the verified responses: a host list on a
/// cluster is `ManagedObjectReference` elements, a datastore's mounts are
/// `DatastoreHostMount` with a `key`, its VMs are `ManagedObjectReference`.
#[cfg(test)]
pub mod test_support {
    use crate::data::snapshot::test_support::object;
    use crate::data::snapshot::InventorySnapshot;
    use crate::vcenter::soap::ManagedObject;

    const GIB: i64 = 1024 * 1024 * 1024;

    fn refs(kind: &str, morefs: &[&str]) -> String {
        morefs
            .iter()
            .map(|m| {
                format!(
                    r#"<ManagedObjectReference type="{kind}" xsi:type="ManagedObjectReference">{m}</ManagedObjectReference>"#
                )
            })
            .collect()
    }

    /// A host with tiered memory: `dram` GiB of DRAM inside a larger total, so
    /// a test fails if anything reads the tiered figure as RAM.
    pub fn host(moref: &str, name: &str, cores: i64, dram: i64, state: &str, maint: bool) -> ManagedObject {
        let tiers = format!(
            "<HostMemoryTierInfo><name>DRAM</name><type>DRAM</type><size>{}</size></HostMemoryTierInfo>\
             <HostMemoryTierInfo><name>NVMe</name><type>NVMe</type><size>{}</size></HostMemoryTierInfo>",
            dram * GIB,
            dram * 4 * GIB
        );
        object(
            "HostSystem",
            moref,
            &[
                ("name", name),
                ("runtime.connectionState", state),
                ("runtime.inMaintenanceMode", if maint { "true" } else { "false" }),
                ("summary.hardware.numCpuCores", &cores.to_string()),
                ("summary.hardware.memorySize", &(dram * 5 * GIB).to_string()),
                ("hardware.memoryTierInfo", &tiers),
            ],
        )
    }

    pub fn cluster(moref: &str, name: &str, ha: Option<bool>, hosts: &[&str]) -> ManagedObject {
        let das = match ha {
            Some(on) => format!("<dasConfig><enabled>{on}</enabled></dasConfig>"),
            None => String::new(),
        };
        object(
            "ClusterComputeResource",
            moref,
            &[
                ("name", name),
                ("host", &refs("HostSystem", hosts)),
                (
                    "configurationEx",
                    &format!("{das}<drsConfig><enabled>true</enabled></drsConfig>"),
                ),
            ],
        )
    }

    pub fn datastore(moref: &str, name: &str, capacity: i64, free: i64, hosts: &[&str], vms: &[&str]) -> ManagedObject {
        let mounts: String = hosts
            .iter()
            .map(|h| {
                format!(
                    r#"<DatastoreHostMount xsi:type="DatastoreHostMount"><key type="HostSystem">{h}</key></DatastoreHostMount>"#
                )
            })
            .collect();
        object(
            "Datastore",
            moref,
            &[
                ("name", name),
                ("summary.type", "VMFS"),
                ("summary.capacity", &(capacity * GIB).to_string()),
                ("summary.freeSpace", &(free * GIB).to_string()),
                ("summary.accessible", "true"),
                ("host", &mounts),
                ("vm", &refs("VirtualMachine", vms)),
            ],
        )
    }

    pub fn vm(moref: &str, name: &str, host: &str, power: &str, vcpus: i64, memory_gib: i64) -> ManagedObject {
        object(
            "VirtualMachine",
            moref,
            &[
                ("name", name),
                ("runtime.host", host),
                ("runtime.powerState", power),
                ("config.template", "false"),
                ("config.hardware.numCPU", &vcpus.to_string()),
                ("config.hardware.memoryMB", &(memory_gib * 1024).to_string()),
            ],
        )
    }

    /// A small estate with the shapes the questions turn on.
    ///
    /// - `prod` (HA on): esx1 and esx2 at 256 GiB DRAM, esx3 at 128 GiB.
    ///   app1 (64 GiB) and app2 (32 GiB) run on esx1, db1 (96 GiB) on esx2,
    ///   off1 is powered off on esx3. `local1` is mounted by esx1 alone and
    ///   holds app2; `shared` is mounted by all three.
    /// - `lab` (HA off): esx4 alone, running lab1.
    /// - esx5 is standalone and runs solo1.
    /// - A vCLS VM sits on esx1 and must be ignored everywhere.
    pub fn estate() -> InventorySnapshot {
        let hosts = vec![
            host("host-1", "esx1", 32, 256, "connected", false),
            host("host-2", "esx2", 32, 256, "connected", false),
            host("host-3", "esx3", 16, 128, "connected", false),
            host("host-4", "esx4", 16, 128, "connected", false),
            host("host-5", "esx5", 8, 64, "connected", false),
        ];
        let vms = vec![
            vm("vm-1", "app1", "host-1", "poweredOn", 8, 64),
            vm("vm-2", "app2", "host-1", "poweredOn", 4, 32),
            vm("vm-3", "db1", "host-2", "poweredOn", 16, 96),
            vm("vm-4", "off1", "host-3", "poweredOff", 2, 16),
            vm("vm-5", "lab1", "host-4", "poweredOn", 4, 16),
            vm("vm-6", "solo1", "host-5", "poweredOn", 2, 8),
            vm("vm-7", "vCLS-abc", "host-1", "poweredOn", 1, 1),
        ];
        let clusters = vec![
            cluster("domain-c1", "prod", Some(true), &["host-1", "host-2", "host-3"]),
            cluster("domain-c2", "lab", Some(false), &["host-4"]),
        ];
        let datastores = vec![
            datastore(
                "datastore-1",
                "shared",
                4096,
                1024,
                &["host-1", "host-2", "host-3"],
                &["vm-1", "vm-2", "vm-3", "vm-4", "vm-7"],
            ),
            datastore("datastore-2", "local1", 512, 256, &["host-1"], &["vm-2"]),
            datastore("datastore-3", "lab-ds", 1024, 512, &["host-4"], &["vm-5"]),
            datastore("datastore-4", "solo-ds", 256, 128, &["host-5"], &["vm-6"]),
            datastore("datastore-5", "empty", 100, 100, &["host-1", "host-2"], &[]),
        ];
        InventorySnapshot::from_parts(vms, hosts)
            .with_clusters(clusters)
            .with_datastores(datastores)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fabric() -> Fabric {
        Fabric::build(&test_support::estate()).expect("estate builds")
    }

    fn host<'a>(f: &'a Fabric, name: &str) -> &'a Host {
        f.hosts.iter().find(|h| h.name == name).expect("host")
    }

    #[test]
    fn hosts_join_their_clusters_and_standalone_hosts_join_none() {
        let f = fabric();
        let prod = f.clusters.iter().position(|c| c.name == "prod").unwrap();
        assert_eq!(host(&f, "esx1").cluster, Some(prod));
        assert_eq!(host(&f, "esx5").cluster, None);
        assert_eq!(f.clusters[prod].hosts.len(), 3);
    }

    /// The tiered total is five times the DRAM in the fixture, so reading
    /// `memorySize` here would be off by a factor no one could miss.
    #[test]
    fn host_memory_is_dram_not_the_tiered_total() {
        assert_eq!(host(&fabric(), "esx1").dram_gib, Some(256.0));
    }

    #[test]
    fn vcls_agents_are_left_out() {
        let f = fabric();
        assert!(f.vms.iter().all(|v| !v.name.starts_with("vCLS-")));
        assert_eq!(host(&f, "esx1").vms.len(), 2);
    }

    #[test]
    fn datastores_link_both_ways() {
        let f = fabric();
        let app2 = f.vms.iter().find(|v| v.name == "app2").unwrap();
        let names: Vec<&str> = app2.datastores.iter().map(|&d| f.datastores[d].name.as_str()).collect();
        assert_eq!(names, vec!["shared", "local1"]);
        assert_eq!(host(&f, "esx1").datastores.len(), 3);
    }

    #[test]
    fn ha_state_comes_off_configuration_ex_and_unknown_stays_unknown() {
        let f = fabric();
        let ha = |n: &str| f.clusters.iter().find(|c| c.name == n).unwrap().ha_enabled;
        assert_eq!(ha("prod"), Some(true));
        assert_eq!(ha("lab"), Some(false));

        let snap = InventorySnapshot::from_parts(Vec::new(), Vec::new())
            .with_clusters(vec![test_support::cluster("domain-c9", "bare", None, &[])]);
        assert_eq!(Fabric::build(&snap).unwrap().clusters[0].ha_enabled, None);
    }

    #[test]
    fn running_vram_counts_powered_on_vms_only() {
        let f = fabric();
        let esx1 = f.hosts.iter().position(|h| h.name == "esx1").unwrap();
        let esx3 = f.hosts.iter().position(|h| h.name == "esx3").unwrap();
        assert_eq!(f.running_vram_gib(esx1), 96.0);
        assert_eq!(f.running_vram_gib(esx3), 0.0);
    }

    #[test]
    fn a_nameless_host_is_an_error_not_a_dropped_row() {
        let snap = InventorySnapshot::from_parts(
            Vec::new(),
            vec![crate::data::snapshot::test_support::host("host-9", &[])],
        );
        assert!(Fabric::build(&snap).is_err());
    }
}
