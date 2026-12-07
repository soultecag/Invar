# CLAUDE.md - Invar

Claude Code reads this automatically at the start of every session, so it
front-loads the domain knowledge that would otherwise cost debugging cycles to
rediscover.

## Repo layout: read this first

This repo is **Invar**. All work happens here and is pushed to `origin`
(`soultecag/Invar`). It is a standalone project with no upstream to sync from.

Invar grew out of Dale Hassinger's VMware Explore 2026 hackathon project, and
parts of that code are still in it. The README credits it, and that line stays:
the project is GPLv3, which requires a modified version to say so.

## Companion references in this repo

These live under `docs/`.

- `docs/LAB-ENVIRONMENT.md`: what's in the lab vCenter, how to reach it (host and
  password stay in the untracked `LAB-CREDENTIALS.local.md`), and which
  empty results are expected rather than bugs
- `docs/VCENTER-PROPERTY-REFERENCE.md`: 89 verified vim25 property paths by object type
- `docs/RVTOOLS-SHEETS-AND-COLUMNS.md`: all 27 RVTools sheets with exact column names,
  and the RVTools export format we reproduce
- `docs/RUNNING-ON-WINDOWS.md`: prerequisites, commands and troubleshooting for
  building and running on Windows

---

## What we're building

A cross-platform desktop app (and optional web service) that pulls VMware vCenter
inventory and presents it as sortable tables, one per object type, a native
alternative to RVTools, which is Windows-only. Data can be exported to a
multi-sheet `.xlsx` workbook matching RVTools' sheet and column naming.

**Stack:** Tauri v2 (Rust backend, plain HTML/CSS/vanilla JS frontend, no framework, no build step).

## Non-negotiable ground rules

1. **Never guess a vCenter API field name or XML shape.** Query the live vCenter
   with `curl` first, look at the actual response, then write the parsing code.
   Guessing has produced silent empty tables more than once.
2. **Verify against the live system before declaring something done.** Compare
   row counts to what vCenter itself reports.
3. Match RVTools' exact sheet and column names where an equivalent exists. If our
   units differ (GiB vs MiB), keep RVTools' term but state the real unit, never
   label GiB values as MiB.

---

## vCenter API essentials

vCenter exposes **two** APIs and you need both.

### REST: easy, but limited coverage

- Login: `POST /rest/com/vmware/cis/session` with HTTP basic auth → returns
  `{"value": "<token>"}`. Send it back as the `vmware-api-session-id` header.
- Two namespaces exist and differ: legacy `/rest/vcenter/*` and newer
  `/api/vcenter/*`. Some endpoints only exist in one. **Sessions are shared
  between them**: one token works for both.
- Good for: host list, VM list, clusters, datastores, resource pools, networks.
- Missing: nearly all hardware detail, per-VM devices, performance stats.

### SOAP (vim25): everything else

- Endpoint: `POST /sdk`, `Content-Type: text/xml; charset=utf-8`,
  `SOAPAction: urn:vim25/8.0`.
- Login: `Login` on `SessionManager` → grab the `vmware_soap_session` cookie from
  `Set-Cookie` and send it on subsequent calls.
- Read properties via `RetrievePropertiesEx` on `propertyCollector`.
- `RetrieveServiceContent` on `ServiceInstance` needs **no** auth, handy for
  version info.

### The single biggest gotcha

**In vim25 SOAP responses, array elements are named after the property's declared
field _type_, not the field name.**

```
config.hardware.device  (VirtualDevice[])  →  <VirtualDevice xsi:type="VirtualDisk">   NOT <device>
guest.disk              (GuestDiskInfo[])  →  <GuestDiskInfo>                          NOT <disk>
snapshot.rootSnapshotList                  →  <VirtualMachineSnapshotTree>
```

Getting this wrong yields **zero rows with no error**. If a new SOAP array query
returns nothing, check the element names first: dump the raw XML and look.

**This applies only to the top-level `<val>` array.** Arrays *nested inside* a
data object repeat the **field** name instead. Verified 2026-08-31 against the
lab:

