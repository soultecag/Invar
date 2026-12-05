//! vInfo — one row per virtual machine.
//!
//! Every property below was read off the live vCenter before this file was
//! written; see `docs/VCENTER-PROPERTY-REFERENCE.md`.

use super::common::{bytes_to_gib, percent};
use super::snapshot::{InventorySnapshot, RowSource, SheetSpec};
use super::{Cell, Column, Table};
use crate::vcenter::soap::ManagedObject;
use crate::vcenter::VCenterConnection;

/// `VirtualMachine` properties this sheet reads.
pub const VM_PROPS: &[&str] = &[
    "name",
    "config.template",
    "runtime.powerState",
    "runtime.host",
    "guest.ipAddress",
    "guest.hostName",
    "guest.guestFullName",
    "config.guestFullName",
    "guest.toolsVersionStatus",
    "guest.toolsRunningStatus",
    "config.createDate",
    "config.version",
    "config.annotation",
    "config.firmware",
    "config.bootOptions.efiSecureBootEnabled",
    "config.hardware.numCPU",
    "config.hardware.numCoresPerSocket",
    "config.hardware.memoryMB",
    "config.files.vmPathName",
    "config.changeVersion",
    "config.uuid",
    "summary.storage.committed",
    "summary.storage.uncommitted",
    "summary.quickStats.overallCpuUsage",
    "summary.runtime.maxCpuUsage",
    "summary.quickStats.guestMemoryUsage",
    "summary.config.memorySizeMB",
    // Phase 4 depth. Every path below was probed across all 164 VMs before it
    // was written: see `examples/property_audit`. Five plausible-looking paths
    // were rejected in the process because vim25 has no such property on
    // VirtualMachine at all -- `summary.guest.guestState`,
    // `config.hardware.numMonitors`, `config.hardware.videoRamSizeInKB` and the
    // two `guest.ipStack.dnsConfig.*` -- and any one of them would have faulted
    // the whole retrieve rather than just emptying a column.
    "summary.overallStatus",
    "runtime.connectionState",
    "guest.guestState",
    "runtime.consolidationNeeded",
    "runtime.bootTime",
    "runtime.faultToleranceState",
    "runtime.dasVmProtection.dasProtected",
    "summary.config.numEthernetCards",
    "summary.config.numVirtualDisks",
    "summary.storage.unshared",
    "config.latencySensitivity.level",
    // For `EnableUUID` only. vim25 cannot ask for one key of `extraConfig`, so
    // the whole array arrives: on the reference lab that is ~58 entries per VM
    // and 271 distinct keys. Measured at export time it costs little, but it
    // is the reason this sheet is the heaviest in the union — worth knowing
    // before adding a second extraConfig-derived column elsewhere.
    "config.extraConfig",
    "config.changeTrackingEnabled",
    "config.swapPlacement",
    "config.files.logDirectory",
    "config.files.snapshotDirectory",
    "config.files.suspendDirectory",
    "config.bootOptions.bootDelay",
    "config.bootOptions.bootRetryEnabled",
    "config.bootOptions.bootRetryDelay",
    "config.bootOptions.enterBIOSSetup",
    "config.scheduledHardwareUpgradeInfo.upgradePolicy",
    "config.scheduledHardwareUpgradeInfo.scheduledHardwareUpgradeStatus",
    "resourcePool",
];

/// RVTools' labels, except where our unit differs: RVTools reports
/// `Provisioned MiB` / `In Use MiB`, and we report GiB, so the label says GiB.
/// Never label a GiB value MiB.
/// One boolean out of `config.extraConfig`, by key.
///
/// Verified live 2026-09-10: the array's elements are `<OptionValue>` — the
/// declared type, not the field name — each carrying `key` and `value`
/// children. `disk.EnableUUID` was present on 15 of 113 VMs and every value
/// read `TRUE` in capitals, so the comparison is case-insensitive; a naive
/// `parse::<bool>()` would have returned `None` for every VM that has it.
///
/// A key that is absent yields `None`, not `false`. The setting being unset
/// and the setting being off are different facts, and only one of them means
/// a guest cannot see its disk serial numbers.
fn extra_config_flag(vm: &ManagedObject, key: &str) -> Option<bool> {
    let entry = vm
        .array_prop("config.extraConfig")
        .into_iter()
        .find(|e| e.text_at("key").as_deref() == Some(key))?;
    match entry.text_at("value")?.trim().to_ascii_lowercase().as_str() {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    }
}

