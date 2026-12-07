//! Performance samples: the newest realtime value of a few counters, per host
//! and per powered-on VM.
//!
//! This is the one input to a sheet that is not inventory. The property
//! collector has nothing like it, `PerformanceManager.QueryPerf` does, and
//! like the datastore file walk it is fetched only when a sheet asks for it
//! (`SheetSpec::perf`). The sheets stay pure functions over the snapshot.
//!
//! ## Shapes
//!
//! Written while the lab was unreachable, from the vim25 reference and a parser
//! that reads the same counters from a live vCenter (DBH Insights,
//! `collect/js/vim.js`). **Checked end to end on 2026-12-05**: Invar 0.2.0
//! against the lab returned a sample for every connected host and every
//! powered-on VM, with no warnings, and CPU percent and MHz agreed on each
//! host's capacity. The test fixtures below are still hand-written; replace
//! them with `cargo run --example perf_probe` output when the lab is reachable,
//! and run that probe before trusting a change here.
//!
//! - `PerformanceManager.perfCounter` is a top-level array, so its members are
//!   named after their type, `<PerfCounterInfo>`. Each carries `key`,
//!   `groupInfo/key`, `nameInfo/key` and `rollupType`, and a counter is named
//!   `group.name.rollup`, e.g. `cpu.usage.average`.
//! - `QueryPerf` returns one `<returnval xsi:type="PerfEntityMetric">` per
//!   entity: `entity`, `sampleInfo/timestamp`, and one
//!   `<value xsi:type="PerfMetricIntSeries">` per series holding `id/counterId`,
//!   `id/instance` and its samples as repeated `<value>` children. Arrays nested
//!   in a data object repeat the field name, which is why a series and its
//!   samples are both called `value`.
//! - An entity with no sample is absent from the response, not an error.
//!
//! ## Units
//!
//! As vSphere reports them, and converted only in the sheets: percentages in
//! hundredths of a percent, CPU in MHz, memory in KiB, network and disk in
//! KiB per second.
//!
//! A VM's `mem.usage` routinely reads one hundredth under a whole number
//! (1.99, 43.99). That is vCenter, not a conversion fault: active memory is a
//! whole percentage of configured memory, truncated to KiB, and the usage
//! derived from it is truncated again, so 44% arrives as 4399. Seen on the lab.

use crate::vcenter::soap::{xml_escape, ManagedObject};
use crate::vcenter::xml::Element;
use crate::vcenter::Session;
use std::collections::{HashMap, HashSet};

pub const CPU_USAGE: &str = "cpu.usage.average";
pub const CPU_MHZ: &str = "cpu.usagemhz.average";
pub const MEM_USAGE: &str = "mem.usage.average";
pub const MEM_CONSUMED: &str = "mem.consumed.average";
pub const MEM_ACTIVE: &str = "mem.active.average";
pub const NET_USAGE: &str = "net.usage.average";
pub const DISK_USAGE: &str = "disk.usage.average";

/// What vHost Performance shows.
pub const HOST_COUNTERS: &[&str] =
    &[CPU_USAGE, CPU_MHZ, MEM_USAGE, MEM_CONSUMED, NET_USAGE, DISK_USAGE];

/// What vInfo Performance shows: the host set plus active memory, which says
/// more about a guest than consumed memory does.
pub const VM_COUNTERS: &[&str] =
    &[CPU_USAGE, CPU_MHZ, MEM_USAGE, MEM_ACTIVE, MEM_CONSUMED, NET_USAGE, DISK_USAGE];

/// The realtime interval: 20-second samples, kept by the hosts for about an
/// hour. Unlike the historical intervals it does not depend on the statistics
/// level configured in vCenter.
pub const REALTIME_INTERVAL: u32 = 20;

/// Entities per `QueryPerf` call. It bounds the size of one response, and how
/// many entities one faulting entity takes down with it before the batch is
/// retried one by one.
const BATCH: usize = 100;

/// `HostSystem` properties the sampler reads to choose which hosts to ask
/// about. `runtime.connectionState` is the one vHost already reads.
pub const HOST_PROPS: &[&str] = &["name", "runtime.connectionState"];