```
config.hardware.device      → <VirtualDevice xsi:type="VirtualDisk">   (type name)
  …its storageIOAllocation  → <shares><shares>1000</shares>…           (field name)
layoutEx.snapshot           → <VirtualMachineFileLayoutExSnapshotLayout>  (type name)
  …its disk chain           → <disk><chain><fileKey>3</fileKey>…       (field name)
snapshot.rootSnapshotList   → <VirtualMachineSnapshotTree>             (type name)
  …its children             → <childSnapshotList>                      (field name)
```

### An upgrade can retire a property, silently

vCenter 9.1.0.0300 returned `hardware.systemInfo.serialNumber` for every host.
9.1.1 returns it for none, on the same hardware, with the hosts still connected
and green. Nothing errors. The column just empties.

`cargo run --example property_audit` exists for exactly this. It re-checks every
path in `data::SHEETS` against a live vCenter and names any that returned for
nothing. **Run it after any vCenter upgrade**, and do not rewrite a mapping
while an upgrade is in flight: a transient absence and a retired field look
identical, and only the second is worth changing code for.

### Distributed-switch settings are wrapped, standard-switch ones are not

Every policy on a distributed port group is an object carrying `inherited` plus
the effective `value`:

```
securityPolicy/allowPromiscuous/value   <- the answer
securityPolicy/allowPromiscuous         <- an envelope, no text of its own
```

Reading the field instead of its `value` child yields an empty cell and no
error. A **standard** switch or port group states the same settings directly,
with no envelope, so the two cannot share a reader. `vlan` is the exception on
the distributed side: it carries `vlanId` directly, because the field is
polymorphic and a trunk group holds ranges under a different type instead.

Also: a `Network` container view returns `DistributedVirtualPortgroup` (a
subclass) but **not** `DistributedVirtualSwitch`. If you need switch names, ask
for that type explicitly.

### Devices do not all report connection the same way

`VirtualCdrom`, `VirtualFloppy` and the ethernet cards carry a `connectable`
block with `connected` / `startConnected` inside it. **`VirtualUSB` does not**:
it reports `connected` directly on the device, alongside `vendor` and `product`.
Reading `connectable/connected` on a USB device yields an empty cell and no
error. Verified 2026-09-03 against a real device.

### Walking `parent`, and querying several types at once

Verified live 2026-09-03, for the inventory path index:

- A moref-valued property carries **two** type attributes:
  `<val type="Folder" xsi:type="ManagedObjectReference">group-v4</val>`.
  `xsi:type` only says "this is a reference"; the plain `type` attribute is the
  managed-object type. Walk `parent` on the latter and do not infer a type from
  the moref prefix.
- `CreateContainerView` accepts a **repeating `<type>`**, and one
  `RetrievePropertiesEx` can carry one `<propSet>` per type against that view.
  Folder + Datacenter + ComputeResource is one round trip, not three.
- A `ComputeResource` view **also returns `ClusterComputeResource`**, its
  subclass. Querying both types is redundant.
- A VM reaches its folder via `parent`, but its cluster via `runtime.host` and
  then the host's `parent`. Folders and compute are separate branches of the
  inventory tree; there is no folder path from a VM to its cluster.

### Other API facts worth knowing

- Lab vCenters use self-signed certs → the HTTP client needs
  `danger_accept_invalid_certs(true)`.
- **Escape XML when interpolating credentials into SOAP envelopes.** A password
  containing `&`, `<`, or `>` produces malformed XML and a confusing failure
  where REST-backed views work and SOAP-backed ones don't.
- Snapshots nest (a snapshot can have children), so flatten recursively.
- Not everything is available: `vMultiPath` and `vFileInfo` need datastore file
  browsing, a different API area entirely. Treat as out of scope unless you have
  time to spare.
- `vHealth` was previously listed here too, on the belief that it needs
  alarm/event aggregation. **It does not**. RVTools computes it from inventory
  it already has (NTP, NTPD, folder-name, CDROM and snapshot checks), so it is
  cheap. Only its `Zombie` check needs datastore browsing. See
  `docs/RVTOOLS-SHEETS-AND-COLUMNS.md`.

