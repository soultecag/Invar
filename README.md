<div align="center">

# Invar

<p>
  A cross-platform vCenter inventory tool. Read your VMware estate, sort it,
  and export it in RVTools' format, on macOS, Windows or Linux.
</p>

</div>

---

## What it does

Invar connects to one or more VMware vCenter servers, reads the inventory, and
shows it as sortable, filterable tables: one per object type. It exports to a
multi-sheet `.xlsx` workbook or to CSV, using RVTools' own sheet and column
names, so anything that already parses an RVTools export keeps working.

RVTools is Windows-only. Invar is not.

**All 27 RVTools sheets are implemented:** vInfo, vCPU, vMemory, vDisk,
vPartition, vNetwork, vCD, vUSB, vSnapshot, vTools, vSource, vRP, vCluster,
vHost, vHBA, vNIC, vSwitch, vPort, dvSwitch, dvPort, vSC_VMK, vDatastore,
vMultiPath, vFileInfo, vLicense, vHealth and vMetaData.

Alongside the tables:

- **Environment Overview**: capacity and utilisation across every configured
  vCenter, downloadable as a standalone HTML file.
- **Topology**: hosts grouped by cluster, their datastores, and a line for every
  mount. Hover to isolate one; click a host or datastore to open its impact.
  Downloadable as a standalone HTML report.
- **Impact**: what stops if one host or one datastore fails. Which running VMs
  vSphere HA could restart, whether the rest of the cluster has the DRAM to take
  them, and which VMs cannot restart anywhere because their files sit on storage
  only that host mounts. Every host and datastore is ranked worst first.
- **Cluster Capacity**: one row per cluster, hosts, cores and DRAM against VMs,
  vCPUs and vRAM, and whether the cluster could lose its largest host and still
  hold its running VMs' memory. Included in the workbook export.
- **vHost Performance and vInfo Performance**: the newest realtime sample of
  CPU, memory, network and disk for every host and every VM, read from vCenter's
  performance manager. One 20-second sample, not an average, and each row says
  when it was taken. Not RVTools sheets, so they come after RVTools' own in the
  workbook.
- **Totals and grouping** on every sheet: a totals row that follows the filter,
  and group-by on any column that is not an amount. Amounts are summed, usage
  percentages averaged, and ratios such as `Free %` or `vCPUs per Core`
  recomputed from the totals rather than averaged.
- **Paging**: 5 to 500 rows per page, or all of them, 25 by default. The totals
  row always covers every page, not just the one on screen.
- **One vCenter or all of them**: a picker at the top of the sidebar narrows
  every view and every export to one configured vCenter.
- **API Explorer**: send one read-only request to a vCenter and read the raw
  answer. A REST `GET`, a property read on any managed object type, or a SOAP
  operation from a fixed read-only list. Useful for checking what a vCenter
  actually returns before trusting a column built on it.

## Screenshots

The app has a light and a dark theme, and follows the operating system unless
you pick one with the System / Light / Dark switch in the sidebar. A second
switch, Invar / Clarity, changes to a look built on VMware's Clarity Design
System. These images show the default look and follow your GitHub theme. They
show an invented two-vCenter estate, not a real one.

**Environment Overview**: capacity and utilisation across every configured vCenter.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/overview-dark.png">
  <img alt="Environment Overview dashboard" src="docs/screenshots/overview-light.png">
</picture>

**Topology**: hosts by cluster, the datastores they mount, and a line for every mount.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/topology-dark.png">
  <img alt="Topology view" src="docs/screenshots/topology-light.png">
</picture>

**Impact**: what stops if one host or one datastore fails, worst first.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/impact-dark.png">
  <img alt="Impact view" src="docs/screenshots/impact-light.png">
</picture>

**Cluster Capacity**: whether each cluster could lose its largest host and still hold its running VMs.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/cluster-capacity-dark.png">
  <img alt="Cluster Capacity sheet" src="docs/screenshots/cluster-capacity-light.png">
</picture>

**vInfo**: one sortable, filterable table per RVTools sheet, paged, with a totals row
that covers every page. The hairline under each column header shows how much of
that column vCenter actually populated.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/vinfo-dark.png">
  <img alt="vInfo sheet" src="docs/screenshots/vinfo-light.png">
</picture>

**vInfo Performance**: the newest realtime sample of CPU, memory, network and disk per VM.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/performance-dark.png">
  <img alt="vInfo Performance sheet" src="docs/screenshots/performance-light.png">
</picture>

**vHealth**: RVTools' health checks, computed from the inventory already read.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/vhealth-dark.png">
  <img alt="vHealth sheet" src="docs/screenshots/vhealth-light.png">
</picture>

**API Explorer**: one read-only request to a vCenter, and its answer exactly as received.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/explorer-dark.png">
  <img alt="API Explorer" src="docs/screenshots/explorer-light.png">
</picture>

**Settings**: several vCenters at once, with passwords kept in the OS credential store.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/settings-dark.png">
  <img alt="vCenter connections dialog" src="docs/screenshots/settings-light.png">
</picture>

## Install