/// `VirtualMachine` properties the sampler reads. A VM's own connection state
/// is deliberately not among them: it has not been checked against a live
/// vCenter, so a VM is judged by the connection state of the host it runs on.
pub const VM_PROPS: &[&str] = &["name", "runtime.powerState", "config.template", "runtime.host"];

/// Which entities a sheet wants samples for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Targets {
    pub hosts: bool,
    pub vms: bool,
}

impl Targets {
    pub const NONE: Self = Self { hosts: false, vms: false };
    pub const HOSTS: Self = Self { hosts: true, vms: false };
    pub const VMS: Self = Self { hosts: false, vms: true };

    pub fn union(self, other: Self) -> Self {
        Self { hosts: self.hosts || other.hosts, vms: self.vms || other.vms }
    }

    pub fn any(self) -> bool {
        self.hosts || self.vms
    }
}

/// The newest sample for one entity.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sample {
    /// `sampleInfo/timestamp`, as vCenter sent it (UTC, RFC 3339).
    pub at: Option<String>,
    /// Counter name → value, in the counter's own unit.
    pub values: HashMap<String, f64>,
}

impl Sample {
    pub fn get(&self, counter: &str) -> Option<f64> {
        self.values.get(counter).copied()
    }
}

/// Everything the sampler found for one vCenter.
#[derive(Debug, Default)]
pub struct Perf {
    /// Entity moref → its newest sample.
    pub samples: HashMap<String, Sample>,
    /// What went wrong for hosts, worded for the warning banner.
    pub host_warnings: Vec<String>,
    /// What went wrong for VMs.
    pub vm_warnings: Vec<String>,
}

impl Perf {
    pub fn sample(&self, moref: &str) -> Option<&Sample> {
        self.samples.get(moref)
    }

    /// The warnings a sheet asking for `targets` should carry, and no others:
    /// a VM sheet has no business reporting a host the VM query never touched.
    pub fn warnings_for(&self, targets: Targets) -> Vec<String> {
        let mut out = Vec::new();
        if targets.hosts {
            out.extend(self.host_warnings.iter().cloned());
        }
        if targets.vms {
            out.extend(self.vm_warnings.iter().cloned());
        }
        out
    }
}

/// `group.name.rollup` → counter id, out of `PerformanceManager.perfCounter`.
///
/// An entry missing any part is skipped. That is not a dropped inventory
/// object: the catalogue has hundreds of counters, and one that cannot be
/// named cannot be one of the seven asked for. A wanted counter that is absent
/// is reported by the caller.
pub fn counter_ids(perf_counters: &[&Element]) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for c in perf_counters {
        let parts = (
            c.text_at("key"),
            c.text_at("groupInfo/key"),
            c.text_at("nameInfo/key"),
            c.text_at("rollupType"),
        );
        if let (Some(key), Some(group), Some(name), Some(rollup)) = parts {
            if !key.is_empty() {
                out.insert(format!("{group}.{name}.{rollup}"), key);
            }
        }
    }
    out
}

/// A `QueryPerf` body asking for the newest realtime sample of `counter_ids`
/// on every entity in `morefs`, aggregate series only (`instance` empty).
pub fn query_body(
    perf_manager: &str,
    entity_type: &str,
    morefs: &[&str],
    counter_ids: &[&str],
) -> String {
    let metrics: String = counter_ids
        .iter()
        .map(|id| {
            format!(
                "<vim25:metricId><vim25:counterId>{}</vim25:counterId><vim25:instance></vim25:instance></vim25:metricId>",
                xml_escape(id)
            )
        })
        .collect();
    let specs: String = morefs
        .iter()
        .map(|m| {
            format!(
                r#"<vim25:querySpec><vim25:entity type="{}">{}</vim25:entity><vim25:maxSample>1</vim25:maxSample>{metrics}<vim25:intervalId>{REALTIME_INTERVAL}</vim25:intervalId></vim25:querySpec>"#,
                xml_escape(entity_type),
                xml_escape(m)
            )
        })
        .collect();
    format!(
        r#"<vim25:QueryPerf><vim25:_this type="PerformanceManager">{}</vim25:_this>{specs}</vim25:QueryPerf>"#,
        xml_escape(perf_manager)
    )
}