### Performance counters (`QueryPerf`)

`data::perf` feeds vHost Performance and vInfo Performance. It was written while
the lab was unreachable, from the vim25 reference and a parser known to work
elsewhere. **Verified 2026-12-05** in the app (0.2.0, on Windows) against the
lab: a sample for every connected host and every powered-on VM, no warnings,
and CPU percent and MHz agree on each host's capacity. Its test fixtures are
still hand-written: replace them with what `cargo run --example perf_probe`
prints, and run that probe before changing the parser. It shows the counter
catalogue ids and the raw XML of one `QueryPerf` per entity type, and exits
non-zero if a counter is missing or nothing came back.

**A VM's Memory Usage (%) ending in .99 is correct.** vCenter keeps a VM's
active memory as a whole percentage of its configured memory, truncates that to
KiB, and truncates the percentage derived from it again, so 44% arrives as
4399. Do not "fix" it by rounding: the column reports what vCenter reports.

What the code assumes:

- Counter ids are looked up by name (`cpu.usage.average` and so on) in
  `PerformanceManager.perfCounter`. They differ between vCenters; never hardcode one.
- One realtime query per batch of 100 entities: `intervalId` 20, `maxSample` 1.
  The answer is a `returnval` per entity, with `sampleInfo/timestamp` and one
  `value` series per counter whose samples repeat as `<value>` children. Only
  the aggregate series (empty `instance`) is read.
- `-1` means no data and is dropped, so a cell stays empty rather than reading 0.
- Units: percentages arrive in hundredths of a percent, CPU in MHz, memory in
  KiB, network and disk in KBps. The sheets convert and their labels name the result.
- Only connected hosts and powered-on, non-template, non-vCLS VMs on a connected
  host are sampled. Everything else keeps its row with empty cells.
- A failed batch is retried one entity at a time, and whatever still fails is
  named in a warning on the sheet that asked for it, not on every sheet in the
  fetch.

The samples are fetched only when a performance sheet is in the request
(`SheetSpec::perf`), the same way `wants_files` keeps vFileInfo's datastore walk
out of everything else. The default export includes both performance sheets, so
a `QueryPerf` failure turns `invar-export`'s exit status from 0 into 2.

---

## Session management (get this right from day one)

vCenter sessions **do not** clean themselves up promptly. They linger until a
~30 minute idle timeout. Logging in per API call leaks sessions fast; an earlier
version of this app accumulated ~300 open sessions in a day of testing.

- Cache and reuse sessions. Key the cache by **host + username** so multiple
  vCenters don't evict each other.
- Refresh on a TTL (15 min is safe against the 30 min idle timeout).
- Log out explicitly: REST `DELETE /rest/com/vmware/cis/session`, SOAP `Logout`
  on `SessionManager`.
- Clean up on shutdown, handling **both SIGINT and SIGTERM**: `systemctl
  stop/restart` sends SIGTERM, so Ctrl-C-only handling leaks on every restart.

`cargo run --example session_audit` does this: `RetrievePropertiesEx` on
`SessionManager` / `sessionList`, counting the `<UserSession>` elements and
separating the ones belonging to the configured user from everyone else's. Use
it as a bracket: audit, run the thing you suspect, audit again. `--all` lists
every session, `--max <n>` makes it exit non-zero so a check can gate on it.

Verified 2026-09-10: **the cache works.** Eight consecutive `invar-export` runs
left the count unchanged, so each process logs out cleanly.

Two things that make the count harder to read than it sounds:

- The app sets **no user agent**, so its sessions are indistinguishable from any
  other client logged in as the same user. Attribution is by username only.
- A REST login also creates a server-side `vapi-endpoint` session from
  `127.0.0.1`, so one connection can appear as more than one row.

---

## Architecture that worked

Each of these was learned by having to retrofit it once. Keep them; don't
refactor them away.

