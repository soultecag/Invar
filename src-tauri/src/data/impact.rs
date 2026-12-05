//! Impact: what stops if one host or one datastore fails.
//!
//! Every host and every datastore is assessed up front, from one snapshot per
//! vCenter, so the view can rank them and answer a pick instantly with no
//! further queries. The assessments are pure functions over [`Fabric`], which
//! is what makes the verdicts testable without a vCenter.
//!
//! Memory figures are *assigned* VM memory against host DRAM: an HA restart
//! has to fit what the VM is configured with, not what it happens to touch.
//! The verdicts are estimates on that basis. They do not model HA admission
//! control policies, restart priorities or reservations, and the UI says so.

use super::common::format_gib;
use super::fabric::{round2, Fabric, CLUSTER_PROPS, DATASTORE_PROPS, HOST_PROPS, VM_PROPS};
use super::snapshot::InventorySnapshot;
use crate::vcenter::{SessionCache, VCenterConnection};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Nothing running would stop.
    Low,
    /// Running VMs would be interrupted but come back: an HA restart, or
    /// powered-off VMs that could not be started until the failure is fixed.
    Warn,
    /// Running VMs would stay down, or would restart into a cluster that
    /// looks short of memory.
    Crit,
}

#[derive(Debug, Clone, Serialize)]
pub struct Kpi {
    pub label: String,
    pub value: String,
    pub sub: String,
}

