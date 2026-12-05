//! Self-contained HTML topology report.
//!
//! Everything is inlined — no external CSS, fonts or scripts — so the file can
//! be emailed or archived and still render years later. The diagram is an SVG
//! whose coordinates are computed here rather than by script in the page, so it
//! is correct even where JavaScript is blocked.
//!
//! vCenter names are free text and are HTML-escaped everywhere they appear.

use crate::data::topology::{DatastoreNode, ServerTopology, Topology};
use serde::Serialize;

/// Escape text for HTML. Datastore and VM names are operator-supplied, so
/// interpolating them raw would be an injection into whatever opens the report.
fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

fn gib(v: Option<f64>) -> String {
    v.map(|n| {
        if n >= 1024.0 {
            format!("{:.2} TiB", n / 1024.0)
        } else {
            format!("{n:.1} GiB")
        }
    })
    .unwrap_or_else(|| "n/a".into())
}

/// Datastore colour by backing type, matching the diagram legend.
fn kind_class(kind: Option<&str>) -> &'static str {
    match kind.map(str::to_ascii_uppercase).as_deref() {
        Some(k) if k.starts_with("VMFS") => "vmfs",
        Some(k) if k.starts_with("NFS") => "nfs",
        Some(k) if k.starts_with("VSAN") => "vsan",
        Some(k) if k.starts_with("VVOL") => "vvol",
        _ => "other",
    }
}

// ---- diagram geometry ----

const HOST_H: f64 = 52.0;
const HOST_GAP: f64 = 12.0;
const DS_H: f64 = 62.0;
const DS_GAP: f64 = 12.0;
const CLUSTER_PAD: f64 = 30.0;
const CLUSTER_GAP: f64 = 22.0;
const NODE_W: f64 = 250.0;
const COL_GAP: f64 = 210.0;
const MARGIN: f64 = 24.0;