### Separate core logic from the UI framework

Each data source is a plain function:

```rust
pub async fn fetch_host_data_core(conn: &VCenterConnection) -> Result<Vec<HostInfo>, String>
```

Tauri commands are thin wrappers around these. This is what makes a web-server
binary possible later without touching any query logic. Retrofitting it meant
mechanically rewriting 21 functions.

### One inventory fetch, not one per sheet

Sheets are **pure functions over an `InventorySnapshot`** (`data/snapshot.rs`).
The snapshot is fetched once per vCenter with the union of the requested sheets'
property sets; a sheet does no I/O of its own.

- **Never add a `retrieve` call inside a sheet.** Declare the properties in the
  sheet's `SheetSpec` and read them off the snapshot. Sheets used to walk the
  inventory themselves and five of them cost ten full passes; ten of RVTools' 27
  sheets are VM-derived, so that shape does not scale.
- A sheet composes shared property groups (`&[VM_CONTEXT_PROPS, VM_PROPS]`)
  rather than restating them, so there is one definition of each group.
- `data::SHEETS` is the single registry. Adding a sheet is a new module plus one
  line there; `lib.rs` and the frontend need no edit.
- Because sheets are pure, they are testable with no vCenter:
  `snapshot::test_support` builds managed objects from XML fragments. Look up
  columns by RVTools label, never by index.

### Questions that cross object types share one join

`data::fabric` joins hosts, clusters, datastores and VMs once per snapshot:
cluster membership, DRAM (`common::dram_bytes`, never the tiered total), which
VMs run, which hosts mount which datastores. Cluster Capacity and Impact both
read it. Answer the next "could this cluster lose a host" question from the
fabric too, rather than re-deriving membership or memory in a new place, or the
two views will one day disagree.

### How a column adds up is decided once

Every `Column` carries a `total` rule (sum, mean, ratio, count, none), filled in
by `Table::new` from `data::total_for`. The UI's totals row and group-by both
use it; the xlsx and CSV ignore it, since RVTools has no totals row. A new
number column that is a setting, speed or limit goes in `NOT_TOTALLED`; a
percentage that can be recomputed gets a `Ratio` arm naming its two inputs.
Tests fail on a ratio naming a column its sheet lacks, and on a listed label
no sheet has.

### Design for multiple vCenters from the start

Config should hold a **list** of connections, not one. Wrap each per-server
function with an aggregator that loops all servers, concatenates rows, and tags
each row with its source vCenter (RVTools calls this column `VI SDK Server`).
Bolting this on afterwards touched the config shape, every command, the session
cache, the settings UI, and the export.

When one vCenter is unreachable, return data from the healthy ones plus a visible
warning. Never fail everything, and never silently under-report: this is an
inventory tool, so a short list that looks complete is the worst outcome.

Narrowing to one vCenter (the sidebar picker, `invar-export --server`) goes
through `config::resolve_scoped`, which filters *before* any password lookup and
keeps each connection's position in the full list. `INVAR_PASSWORD_<n>` follows
that position, so `INVAR_PASSWORD_2` still belongs to the second vCenter when it
is the only one asked for. Every fetch and export command takes the same
optional `server`; the frontend keys its cache by scope and sheet so the two
cannot mix.

### Don't duplicate column definitions

Define each table's columns once. When adding a cross-cutting column (like
`VI SDK Server`), append it **generically** in the table renderer and the xlsx
writer: two places, not once per table. There are ~24 tables; editing them all
by hand is where mistakes creep in.

### Surface errors, don't swallow them

Avoid `let Ok(x) = ... else { continue }` in per-object loops. A host that fails
to query should be reported, not silently dropped from the results.

---

## Security (build it right the first time)

An earlier version of this code got each of these wrong; don't reintroduce them.

- **Escape HTML when rendering vCenter data.** VM annotations and names are
  free-text and become XSS if interpolated into `innerHTML`. In a Tauri webview
  with `withGlobalTauri: true`, injected script can reach `window.__TAURI__` and
  call backend commands.