Download the build for your platform from the
[Releases](https://github.com/soultecag/Invar/releases) page.

| Platform | File |
|---|---|
| macOS | `Invar_<version>_universal.dmg` (Apple silicon and Intel) |
| Windows | `Invar_<version>_x64-setup.exe`, or the `.msi` (see below) |
| Linux | `.deb`, `.rpm` or `.AppImage` |

On Windows the two installers differ in more than packaging. The
`-setup.exe` installs **per user** into `%LOCALAPPDATA%` and needs **no
administrator rights**; the `.msi` installs **per machine** into
`C:\Program Files` and **requires elevation**, which makes it the one for Group
Policy or Intune. If you are not a local administrator, take the `-setup.exe`.

The Windows installers are not code-signed yet, so SmartScreen shows *"Windows
protected your PC"* on first run. Choose **More info**, then **Run anyway**. The
macOS build is signed and notarized and opens normally.

Each release also ships `invar-export`, the headless exporter, as a standalone
binary for each platform. It is also installed alongside the desktop app on
Windows, though neither installer puts it on `PATH`. A browser download does not
keep the executable bit, so on macOS and Linux run `chmod +x` on it first.

Linux packages need `libwebkit2gtk-4.1-0` and `libgtk-3-0`, which the `.deb` and
`.rpm` declare as dependencies.

## Multiple vCenters

Invar was built for more than one server from the start. Add as many as you
like in Settings; every sheet concatenates their rows and tags each one with the
vCenter it came from, in the `VI SDK Server` column that RVTools also uses.

To look at one of them on its own, pick it at the top of the sidebar. Every view
and every export then covers that vCenter only, until you switch back to all.

If one vCenter is unreachable, the others still report. The missing one is named
in a warning above the table rather than being quietly left out, because a short
inventory that looks complete is the worst outcome an inventory tool can produce.

## Credentials and certificates

Two things worth knowing before you point this at production.

**Passwords are not kept in a file.** They go to the operating system's
credential store: Keychain on macOS, Credential Manager on Windows, Secret
Service on Linux. `config.json` holds only hosts, usernames and the certificate
policy, and the app never sends a stored password back to its own UI.

**Certificate verification is on by default.** A lab vCenter with a self-signed
certificate needs the per-connection "trust a certificate that does not
validate" checkbox in Settings. It is off unless you turn it on, per connection.

## Scheduled and headless exports

`invar-export` runs the same export with no window, which is how you put it in
cron, a systemd timer or a scheduled task.

```bash
# Everything, to a workbook
invar-export --xlsx /srv/inventory/$(date +%F).xlsx

# One CSV per sheet, into a directory
invar-export --csv /srv/inventory/today

# Just the sheets you need
invar-export --xlsx out.xlsx --sheets vInfo,vHost,vDatastore

# Just one of the configured vCenters
invar-export --xlsx out.xlsx --server vcenter01.corp.example
```

It reads the same `config.json` the desktop app writes, so a vCenter configured
once is configured for both. On a server with no credential store, supply
passwords through the environment instead:

```bash
INVAR_PASSWORD_1='…' invar-export --csv /srv/inventory/today
```

`INVAR_PASSWORD_<n>` is 1-based and follows the order of the connections in
`config.json`. Exit status is `0` for a clean run, `1` if nothing was produced,
and `2` if the export was written but a vCenter reported a warning, so a
scheduled job can tell a complete inventory from a partial one.

Run `invar-export --help` for the rest.

`vFileInfo` is left out of exports unless you ask for it: in the desktop app it
is fetched only when you open that sheet, and `invar-export` includes it only
with `--include-file-info`. It walks datastore filesystems rather than reading
inventory vCenter already holds, and a large vSAN datastore can take longer than
anyone wants a nightly job to take.

## Build from source

Needs [Rust](https://rustup.rs) 1.88 or newer and Node 20 or newer.

```bash
npm install
npm run tauri dev      # run it
npm run tauri build    # produce an installer for the current platform
```

`tauri build` only ever builds for the platform you are on. Windows and Linux
installers come out of the release workflow in `.github/workflows/release.yml`.
Windows-specific setup is written up in [`docs/RUNNING-ON-WINDOWS.md`](docs/RUNNING-ON-WINDOWS.md).

The stack is Tauri v2 with a Rust backend and a plain HTML, CSS and vanilla
JavaScript frontend. No framework, no build step for the UI.

## Documentation

| | |
|---|---|
| [`docs/PARITY-PLAN.md`](docs/PARITY-PLAN.md) | What is built, what is left, and why |
| [`docs/RVTOOLS-SHEETS-AND-COLUMNS.md`](docs/RVTOOLS-SHEETS-AND-COLUMNS.md) | All 27 sheets with exact column names |
| [`docs/VCENTER-PROPERTY-REFERENCE.md`](docs/VCENTER-PROPERTY-REFERENCE.md) | Verified vim25 property paths |
| [`docs/LAB-ENVIRONMENT.md`](docs/LAB-ENVIRONMENT.md) | The lab this is developed against |
| [`docs/RUNNING-ON-WINDOWS.md`](docs/RUNNING-ON-WINDOWS.md) | Prerequisites and troubleshooting on Windows |
| [`docs/RELEASING.md`](docs/RELEASING.md) | Cutting a release, and the signing secrets it needs |

## Licence

GNU General Public License v3.0 or later. See [`LICENSE`](LICENSE).

Invar grew out of Dale Hassinger's VMware Explore 2026 hackathon project,
[VMware-Explore-Hackathon-2026-Live](https://github.com/dalehassinger/VMware-Explore-Hackathon-2026-Live),
also GPLv3, and still contains parts of its code.

The Clarity look bundles design tokens from
[`@cds/core`](https://www.npmjs.com/package/@cds/core) (MIT) and the Clarity City
typeface (SIL Open Font License). Their licence texts are in
[`src/skins/clarity/vendor`](src/skins/clarity/vendor).