/// A cluster's dashed box, with its label.
#[derive(Debug, Clone, Serialize)]
pub struct ClusterBox {
    pub label: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub label_x: f64,
    pub label_y: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostBox {
    pub moref: String,
    pub name: String,
    pub detail: String,
    /// `ok`, `maint` or `bad`, which colours the status dot.
    pub state: &'static str,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DatastoreBox {
    pub moref: String,
    pub name: String,
    pub detail: String,
    /// Backing-type class, matching the legend: `vmfs`, `nfs`, `vsan`, …
    pub kind: &'static str,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    /// Used capacity as a fraction of 1, for the bar under the name.
    pub used_fraction: f64,
}

/// One host-to-datastore mount, as an SVG path.
#[derive(Debug, Clone, Serialize)]
pub struct Link {
    pub host: String,
    pub datastore: String,
    pub kind: &'static str,
    pub path: String,
}

/// Where everything in one vCenter's diagram goes.
///
/// Computed once, here, and drawn twice: as SVG text in the exported report,
/// and as DOM elements in the app's Topology view. The app builds its nodes
/// with `createElementNS` rather than parsing markup, so it needs the geometry
/// rather than the SVG, and two copies of the layout would drift.
#[derive(Debug, Clone, Serialize)]
pub struct Layout {
    pub width: f64,
    pub height: f64,
    pub host_x: f64,
    pub ds_x: f64,
    pub clusters: Vec<ClusterBox>,
    pub hosts: Vec<HostBox>,
    pub datastores: Vec<DatastoreBox>,
    pub links: Vec<Link>,
}

/// Lay out one vCenter's hosts (left, grouped by cluster) and datastores
/// (right), then connect each host to the datastores it has mounted.
pub fn layout(t: &ServerTopology) -> Layout {
    let host_x = MARGIN;
    let ds_x = MARGIN + NODE_W + COL_GAP;
    let width = ds_x + NODE_W + MARGIN;

    // Left column: cluster boxes stacked, hosts inside them.
    let mut clusters = Vec::new();
    let mut host_boxes = Vec::new();
    let mut y = MARGIN + 26.0;

    let mut groups: Vec<(String, Vec<&crate::data::topology::HostNode>)> = t
        .clusters
        .iter()
        .map(|(name, hosts)| (name.clone(), hosts.iter().collect()))
        .collect();
    if !t.standalone_hosts.is_empty() {
        groups.push((
            "Standalone hosts".into(),
            t.standalone_hosts.iter().collect(),
        ));
    }

    for (cluster, hosts) in &groups {
        let inner = if hosts.is_empty() {
            HOST_H
        } else {
            hosts.len() as f64 * HOST_H + (hosts.len() as f64 - 1.0) * HOST_GAP
        };
        let box_h = inner + CLUSTER_PAD + 14.0;
        clusters.push(ClusterBox {
            label: cluster.clone(),
            x: host_x - 14.0,
            y: y - 24.0,
            w: NODE_W + 28.0,
            h: box_h,
            label_x: host_x - 2.0,
            label_y: y - 7.0,
        });

        let mut hy = y + 8.0;
        for host in hosts {
            let state = if host.in_maintenance {
                "maint"
            } else if host.connection_state.as_deref() == Some("connected") {
                "ok"
            } else {
                "bad"
            };
            // With memory tiering on, `memorySize` counts the NVMe tier too, so
            // the node shows DRAM — the figure an operator reads as "RAM".
            let cores = host.cpu_cores.map(|c| c.to_string()).unwrap_or_else(|| "n/a".into());
            let detail = match host.dram_gib {
                Some(dram) => format!("{cores} cores · {} DRAM", gib(Some(dram))),
                None => format!("{cores} cores · {}", gib(host.memory_gib)),
            };
            host_boxes.push(HostBox {
                moref: host.moref.clone(),
                name: host.name.clone(),
                detail,
                state,
                x: host_x,
                y: hy,
                w: NODE_W,
                h: HOST_H,
            });
            hy += HOST_H + HOST_GAP;
        }
        y += box_h + CLUSTER_GAP;
    }
    let left_height = y;

    // Right column: datastores.
    let mut ds_boxes = Vec::new();
    let mut dy = MARGIN + 26.0;
    for ds in &t.datastores {
        let used_pct = ds.used_percent().unwrap_or(0.0);
        ds_boxes.push(DatastoreBox {
            moref: ds.moref.clone(),
            name: ds.name.clone(),
            detail: format!(
                "{} · {} free of {}",
                ds.kind.clone().unwrap_or_else(|| "n/a".into()),
                gib(ds.free_gib),
                gib(ds.capacity_gib)
            ),
            kind: kind_class(ds.kind.as_deref()),
            x: ds_x,
            y: dy,
            w: NODE_W,
            h: DS_H,
            used_fraction: (used_pct / 100.0).clamp(0.0, 1.0),
        });
        dy += DS_H + DS_GAP;
    }
    let right_height = dy;

    let mut links = Vec::new();
    for ds in &ds_boxes {
        let mounted_by = &t
            .datastores
            .iter()
            .find(|d| d.moref == ds.moref)
            .expect("every box comes from a datastore")
            .mounted_by;
        let dsy = ds.y + DS_H / 2.0;
        for host_moref in mounted_by {
            let Some(host) = host_boxes.iter().find(|h| &h.moref == host_moref) else {
                // A datastore can be mounted by a host outside this vCenter's
                // inventory view; skip rather than drawing a line to nowhere.
                continue;
            };
            let hy = host.y + HOST_H / 2.0;
            let x1 = host_x + NODE_W;
            let x2 = ds_x;
            let mid = (x1 + x2) / 2.0;
            links.push(Link {
                host: host_moref.clone(),
                datastore: ds.moref.clone(),
                kind: ds.kind,
                path: format!(
                    "M{x1:.1},{hy:.1} C{mid:.1},{hy:.1} {mid:.1},{dsy:.1} {x2:.1},{dsy:.1}"
                ),
            });
        }
    }

    Layout {
        width,
        height: left_height.max(right_height) + MARGIN,
        host_x,
        ds_x,
        clusters,
        hosts: host_boxes,
        datastores: ds_boxes,
        links,
    }
}

/// One vCenter's topology with its diagram laid out, for the app's view.
#[derive(Debug, Clone, Serialize)]
pub struct ServerView {
    #[serde(flatten)]
    pub topology: ServerTopology,
    pub layout: Layout,
}

/// What the Topology view receives: the same data and geometry the exported
/// report draws, so the two cannot show different diagrams.
#[derive(Debug, Clone, Serialize)]
pub struct TopologyView {
    pub servers: Vec<ServerView>,
    pub warnings: Vec<String>,
}

pub fn topology_view(t: Topology) -> TopologyView {
    TopologyView {
        servers: t
            .servers
            .into_iter()
            .map(|s| ServerView { layout: layout(&s), topology: s })
            .collect(),
        warnings: t.warnings,
    }
}

/// The layout as SVG text, for the exported report.
fn diagram(t: &ServerTopology) -> String {
    let l = layout(t);

    let mut left = String::new();
    let mut hosts = l.hosts.iter().peekable();
    for c in &l.clusters {
        left.push_str(&format!(
            r#"<g class="cluster"><rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" rx="8"/>
<text class="cluster-label" x="{tx:.1}" y="{ty:.1}">{name}</text></g>"#,
            x = c.x,
            y = c.y,
            w = c.w,
            h = c.h,
            tx = c.label_x,
            ty = c.label_y,
            name = esc(&c.label),
        ));
        // Hosts follow their cluster box in paint order, as they always have.
        while let Some(host) = hosts.next_if(|h| h.y < c.y + c.h) {
            left.push_str(&format!(
                r#"<g class="node host {state}" data-host="{id}"><rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" rx="6"/>
<circle class="dot" cx="{cx:.1}" cy="{cy:.1}" r="4"/>
<text class="node-title" x="{tx:.1}" y="{t1:.1}">{name}</text>
<text class="node-sub" x="{tx:.1}" y="{t2:.1}">{detail}</text></g>"#,
                state = host.state,
                id = esc(&host.moref),
                x = host.x,
                y = host.y,
                w = host.w,
                h = host.h,
                cx = host.x + 16.0,
                cy = host.y + host.h / 2.0,
                tx = host.x + 30.0,
                t1 = host.y + 21.0,
                t2 = host.y + 38.0,
                name = esc(&host.name),
                detail = esc(&host.detail),
            ));
        }
    }

    let mut right = String::new();
    for ds in &l.datastores {
        right.push_str(&format!(
            r#"<g class="node ds {class}" data-ds="{id}"><rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" rx="6"/>
<rect class="kind-bar" x="{x:.1}" y="{y:.1}" width="5" height="{h:.1}"/>
<text class="node-title" x="{tx:.1}" y="{t1:.1}">{name}</text>
<text class="node-sub" x="{tx:.1}" y="{t2:.1}">{sub}</text>
<rect class="cap-track" x="{tx:.1}" y="{t3:.1}" width="{track:.1}" height="5" rx="2.5"/>
<rect class="cap-fill" x="{tx:.1}" y="{t3:.1}" width="{bar:.1}" height="5" rx="2.5"/></g>"#,
            class = ds.kind,
            id = esc(&ds.moref),
            x = ds.x,
            y = ds.y,
            w = ds.w,
            h = ds.h,
            tx = ds.x + 16.0,
            t1 = ds.y + 20.0,
            t2 = ds.y + 36.0,
            t3 = ds.y + 46.0,
            track = ds.w - 32.0,
            bar = (ds.w - 32.0) * ds.used_fraction,
            name = esc(&ds.name),
            sub = esc(&ds.detail),
        ));
    }

    // Links, drawn first so nodes paint over them.
    let links: String = l
        .links
        .iter()
        .map(|k| {
            format!(
                r#"<path class="link {class}" data-host="{h}" data-ds="{d}" d="{path}"/>"#,
                class = k.kind,
                h = esc(&k.host),
                d = esc(&k.datastore),
                path = k.path,
            )
        })
        .collect();

    format!(
        r#"<svg class="topology" viewBox="0 0 {width:.0} {height:.0}" role="img" aria-label="Host and storage topology">
<text class="col-head" x="{hx:.1}" y="18">HOSTS</text>
<text class="col-head" x="{dx:.1}" y="18">DATASTORES</text>
<g class="links">{links}</g>{left}{right}</svg>"#,
        width = l.width,
        height = l.height,
        hx = l.host_x,
        dx = l.ds_x,
    )
}

fn datastore_rows(t: &ServerTopology) -> String {
    let host_name = |moref: &str| {
        t.all_hosts()
            .into_iter()
            .find(|h| h.moref == moref)
            .map(|h| h.name.clone())
            .unwrap_or_else(|| moref.to_string())
    };

    t.datastores
        .iter()
        .map(|ds| {
            let mut mounts: Vec<String> = ds.mounted_by.iter().map(|m| host_name(m)).collect();
            mounts.sort();
            let pct = ds.used_percent();
            format!(
                r#"<tr><td>{name}</td><td><span class="tag {class}">{kind}</span></td>
<td class="num">{cap}</td><td class="num">{used}</td><td class="num">{free}</td>
<td class="num">{pct}</td><td class="num">{vms}</td><td class="num">{nmounts}</td><td class="hosts">{mounts}</td></tr>"#,
                name = esc(&ds.name),
                class = kind_class(ds.kind.as_deref()),
                kind = esc(ds.kind.as_deref().unwrap_or("n/a")),
                cap = gib(ds.capacity_gib),
                used = gib(ds.used_gib()),
                free = gib(ds.free_gib),
                pct = pct.map(|p| format!("{p:.1}%")).unwrap_or_else(|| "n/a".into()),
                vms = ds.vm_count,
                nmounts = ds.mounted_by.len(),
                mounts = esc(&mounts.join(", ")),
            )
        })
        .collect()
}

fn host_rows(t: &ServerTopology) -> String {
    t.all_hosts()
        .into_iter()
        .map(|h| {
            let mounted: Vec<&DatastoreNode> = t
                .datastores
                .iter()
                .filter(|d| d.mounted_by.contains(&h.moref))
                .collect();
            let names: Vec<String> = mounted.iter().map(|d| esc(&d.name)).collect();
            format!(
                r#"<tr><td>{name}</td><td>{cluster}</td><td>{state}</td><td class="num">{cores}</td>
<td class="num">{dram}</td><td class="num">{mem}</td><td class="num">{n}</td><td class="hosts">{list}</td></tr>"#,
                name = esc(&h.name),
                cluster = esc(h.cluster.as_deref().unwrap_or("n/a")),
                state = esc(if h.in_maintenance {
                    "maintenance"
                } else {
                    h.connection_state.as_deref().unwrap_or("n/a")
                }),
                cores = h.cpu_cores.map(|c| c.to_string()).unwrap_or_else(|| "n/a".into()),
                dram = gib(h.dram_gib),
                mem = gib(h.memory_gib),
                n = mounted.len(),
                list = names.join(", "),
            )
        })
        .collect()
}

fn server_section(t: &ServerTopology) -> String {
    let hosts = t.all_hosts().len();
    let capacity: f64 = t.datastores.iter().filter_map(|d| d.capacity_gib).sum();
    let free: f64 = t.datastores.iter().filter_map(|d| d.free_gib).sum();

    format!(
        r#"<section class="server">
<h2>{server}</h2>
<p class="meta">{dcs} · {clusters} clusters · {hosts} hosts · {ds} datastores · {cap} capacity, {free} free</p>
<div class="legend">
  <span><i class="swatch vmfs"></i>VMFS</span><span><i class="swatch nfs"></i>NFS</span>
  <span><i class="swatch vsan"></i>vSAN</span><span><i class="swatch vvol"></i>vVol</span>
  <span><i class="swatch other"></i>Other</span>
</div>
<div class="diagram">{diagram}</div>
<h3>Datastores</h3>
<div class="table-wrap"><table>
<thead><tr><th>Datastore</th><th>Type</th><th>Capacity</th><th>Used</th><th>Free</th><th>Used %</th><th>VMs</th><th>Mounts</th><th>Mounted by</th></tr></thead>
<tbody>{ds_rows}</tbody></table></div>
<h3>Hosts</h3>
<div class="table-wrap"><table>
<thead><tr><th>Host</th><th>Cluster</th><th>State</th><th>Cores</th><th>DRAM</th><th>Memory (incl. tiers)</th><th>Datastores</th><th>Mounted datastores</th></tr></thead>
<tbody>{host_rows}</tbody></table></div>
</section>"#,
        server = esc(&t.server),
        dcs = if t.datacenters.is_empty() {
            "no datacenter".to_string()
        } else {
            esc(&t.datacenters.join(", "))
        },
        clusters = t.clusters.len(),
        hosts = hosts,
        ds = t.datastores.len(),
        cap = gib(Some(capacity)),
        free = gib(Some(free)),
        diagram = diagram(t),
        ds_rows = datastore_rows(t),
        host_rows = host_rows(t),
    )
}

const STYLE: &str = r#"
:root{--bg:#1b2a32;--panel:#22343c;--panel-alt:#1e2f37;--line:#314351;--line-2:#495a63;
--text:#eaedf0;--dim:#adbbc4;--faint:#798d99;--accent:#49afd9;--warn:#f5c348;
--vmfs:#49afd9;--nfs:#60b515;--vsan:#c47bd6;--vvol:#f5c348;--other:#798d99;}
*{box-sizing:border-box}
body{margin:0;background:var(--bg);color:var(--text);
font:14px/1.5 -apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif;-webkit-font-smoothing:antialiased}
header{padding:22px 28px;border-bottom:1px solid var(--line);background:var(--panel-alt)}
h1{margin:0;font-size:19px;font-weight:600}
header .meta{margin:4px 0 0;color:var(--dim);font-size:12px}
main{padding:24px 28px 48px;max-width:1400px}
section.server{margin-bottom:44px}
h2{font-size:16px;margin:0 0 4px;color:var(--accent)}
h3{font-size:13px;text-transform:uppercase;letter-spacing:.07em;color:var(--faint);margin:26px 0 8px}
p.meta{margin:0 0 14px;color:var(--dim);font-size:12px}
.warnings{margin:0 0 20px;padding:10px 14px;border-left:3px solid var(--warn);
background:rgba(245,195,72,.1);border-radius:3px}
.warnings ul{margin:6px 0 0;padding-left:18px;color:var(--dim)}
.legend{display:flex;gap:16px;flex-wrap:wrap;margin-bottom:10px;color:var(--dim);font-size:12px}
.legend span{display:flex;align-items:center;gap:6px}
.swatch{width:10px;height:10px;border-radius:2px;display:inline-block}
.swatch.vmfs{background:var(--vmfs)}.swatch.nfs{background:var(--nfs)}
.swatch.vsan{background:var(--vsan)}.swatch.vvol{background:var(--vvol)}
.swatch.other{background:var(--other)}
.diagram{background:var(--panel);border:1px solid var(--line);border-radius:4px;padding:8px;overflow-x:auto}
svg.topology{display:block;width:100%;height:auto;min-width:760px}
.col-head{fill:var(--faint);font-size:10px;letter-spacing:.09em;font-weight:600}
.cluster rect{fill:rgba(73,175,217,.04);stroke:var(--line-2);stroke-dasharray:3 3}
.cluster-label{fill:var(--dim);font-size:11px;font-weight:600}
.node rect{fill:var(--panel-alt);stroke:var(--line-2)}
.node-title{fill:var(--text);font-size:12.5px;font-weight:600}
.node-sub{fill:var(--faint);font-size:11px}
.host .dot{fill:var(--nfs)}
.host.maint .dot{fill:var(--vvol)}
.host.bad .dot{fill:#f54f47}
.kind-bar{stroke:none}
.ds.vmfs .kind-bar{fill:var(--vmfs)}.ds.nfs .kind-bar{fill:var(--nfs)}
.ds.vsan .kind-bar{fill:var(--vsan)}.ds.vvol .kind-bar{fill:var(--vvol)}
.ds.other .kind-bar{fill:var(--other)}
.cap-track{fill:#16242b}
.cap-fill{fill:var(--accent)}
.link{fill:none;stroke-width:1.4;opacity:.42}
.link.vmfs{stroke:var(--vmfs)}.link.nfs{stroke:var(--nfs)}
.link.vsan{stroke:var(--vsan)}.link.vvol{stroke:var(--vvol)}.link.other{stroke:var(--other)}
svg.topology.focus .link{opacity:.08}
svg.topology.focus .link.on{opacity:1;stroke-width:2.4}
svg.topology.focus .node{opacity:.35}
svg.topology.focus .node.on{opacity:1}
.node{cursor:pointer}
.table-wrap{overflow-x:auto;border:1px solid var(--line);border-radius:4px;background:var(--panel)}
table{border-collapse:collapse;width:100%;font-size:12.5px}
th,td{padding:7px 12px;text-align:left;border-bottom:1px solid var(--line);white-space:nowrap}
th{background:#17262e;color:var(--dim);font-size:10.5px;text-transform:uppercase;letter-spacing:.06em}
tbody tr:nth-child(even){background:#1f313a}
td.num{text-align:right;font-variant-numeric:tabular-nums}
td.hosts{white-space:normal;color:var(--dim);min-width:220px}
.tag{padding:1px 7px;border-radius:9px;font-size:11px;font-weight:600;color:#0b1a21}
.tag.vmfs{background:var(--vmfs)}.tag.nfs{background:var(--nfs)}
.tag.vsan{background:var(--vsan)}.tag.vvol{background:var(--vvol)}.tag.other{background:var(--other)}
footer{padding:18px 28px;border-top:1px solid var(--line);color:var(--faint);font-size:11.5px}
@media print{body{background:#fff;color:#000}.diagram,.table-wrap{background:#fff}}
"#;

/// Hover highlighting only — the diagram is fully laid out without it, so the
/// report is complete with scripting disabled.
const SCRIPT: &str = r#"
document.querySelectorAll('svg.topology').forEach(function (svg) {
  function clear() {
    svg.classList.remove('focus');
    svg.querySelectorAll('.on').forEach(function (el) { el.classList.remove('on'); });
  }
  svg.querySelectorAll('.node').forEach(function (node) {
    node.addEventListener('mouseenter', function () {
      clear();
      var host = node.getAttribute('data-host');
      var ds = node.getAttribute('data-ds');
      var sel = host ? '[data-host="' + host + '"]' : '[data-ds="' + ds + '"]';
      svg.classList.add('focus');
      node.classList.add('on');
      svg.querySelectorAll('.link' + sel).forEach(function (link) {
        link.classList.add('on');
        var other = host ? link.getAttribute('data-ds') : link.getAttribute('data-host');
        var attr = host ? 'data-ds' : 'data-host';
        var peer = svg.querySelector('.node[' + attr + '="' + other + '"]');
        if (peer) { peer.classList.add('on'); }
      });
    });
    node.addEventListener('mouseleave', clear);
  });
});
"#;

/// Render the whole report.
pub fn render(topology: &Topology) -> String {
    let generated = chrono::Local::now().format("%Y-%m-%d %H:%M:%S %Z").to_string();

    let warnings = if topology.warnings.is_empty() {
        String::new()
    } else {
        format!(
            r#"<div class="warnings"><strong>{n} vCenter{s} could not be queried, so this report is incomplete:</strong><ul>{items}</ul></div>"#,
            n = topology.warnings.len(),
            s = if topology.warnings.len() == 1 { "" } else { "s" },
            items = topology
                .warnings
                .iter()
                .map(|w| format!("<li>{}</li>", esc(w)))
                .collect::<String>(),
        )
    };

    let body = if topology.servers.is_empty() {
        "<p class=\"meta\">No vCenter returned any topology data.</p>".to_string()
    } else {
        topology.servers.iter().map(server_section).collect()
    };

    let servers = topology
        .servers
        .iter()
        .map(|s| esc(&s.server))
        .collect::<Vec<_>>()
        .join(", ");

    format!(
        r#"<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>vCenter Topology Report</title>
<style>{STYLE}</style></head>
<body>
<header>
  <h1>Host &amp; Storage Topology</h1>
  <p class="meta">{servers} · generated {generated} by {tool} {version}</p>
</header>
<main>{warnings}{body}</main>
<footer>Lines connect each host to the datastores it has mounted. Hover a host or datastore to isolate its connections.</footer>
<script>{SCRIPT}</script>
</body></html>"#,
        servers = if servers.is_empty() { "No vCenter".into() } else { servers },
        tool = env!("CARGO_PKG_NAME"),
        version = env!("CARGO_PKG_VERSION"),
    )
}

// ---- Environment Overview report ----

const INSIGHTS_STYLE: &str = r#"
.kpis{display:grid;grid-template-columns:repeat(auto-fit,minmax(190px,1fr));gap:12px;margin-bottom:18px}
.kpi{background:var(--panel);border:1px solid var(--line);border-radius:4px;padding:14px 16px}
.kpi .label{margin:0;color:var(--faint);font-size:10.5px;text-transform:uppercase;letter-spacing:.07em;font-weight:600}
.kpi .value{font-size:26px;font-weight:600;margin-top:4px;font-variant-numeric:tabular-nums}
.kpi .sub{color:var(--dim);font-size:12px;margin-top:2px}
.panels{display:grid;grid-template-columns:repeat(auto-fit,minmax(380px,1fr));gap:12px;margin-bottom:12px}
.panel{background:var(--panel);border:1px solid var(--line);border-radius:4px;padding:14px 16px}
.panel h3{margin:0 0 12px}
.bar{display:grid;grid-template-columns:1fr auto;gap:2px 12px;margin-bottom:10px;font-size:12.5px}
.bar .v{color:var(--dim);font-variant-numeric:tabular-nums}
.bar .track{grid-column:1/-1;height:6px;border-radius:3px;background:#16242b;overflow:hidden}
.bar .fill{height:100%;background:var(--accent)}
.bar .fill.warn{background:var(--warn)}.bar .fill.crit{background:#f54f47}
.bar .fill.vmfs{background:var(--vmfs)}.bar .fill.nfs{background:var(--nfs)}
.bar .fill.vsan{background:var(--vsan)}.bar .fill.vvol{background:var(--vvol)}
.big{font-size:34px;font-weight:600;font-variant-numeric:tabular-nums}
.stats{display:grid;grid-template-columns:auto 1fr;gap:4px 16px;margin-top:8px;font-size:12.5px}
.stats .k{color:var(--faint)}.stats .v{font-variant-numeric:tabular-nums}
"#;

fn bar(name: &str, value: &str, percent: f64, class: &str) -> String {
    format!(
        r#"<div class="bar"><span>{name}</span><span class="v">{value}</span><div class="track"><div class="fill {class}" style="width:{w:.1}%"></div></div></div>"#,
        name = esc(name),
        value = esc(value),
        class = class,
        w = percent.clamp(0.0, 100.0),
    )
}

fn kpi(label: &str, value: &str, sub: &str) -> String {
    format!(
        r#"<div class="kpi"><p class="label">{}</p><div class="value">{}</div><div class="sub">{}</div></div>"#,
        esc(label),
        esc(value),
        esc(sub)
    )
}

fn count(n: impl std::fmt::Display, one: &str, many: &str, is_one: bool) -> String {
    format!("{n} {}", if is_one { one } else { many })
}

/// The Environment Overview as a self-contained HTML file, for emailing or
/// archiving. Same numbers as the in-app dashboard, from the same `Insights`.
pub fn render_insights(i: &crate::data::insights::Insights) -> String {
    use crate::data::common::format_gib;

    let generated = chrono::Local::now().format("%Y-%m-%d %H:%M:%S %Z").to_string();
    let warnings = if i.warnings.is_empty() {
        String::new()
    } else {
        format!(
            r#"<div class="warnings"><strong>{} could not be queried. The figures below cover the rest only:</strong><ul>{}</ul></div>"#,
            count(i.warnings.len(), "vCenter", "vCenters", i.warnings.len() == 1),
            i.warnings.iter().map(|w| format!("<li>{}</li>", esc(w))).collect::<String>()
        )
    };

    let hosts_sub = if i.hosts_in_maintenance > 0 || i.hosts_disconnected > 0 {
        format!("{} in maintenance · {} disconnected", i.hosts_in_maintenance, i.hosts_disconnected)
    } else {
        format!("{} · all connected", count(i.clusters, "cluster", "clusters", i.clusters == 1))
    };
    let kpis = [
        kpi("Total hosts", &i.hosts.to_string(), &hosts_sub),
        kpi("Total cores", &i.cores.to_string(), &format!("{} vCPUs assigned", i.vcpus)),
        kpi(
            "Total storage",
            &format_gib(i.storage_capacity_gib),
            &format!("{} free across {} datastores", format_gib(i.storage_free_gib), i.datastores),
        ),
        kpi("Virtual machines", &i.vms_total.to_string(), &format!("{} powered on", i.vms_powered_on)),
        kpi(
            "Physical memory",
            &format_gib(i.dram_gib),
            &if i.memory_total_gib > i.dram_gib {
                format!("{} including memory tiers", format_gib(i.memory_total_gib))
            } else {
                "DRAM".to_string()
            },
        ),
        kpi(
            "vCPU : core",
            &i.vcpu_core_ratio.map(|r| format!("{r:.2}:1")).unwrap_or_else(|| "not reported".into()),
            &format!("{} vRAM assigned", format_gib(i.vram_gib)),
        ),
    ]
    .concat();

    let max_type = i.storage_by_type.iter().map(|t| t.capacity_gib).fold(1.0, f64::max);
    let by_type: String = i
        .storage_by_type
        .iter()
        .map(|t| {
            bar(
                &format!("{} · {}", t.kind, count(t.datastores, "datastore", "datastores", t.datastores == 1)),
                &format!("{} of {}", format_gib(t.used_gib), format_gib(t.capacity_gib)),
                t.capacity_gib / max_type * 100.0,
                kind_class(Some(&t.kind)),
            )
        })
        .collect();

    let fullest: String = i
        .top_datastores
        .iter()
        .map(|d| {
            let tone = if d.used_percent >= 90.0 {
                "crit"
            } else if d.used_percent >= 75.0 {
                "warn"
            } else {
                ""
            };
            bar(
                &d.name,
                &format!("{:.1}% · {}", d.used_percent, format_gib(d.capacity_gib)),
                d.used_percent,
                tone,
            )
        })
        .collect();

    let clusters: String = i
        .cluster_summaries
        .iter()
        .map(|c| {
            format!(
                r#"<tr><td>{}</td><td>{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td></tr>"#,
                esc(&c.name),
                esc(&c.server),
                c.hosts,
                c.cores,
                format_gib(c.dram_gib)
            )
        })
        .collect();

    let servers = i.servers.iter().map(|s| esc(s)).collect::<Vec<_>>().join(", ");

    format!(
        r#"<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Environment Overview</title>
<style>{STYLE}{INSIGHTS_STYLE}</style></head>
<body>
<header>
  <h1>Environment Overview</h1>
  <p class="meta">{servers} · generated {generated} by {tool} {version}</p>
</header>
<main>{warnings}
<div class="kpis">{kpis}</div>
<div class="panels">
  <div class="panel"><h3>Storage utilisation</h3>
    <div class="big">{used_pct:.1}% used</div>
    <div class="stats">
      <span class="k">Capacity</span><span class="v">{cap}</span>
      <span class="k">Used</span><span class="v">{used}</span>
      <span class="k">Free</span><span class="v">{free}</span>
      <span class="k">Datastores</span><span class="v">{ds}</span>
    </div>
  </div>
  <div class="panel"><h3>Capacity by datastore type</h3>{by_type}</div>
</div>
<div class="panels">
  <div class="panel"><h3>Fullest datastores</h3>{fullest}</div>
  <div class="panel"><h3>Clusters</h3>
    <div class="table-wrap"><table>
    <thead><tr><th>Cluster</th><th>vCenter</th><th>Hosts</th><th>Cores</th><th>DRAM</th></tr></thead>
    <tbody>{clusters}</tbody></table></div>
  </div>
</div>
</main>
<footer>Memory figures are physical DRAM. Where hosts use memory tiering, the tiered total is shown separately.</footer>
</body></html>"#,
        servers = if servers.is_empty() { "No vCenter".into() } else { servers },
        tool = env!("CARGO_PKG_NAME"),
        version = env!("CARGO_PKG_VERSION"),
        used_pct = i.storage_used_percent,
        cap = format_gib(i.storage_capacity_gib),
        used = format_gib(i.storage_used_gib),
        free = format_gib(i.storage_free_gib),
        ds = i.datastores,
    )
}

/// Default filename for the Environment Overview report.
pub fn default_insights_filename() -> String {
    format!(
        "vCenter_Overview_{}.html",
        chrono::Local::now().format("%Y-%m-%d_%H.%M.%S")
    )
}

/// Default filename, in the same spirit as the xlsx export.
pub fn default_filename() -> String {
    format!(
        "vCenter_Topology_{}.html",
        chrono::Local::now().format("%Y-%m-%d_%H.%M.%S")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::topology::HostNode;

    pub fn sample() -> ServerTopology {
        let h = |m: &str, n: &str, maint: bool, dram: Option<f64>| HostNode {
            moref: m.into(),
            name: n.into(),
            cluster: Some("c<1>".into()),
            connection_state: Some("connected".into()),
            in_maintenance: maint,
            cpu_cores: Some(32),
            memory_gib: Some(512.0),
            dram_gib: dram,
        };
        let d = |m: &str, n: &str, kind: &str, hosts: &[&str]| DatastoreNode {
            moref: m.into(),
            name: n.into(),
            kind: Some(kind.into()),
            capacity_gib: Some(2048.0),
            free_gib: Some(512.0),
            vm_count: 3,
            mounted_by: hosts.iter().map(|s| s.to_string()).collect(),
            accessible: Some(true),
        };
        ServerTopology {
            server: "vc & co".into(),
            datacenters: vec!["dc1".into()],
            clusters: vec![
                ("c<1>".into(), vec![h("host-1", "esx1", false, Some(256.0)), h("host-2", "esx2", true, None)]),
                ("empty".into(), vec![]),
            ],
            standalone_hosts: vec![h("host-3", "solo", false, Some(64.0))],
            datastores: vec![
                d("ds-1", "shared", "VMFS", &["host-1", "host-2"]),
                d("ds-2", "nfs\"x", "NFS", &["host-3", "host-9"]),
                d("ds-3", "vsan", "vsan", &[]),
            ],
        }
    }

    #[test]
    fn a_mount_by_a_host_outside_the_inventory_draws_no_line() {
        let l = layout(&sample());
        // ds-2 is mounted by host-3 and by host-9, which is not in the view.
        let to_ds2: Vec<&Link> = l.links.iter().filter(|k| k.datastore == "ds-2").collect();
        assert_eq!(to_ds2.len(), 1);
        assert_eq!(to_ds2[0].host, "host-3");
        assert_eq!(l.links.len(), 3);
    }

    #[test]
    fn standalone_hosts_get_a_box_of_their_own() {
        let l = layout(&sample());
        let labels: Vec<&str> = l.clusters.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, vec!["c<1>", "empty", "Standalone hosts"]);
        assert_eq!(l.hosts.len(), 3);
    }

    /// The node shows DRAM where the host reports it, because the tiered
    /// total is not what anyone means by RAM.
    #[test]
    fn host_detail_prefers_dram_over_the_tiered_total() {
        let l = layout(&sample());
        assert_eq!(l.hosts[0].detail, "32 cores · 256.0 GiB DRAM");
        assert_eq!(l.hosts[1].detail, "32 cores · 512.0 GiB");
        assert_eq!(l.hosts[1].state, "maint");
    }

    #[test]
    fn the_overview_report_escapes_names_and_carries_warnings() {
        use crate::data::insights::{ClusterSummary, DatastoreUsage, Insights};
        let i = Insights {
            servers: vec!["vc<1>".into()],
            hosts: 3,
            storage_capacity_gib: 2048.0,
            cluster_summaries: vec![ClusterSummary {
                name: "<script>x</script>".into(),
                server: "vc<1>".into(),
                hosts: 3,
                cores: 96,
                dram_gib: 768.0,
            }],
            top_datastores: vec![DatastoreUsage {
                name: "ds&1".into(),
                kind: "VMFS".into(),
                server: "vc<1>".into(),
                capacity_gib: 1024.0,
                used_gib: 950.0,
                used_percent: 92.8,
            }],
            warnings: vec!["vc2: unreachable".into()],
            ..Default::default()
        };
        let html = render_insights(&i);
        assert!(html.contains("&lt;script&gt;x&lt;/script&gt;"));
        assert!(!html.contains("<script>x"));
        assert!(html.contains("ds&amp;1"));
        assert!(html.contains("1 vCenter could not be queried"));
        assert!(html.contains("2.00 TiB"));
        // The fullest datastore is over 90% and drawn as critical.
        assert!(html.contains(r#"class="fill crit""#));
    }

    #[test]
    fn names_are_escaped_in_the_svg() {
        let svg = diagram(&sample());
        assert!(svg.contains("c&lt;1&gt;"));
        assert!(svg.contains("nfs&quot;x"));
        assert!(!svg.contains("c<1>"));
    }
}