- **If you build a web server, authenticate it.** Binding `0.0.0.0` with no auth
  and an endpoint that returns stored vCenter credentials in cleartext exposes
  admin passwords to the whole network.
- Don't log credentials.
- **The API Explorer (`explore` command, `explorer.rs`) is read-only by
  construction, and the backend is what enforces it.** REST is `GET` only, to a
  path under `/api/` or `/rest/` whose characters are checked, and the host is
  compared again after the URL is built. A raw SOAP body is parsed and must hold
  exactly one operation from `READ_ONLY_OPERATIONS`; declarations, processing
  instructions and DTDs are refused. The property form validates type names,
  paths and morefs before building its body. The response never echoes the
  session token or cookie. Adding an operation to the allowlist is a security
  decision: check in the vim25 reference that it cannot change state.

### Where secrets live, and what must not change

- **Passwords are not in `config.json`.** They go to the OS credential store via
  `vcenter::secrets`. `VCenterConnection::password` is `#[serde(default,
  skip_serializing)]`, which does double duty: it keeps secrets out of the file
  *and* out of the JSON `get_config` hands to the webview. Removing that
  attribute reintroduces both holes at once.
- `config::load` returns connections with **blank** passwords by design.
  `config::resolve` is what fills them in, checking `INVAR_PASSWORD_<n>` before
  the credential store so a headless Linux box with no Secret Service works.
- **An empty password on save means "keep the stored one", never "erase it".**
  The settings dialog cannot display an existing password, so it cannot resend
  one; treating blank as erase would wipe a working credential on every edit.
- **`skip_cert_verify` defaults to `false`.** An earlier build pinned it to
  `true` in the settings UI with no way to turn it off, so every connection the
  app made was open to interception. It is a per-connection checkbox now. Do not
  reintroduce a default that skips verification.
- **CSV is an injection surface.** A cell starting `=`, `+`, `@` or a control
  character executes when Excel opens the file, and VM names and annotations are
  free text. `export::defuse_formula` handles it. `-` is deliberately excluded:
  it starts every negative number.

---

## Build/run notes

- `npm run tauri dev`: run the desktop app.
- `npm run tauri build`: produce an installer. It only builds for the platform
  you're on; Windows/Linux installers need to be built on those platforms.
  Windows setup is written up in `docs/RUNNING-ON-WINDOWS.md`.
- `cargo run --bin invar-export -- --help`: the headless exporter. It shares
  `config.json` with the desktop app, and `config::default_dir()` is how a
  non-Tauri binary finds that directory without an `AppHandle`.
- Adding a second binary breaks `cargo run`, which `tauri dev` uses internally.
  Fixed by `default-run = "invar"` in `Cargo.toml`'s `[package]`, already set.
- **A second binary also breaks `tauri build --target universal-apple-darwin`**,
  and only that target. The bundler copies every binary in the package into the
  `.app`, but its universal handling lipos only the *main* one, so it dies with
  `Failed to copy binary from ".../universal-apple-darwin/release/invar-export"`.
  Build both slices and `lipo` them into that directory *before* bundling; the
  release workflow does this. Verified 2026-09-10: plain `tauri build` is
  unaffected, because cargo has already put every binary in `target/release`.
- **CI gates on `cargo clippy --all-targets -- -D warnings`.** Two lints are
  allowed in `Cargo.toml`'s `[lints.clippy]` with reasons; don't add more
  without one. `cargo fmt` is deliberately *not* enforced: the codebase predates
  any rustfmt config and reformatting it would bury real changes in noise.
- Releases come from `.github/workflows/release.yml` on a `v*` tag. macOS builds
  are signed and notarized when the `APPLE_*` secrets are present, and produce
  one universal `.dmg`. Windows code signing is not wired up. The whole
  procedure, including where each secret comes from, is `docs/RELEASING.md`.
  Three version fields have to agree: `tauri.conf.json`, `Cargo.toml`,
  `package.json`.
- Keep tests free of absolute machine-specific paths: write to `std::env::temp_dir()`.