/// A small table inside an assessment. Cells are display text; `numeric`
/// says which columns to right-align.
#[derive(Debug, Clone, Serialize)]
pub struct Block {
    pub title: String,
    pub note: Option<String>,
    pub columns: Vec<String>,
    pub numeric: Vec<bool>,
    pub rows: Vec<Vec<String>>,
    /// Shown when `rows` is empty.
    pub empty: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Assessment {
    /// `host` or `datastore`.
    pub kind: &'static str,
    pub moref: String,
    pub name: String,
    /// The `VI SDK Server` this object came from.
    pub server: String,
    /// For the picker to filter on: a host's cluster.
    pub cluster: Option<String>,
    /// For the picker to filter on: a datastore's type.
    pub datastore_type: Option<String>,
    pub subtitle: String,
    pub severity: Severity,
    pub headline: String,
    pub detail: String,
    /// Running VMs this failure would interrupt, for ranking.
    pub running_affected: usize,
    pub kpis: Vec<Kpi>,
    pub facts: Vec<(String, String)>,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Impact {
    /// Worst first: severity, then running VMs affected, then name.
    pub assessments: Vec<Assessment>,
    pub warnings: Vec<String>,
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn vms(n: usize) -> String {
    plural(n, "VM", "VMs")
}

fn running_vms(n: usize) -> String {
    plural(n, "running VM", "running VMs")
}

fn hosts(n: usize) -> String {
    plural(n, "host", "hosts")
}

fn power_label(f: &Fabric, v: usize) -> String {
    let vm = &f.vms[v];
    if vm.template {
        return "Template".into();
    }
    match vm.power_state.as_deref() {
        Some("poweredOn") => "Powered on",
        Some("suspended") => "Suspended",
        Some("poweredOff") => "Powered off",
        _ => "Unknown",
    }
    .into()
}

/// Running VMs first, then by name: the ones that actually stop are read first.
fn sort_vms(f: &Fabric, list: &mut [usize]) {
    list.sort_by(|&a, &b| {
        let (a, b) = (&f.vms[a], &f.vms[b]);
        b.running().cmp(&a.running()).then_with(|| a.name.cmp(&b.name))
    });
}

fn datastore_names(f: &Fabric, v: usize) -> String {
    let names: Vec<&str> = f.vms[v].datastores.iter().map(|&d| f.datastores[d].name.as_str()).collect();
    if names.is_empty() {
        "not reported".into()
    } else {
        names.join(", ")
    }
}

fn opt_gib(v: Option<f64>) -> String {
    v.map(format_gib).unwrap_or_else(|| "not reported".into())
}

fn ha_label(v: Option<bool>) -> &'static str {
    match v {
        Some(true) => "Enabled",
        Some(false) => "Disabled",
        None => "Not reported",
    }
}

/// What losing host `h` would take with it.
pub fn assess_host(f: &Fabric, server: &str, h: usize) -> Assessment {
    let host = &f.hosts[h];
    let cluster = host.cluster.map(|c| &f.clusters[c]);

    let mut on_host = host.vms.clone();
    sort_vms(f, &mut on_host);
    let running: Vec<usize> = on_host.iter().copied().filter(|&v| f.vms[v].running()).collect();
    let templates = on_host.iter().filter(|&&v| f.vms[v].template).count();

    // Hosts that could take the load: same cluster, connected, not already
    // in maintenance.
    let survivors: Vec<usize> = cluster
        .map(|c| {
            c.hosts
                .iter()
                .copied()
                .filter(|&s| s != h && f.hosts[s].available())
                .collect()
        })
        .unwrap_or_default();

    // A VM can only restart on a host that mounts every datastore it uses.
    // A VM on local disk, or on a LUN only this host sees, has nowhere to go.
    let reachable = |v: usize| {
        survivors.iter().any(|&s| {
            f.vms[v].datastores.iter().all(|d| f.hosts[s].datastores.contains(d))
        })
    };
    let (restartable, stuck): (Vec<usize>, Vec<usize>) =
        running.iter().copied().partition(|&v| reachable(v));

    let need_gib = round2(restartable.iter().map(|&v| f.vms[v].memory_gib).sum());
    let need_vcpus: i64 = running.iter().map(|&v| f.vms[v].vcpus).sum();
    let survivor_dram = round2(survivors.iter().filter_map(|&s| f.hosts[s].dram_gib).sum());
    let survivor_cores: i64 = survivors.iter().filter_map(|&s| f.hosts[s].cores).sum();
    let committed = round2(survivors.iter().map(|&s| f.running_vram_gib(s)).sum());
    let headroom = round2(survivor_dram - committed);
    let fits = !survivors.is_empty() && headroom >= need_gib;

    // Storage only this host presents, and what else depends on it.
    let lone: Vec<usize> =
        host.datastores.iter().copied().filter(|&d| f.datastores[d].hosts.len() == 1).collect();
    let mut stranded: Vec<usize> = lone
        .iter()
        .flat_map(|&d| f.datastores[d].vms.clone())
        .filter(|&v| f.vms[v].host != Some(h))
        .collect();
    stranded.sort_unstable();
    stranded.dedup();
    sort_vms(f, &mut stranded);
    let stranded_running = stranded.iter().filter(|&&v| f.vms[v].running()).count();

    // Whether HA could restart anything at all, and if not, why not.
    let no_restart: Option<String> = match cluster {
        None => Some(format!(
            "{} is not in a cluster, so there is no vSphere HA to restart them.",
            host.name
        )),
        Some(c) if c.ha_enabled == Some(false) => Some(format!(
            "vSphere HA is turned off on {}, so nothing would restart automatically.",
            c.name
        )),
        Some(c) if survivors.is_empty() => Some(format!(
            "No other host in {} is connected and out of maintenance, so there is nowhere to restart them.",
            c.name
        )),
        _ => None,
    };

    let n = running.len();
    let (mut severity, headline, mut detail) = if n == 0 {
        (
            Severity::Low,
            "Nothing running would stop.".to_string(),
            format!(
                "{} has no powered-on VMs. Losing it would cost capacity, not uptime.",
                host.name
            ),
        )
    } else if let Some(reason) = &no_restart {
        (Severity::Crit, format!("{} would stay down.", running_vms(n)), reason.clone())
    } else {
        let c = cluster.expect("no_restart is None only inside a cluster");
        let ha = if c.ha_enabled.is_none() { " (its state was not reported)" } else { "" };
        let have = if survivors.len() == 1 { "has" } else { "have" };
        let memory = if fits {
            format!(
                "The {} left {have} about {} of DRAM not already assigned to running VMs, enough for the {} the restarts need.",
                hosts(survivors.len()),
                format_gib(headroom),
                format_gib(need_gib)
            )
        } else {
            format!(
                "The restarts need {}, and the {} left {have} only about {} of DRAM not already assigned to running VMs.",
                format_gib(need_gib),
                hosts(survivors.len()),
                format_gib(headroom)
            )
        };
        if !stuck.is_empty() {
            let rest = if restartable.is_empty() {
                String::new()
            } else {
                format!(
                    " vSphere HA{ha} would restart {} elsewhere in {}. {memory}",
                    if restartable.len() == 1 {
                        "the other one".to_string()
                    } else {
                        format!("the other {}", restartable.len())
                    },
                    c.name
                )
            };
            (
                Severity::Crit,
                format!("{} of {} would stay down.", stuck.len(), running_vms(n)),
                format!(
                    "Their files are on storage only {} mounts, so no other host could start them.{rest}",
                    host.name
                ),
            )
        } else if !fits {
            (
                Severity::Crit,
                format!("{} would restart, but {} looks short of memory.", running_vms(n), c.name),
                memory,
            )
        } else {
            (
                Severity::Warn,
                format!("{} would restart on other hosts.", running_vms(n)),
                format!(
                    "vSphere HA{ha} would restart them elsewhere in {}. A restart is a reboot, not a live migration. {memory}",
                    c.name
                ),
            )
        }
    };

    if !stranded.is_empty() {
        detail.push_str(&format!(
            " {} on other hosts also {} files on storage only {} mounts.",
            vms(stranded.len()),
            if stranded.len() == 1 { "has" } else { "have" },
            host.name
        ));
        severity = severity.max(if stranded_running > 0 { Severity::Crit } else { Severity::Warn });
    }

    let outcome = |v: usize| -> String {
        if !f.vms[v].running() {
            "Not running".into()
        } else if no_restart.is_some() {
            "Stays down".into()
        } else if stuck.contains(&v) {
            "Stays down, storage only here".into()
        } else if fits {
            "Restarts elsewhere".into()
        } else {
            "Restarts, memory short".into()
        }
    };

    let mut blocks = Vec::new();
    if !lone.is_empty() {
        blocks.push(Block {
            title: "Datastores only this host mounts".into(),
            note: Some("No other host has these mounted, so they go offline with it.".into()),
            columns: vec!["Datastore".into(), "Type".into(), "VMs".into(), "Used".into()],
            numeric: vec![false, false, true, true],
            rows: lone
                .iter()
                .map(|&d| {
                    let ds = &f.datastores[d];
                    vec![
                        ds.name.clone(),
                        ds.kind.clone().unwrap_or_default(),
                        ds.vms.len().to_string(),
                        opt_gib(ds.used_gib()),
                    ]
                })
                .collect(),
            empty: None,
        });
    }
    if !stranded.is_empty() {
        blocks.push(Block {
            title: "VMs on other hosts using that storage".into(),
            note: Some("Registered elsewhere, but with files on a datastore only this host presents.".into()),
            columns: vec!["Virtual machine".into(), "Power".into(), "Registered on".into()],
            numeric: vec![false, false, false],
            rows: stranded
                .iter()
                .map(|&v| {
                    vec![
                        f.vms[v].name.clone(),
                        power_label(f, v),
                        f.vms[v].host.map(|x| f.hosts[x].name.clone()).unwrap_or_default(),
                    ]
                })
                .collect(),
            empty: None,
        });
    }
    blocks.push(Block {
        title: "Virtual machines on this host".into(),
        note: None,
        columns: vec![
            "Virtual machine".into(),
            "Power".into(),
            "vCPU".into(),
            "Memory".into(),
            "Datastores".into(),
            "If the host fails".into(),
        ],
        numeric: vec![false, false, true, true, false, false],
        rows: on_host
            .iter()
            .map(|&v| {
                vec![
                    f.vms[v].name.clone(),
                    power_label(f, v),
                    f.vms[v].vcpus.to_string(),
                    format_gib(f.vms[v].memory_gib),
                    datastore_names(f, v),
                    outcome(v),
                ]
            })
            .collect(),
        empty: Some("No virtual machines are registered on this host.".into()),
    });

    let after = round2(headroom - need_gib);
    Assessment {
        kind: "host",
        moref: host.moref.clone(),
        name: host.name.clone(),
        server: server.to_string(),
        cluster: cluster.map(|c| c.name.clone()),
        datastore_type: None,
        subtitle: match cluster {
            Some(c) => format!("Host in {}", c.name),
            None => "Standalone host".into(),
        },
        severity,
        headline,
        detail,
        running_affected: n + stranded_running,
        kpis: vec![
            Kpi {
                label: "VMs affected".into(),
                value: on_host.len().to_string(),
                sub: format!("{n} running · {}", plural(templates, "template", "templates")),
            },
            Kpi {
                label: "Memory to restart".into(),
                value: format_gib(need_gib),
                sub: format!("{need_vcpus} vCPUs assigned to running VMs"),
            },
            Kpi {
                label: "Hosts left in cluster".into(),
                value: if cluster.is_some() { survivors.len().to_string() } else { "None".into() },
                sub: if cluster.is_some() {
                    format!("{survivor_cores} cores · {} DRAM", format_gib(survivor_dram))
                } else {
                    "Standalone host".into()
                },
            },
            Kpi {
                label: "Spare DRAM after restarts".into(),
                value: if survivors.is_empty() { "None".into() } else { format_gib(after) },
                sub: if survivors.is_empty() {
                    "Nothing to restart onto".into()
                } else if fits {
                    "Enough for the restarts".into()
                } else {
                    format!("Short by {}", format_gib(-after))
                },
            },
        ],
        facts: vec![
            ("Cluster".into(), cluster.map(|c| c.name.clone()).unwrap_or_else(|| "Standalone".into())),
            (
                "vSphere HA".into(),
                cluster.map(|c| ha_label(c.ha_enabled)).unwrap_or("Not applicable").into(),
            ),
            (
                "DRS".into(),
                cluster.map(|c| ha_label(c.drs_enabled)).unwrap_or("Not applicable").into(),
            ),
            (
                "Host state".into(),
                format!(
                    "{}{}",
                    host.connection_state.as_deref().unwrap_or("not reported"),
                    if host.in_maintenance { ", in maintenance" } else { "" }
                ),
            ),
            (
                "Cores and DRAM".into(),
                format!(
                    "{} cores · {}",
                    host.cores.map(|c| c.to_string()).unwrap_or_else(|| "not reported".into()),
                    opt_gib(host.dram_gib)
                ),
            ),
            ("Datastores mounted".into(), host.datastores.len().to_string()),
            ("Mounted by this host alone".into(), lone.len().to_string()),
        ],
        blocks,
    }
}

/// What losing datastore `d` would take with it.
pub fn assess_datastore(f: &Fabric, server: &str, d: usize) -> Assessment {
    let ds = &f.datastores[d];
    let mut stored = ds.vms.clone();
    sort_vms(f, &mut stored);
    let running = stored.iter().filter(|&&v| f.vms[v].running()).count();
    let wholly = stored.iter().filter(|&&v| f.vms[v].datastores.len() == 1).count();
    let spanning = stored.len() - wholly;
    let memory = round2(
        stored.iter().filter(|&&v| f.vms[v].running()).map(|&v| f.vms[v].memory_gib).sum(),
    );
    let mut clusters: Vec<String> = stored
        .iter()
        .map(|&v| {
            f.vms[v]
                .host
                .and_then(|h| f.hosts[h].cluster)
                .map(|c| f.clusters[c].name.clone())
                .unwrap_or_else(|| "Standalone hosts".into())
        })
        .collect();
    clusters.sort();
    clusters.dedup();

    let split = if spanning > 0 {
        format!(
            " {} every file here; {}.",
            if wholly == 1 { "1 VM has".to_string() } else { format!("{wholly} VMs have") },
            if spanning == 1 {
                "1 also uses other datastores and would lose only part of itself".to_string()
            } else {
                format!("{spanning} also use other datastores and would lose only part of themselves")
            }
        )
    } else {
        " Every one of them has all its files here.".to_string()
    };

    let (severity, headline, detail) = if stored.is_empty() {
        (
            Severity::Low,
            format!("Nothing is stored on {}.", ds.name),
            "No VM has files here, so losing it would cost capacity only.".to_string(),
        )
    } else if running > 0 {
        (
            Severity::Crit,
            format!("{} would stop.", running_vms(running)),
            format!(
                "Their files are on this datastore, so vSphere HA cannot help: the storage is what failed.{split}"
            ),
        )
    } else {
        (
            Severity::Warn,
            format!("{} could not be started.", vms(stored.len())),
            format!(
                "They are powered off, so nothing stops now, but none of them could start until the datastore is back.{split}"
            ),
        )
    };

    let mut mounted = ds.hosts.clone();
    mounted.sort_by(|&a, &b| f.hosts[a].name.cmp(&f.hosts[b].name));

    let blocks = vec![
        Block {
            title: "Hosts that mount it".into(),
            note: Some("These hosts would see the datastore disappear.".into()),
            columns: vec!["Host".into(), "Cluster".into(), "VMs with files here".into()],
            numeric: vec![false, false, true],
            rows: mounted
                .iter()
                .map(|&h| {
                    vec![
                        f.hosts[h].name.clone(),
                        f.hosts[h]
                            .cluster
                            .map(|c| f.clusters[c].name.clone())
                            .unwrap_or_else(|| "Standalone".into()),
                        stored.iter().filter(|&&v| f.vms[v].host == Some(h)).count().to_string(),
                    ]
                })
                .collect(),
            empty: Some("No host has this datastore mounted.".into()),
        },
        Block {
            title: "Virtual machines with files here".into(),
            note: None,
            columns: vec![
                "Virtual machine".into(),
                "Power".into(),
                "Registered on".into(),
                "Cluster".into(),
                "Scope".into(),
            ],
            numeric: vec![false; 5],
            rows: stored
                .iter()
                .map(|&v| {
                    let vm = &f.vms[v];
                    vec![
                        vm.name.clone(),
                        power_label(f, v),
                        vm.host.map(|h| f.hosts[h].name.clone()).unwrap_or_default(),
                        vm.host
                            .and_then(|h| f.hosts[h].cluster)
                            .map(|c| f.clusters[c].name.clone())
                            .unwrap_or_else(|| "Standalone".into()),
                        if vm.datastores.len() <= 1 {
                            "All files here".into()
                        } else {
                            format!("Split across {} datastores", vm.datastores.len())
                        },
                    ]
                })
                .collect(),
            empty: Some("No VM has files on this datastore.".into()),
        },
    ];

    Assessment {
        kind: "datastore",
        moref: ds.moref.clone(),
        name: ds.name.clone(),
        server: server.to_string(),
        cluster: None,
        datastore_type: ds.kind.clone(),
        subtitle: format!(
            "{} · mounted by {}",
            ds.kind.as_deref().unwrap_or("Datastore"),
            hosts(ds.hosts.len())
        ),
        severity,
        headline,
        detail,
        running_affected: running,
        kpis: vec![
            Kpi {
                label: "VMs affected".into(),
                value: stored.len().to_string(),
                sub: format!("{running} running now"),
            },
            Kpi {
                label: "Entirely on this datastore".into(),
                value: wholly.to_string(),
                sub: format!("{spanning} also use other datastores"),
            },
            Kpi {
                label: "Hosts that mount it".into(),
                value: ds.hosts.len().to_string(),
                sub: if clusters.is_empty() { "No VMs stored here".into() } else { clusters.join(", ") },
            },
            Kpi {
                label: "Capacity offline".into(),
                value: opt_gib(ds.capacity_gib),
                sub: format!("{} used · {} free", opt_gib(ds.used_gib()), opt_gib(ds.free_gib)),
            },
        ],
        facts: vec![
            ("Type".into(), ds.kind.clone().unwrap_or_else(|| "not reported".into())),
            (
                "Accessible now".into(),
                match ds.accessible {
                    Some(true) => "Yes",
                    Some(false) => "No",
                    None => "Not reported",
                }
                .into(),
            ),
            ("Running VM memory".into(), format_gib(memory)),
            (
                "Mounted by one host only".into(),
                match ds.hosts.as_slice() {
                    [only] => format!("Yes, {}", f.hosts[*only].name),
                    _ => "No".into(),
                },
            ),
        ],
        blocks,
    }
}

/// Every host and datastore in one vCenter's fabric.
pub fn assess_all(f: &Fabric, server: &str) -> Vec<Assessment> {
    let mut out: Vec<Assessment> = (0..f.hosts.len())
        .map(|h| assess_host(f, server, h))
        .chain((0..f.datastores.len()).map(|d| assess_datastore(f, server, d)))
        .collect();
    rank(&mut out);
    out
}

fn rank(list: &mut [Assessment]) {
    list.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then(b.running_affected.cmp(&a.running_affected))
            .then_with(|| a.name.cmp(&b.name))
    });
}