pub fn columns() -> Vec<Column> {
    vec![
        Column::text("VM"),
        Column::text("Powerstate"),
        Column::bool("Template"),
        Column::text("DNS Name"),
        Column::number("CPUs"),
        Column::number("Cores p/s"),
        Column::number("Memory"),
        Column::number("CPU Usage (%)"),
        Column::number("Memory Usage (%)"),
        Column::number("Provisioned GiB"),
        Column::number("In Use GiB"),
        Column::text("Primary IP Address"),
        Column::text("OS according to the configuration file"),
        Column::text("OS according to the VMware Tools"),
        Column::text("Tools Version Status"),
        Column::text("Tools Running Status"),
        Column::text("Host"),
        Column::text("Creation date"),
        Column::text("HW version"),
        Column::text("Firmware"),
        Column::bool("EFI Secure boot"),
        Column::text("Path"),
        Column::text("Annotation"),
        Column::text("Change Version"),
        Column::text("VM UUID"),
        Column::text("VM ID"),
        // ---- Phase 4 ----
        Column::text("Config status"),
        Column::text("Connection state"),
        Column::text("Guest state"),
        Column::bool("Consolidation Needed"),
        Column::text("PowerOn"),
        Column::text("FT State"),
        Column::bool("DAS protection"),
        Column::number("NICs"),
        Column::number("Disks"),
        Column::number("Unshared GiB"),
        Column::text("Latency Sensitivity"),
        Column::bool("EnableUUID"),
        Column::bool("CBT"),
        Column::text("Swap file placement"),
        Column::text("Resource pool"),
        Column::text("Log directory"),
        Column::text("Snapshot directory"),
        Column::text("Suspend directory"),
        Column::number("Boot delay"),
        Column::bool("Boot retry enabled"),
        Column::number("Boot retry delay"),
        Column::bool("Boot BIOS setup"),
        Column::text("HW upgrade policy"),
        Column::text("HW upgrade status"),
    ]
}