/// Samples out of a `QueryPerf` response body, keyed by entity moref.
///
/// `names` maps counter id → counter name. Per-instance series (one NIC, one
/// disk, one vCPU) are skipped, because only the aggregate, whose `instance`
/// is empty, describes the whole host or VM. A negative value is vSphere's
/// "no data" and is dropped rather than shown as a number.
pub fn parse_samples(body: &Element, names: &HashMap<String, String>) -> HashMap<String, Sample> {
    let response = body.find("QueryPerfResponse").unwrap_or(body);
    let mut out = HashMap::new();
    for metric in response.children_named("returnval") {
        let entity = metric.child("entity").map(|e| e.text.trim().to_string()).unwrap_or_default();
        if entity.is_empty() {
            continue;
        }
        let at = metric
            .children_named("sampleInfo")
            .last()
            .and_then(|s| s.text_at("timestamp"))
            .filter(|t| !t.is_empty());
        let mut values = HashMap::new();
        for series in metric.children_named("value") {
            let instance = series.text_at("id/instance").unwrap_or_default();
            if !instance.is_empty() {
                continue;
            }
            let Some(name) = series.text_at("id/counterId").and_then(|id| names.get(id.trim())) else {
                continue;
            };
            let newest = series
                .children_named("value")
                .last()
                .and_then(|v| v.text.trim().parse::<f64>().ok())
                .filter(|v| *v >= 0.0);
            if let Some(v) = newest {
                values.insert(name.clone(), v);
            }
        }
        out.insert(entity, Sample { at, values });
    }
    out
}

/// Hosts worth asking about: connected ones. A disconnected host has no
/// realtime data to give, and asking would fault the batch it is in.
pub fn sampled_hosts(hosts: &[ManagedObject]) -> Vec<&ManagedObject> {
    hosts.iter().filter(|h| is_connected(h)).collect()
}

/// VMs worth asking about: powered on, not a template, not a vSphere-managed
/// vCLS VM, and on a connected host.
pub fn sampled_vms<'a>(vms: &'a [ManagedObject], hosts: &[ManagedObject]) -> Vec<&'a ManagedObject> {
    let connected: HashSet<&str> =
        hosts.iter().filter(|h| is_connected(h)).map(|h| h.moref.as_str()).collect();
    vms.iter()
        .filter(|vm| vm.str_prop("runtime.powerState").as_deref() == Some("poweredOn"))
        .filter(|vm| vm.bool_prop("config.template") != Some(true))
        .filter(|vm| !vm.str_prop("name").unwrap_or_default().starts_with("vCLS-"))
        .filter(|vm| vm.str_prop("runtime.host").is_some_and(|h| connected.contains(h.as_str())))
        .collect()
}

fn is_connected(host: &ManagedObject) -> bool {
    host.str_prop("runtime.connectionState").as_deref() == Some("connected")
}

/// Sample every host and VM `targets` asks for.
///
/// Never fails as a whole. What could not be sampled is named in a warning,
/// and the rows it would have filled stay in their sheets with empty cells,
/// so a missing sample can never pass for a quiet host.
pub async fn fetch(
    session: &Session,
    hosts: &[ManagedObject],
    vms: &[ManagedObject],
    targets: Targets,
) -> Perf {
    let mut perf = Perf::default();
    let host_list = if targets.hosts { sampled_hosts(hosts) } else { Vec::new() };
    let vm_list = if targets.vms { sampled_vms(vms, hosts) } else { Vec::new() };
    if host_list.is_empty() && vm_list.is_empty() {
        return perf;
    }

    let setup = async {
        let content = session.soap.service_content().await?;
        let manager = content
            .text_at("perfManager")
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| "PerfMgr".to_string());
        let catalogue = session
            .soap
            .retrieve_moref("PerformanceManager", &manager, &["perfCounter"])
            .await?
            .map(|pm| counter_ids(&pm.array_prop("perfCounter")))
            .unwrap_or_default();
        Ok::<_, String>((manager, catalogue))
    };
    let (manager, catalogue) = match setup.await {
        Ok(found) => found,
        Err(e) => {
            let w = format!("performance data could not be read: {e}");
            if targets.hosts {
                perf.host_warnings.push(w.clone());
            }
            if targets.vms {
                perf.vm_warnings.push(w);
            }
            return perf;
        }
    };

    if !host_list.is_empty() {
        let mut ask = Ask {
            session,
            manager: &manager,
            catalogue: &catalogue,
            samples: &mut perf.samples,
            warnings: &mut perf.host_warnings,
        };
        ask.run("HostSystem", &host_list, HOST_COUNTERS, ("host", "hosts")).await;
    }
    if !vm_list.is_empty() {
        let mut ask = Ask {
            session,
            manager: &manager,
            catalogue: &catalogue,
            samples: &mut perf.samples,
            warnings: &mut perf.vm_warnings,
        };
        ask.run("VirtualMachine", &vm_list, VM_COUNTERS, ("VM", "VMs")).await;
    }
    perf
}