/// Assess every configured vCenter. One that cannot be reached contributes a
/// warning, and the others are still assessed.
pub async fn fetch_impact_all(conns: &[VCenterConnection], cache: &SessionCache) -> Impact {
    let mut out = Impact::default();
    for conn in conns {
        let label = conn.label();
        let result = async {
            let session = cache.get(conn).await?;
            let snap = InventorySnapshot::fetch(
                &session,
                &label,
                VM_PROPS,
                HOST_PROPS,
                &[],
                &[],
                CLUSTER_PROPS,
                DATASTORE_PROPS,
                &[],
                false,
                false,
                false,
                crate::data::perf::Targets::NONE,
            )
            .await?;
            Fabric::build(&snap)
        }
        .await;
        match result {
            Ok(fabric) => out.assessments.extend(assess_all(&fabric, &label)),
            Err(e) => out.warnings.push(format!("{label}: {e}")),
        }
    }
    rank(&mut out.assessments);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::fabric::test_support::{cluster, datastore, estate, host, vm};

    fn fabric() -> Fabric {
        Fabric::build(&estate()).expect("estate builds")
    }

    fn host_named(f: &Fabric, name: &str) -> Assessment {
        let h = f.hosts.iter().position(|x| x.name == name).expect("host");
        assess_host(f, "vc", h)
    }

    fn ds_named(f: &Fabric, name: &str) -> Assessment {
        let d = f.datastores.iter().position(|x| x.name == name).expect("datastore");
        assess_datastore(f, "vc", d)
    }

    fn vm_outcome(a: &Assessment, vm: &str) -> String {
        let table = a.blocks.last().expect("vm table");
        let col = table.columns.iter().position(|c| c == "If the host fails").unwrap();
        table
            .rows
            .iter()
            .find(|r| r[0] == vm)
            .map(|r| r[col].clone())
            .unwrap_or_else(|| panic!("{vm} not listed"))
    }

    /// esx1 runs app1 (shared storage) and app2 (also on local1, which only
    /// esx1 mounts). app1 can restart; app2 cannot, whatever HA does.
    #[test]
    fn a_vm_on_storage_only_its_host_mounts_cannot_restart() {
        let a = host_named(&fabric(), "esx1");
        assert_eq!(a.severity, Severity::Crit);
        assert_eq!(a.headline, "1 of 2 running VMs would stay down.");
        assert_eq!(vm_outcome(&a, "app1"), "Restarts elsewhere");
        assert_eq!(vm_outcome(&a, "app2"), "Stays down, storage only here");
        assert!(a.blocks.iter().any(|b| b.title == "Datastores only this host mounts"));
    }

    /// One survivor takes "has"; one restartable VM is "the other one".
    #[test]
    fn the_wording_agrees_with_its_counts() {
        let snap = InventorySnapshot::from_parts(
            vec![
                vm("vm-1", "a1", "host-1", "poweredOn", 2, 8),
                vm("vm-2", "a2", "host-1", "poweredOn", 2, 8),
            ],
            vec![
                host("host-1", "a", 8, 64, "connected", false),
                host("host-2", "b", 8, 64, "connected", false),
            ],
        )
        .with_clusters(vec![cluster("domain-c1", "c", Some(true), &["host-1", "host-2"])])
        .with_datastores(vec![
            datastore("datastore-1", "shared", 100, 50, &["host-1", "host-2"], &["vm-1", "vm-2"]),
            datastore("datastore-2", "local", 100, 50, &["host-1"], &["vm-2"]),
        ]);
        let f = Fabric::build(&snap).unwrap();
        let a = assess_host(&f, "vc", 0);
        assert!(a.detail.contains("would restart the other one elsewhere"), "{}", a.detail);
        assert!(a.detail.contains("The 1 host left has about"), "{}", a.detail);
    }

    /// esx2 runs db1 (96 GiB). esx1 and esx3 have 384 GiB of DRAM with 96 GiB
    /// already running on esx1: 288 GiB spare, so it fits.
    #[test]
    fn a_restart_that_fits_is_a_warning_not_a_crisis() {
        let a = host_named(&fabric(), "esx2");
        assert_eq!(a.severity, Severity::Warn);
        assert_eq!(a.headline, "1 running VM would restart on other hosts.");
        assert_eq!(vm_outcome(&a, "db1"), "Restarts elsewhere");
        let spare = a.kpis.iter().find(|k| k.label == "Spare DRAM after restarts").unwrap();
        assert_eq!(spare.value, "192.0 GiB");
    }

    #[test]
    fn a_host_running_nothing_costs_capacity_only() {
        let a = host_named(&fabric(), "esx3");
        assert_eq!(a.severity, Severity::Low);
        assert_eq!(a.running_affected, 0);
    }

    #[test]
    fn ha_off_means_nothing_restarts() {
        let a = host_named(&fabric(), "esx4");
        assert_eq!(a.severity, Severity::Crit);
        assert!(a.detail.contains("vSphere HA is turned off on lab"), "{}", a.detail);
        assert_eq!(vm_outcome(&a, "lab1"), "Stays down");
    }

    #[test]
    fn a_standalone_host_has_no_ha() {
        let a = host_named(&fabric(), "esx5");
        assert_eq!(a.severity, Severity::Crit);
        assert_eq!(a.subtitle, "Standalone host");
        assert!(a.detail.contains("not in a cluster"), "{}", a.detail);
    }

    /// Two hosts of 64 GiB, each running 48 GiB. Losing one leaves 16 GiB
    /// spare for 48 GiB of restarts.
    #[test]
    fn a_cluster_short_of_memory_is_flagged() {
        let snap = InventorySnapshot::from_parts(
            vec![
                vm("vm-1", "big1", "host-1", "poweredOn", 4, 48),
                vm("vm-2", "big2", "host-2", "poweredOn", 4, 48),
            ],
            vec![
                host("host-1", "a", 8, 64, "connected", false),
                host("host-2", "b", 8, 64, "connected", false),
            ],
        )
        .with_clusters(vec![cluster("domain-c1", "tight", Some(true), &["host-1", "host-2"])])
        .with_datastores(vec![datastore(
            "datastore-1",
            "shared",
            100,
            50,
            &["host-1", "host-2"],
            &["vm-1", "vm-2"],
        )]);
        let f = Fabric::build(&snap).unwrap();
        let a = assess_host(&f, "vc", 0);
        assert_eq!(a.severity, Severity::Crit);
        assert!(a.headline.contains("looks short of memory"), "{}", a.headline);
        assert_eq!(vm_outcome(&a, "big1"), "Restarts, memory short");
        let spare = a.kpis.iter().find(|k| k.label == "Spare DRAM after restarts").unwrap();
        assert_eq!(spare.sub, "Short by 32.0 GiB");
    }

    #[test]
    fn a_host_in_maintenance_is_not_somewhere_to_restart() {
        let snap = InventorySnapshot::from_parts(
            vec![vm("vm-1", "app", "host-1", "poweredOn", 2, 8)],
            vec![
                host("host-1", "a", 8, 64, "connected", false),
                host("host-2", "b", 8, 64, "connected", true),
            ],
        )
        .with_clusters(vec![cluster("domain-c1", "c", Some(true), &["host-1", "host-2"])]);
        let f = Fabric::build(&snap).unwrap();
        let a = assess_host(&f, "vc", 0);
        assert!(a.detail.contains("nowhere to restart"), "{}", a.detail);
    }

    #[test]
    fn a_datastore_with_running_vms_is_critical_and_says_why_ha_cannot_help() {
        let a = ds_named(&fabric(), "shared");
        assert_eq!(a.severity, Severity::Crit);
        assert_eq!(a.headline, "3 running VMs would stop.");
        assert!(a.detail.contains("vSphere HA cannot help"));
        // app2 also lives on local1.
        assert!(a.detail.contains("3 VMs have every file here; 1 also uses"), "{}", a.detail);
    }

    #[test]
    fn an_empty_datastore_costs_capacity_only() {
        let a = ds_named(&fabric(), "empty");
        assert_eq!(a.severity, Severity::Low);
    }

    #[test]
    fn the_worst_failures_rank_first() {
        let all = assess_all(&fabric(), "vc");
        assert_eq!(all[0].severity, Severity::Crit);
        assert_eq!(all[0].name, "shared");
        assert_eq!(all.last().unwrap().severity, Severity::Low);
    }

    /// Nothing a reader sees may carry an em dash.
    #[test]
    fn no_em_dash_reaches_the_reader() {
        for a in assess_all(&fabric(), "vc") {
            let mut text = vec![a.subtitle.clone(), a.headline.clone(), a.detail.clone()];
            text.extend(a.kpis.iter().flat_map(|k| [k.label.clone(), k.value.clone(), k.sub.clone()]));
            text.extend(a.facts.iter().flat_map(|(k, v)| [k.clone(), v.clone()]));
            for b in &a.blocks {
                text.push(b.title.clone());
                text.extend(b.note.clone());
                text.extend(b.rows.iter().flatten().cloned());
            }
            for t in text {
                assert!(!t.contains('\u{2014}'), "em dash in {t:?}");
            }
        }
    }
}