/// Build vInfo rows from an already-fetched snapshot. Framework-free and
/// I/O-free by design: the Tauri command is a thin wrapper, so a web-server
/// binary can call this untouched and a test can call it with captured XML.
pub fn rows(snap: &InventorySnapshot) -> Result<Vec<(String, Vec<Cell>)>, String> {
    let hosts = &snap.host_names;

    let mut rows = Vec::with_capacity(snap.vms.len());
    for vm in &snap.vms {
        let Some(name) = vm.str_prop("name") else {
            // Reported rather than dropped: a nameless VM means the query shape
            // is wrong, and silently skipping it would hide that.
            return Err(format!("VirtualMachine {} returned no name property", vm.moref));
        };
        // vCLS VMs are vSphere-managed; vSphere's own VM count excludes them.
        if name.starts_with("vCLS-") {
            continue;
        }

        let committed = vm.i64_prop("summary.storage.committed");
        let uncommitted = vm.i64_prop("summary.storage.uncommitted");
        let provisioned = match (committed, uncommitted) {
            (Some(c), Some(u)) => Some(bytes_to_gib(c + u)),
            _ => None,
        };

        rows.push((vm.moref.clone(), vec![
            Cell::Text(name),
            Cell::opt_text(vm.str_prop("runtime.powerState")),
            Cell::opt_bool(vm.bool_prop("config.template")),
            Cell::opt_text(vm.str_prop("guest.hostName")),
            Cell::opt_num(vm.i64_prop("config.hardware.numCPU").map(|v| v as f64)),
            Cell::opt_num(vm.i64_prop("config.hardware.numCoresPerSocket").map(|v| v as f64)),
            Cell::opt_num(vm.i64_prop("config.hardware.memoryMB").map(|v| v as f64)),
            Cell::opt_num(percent(
                vm.i64_prop("summary.quickStats.overallCpuUsage"),
                vm.i64_prop("summary.runtime.maxCpuUsage"),
            )),
            Cell::opt_num(percent(
                vm.i64_prop("summary.quickStats.guestMemoryUsage"),
                vm.i64_prop("summary.config.memorySizeMB"),
            )),
            Cell::opt_num(provisioned),
            Cell::opt_num(committed.map(bytes_to_gib)),
            Cell::opt_text(vm.str_prop("guest.ipAddress")),
            Cell::opt_text(vm.str_prop("config.guestFullName")),
            Cell::opt_text(vm.str_prop("guest.guestFullName")),
            Cell::opt_text(vm.str_prop("guest.toolsVersionStatus")),
            Cell::opt_text(vm.str_prop("guest.toolsRunningStatus")),
            Cell::opt_text(
                vm.str_prop("runtime.host")
                    .map(|h| hosts.get(&h).cloned().unwrap_or(h)),
            ),
            Cell::opt_text(vm.str_prop("config.createDate")),
            Cell::opt_text(vm.str_prop("config.version")),
            Cell::opt_text(vm.str_prop("config.firmware")),
            Cell::opt_bool(vm.bool_prop("config.bootOptions.efiSecureBootEnabled")),
            Cell::opt_text(vm.str_prop("config.files.vmPathName")),
            Cell::opt_text(vm.str_prop("config.annotation")),
            Cell::opt_text(vm.str_prop("config.changeVersion")),
            Cell::opt_text(vm.str_prop("config.uuid")),
            // The managed-object reference, which is what RVTools' VM ID is and
            // the only identifier guaranteed unique within one vCenter.
            Cell::Text(vm.moref.clone()),
            // ---- Phase 4 ----
            Cell::opt_text(vm.str_prop("summary.overallStatus")),
            Cell::opt_text(vm.str_prop("runtime.connectionState")),
            Cell::opt_text(vm.str_prop("guest.guestState")),
            Cell::opt_bool(vm.bool_prop("runtime.consolidationNeeded")),
            // Only a running VM has a boot time; a powered-off one reports none.
            Cell::opt_text(vm.str_prop("runtime.bootTime")),
            Cell::opt_text(vm.str_prop("runtime.faultToleranceState")),
            Cell::opt_bool(vm.bool_prop("runtime.dasVmProtection.dasProtected")),
            Cell::opt_num(vm.i64_prop("summary.config.numEthernetCards").map(|v| v as f64)),
            Cell::opt_num(vm.i64_prop("summary.config.numVirtualDisks").map(|v| v as f64)),
            // Bytes on the wire. RVTools' column is MiB; this is GiB and says so,
            // to stay consistent with Provisioned/In Use on this sheet.
            Cell::opt_num(vm.i64_prop("summary.storage.unshared").map(bytes_to_gib)),
            Cell::opt_text(vm.str_prop("config.latencySensitivity.level")),
            Cell::opt_bool(extra_config_flag(vm, "disk.EnableUUID")),
            Cell::opt_bool(vm.bool_prop("config.changeTrackingEnabled")),
            Cell::opt_text(vm.str_prop("config.swapPlacement")),
            // A moref; the inventory index turns it into the pool's name.
            Cell::opt_text(
                vm.str_prop("resourcePool").map(|m| snap.paths.name_of(&m).unwrap_or(m)),
            ),
            Cell::opt_text(vm.str_prop("config.files.logDirectory")),
            Cell::opt_text(vm.str_prop("config.files.snapshotDirectory")),
            Cell::opt_text(vm.str_prop("config.files.suspendDirectory")),
            // Milliseconds, as vCenter reports them.
            Cell::opt_num(vm.i64_prop("config.bootOptions.bootDelay").map(|v| v as f64)),
            Cell::opt_bool(vm.bool_prop("config.bootOptions.bootRetryEnabled")),
            Cell::opt_num(vm.i64_prop("config.bootOptions.bootRetryDelay").map(|v| v as f64)),
            Cell::opt_bool(vm.bool_prop("config.bootOptions.enterBIOSSetup")),
            Cell::opt_text(vm.str_prop("config.scheduledHardwareUpgradeInfo.upgradePolicy")),
            Cell::opt_text(
                vm.str_prop("config.scheduledHardwareUpgradeInfo.scheduledHardwareUpgradeStatus"),
            ),
        ]));
    }

    Ok(rows)
}