/// One entity type's worth of `QueryPerf` calls, and where their results go.
struct Ask<'a> {
    session: &'a Session,
    manager: &'a str,
    catalogue: &'a HashMap<String, String>,
    samples: &'a mut HashMap<String, Sample>,
    warnings: &'a mut Vec<String>,
}

impl Ask<'_> {
    async fn run(
        &mut self,
        entity_type: &str,
        objects: &[&ManagedObject],
        counters: &[&str],
        noun: (&str, &str),
    ) {
        let mut ids: Vec<&str> = Vec::new();
        let mut names = HashMap::new();
        let mut missing = Vec::new();
        for counter in counters {
            match self.catalogue.get(*counter) {
                Some(id) => {
                    ids.push(id);
                    names.insert(id.clone(), counter.to_string());
                }
                None => missing.push(*counter),
            }
        }
        if !missing.is_empty() {
            self.warnings.push(format!(
                "vCenter offers no {} counter, so the {} column it fills is empty",
                missing.join(", "),
                if missing.len() == 1 { "one" } else { "columns" }
            ));
        }
        if ids.is_empty() {
            return;
        }

        let mut failed: Vec<(String, String)> = Vec::new();
        for batch in objects.chunks(BATCH) {
            let morefs: Vec<&str> = batch.iter().map(|o| o.moref.as_str()).collect();
            match self.session.soap.call(&query_body(self.manager, entity_type, &morefs, &ids)).await {
                Ok(body) => self.samples.extend(parse_samples(&body, &names)),
                Err(e) if batch.len() == 1 => failed.push((name_of(batch[0]), e)),
                Err(_) => {
                    // One entity can fault the whole call. Asking for each on
                    // its own means a bad VM costs its own row, not 99 others.
                    for o in batch {
                        let body = query_body(self.manager, entity_type, &[o.moref.as_str()], &ids);
                        match self.session.soap.call(&body).await {
                            Ok(body) => self.samples.extend(parse_samples(&body, &names)),
                            Err(e) => failed.push((name_of(o), e)),
                        }
                    }
                }
            }
        }

        if !failed.is_empty() {
            self.warnings.push(describe_failures(noun, &failed));
        }
        let answered = objects.iter().filter(|o| self.samples.contains_key(&o.moref)).count();
        if answered == 0 && failed.is_empty() {
            self.warnings.push(format!(
                "vCenter returned no realtime sample for any of the {} {} asked about",
                objects.len(),
                if objects.len() == 1 { noun.0 } else { noun.1 }
            ));
        }
    }
}

fn name_of(o: &ManagedObject) -> String {
    o.str_prop("name").unwrap_or_else(|| o.moref.clone())
}

/// "no performance sample for 3 VMs (a, b, c): <first error>", naming at most
/// five so one bad host's worth of VMs does not fill the banner.
pub fn describe_failures(noun: (&str, &str), failed: &[(String, String)]) -> String {
    const NAMED: usize = 5;
    let mut names: Vec<&str> = failed.iter().take(NAMED).map(|(n, _)| n.as_str()).collect();
    let more = failed.len().saturating_sub(NAMED);
    let extra = if more > 0 { format!(" and {more} more") } else { String::new() };
    names.sort_unstable();
    format!(
        "no performance sample for {} {} ({}{extra}): {}",
        failed.len(),
        if failed.len() == 1 { noun.0 } else { noun.1 },
        names.join(", "),
        failed[0].1
    )
}

