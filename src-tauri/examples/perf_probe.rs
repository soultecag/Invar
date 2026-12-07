//! Show what `QueryPerf` really returns, for one host and one running VM.
//!
//! `data::perf` was written while the lab was unreachable, and checked in the
//! app against it afterwards. This is the check ground rule 1 asks for before
//! changing it: it prints the counter catalogue entries the performance sheets
//! use and the raw XML of one `QueryPerf` per entity type, then what
//! `data::perf` made of the whole estate. The XML is what the hand-written
//! fixtures in `data::perf` should be replaced with.
//!
//! ```text
//! cargo run --example perf_probe
//! ```
//!
//! Uses the first configured vCenter. Exit status is non-zero if a wanted
//! counter is missing or nothing came back, so a regression is loud.

use invar_lib::data::perf;
use invar_lib::vcenter::{config, SessionCache};

#[tokio::main]
async fn main() {
    let dir = config::default_dir().expect("a settings directory");
    let cfg = config::load(&config::config_path(dir)).expect("config loads");
    let conns = config::resolve(&cfg).expect("passwords resolve");
    let conn = conns.first().expect("a configured vCenter").clone();
    let cache = SessionCache::new();
    let session = cache.get(&conn).await.unwrap_or_else(|e| {
        eprintln!("could not connect to {}: {e}", conn.label());
        std::process::exit(2);
    });

    let content = session.soap.service_content().await.expect("ServiceContent");
    let manager = content.text_at("perfManager").unwrap_or_else(|| "PerfMgr".into());
    eprintln!("{}: performance manager {manager}", conn.label());

    let pm = session
        .soap
        .retrieve_moref("PerformanceManager", &manager, &["perfCounter"])
        .await
        .expect("perfCounter")
        .expect("the performance manager answers");
    let entries = pm.array_prop("perfCounter");
    let names: std::collections::BTreeSet<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    eprintln!("catalogue: {} entries, element names {names:?}", entries.len());
    let ids = perf::counter_ids(&entries);
    let mut failed = false;
    for counter in perf::VM_COUNTERS {
        match ids.get(*counter) {
            Some(id) => eprintln!("  {counter:<24} id {id}"),
            None => {
                eprintln!("  {counter:<24} MISSING");
                failed = true;
            }
        }
    }

    let hosts = session
        .soap
        .retrieve("HostSystem", perf::HOST_PROPS)
        .await
        .expect("hosts");
    let vms = session
        .soap
        .retrieve("VirtualMachine", perf::VM_PROPS)
        .await
        .expect("VMs");
    let host = perf::sampled_hosts(&hosts).first().map(|h| h.moref.clone());
    let vm = perf::sampled_vms(&vms, &hosts).first().map(|v| v.moref.clone());

    let wanted: Vec<&str> = perf::VM_COUNTERS.iter().filter_map(|c| ids.get(*c).map(String::as_str)).collect();
    for (kind, moref) in [("HostSystem", host), ("VirtualMachine", vm)] {
        let Some(moref) = moref else {
            eprintln!("\nno {kind} to sample");
            continue;
        };
        let body = perf::query_body(&manager, kind, &[moref.as_str()], &wanted);
        let (status, text) = session.soap.call_raw(&body).await.expect("QueryPerf");
        println!("\n==== QueryPerf {kind} {moref}: HTTP {status} ====");
        println!("{}", invar_lib::explorer::indent_xml(&text));
    }

    let sampled = perf::fetch(&session, &hosts, &vms, perf::Targets { hosts: true, vms: true }).await;
    eprintln!(
        "\ndata::perf: {} of {} hosts and {} of {} VMs eligible came back with a sample",
        perf::sampled_hosts(&hosts).iter().filter(|h| sampled.samples.contains_key(&h.moref)).count(),
        perf::sampled_hosts(&hosts).len(),
        perf::sampled_vms(&vms, &hosts).iter().filter(|v| sampled.samples.contains_key(&v.moref)).count(),
        perf::sampled_vms(&vms, &hosts).len(),
    );
    for w in sampled.host_warnings.iter().chain(&sampled.vm_warnings) {
        eprintln!("  warning: {w}");
    }
    if sampled.samples.is_empty() {
        failed = true;
    }
    cache.close_all().await;
    std::process::exit(if failed { 1 } else { 0 });
}