pub const SPEC: SheetSpec = SheetSpec {
    name: "vInfo",
    columns,
    vm_props: &[VM_PROPS],
    host_props: &[],
    dvs_props: &[],
    dvpg_props: &[],
    cluster_props: &[],
    datastore_props: &[],
    rp_props: &[],
    wants_licenses: false,
    wants_about: false,
    wants_files: false,
    perf: crate::data::perf::Targets::NONE,
    source: RowSource::Vm,
    rows,
};

/// Aggregate vInfo across every configured vCenter.
///
/// One unreachable server yields a warning, not an empty table.
pub async fn fetch_vinfo_all(
    conns: &[VCenterConnection],
    cache: &crate::vcenter::SessionCache,
) -> Table {
    super::snapshot::fetch_table(&SPEC, conns, cache).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::snapshot::test_support::{cells, col, host, vm};

    fn cell(rows: &[Vec<Cell>], row: usize, label: &str) -> Cell {
        rows[row][col(&columns(), label)].clone()
    }

    /// A VM carrying an `extraConfig` array shaped the way the live vCenter
    /// returns it: `<OptionValue>` elements — the declared type, not the field
    /// name — each with `key` and `value` children.
    fn vm_with_extra_config(moref: &str, entries: &[(&str, &str)]) -> ManagedObject {
        let inner: String = entries
            .iter()
            .map(|(k, v)| {
                format!("<OptionValue><key>{k}</key><value>{v}</value></OptionValue>")
            })
            .collect();
        let fragment = format!(
            r#"<objects><obj type="VirtualMachine">{moref}</obj><propSet><name>name</name><val>probe</val></propSet><propSet><name>config.extraConfig</name><val>{inner}</val></propSet></objects>"#
        );
        ManagedObject::from_element(
            &crate::vcenter::xml::parse(&fragment).expect("fragment parses"),
        )
    }

    /// Live values come back as `TRUE` in capitals, which `parse::<bool>()`
    /// would reject — every VM that has the setting would have read as unset.
    #[test]
    fn enable_uuid_is_read_case_insensitively() {
        let vm = vm_with_extra_config("vm-1", &[("disk.EnableUUID", "TRUE")]);
        assert_eq!(extra_config_flag(&vm, "disk.EnableUUID"), Some(true));

        let vm = vm_with_extra_config("vm-2", &[("disk.EnableUUID", "false")]);
        assert_eq!(extra_config_flag(&vm, "disk.EnableUUID"), Some(false));
    }

    /// Unset and off are different facts: only one of them means the guest
    /// cannot see its disk serial numbers.
    #[test]
    fn an_absent_extra_config_key_is_not_false() {
        let other_keys = vm_with_extra_config("vm-1", &[("nvram", "probe.nvram")]);
        assert_eq!(extra_config_flag(&other_keys, "disk.EnableUUID"), None);

        // And a VM with no extraConfig at all must not panic.
        let bare = vm("vm-2", &[("name", "bare")]);
        assert_eq!(extra_config_flag(&bare, "disk.EnableUUID"), None);
    }

    /// The key is found among its neighbours, not just at position zero.
    #[test]
    fn the_wanted_key_is_found_among_many() {
        let vm = vm_with_extra_config(
            "vm-1",
            &[
                ("nvram", "probe.nvram"),
                ("migrate.hostLog", "probe.hlog"),
                ("disk.EnableUUID", "TRUE"),
                ("svga.present", "TRUE"),
            ],
        );
        assert_eq!(extra_config_flag(&vm, "disk.EnableUUID"), Some(true));
        assert_eq!(extra_config_flag(&vm, "svga.present"), Some(true));
        assert_eq!(extra_config_flag(&vm, "not.a.key"), None);
    }

    #[test]
    fn a_vm_resolves_its_host_through_the_snapshot() {
        let snap = InventorySnapshot::from_parts(
            vec![vm("vm-1", &[("name", "OPS91"), ("runtime.host", "host-7")])],
            vec![host("host-7", &[("name", "esx9-01.example.com")])],
        );

        let rows = cells(rows(&snap).expect("named VM yields a row"));
        assert_eq!(rows.len(), 1);
        assert!(matches!(cell(&rows, 0, "VM"), Cell::Text(v) if v == "OPS91"));
        assert!(
            matches!(cell(&rows, 0, "Host"), Cell::Text(v) if v == "esx9-01.example.com"),
            "runtime.host should be resolved to the host name"
        );
    }

    /// An unresolvable moref is shown as the moref rather than dropped: losing
    /// the row would under-report the inventory, which is the worst outcome.
    #[test]
    fn an_unknown_host_moref_falls_back_to_the_moref() {
        let snap = InventorySnapshot::from_parts(
            vec![vm("vm-1", &[("name", "OPS91"), ("runtime.host", "host-404")])],
            Vec::new(),
        );
        let rows = cells(rows(&snap).expect("row is still produced"));
        assert!(matches!(cell(&rows, 0, "Host"), Cell::Text(v) if v == "host-404"));
    }

    #[test]
    fn vcls_vms_are_excluded() {
        let snap = InventorySnapshot::from_parts(
            vec![
                vm("vm-1", &[("name", "vCLS-4f2e")]),
                vm("vm-2", &[("name", "OPS91")]),
            ],
            Vec::new(),
        );
        let rows = cells(rows(&snap).expect("rows build"));
        assert_eq!(rows.len(), 1);
        assert!(matches!(cell(&rows, 0, "VM"), Cell::Text(v) if v == "OPS91"));
    }

    /// A nameless VM means the query shape is wrong. Skipping it silently would
    /// hide that, so it is an error.
    #[test]
    fn a_vm_without_a_name_is_an_error() {
        let snap = InventorySnapshot::from_parts(vec![vm("vm-1", &[])], Vec::new());
        let err = rows(&snap).expect_err("a nameless VM is reported");
        assert!(err.contains("vm-1"), "the error names the object: {err}");
    }

    /// A powered-off VM reports no max CPU. 0% would be a lie, so the cell is
    /// empty instead.
    #[test]
    fn a_missing_denominator_leaves_usage_empty() {
        let snap = InventorySnapshot::from_parts(
            vec![vm(
                "vm-1",
                &[
                    ("name", "OPS91"),
                    ("summary.quickStats.overallCpuUsage", "0"),
                ],
            )],
            Vec::new(),
        );
        let rows = cells(rows(&snap).expect("rows build"));
        assert!(matches!(cell(&rows, 0, "CPU Usage (%)"), Cell::Empty));
    }

    /// Provisioned is committed + uncommitted; either one missing means the sum
    /// is unknown, not zero.
    #[test]
    fn provisioned_needs_both_halves() {
        let both = InventorySnapshot::from_parts(
            vec![vm(
                "vm-1",
                &[
                    ("name", "OPS91"),
                    ("summary.storage.committed", "1073741824"),
                    ("summary.storage.uncommitted", "1073741824"),
                ],
            )],
            Vec::new(),
        );
        let built = cells(rows(&both).expect("rows build"));
        assert!(matches!(cell(&built, 0, "Provisioned GiB"), Cell::Number(v) if v == 2.0));
        assert!(matches!(cell(&built, 0, "In Use GiB"), Cell::Number(v) if v == 1.0));

        let half = InventorySnapshot::from_parts(
            vec![vm(
                "vm-1",
                &[("name", "OPS91"), ("summary.storage.committed", "1073741824")],
            )],
            Vec::new(),
        );
        let built = cells(rows(&half).expect("rows build"));
        assert!(matches!(cell(&built, 0, "Provisioned GiB"), Cell::Empty));
    }
}