#[cfg(test)]
pub mod test_support {
    use super::*;

    /// A `Sample` with these counters, as vCenter would report them.
    pub fn sample(at: &str, values: &[(&str, f64)]) -> Sample {
        Sample {
            at: Some(at.to_string()),
            values: values.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::snapshot::test_support::{host, vm};
    use crate::vcenter::xml;

    /// Two catalogue entries in the shape `perfCounter` is documented to take,
    /// plus one with no rollup that must not produce a name.
    ///
    /// Hand-written from the vim25 reference, not captured: replace with a
    /// capture once a live vCenter has been seen (see the module notes).
    const CATALOGUE: &str = r#"<val xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:type="ArrayOfPerfCounterInfo">
<PerfCounterInfo><key>2</key><nameInfo><label>Usage</label><summary>CPU usage</summary><key>usage</key></nameInfo><groupInfo><label>CPU</label><summary>CPU</summary><key>cpu</key></groupInfo><unitInfo><label>%</label><summary>Percentage</summary><key>percent</key></unitInfo><rollupType>average</rollupType><statsType>rate</statsType><level>1</level></PerfCounterInfo>
<PerfCounterInfo><key>24</key><nameInfo><label>Usage</label><summary>Memory usage</summary><key>usage</key></nameInfo><groupInfo><label>Memory</label><summary>Memory</summary><key>mem</key></groupInfo><unitInfo><label>%</label><summary>Percentage</summary><key>percent</key></unitInfo><rollupType>average</rollupType><statsType>absolute</statsType><level>1</level></PerfCounterInfo>
<PerfCounterInfo><key>99</key><nameInfo><key>broken</key></nameInfo><groupInfo><key>cpu</key></groupInfo></PerfCounterInfo>
</val>"#;

    /// A `QueryPerf` response for two hosts: one with an aggregate and a
    /// per-NIC series, one whose only value is vSphere's -1 for "no data".
    const RESPONSE: &str = r#"<Body xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"><QueryPerfResponse xmlns="urn:vim25">
<returnval xsi:type="PerfEntityMetric">
  <entity type="HostSystem">host-10</entity>
  <sampleInfo><timestamp>2026-12-05T13:40:00Z</timestamp><interval>20</interval></sampleInfo>
  <value xsi:type="PerfMetricIntSeries"><id><counterId>2</counterId><instance></instance></id><value>1234</value></value>
  <value xsi:type="PerfMetricIntSeries"><id><counterId>2</counterId><instance>0</instance></id><value>9999</value></value>
  <value xsi:type="PerfMetricIntSeries"><id><counterId>24</counterId><instance></instance></id><value>5120</value></value>
</returnval>
<returnval xsi:type="PerfEntityMetric">
  <entity type="HostSystem">host-11</entity>
  <sampleInfo><timestamp>2026-12-05T13:40:00Z</timestamp><interval>20</interval></sampleInfo>
  <value xsi:type="PerfMetricIntSeries"><id><counterId>2</counterId><instance></instance></id><value>-1</value></value>
</returnval>
</QueryPerfResponse></Body>"#;

    fn names() -> HashMap<String, String> {
        [("2", CPU_USAGE), ("24", MEM_USAGE)]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn the_catalogue_names_counters_group_name_rollup() {
        let root = xml::parse(CATALOGUE).unwrap();
        let entries: Vec<&Element> = root.children.iter().collect();
        let ids = counter_ids(&entries);
        assert_eq!(ids.get(CPU_USAGE).map(String::as_str), Some("2"));
        assert_eq!(ids.get(MEM_USAGE).map(String::as_str), Some("24"));
        assert_eq!(ids.len(), 2, "an entry with no rollup has no name: {ids:?}");
    }

    #[test]
    fn only_the_aggregate_series_is_read() {
        let body = xml::parse(RESPONSE).unwrap();
        let samples = parse_samples(&body, &names());
        let h = &samples["host-10"];
        assert_eq!(h.get(CPU_USAGE), Some(1234.0), "the per-instance 9999 must not win");
        assert_eq!(h.get(MEM_USAGE), Some(5120.0));
        assert_eq!(h.at.as_deref(), Some("2026-12-05T13:40:00Z"));
    }

    #[test]
    fn minus_one_is_no_data_not_a_value() {
        let body = xml::parse(RESPONSE).unwrap();
        let samples = parse_samples(&body, &names());
        assert_eq!(samples["host-11"].get(CPU_USAGE), None);
        assert!(samples.contains_key("host-11"), "the entity answered, so it is known");
    }

    #[test]
    fn the_query_asks_for_one_realtime_aggregate_sample_per_entity() {
        let body = query_body("PerfMgr", "HostSystem", &["host-10", "host-11"], &["2", "24"]);
        assert_eq!(body.matches("<vim25:querySpec>").count(), 2);
        assert_eq!(body.matches("<vim25:metricId>").count(), 4);
        assert!(body.contains(r#"<vim25:entity type="HostSystem">host-10</vim25:entity>"#));
        assert!(body.contains("<vim25:maxSample>1</vim25:maxSample>"));
        assert!(body.contains("<vim25:intervalId>20</vim25:intervalId>"));
        assert!(body.contains("<vim25:instance></vim25:instance>"));
        // The body is well-formed XML once namespaces are declared.
        let wrapped = format!(r#"<r xmlns:vim25="urn:vim25">{body}</r>"#);
        assert!(xml::parse(&wrapped).is_ok());
    }

    #[test]
    fn only_running_vms_on_connected_hosts_are_sampled() {
        let hosts = vec![
            host("host-1", &[("name", "a"), ("runtime.connectionState", "connected")]),
            host("host-2", &[("name", "b"), ("runtime.connectionState", "disconnected")]),
        ];
        let vms = vec![
            vm("vm-1", &[("name", "on"), ("runtime.powerState", "poweredOn"), ("runtime.host", "host-1")]),
            vm("vm-2", &[("name", "off"), ("runtime.powerState", "poweredOff"), ("runtime.host", "host-1")]),
            vm("vm-3", &[("name", "lost"), ("runtime.powerState", "poweredOn"), ("runtime.host", "host-2")]),
            vm("vm-4", &[("name", "vCLS-1"), ("runtime.powerState", "poweredOn"), ("runtime.host", "host-1")]),
            vm(
                "vm-5",
                &[("name", "tpl"), ("runtime.powerState", "poweredOn"), ("config.template", "true"), ("runtime.host", "host-1")],
            ),
        ];
        let picked: Vec<&str> = sampled_vms(&vms, &hosts).iter().map(|v| v.moref.as_str()).collect();
        assert_eq!(picked, vec!["vm-1"]);
        let hosts_picked: Vec<&str> = sampled_hosts(&hosts).iter().map(|h| h.moref.as_str()).collect();
        assert_eq!(hosts_picked, vec!["host-1"]);
    }

    #[test]
    fn failures_name_a_few_and_count_the_rest() {
        let failed: Vec<(String, String)> =
            (1..=7).map(|i| (format!("vm{i}"), "fault".to_string())).collect();
        let w = describe_failures(("VM", "VMs"), &failed);
        assert_eq!(w, "no performance sample for 7 VMs (vm1, vm2, vm3, vm4, vm5 and 2 more): fault");
        let one = describe_failures(("VM", "VMs"), &failed[..1]);
        assert_eq!(one, "no performance sample for 1 VM (vm1): fault");
    }

    #[test]
    fn a_vm_sheet_hears_only_vm_warnings() {
        let perf = Perf {
            samples: HashMap::new(),
            host_warnings: vec!["host trouble".into()],
            vm_warnings: vec!["vm trouble".into()],
        };
        assert_eq!(perf.warnings_for(Targets::VMS), vec!["vm trouble".to_string()]);
        assert_eq!(perf.warnings_for(Targets::HOSTS), vec!["host trouble".to_string()]);
        assert!(perf.warnings_for(Targets::NONE).is_empty());
    }
}