/// vInfo over real captured `RetrievePropertiesEx` responses.
#[cfg(test)]
mod captured_tests {
    use super::*;
    use crate::data::snapshot::test_support::{captured_snapshot, cells, col};

    fn row_for<'a>(rows: &'a [Vec<Cell>], vm: &str) -> &'a Vec<Cell> {
        let i = col(&columns(), "VM");
        rows.iter()
            .find(|r| matches!(&r[i], Cell::Text(n) if n == vm))
            .unwrap_or_else(|| panic!("no row for {vm}"))
    }

    #[test]
    fn one_row_per_captured_vm() {
        let rows = cells(rows(&captured_snapshot()).expect("captured VMs all have names"));
        assert_eq!(rows.len(), 5);
    }

    /// A template is still a vInfo row. RVTools counts templates, which is why
    /// SOAP's 161 rather than REST's 154 is the right VM total for this lab.
    #[test]
    fn a_template_is_a_row_and_is_flagged() {
        let rows = cells(rows(&captured_snapshot()).expect("named VMs"));
        let r = row_for(&rows, "Windows Server 2025");
        assert!(matches!(r[col(&columns(), "Template")], Cell::Bool(true)));
        assert!(matches!(&r[col(&columns(), "Powerstate")], Cell::Text(s) if s == "poweredOff"));
    }

    /// `runtime.host` is a moref. Only the captured host resolves to a name;
    /// the other captures reference a host absent from the snapshot, so they
    /// fall back to the raw moref rather than inventing a name or dropping the
    /// row.
    #[test]
    fn host_resolves_when_present_and_falls_back_when_not() {
        let rows = cells(rows(&captured_snapshot()).expect("named VMs"));
        let on_host = row_for(&rows, "vSAN File Service Node (1)");
        assert!(
            matches!(&on_host[col(&columns(), "Host")], Cell::Text(h) if h == "esx01.lab.local")
        );
        let elsewhere = row_for(&rows, "appliance01");
        assert!(
            matches!(&elsewhere[col(&columns(), "Host")], Cell::Text(h) if h == "host-28"),
            "an unresolved moref is reported as-is"
        );
    }

    /// A name carrying spaces and parentheses survives the XML round trip.
    #[test]
    fn a_name_with_spaces_and_parentheses_survives() {
        let rows = cells(rows(&captured_snapshot()).expect("named VMs"));
        let r = row_for(&rows, "vSAN File Service Node (1)");
        assert!(matches!(&r[col(&columns(), "HW version")], Cell::Text(v) if v == "vmx-21"));
    }

    #[test]
    fn hardware_columns_match_the_capture() {
        let rows = cells(rows(&captured_snapshot()).expect("named VMs"));
        let r = row_for(&rows, "appliance01");
        let at = |l: &str| r[col(&columns(), l)].clone();
        assert!(matches!(at("CPUs"), Cell::Number(n) if n == 4.0));
        assert!(matches!(at("Cores p/s"), Cell::Number(n) if n == 1.0));
        assert!(matches!(at("Memory"), Cell::Number(n) if n == 16384.0));
        assert!(matches!(at("Firmware"), Cell::Text(ref s) if s == "efi"));
    }
}
