//! Zero-JS Pure Rust server-side HTML dashboard renderer for `ncue web` / `ncue serve`.
//!
//! Renders the complete dark-theme `ncue` dashboard (Topbar, Node Strip, 3-col KPI cards,
//! Slurm Nodes/Jobs, Top Memory HOST|GPU cards, native `<details>` Process Tree, Flat table,
//! and Storage `df` view) directly from `DashboardSnapshot` with strict HTML escaping and
//! zero client-side JavaScript (`CSP: default-src 'none'; style-src 'unsafe-inline'`).

use std::fmt::Write;

use crate::gpu::GpuInfo;
use crate::gui::common::{fmt_kib, fmt_mib, fmt_uptime};
use crate::procfs::{LocalSnapshot, StorageMount};
use crate::ssh::{RemoteNodeSnapshot, SlurmClusterInfo};
use crate::tree::{build_process_tree_filtered, TreeSort};
use crate::DashboardSnapshot;

#[derive(Clone, Debug, Default)]
pub struct PageQuery {
    pub node: Option<String>,
    pub view: String,   // "tree" | "flat" | "storage" | "cluster"
    pub sort: String,   // "mem" | "cpu" | "gpu" | "pid"
    pub filter: String, // command/mount search filter
    pub refresh: u32,   // 0 (off), 2, 5, 10
    pub token_qs: Option<String>,
}

impl PageQuery {
    pub fn from_query(query: &str, token_in_query: Option<String>) -> Self {
        let mut q = Self {
            node: None,
            view: "tree".to_string(),
            sort: "mem".to_string(),
            filter: String::new(),
            refresh: 2,
            token_qs: token_in_query,
        };
        for pair in query.split('&') {
            let Some((k, v)) = pair.split_once('=') else {
                continue;
            };
            let val = url_decode_simple(v);
            match k {
                "node" if !val.is_empty() => q.node = Some(val),
                "view" => {
                    if matches!(val.as_str(), "tree" | "flat" | "storage" | "cluster") {
                        q.view = val;
                    }
                }
                "sort" => {
                    if matches!(val.as_str(), "mem" | "cpu" | "gpu" | "pid") {
                        q.sort = val;
                    }
                }
                "q" | "filter" => q.filter = val,
                "refresh" => {
                    if let Ok(sec) = val.parse::<u32>() {
                        q.refresh = match sec {
                            0 => 0,
                            1..=3 => 2,
                            4..=7 => 5,
                            _ => 10,
                        };
                    }
                }
                _ => {}
            }
        }
        q
    }

    fn href(
        &self,
        node: Option<&str>,
        view: &str,
        sort: &str,
        filter: &str,
        refresh: u32,
    ) -> String {
        let mut out = String::from("/?");
        let mut first = true;
        let mut push_kv = |k: &str, v: &str| {
            if !first {
                out.push('&');
            }
            first = false;
            out.push_str(k);
            out.push('=');
            url_encode_into(&mut out, v);
        };
        if let Some(n) = node {
            push_kv("node", n);
        }
        if view != "tree" {
            push_kv("view", view);
        }
        if sort != "mem" {
            push_kv("sort", sort);
        }
        if !filter.is_empty() {
            push_kv("q", filter);
        }
        if refresh != 2 {
            push_kv("refresh", &refresh.to_string());
        }
        if let Some(ref tok) = self.token_qs {
            push_kv("token", tok);
        }
        if first {
            "/".to_string()
        } else {
            out
        }
    }
}

pub const STYLES_CSS: &str = r#":root{--bg:#0b0f14;--strip:#0e131b;--panel:#121821;--panel2:#171f2b;--border:#232f40;--ctrl:#5b708c;--text:#e6edf5;--muted:#8b9bb0;--accent:#38bdf8;--ok:#22c55e;--warn:#f59e0b;--hot:#ef4444;--gpu:#a855f7;--cached:#2563eb}
*{box-sizing:border-box}
html,body{margin:0;padding:0;background:var(--bg);color:var(--text);font:13px/1.4 -apple-system,BlinkMacSystemFont,"Inter","Segoe UI",sans-serif}
a{color:inherit;text-decoration:none}
.mono{font-family:ui-monospace,"JetBrains Mono","Fira Code",Menlo,monospace}
.muted{color:var(--muted)}
.num{text-align:right;font-variant-numeric:tabular-nums}
.topbar{display:flex;align-items:center;justify-content:space-between;flex-wrap:wrap;gap:8px 12px;padding:10px 16px;background:var(--panel);border-bottom:1px solid var(--border)}
.brand{display:flex;align-items:center;gap:8px;flex-wrap:wrap}
.brand h1{margin:0;font-size:16px;font-weight:700;letter-spacing:.04em}
.dot{display:inline-block;width:8px;height:8px;border-radius:50%;background:var(--ok)}
.dot.warn{background:var(--warn)}.dot.hot{background:var(--hot)}.dot.idle{background:#94a3b8}
.badge{background:var(--panel2);border:1px solid var(--border);padding:2px 8px;border-radius:999px;font-size:11px;white-space:nowrap}
.badge.ok{border-color:#1e4d32;color:#86efac;background:#0f291c}
.badge.warn{border-color:#78350f;color:#fcd34d;background:#2c1c09}
.badge.hot{border-color:#7f1d1d;color:#fecaca;background:#2c1215}
.top-actions{display:flex;align-items:center;gap:6px;flex-wrap:wrap}
.seg{display:inline-flex;background:var(--bg);border:1px solid var(--ctrl);border-radius:6px;padding:2px}
.seg a{color:var(--muted);padding:3px 8px;border-radius:4px;font-size:11px;font-weight:600}
.seg a.active{background:var(--accent);color:#04131c}
.btn{background:var(--panel2);color:var(--text);border:1px solid var(--ctrl);border-radius:6px;padding:4px 9px;font-size:11px;font-weight:500}
.btn:hover{border-color:var(--accent)}
.strip{display:flex;align-items:center;gap:6px;padding:8px 16px;overflow-x:auto;background:var(--strip);border-bottom:1px solid var(--border)}
.pill{display:inline-flex;align-items:center;gap:6px;padding:4px 10px;border-radius:999px;border:1px solid var(--ctrl);background:var(--panel);font-size:12px;white-space:nowrap}
.pill.active{border-color:var(--accent);background:#102638}
.tag{font-size:10px;padding:0 5px;border-radius:4px;background:#173322;color:#86efac;font-weight:700}
.layout{padding:12px 16px 20px;display:flex;flex-direction:column;gap:12px}
.kpi{display:grid;grid-template-columns:minmax(250px,1fr) minmax(250px,1fr) minmax(320px,1.35fr);gap:12px}
.card,.panel{background:var(--panel);border:1px solid var(--border);border-radius:10px;padding:12px}
.head{display:flex;align-items:center;justify-content:space-between;gap:8px;margin-bottom:8px;font-size:11px;font-weight:700;letter-spacing:.05em;color:var(--muted);flex-wrap:wrap}
.kpi-main{display:flex;align-items:baseline;justify-content:space-between;gap:8px;margin-bottom:8px}
.big{font-size:26px;font-weight:700;line-height:1.1}
.track{height:8px;background:var(--bg);border-radius:999px;overflow:hidden;display:flex;border:1px solid var(--ctrl)}
.fill-used{background:var(--accent)}.fill-cached{background:var(--cached)}.fill-ok{background:var(--ok)}.fill-warn{background:var(--warn)}.fill-hot{background:var(--hot)}.fill-gpu{background:var(--gpu)}
.foot{display:flex;justify-content:space-between;gap:8px;margin-top:8px;font-size:11px;color:var(--muted)}
.cores{display:grid;grid-template-columns:repeat(auto-fill,minmax(24px,1fr));gap:3px}
.core{height:17px;border-radius:3px;background:var(--bg);border:1px solid var(--ctrl);position:relative;overflow:hidden;font-size:9px;font-weight:600;display:flex;align-items:center;justify-content:center}
.core i{position:absolute;left:0;right:0;bottom:0;opacity:.65}
.core b{position:relative;z-index:1;color:#f8fafc}
.gpu-list{display:flex;flex-direction:column;gap:8px}
.gpu-item{background:var(--bg);border:1px solid #1e293b;border-radius:8px;padding:8px 10px}
.gpu-top{display:flex;justify-content:space-between;gap:8px;margin-bottom:5px;font-size:12px}
.gpu-chips{display:flex;flex-wrap:wrap;gap:4px;margin-top:6px}
.gpu-chip{font-size:10px;background:#1f1430;border:1px solid var(--gpu);color:#e9d5ff;border-radius:4px;padding:1px 6px}
.split{display:grid;grid-template-columns:minmax(300px,.85fr) minmax(520px,1.65fr);gap:12px;align-items:start}
.groups{display:flex;flex-direction:column;gap:6px;max-height:68vh;overflow-y:auto}
.grp{display:block;padding:7px 9px;border-radius:7px;background:var(--bg);border:1px solid var(--ctrl)}
.grp.sel{border-color:var(--accent);background:#102436}
.grp-top{display:flex;justify-content:space-between;gap:8px;font-size:12px}
.sbar{display:flex;align-items:center;gap:4px;margin-top:5px}
.shalf{flex:1;height:5px;background:#17202e;border-radius:99px;overflow:hidden}
.sdiv{width:2px;height:9px;background:var(--border)}
.kbadge{font-size:9px;padding:0 4px;border-radius:3px;background:#26163b;border:1px solid #581c87;color:#e9d5ff}
.fspill{font-size:10px;padding:1px 5px;border-radius:4px;background:#102436;border:1px solid #3c6082;color:#bae6fd}
.tcnt{font-size:10px;color:var(--accent);background:#102638;border-radius:4px;padding:0 4px;margin-left:4px}
.ctrls{display:flex;align-items:center;gap:6px;flex-wrap:wrap}
.ctrls input{background:var(--bg);color:var(--text);border:1px solid var(--ctrl);border-radius:6px;padding:3px 8px;font-size:12px;width:160px}
.twrap{max-height:68vh;overflow:auto}
table{width:100%;border-collapse:collapse;font-size:12px}
th{position:sticky;top:0;background:var(--panel);color:var(--muted);font-size:10px;font-weight:700;letter-spacing:.05em;text-align:left;padding:6px;border-bottom:1px solid var(--border)}
td{padding:5px 6px;border-bottom:1px solid #18202c;vertical-align:middle}
tr:hover td{background:#161f2c}
.host-val{color:#7dd3fc}.gpu-val{color:#d8b4fe;font-weight:600}.ok-val{color:#86efac;font-weight:600}.warn-val{color:#fcd34d;font-weight:600}.hot-val{color:#fca5a5;font-weight:700}
.slurm-grid{display:grid;grid-template-columns:minmax(340px,1fr) minmax(420px,1.15fr);gap:12px}
.err-box{background:#2c1215;border:1px solid #7f1d1d;color:#fecaca;padding:10px 12px;border-radius:8px;font-size:12px}
details>summary{cursor:pointer;list-style:none}
details>summary::-webkit-details-marker{display:none}
@media(max-width:1060px){.kpi,.split,.slurm-grid{grid-template-columns:minmax(0,1fr)}}
"#;

pub fn render_dashboard_html(
    snap: &DashboardSnapshot,
    q: &PageQuery,
    read_only: bool,
    auth_enabled: bool,
) -> String {
    let mut out = String::with_capacity(20 * 1024);
    let active_remote = q
        .node
        .as_deref()
        .and_then(|alias| snap.nodes.iter().find(|n| n.alias == alias));

    let _ = write!(
        out,
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">"
    );
    if q.refresh > 0 {
        let _ = write!(
            out,
            "<meta http-equiv=\"refresh\" content=\"{}\">",
            q.refresh
        );
    }
    out.push_str("<title>ncue - Pure Rust System &amp; GPU Monitor</title><style>");
    out.push_str(STYLES_CSS);
    out.push_str("</style></head><body>");

    // 1. Topbar
    render_topbar(&mut out, snap, active_remote, q, read_only, auth_enabled);

    // 2. Top Node Strip
    render_node_strip(&mut out, snap, active_remote, q);

    out.push_str("<main class=\"layout\">");

    if q.view == "cluster" {
        render_cluster_overview(&mut out, snap, q);
    } else if let Some(rn) = active_remote {
        render_remote_banner(&mut out, rn, q);
        let view = rn.as_local_view();
        render_kpi_grid(&mut out, &view, &rn.gpus, Some(rn));
        if rn.status != "online" {
            let err = rn.error.as_deref().unwrap_or("unreachable");
            let _ = write!(
                out,
                "<div class=\"err-box\">SSH host <b>{}</b> is {}: {}</div>",
                esc(&rn.alias),
                esc(&rn.status),
                esc(err)
            );
        }
        if let Some(ref slurm) = rn.slurm {
            render_slurm_band(&mut out, &rn.alias, slurm, q);
        }
        render_bottom_split(&mut out, &view, q, Some(&rn.alias));
    } else {
        render_kpi_grid(&mut out, &snap.local, &snap.gpus, None);
        render_bottom_split(&mut out, &snap.local, q, None);
    }

    out.push_str("</main></body></html>");
    out
}

fn render_topbar(
    out: &mut String,
    snap: &DashboardSnapshot,
    active_remote: Option<&RemoteNodeSnapshot>,
    q: &PageQuery,
    read_only: bool,
    auth_enabled: bool,
) {
    let (host_lbl, up_sec) = if let Some(rn) = active_remote {
        let h = if rn.hostname.is_empty() {
            rn.target.as_str()
        } else {
            rn.hostname.as_str()
        };
        let s = if rn.kernel.is_empty() {
            format!("{h} ({})", rn.alias)
        } else {
            format!("{h} ({}) | {}", rn.alias, rn.kernel)
        };
        (s, rn.uptime_sec)
    } else {
        let s = if snap.local.kernel.is_empty() {
            snap.local.hostname.clone()
        } else {
            format!("{} | {}", snap.local.hostname, snap.local.kernel)
        };
        (s, snap.local.uptime_sec)
    };

    out.push_str("<header class=\"topbar\"><div class=\"brand\">");
    out.push_str("<span class=\"dot\"></span><h1>ncue</h1>");
    out.push_str("<span class=\"badge ok\">PURE RUST</span>");
    if read_only {
        out.push_str("<span class=\"badge warn\">READ-ONLY</span>");
    }
    if auth_enabled {
        out.push_str("<span class=\"badge ok\">AUTH</span>");
    }
    let _ = write!(
        out,
        "<span class=\"badge mono\">{}</span>\
         <span class=\"badge muted mono\">up {}</span>\
         <span class=\"badge ok mono\">ncue {:.2} MiB</span>",
        esc(&host_lbl),
        esc(&fmt_uptime(up_sec)),
        snap.self_rss_kib as f64 / 1024.0
    );
    out.push_str("</div><div class=\"top-actions\">");

    // Refresh cadence selector (meta refresh, zero JS)
    out.push_str("<div class=\"seg\" title=\"Auto-refresh\">");
    for (sec, lbl) in [(2u32, "2s"), (5, "5s"), (10, "10s"), (0, "Off")] {
        let href = q.href(q.node.as_deref(), &q.view, &q.sort, &q.filter, sec);
        let cls = if q.refresh == sec { " class=\"active\"" } else { "" };
        let _ = write!(out, "<a href=\"{}\"{cls}>{lbl}</a>", esc(&href));
    }
    out.push_str("</div>");

    // Direct API links
    let mut tok_suffix = String::new();
    if let Some(ref t) = q.token_qs {
        tok_suffix.push_str("?token=");
        url_encode_into(&mut tok_suffix, t);
    }
    let _ = write!(
        out,
        "<a class=\"btn mono\" href=\"/api/snapshot{}\">JSON</a>\
         <a class=\"btn mono\" href=\"/events{}\">SSE</a>\
         <a class=\"btn mono\" href=\"/api/health{}\">Health</a>",
        esc(&tok_suffix),
        esc(&tok_suffix),
        esc(&tok_suffix),
    );
    out.push_str("</div></header>");
}

fn render_node_strip(
    out: &mut String,
    snap: &DashboardSnapshot,
    active_remote: Option<&RemoteNodeSnapshot>,
    q: &PageQuery,
) {
    out.push_str("<nav class=\"strip\">");
    let local_mem_pct = if snap.local.mem.total_kib > 0 {
        (snap.local.mem.used_kib as f64 / snap.local.mem.total_kib as f64) * 100.0
    } else {
        0.0
    };
    let local_active = q.view != "cluster" && active_remote.is_none();
    let local_view = if q.view == "cluster" { "tree" } else { &q.view };
    let local_href = q.href(None, local_view, &q.sort, "", q.refresh);
    let _ = write!(
        out,
        "<a class=\"pill{}\" href=\"{}\"><span class=\"dot\"></span><b>{}</b>\
         <span class=\"muted mono\">CPU {:.0}% | MEM {:.0}%</span></a>",
        if local_active { " active" } else { "" },
        esc(&local_href),
        esc(&snap.local.hostname),
        snap.local.cpu_total_pct,
        local_mem_pct
    );

    let online_cnt = snap.nodes.iter().filter(|n| n.status == "online").count();
    let cluster_href = q.href(None, "cluster", &q.sort, "", q.refresh);
    let _ = write!(
        out,
        "<a class=\"pill{}\" href=\"{}\"><b>Cluster</b><span class=\"muted mono\">{}/{}</span></a>",
        if q.view == "cluster" { " active" } else { "" },
        esc(&cluster_href),
        online_cnt,
        snap.nodes.len()
    );

    for n in &snap.nodes {
        let is_sel = q.view != "cluster" && active_remote.is_some_and(|r| r.alias == n.alias);
        let dot_cls = match n.status.as_str() {
            "online" => "",
            "probing" => " warn",
            "offline" => " hot",
            _ => " idle",
        };
        let href = q.href(Some(&n.alias), local_view, &q.sort, "", q.refresh);
        let _ = write!(
            out,
            "<a class=\"pill{}\" href=\"{}\"><span class=\"dot{dot_cls}\"></span><span>{}</span>",
            if is_sel { " active" } else { "" },
            esc(&href),
            esc(&n.alias)
        );
        if n.active_sessions > 0 {
            let _ = write!(out, "<span class=\"tag\">SSHx{}</span>", n.active_sessions);
        }
        let meta = if n.status == "online" {
            let g_mib: u64 = n.gpus.iter().map(|g| g.mem_used_mib).sum();
            if let Some(ref sl) = n.slurm {
                format!("{}N {}R/{}PD", sl.nodes.len(), sl.running_jobs, sl.pending_jobs)
            } else if g_mib > 0 {
                format!("CPU {:.0}% | {}", n.cpu_pct, fmt_mib(g_mib))
            } else {
                format!("CPU {:.0}% | {}", n.cpu_pct, fmt_kib(n.mem_used_kib))
            }
        } else {
            n.status.clone()
        };
        let _ = write!(out, "<span class=\"muted mono\">{}</span></a>", esc(&meta));
    }

    out.push_str("</nav>");
}

fn render_remote_banner(out: &mut String, rn: &RemoteNodeSnapshot, q: &PageQuery) {
    let local_href = q.href(None, "tree", &q.sort, "", q.refresh);
    let _ = write!(
        out,
        "<section class=\"panel\" style=\"display:flex;align-items:center;justify-content:space-between;gap:8px;flex-wrap:wrap;padding:8px 12px\">\
         <div class=\"brand\"><b>SSH: {}</b><span class=\"badge mono\">{}</span>",
        esc(&rn.alias),
        esc(&rn.target)
    );
    let st_cls = match rn.status.as_str() {
        "online" => "",
        "probing" => " warn",
        _ => " hot",
    };
    if rn.status == "online" {
        let _ = write!(
            out,
            "<span class=\"badge mono\">online {}ms</span>",
            rn.latency_ms
        );
    } else {
        let _ = write!(
            out,
            "<span class=\"badge{st_cls} mono\">{}</span>",
            esc(&rn.status)
        );
    }
    if rn.active_sessions > 0 {
        let _ = write!(
            out,
            "<span class=\"badge ok mono\">SSHx{} active</span>",
            rn.active_sessions
        );
    }
    if let Some(ref sl) = rn.slurm {
        let _ = write!(
            out,
            "<span class=\"badge ok mono\">SLURM {}N {}R/{}PD</span>",
            sl.nodes.len(),
            sl.running_jobs,
            sl.pending_jobs
        );
    }
    out.push_str("</div><div class=\"top-actions\">");
    if let Some(ref jump) = rn.jump_host {
        let jhref = q.href(Some(jump), &q.view, &q.sort, "", q.refresh);
        let _ = write!(
            out,
            "<a class=\"btn\" href=\"{}\">&lt; {}</a>",
            esc(&jhref),
            esc(jump)
        );
    }
    let _ = write!(
        out,
        "<a class=\"btn\" href=\"{}\">Back to Local</a></div></section>",
        esc(&local_href)
    );
}

fn render_kpi_grid(
    out: &mut String,
    l: &LocalSnapshot,
    gpus: &[GpuInfo],
    remote: Option<&RemoteNodeSnapshot>,
) {
    let online = remote.map(|r| r.status == "online").unwrap_or(true);
    let mem_pct = if l.mem.total_kib > 0 {
        (l.mem.used_kib as f64 / l.mem.total_kib as f64) * 100.0
    } else {
        0.0
    };
    let cache_pct = if l.mem.total_kib > 0 {
        ((l.mem.cached_kib + l.mem.buffers_kib) as f64 / l.mem.total_kib as f64) * 100.0
    } else {
        0.0
    };
    let used_bar = mem_pct.clamp(0.0, 100.0);
    let cache_bar = cache_pct.clamp(0.0, (100.0 - used_bar).max(0.0));
    let top_cmd = l
        .command_groups
        .first()
        .map(|g| format!("Top: {} ({})", g.name, fmt_kib(g.host_mem_kib())))
        .unwrap_or_default();

    out.push_str("<section class=\"kpi\">");

    // Memory card
    let _ = write!(
        out,
        "<div class=\"card\"><div class=\"head\"><span>MEMORY (RAM / SWAP)</span><span class=\"mono\">avail {}</span></div>\
         <div class=\"kpi-main\"><span class=\"big mono\">{}</span><span class=\"muted mono\">{} / {}</span></div>\
         <div class=\"track\"><div class=\"fill-used\" style=\"width:{used_bar:.1}%\"></div>\
         <div class=\"fill-cached\" style=\"width:{cache_bar:.1}%\"></div></div>\
         <div class=\"foot mono\"><span>Swap {} / {}</span><span>{}</span></div></div>",
        if online { fmt_kib(l.mem.available_kib) } else { "-".into() },
        if online { format!("{mem_pct:.1}%") } else { "--%".into() },
        if online { fmt_kib(l.mem.used_kib) } else { "--".into() },
        if online { fmt_kib(l.mem.total_kib) } else { "--".into() },
        fmt_kib(l.mem.swap_used_kib),
        fmt_kib(l.mem.swap_total_kib),
        esc(&top_cmd)
    );

    // CPU card
    let _ = write!(
        out,
        "<div class=\"card\"><div class=\"head\"><span>CPU (TOP)</span><span class=\"mono\">load {:.2} {:.2} {:.2}</span></div>\
         <div class=\"kpi-main\"><span class=\"big mono\">{}</span><span class=\"muted mono\">{} tasks ({} run)</span></div>",
        l.load_1,
        l.load_5,
        l.load_15,
        if online { format!("{:.1}%", l.cpu_total_pct) } else { "--%".into() },
        l.proc_total,
        l.proc_running
    );
    if !l.cpu_cores_pct.is_empty() {
        out.push_str("<div class=\"cores\">");
        for &p in l.cpu_cores_pct.iter().take(48) {
            let clamped = p.clamp(0.0, 100.0);
            let clr = if clamped >= 85.0 {
                "var(--hot)"
            } else if clamped >= 60.0 {
                "var(--warn)"
            } else {
                "var(--accent)"
            };
            let _ = write!(
                out,
                "<div class=\"core\"><i style=\"height:{clamped:.0}%;background:{clr}\"></i><b>{:.0}</b></div>",
                clamped
            );
        }
        out.push_str("</div>");
    } else if online {
        let vcpu = remote.map(|r| r.cpu_count).unwrap_or(1).max(1);
        let fill_cls = if l.cpu_total_pct >= 85.0 {
            "fill-hot"
        } else if l.cpu_total_pct >= 70.0 {
            "fill-warn"
        } else {
            "fill-ok"
        };
        let _ = write!(
            out,
            "<div class=\"track\"><div class=\"{fill_cls}\" style=\"width:{:.1}%\"></div></div>\
             <div class=\"foot mono\"><span>Remote host total ({vcpu} vCPU)</span></div>",
            l.cpu_total_pct.clamp(0.0, 100.0)
        );
    } else {
        out.push_str("<div class=\"muted\">No live telemetry</div>");
    }
    out.push_str("</div>");

    // GPU card
    let gpu_title = if remote.and_then(|r| r.slurm.as_ref()).is_some() && !gpus.is_empty() {
        "SLURM GPU (LIVE)"
    } else {
        "GPU (GPUSTAT)"
    };
    let gpu_sum = if gpus.is_empty() {
        "none".to_string()
    } else {
        let u: u64 = gpus.iter().map(|g| g.mem_used_mib).sum();
        let t: u64 = gpus.iter().map(|g| g.mem_total_mib).sum();
        format!("{} GPU | {} / {}", gpus.len(), fmt_mib(u), fmt_mib(t))
    };
    let _ = write!(
        out,
        "<div class=\"card\"><div class=\"head\"><span>{gpu_title}</span><span class=\"mono\">{}</span></div>",
        esc(&gpu_sum)
    );
    if gpus.is_empty() {
        out.push_str("<div class=\"muted\">No GPU reported</div>");
    } else {
        out.push_str("<div class=\"gpu-list\">");
        for g in gpus.iter().take(8) {
            let vp = if g.mem_total_mib > 0 {
                (g.mem_used_mib as f64 / g.mem_total_mib as f64) * 100.0
            } else {
                0.0
            };
            let fill = if vp >= 90.0 { "fill-hot" } else { "fill-gpu" };
            let _ = write!(
                out,
                "<div class=\"gpu-item\"><div class=\"gpu-top\"><b>GPU{} {}</b>\
                 <span class=\"mono\"><b>{}%</b> <span class=\"muted\">{}/{} MiB</span></span></div>\
                 <div class=\"track\"><div class=\"{fill}\" style=\"width:{:.1}%\"></div></div>\
                 <div class=\"foot mono\"><span>{}C {:.0}/{:.0}W{}</span></div>",
                g.index,
                esc(&g.name),
                g.util_pct,
                g.mem_used_mib,
                g.mem_total_mib,
                vp.clamp(0.0, 100.0),
                g.temp_c,
                g.power_w,
                g.power_limit_w,
                g.fan_pct.map(|f| format!(" FAN {f}%")).unwrap_or_default()
            );
            if !g.processes.is_empty() {
                out.push_str("<div class=\"gpu-chips\">");
                for p in g.processes.iter().take(6) {
                    let _ = write!(
                        out,
                        "<span class=\"gpu-chip mono\">{}&#58;{} ({} {})</span>",
                        p.pid,
                        esc(&p.comm),
                        fmt_mib(p.mem_mib),
                        esc(&p.kind)
                    );
                }
                out.push_str("</div>");
            }
            out.push_str("</div>");
        }
        out.push_str("</div>");
    }
    out.push_str("</div></section>");
}

fn render_slurm_band(
    out: &mut String,
    head_alias: &str,
    slurm: &SlurmClusterInfo,
    q: &PageQuery,
) {
    let _ = write!(
        out,
        "<section class=\"slurm-grid\"><div class=\"panel\">\
         <div class=\"head\"><span>SLURM NODES (click -&gt; ProxyJump)</span>\
         <span class=\"mono\">CPU {}/{} | MEM {:.0}/{:.0}G | GPU {}/{}</span></div>\
         <div class=\"twrap\"><table><thead><tr><th>NODE</th><th>PART</th><th>STATE</th>\
         <th class=\"num\">CPU</th><th class=\"num\">MEM</th><th class=\"num\">GPU</th></tr></thead><tbody>",
        slurm.alloc_cpus,
        slurm.total_cpus,
        slurm.alloc_mem_mib as f64 / 1024.0,
        slurm.total_mem_mib as f64 / 1024.0,
        slurm.used_gpus,
        slurm.total_gpus
    );
    for sn in &slurm.nodes {
        let jump_alias = format!("{head_alias}/{}", sn.name);
        let href = q.href(Some(&jump_alias), &q.view, &q.sort, "", q.refresh);
        let st_cls = if sn.state.contains("ALLOC") {
            "gpu-val"
        } else if sn.state.contains("MIX") {
            "warn-val"
        } else if sn.state.contains("IDLE") {
            "ok-val"
        } else {
            "hot-val"
        };
        let gpu_s = if sn.gpu_total > 0 {
            format!("{}/{}", sn.gpu_used, sn.gpu_total)
        } else {
            "-".to_string()
        };
        let _ = write!(
            out,
            "<tr><td class=\"mono\"><a href=\"{}\"><b>{}</b></a>{}</td>\
             <td class=\"muted mono\">{}</td><td class=\"{st_cls} mono\">{}</td>\
             <td class=\"num mono\">{}/{}</td><td class=\"num mono\">{:.0}/{:.0}G</td>\
             <td class=\"num gpu-val mono\">{gpu_s}</td></tr>",
            esc(&href),
            esc(&sn.name),
            if sn.ssh_ok { " <span class=\"tag\">SSH</span>" } else { "" },
            esc(&sn.partitions),
            esc(&sn.state),
            sn.cpu_alloc,
            sn.cpu_total,
            sn.mem_alloc_mib as f64 / 1024.0,
            sn.mem_total_mib as f64 / 1024.0
        );
    }
    let _ = write!(
        out,
        "</tbody></table></div></div><div class=\"panel\">\
         <div class=\"head\"><span>SLURM JOBS ({} RUN / {} PEND)</span>\
         <span class=\"mono\">avail CPU {} | MEM {:.0}G | GPU {}</span></div>\
         <div class=\"twrap\"><table><thead><tr><th>JOBID</th><th>USER</th><th>PART</th>\
         <th>ST</th><th>TIME</th><th class=\"num\">CPU</th><th>MEM</th><th class=\"num\">G</th>\
         <th>NODE</th><th>NAME</th></tr></thead><tbody>",
        slurm.running_jobs,
        slurm.pending_jobs,
        slurm.avail_cpus,
        slurm.avail_mem_mib as f64 / 1024.0,
        slurm.avail_gpus
    );
    if slurm.jobs.is_empty() {
        out.push_str("<tr><td colspan=\"10\" class=\"muted\">(no active or pending Slurm jobs)</td></tr>");
    } else {
        for j in &slurm.jobs {
            let where_s = if j.state == "PD" {
                format!("({})", j.reason)
            } else {
                j.nodelist.clone()
            };
            let _ = write!(
                out,
                "<tr class=\"mono\"><td>{}</td><td>{}</td><td class=\"muted\">{}</td>\
                 <td>{}</td><td>{}</td><td class=\"num\">{}</td><td>{}</td>\
                 <td class=\"num gpu-val\">{}</td><td>{}</td><td>{}</td></tr>",
                esc(&j.job_id),
                esc(&j.user),
                esc(&j.partition),
                esc(&j.state),
                esc(&j.elapsed),
                j.cpus,
                esc(&j.mem),
                if j.gpus > 0 { j.gpus.to_string() } else { "-".into() },
                esc(&where_s),
                esc(&j.name)
            );
        }
    }
    out.push_str("</tbody></table></div></div></section>");
}

fn render_bottom_split(
    out: &mut String,
    l: &LocalSnapshot,
    q: &PageQuery,
    node: Option<&str>,
) {
    out.push_str("<section class=\"split\">");

    // Left: TOP MEMORY (HOST | GPU)
    let has_pss = l.command_groups.iter().any(|g| g.pss_kib.is_some());
    let grp_hint = if has_pss {
        "PSS | click to filter"
    } else {
        "RSS | click to filter"
    };
    let _ = write!(
        out,
        "<div class=\"panel\"><div class=\"head\"><span>TOP MEMORY (HOST | GPU)</span>\
         <span class=\"muted\">{grp_hint}</span></div><div class=\"groups\">"
    );
    let max_host = l
        .command_groups
        .iter()
        .map(|g| g.host_mem_kib())
        .max()
        .unwrap_or(1)
        .max(1);
    let max_gpu = l
        .command_groups
        .iter()
        .map(|g| g.gpu_mem_mib)
        .max()
        .unwrap_or(1)
        .max(1);
    for g in l.command_groups.iter().take(20) {
        let is_sel = q.filter == g.name;
        let next_f = if is_sel { "" } else { g.name.as_str() };
        let href = q.href(node, &q.view, &q.sort, next_f, q.refresh);
        let host_kib = g.host_mem_kib();
        let hp = ((host_kib as f64 / max_host as f64) * 100.0).clamp(0.0, 100.0);
        let gp = if g.gpu_mem_mib > 0 {
            ((g.gpu_mem_mib as f64 / max_gpu as f64) * 100.0).clamp(0.0, 100.0)
        } else {
            0.0
        };
        let gpu_s = if g.gpu_mem_mib > 0 {
            fmt_mib(g.gpu_mem_mib)
        } else {
            "-".to_string()
        };
        let kind_html = if g.gpu_mem_mib > 0 && !g.gpu_kind.is_empty() {
            format!(" <span class=\"kbadge\">{}</span>", esc(&g.gpu_kind))
        } else {
            String::new()
        };
        let tip = match g.pss_kib {
            Some(pss) if g.rss_kib > pss => format!(
                "{} (x{}) | HOST {} PSS (sum RSS {}, {:.1}%) | CPU {:.1}%",
                g.name,
                g.count,
                fmt_kib(pss),
                fmt_kib(g.rss_kib),
                g.mem_pct,
                g.cpu_pct
            ),
            Some(pss) => format!(
                "{} (x{}) | HOST {} PSS ({:.1}%) | CPU {:.1}%",
                g.name,
                g.count,
                fmt_kib(pss),
                g.mem_pct,
                g.cpu_pct
            ),
            None => format!(
                "{} (x{}) | HOST {} RSS ({:.1}%) | CPU {:.1}%",
                g.name,
                g.count,
                fmt_kib(g.rss_kib),
                g.mem_pct,
                g.cpu_pct
            ),
        };
        let _ = write!(
            out,
            "<a class=\"grp{}\" href=\"{}\" title=\"{}\"><div class=\"grp-top\">\
             <span><b>{}</b> <span class=\"muted mono\">x{}</span></span>\
             <span class=\"mono\"><span class=\"host-val\">H:{}</span> <span class=\"muted\">|</span> \
             <span class=\"gpu-val\">G:{gpu_s}</span>{kind_html}</span></div>\
             <div class=\"sbar\"><div class=\"shalf\"><div class=\"fill-used\" style=\"width:{hp:.1}%;height:100%\"></div></div>\
             <div class=\"sdiv\"></div>\
             <div class=\"shalf\"><div class=\"fill-gpu\" style=\"width:{gp:.1}%;height:100%\"></div></div></div>\
             <div class=\"muted mono\" style=\"font-size:10px;margin-top:3px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap\">CPU {:.1}% | {}</div></a>",
            if is_sel { " sel" } else { "" },
            esc(&href),
            esc(&tip),
            esc(&g.name),
            g.count,
            fmt_kib(host_kib),
            g.cpu_pct,
            esc(&g.sample_cmd)
        );
    }
    out.push_str("</div></div>");

    // Right: Process Tree / Flat / Storage
    out.push_str("<div class=\"panel\"><div class=\"head\"><span>");
    match q.view.as_str() {
        "storage" => {
            let _ = write!(out, "STORAGE (DF) &nbsp; {} vols", l.storage.len());
        }
        "flat" => out.push_str("PROCESSES (FLAT)"),
        _ => out.push_str("PROCESS TREE (CLICK TO EXPAND)"),
    }
    out.push_str("</span><div class=\"ctrls\">");

    // Zero-JS GET filter form
    out.push_str("<form method=\"get\" action=\"/\" style=\"display:inline-flex;gap:4px\">");
    if let Some(n) = node {
        let _ = write!(out, "<input type=\"hidden\" name=\"node\" value=\"{}\">", esc(n));
    }
    if q.view != "tree" {
        let _ = write!(out, "<input type=\"hidden\" name=\"view\" value=\"{}\">", esc(&q.view));
    }
    if q.sort != "mem" {
        let _ = write!(out, "<input type=\"hidden\" name=\"sort\" value=\"{}\">", esc(&q.sort));
    }
    if q.refresh != 2 {
        let _ = write!(out, "<input type=\"hidden\" name=\"refresh\" value=\"{}\">", q.refresh);
    }
    if let Some(ref t) = q.token_qs {
        let _ = write!(out, "<input type=\"hidden\" name=\"token\" value=\"{}\">", esc(t));
    }
    let _ = write!(
        out,
        "<input name=\"q\" value=\"{}\" placeholder=\"Filter cmd / mount...\" aria-label=\"Filter\">",
        esc(&q.filter)
    );
    if !q.filter.is_empty() {
        let clr = q.href(node, &q.view, &q.sort, "", q.refresh);
        let _ = write!(out, "<a class=\"btn\" href=\"{}\">Clear</a>", esc(&clr));
    }
    out.push_str("</form>");

    // Segmented mode toggle: Tree | Flat | Storage
    out.push_str("<div class=\"seg\">");
    for (v, lbl) in [("tree", "Tree"), ("flat", "Flat"), ("storage", "Storage")] {
        let href = q.href(node, v, &q.sort, &q.filter, q.refresh);
        let cls = if q.view == v { " class=\"active\"" } else { "" };
        let _ = write!(out, "<a href=\"{}\"{cls}>{lbl}</a>", esc(&href));
    }
    out.push_str("</div>");

    // Segmented sort toggle: MEM | CPU | GPU | PID
    if q.view != "storage" {
        out.push_str("<div class=\"seg\">");
        for (s, lbl) in [("mem", "MEM"), ("cpu", "CPU"), ("gpu", "GPU"), ("pid", "PID")] {
            let href = q.href(node, &q.view, s, &q.filter, q.refresh);
            let cls = if q.sort == s { " class=\"active\"" } else { "" };
            let _ = write!(out, "<a href=\"{}\"{cls}>{lbl}</a>", esc(&href));
        }
        out.push_str("</div>");
    }
    out.push_str("</div></div>");

    match q.view.as_str() {
        "storage" => render_storage_table(out, &l.storage, &q.filter),
        "flat" => render_flat_table(out, l, &q.sort, &q.filter),
        _ => render_tree_table(out, l, &q.sort, &q.filter),
    }

    out.push_str("</div></section>");
}

fn render_tree_table(out: &mut String, l: &LocalSnapshot, sort: &str, filter: &str) {
    let tsort = match sort {
        "cpu" => TreeSort::Cpu,
        "gpu" => TreeSort::Gpu,
        "pid" => TreeSort::Pid,
        _ => TreeSort::Mem,
    };
    let expanded = std::collections::HashSet::new();
    let rows = build_process_tree_filtered(&l.processes, tsort, &expanded, true, None, filter);
    let host_col = if l.processes.iter().any(|p| p.pss_kib.is_some()) {
        "HOST(PSS)"
    } else {
        "HOST"
    };
    let _ = write!(
        out,
        "<div class=\"twrap\"><table><thead><tr><th class=\"num\">PID</th><th>USER</th>\
         <th>COMMAND</th><th class=\"num\">{host_col}</th><th class=\"num\">SWAP</th>\
         <th class=\"num\">CPU%</th><th class=\"num\">GPU (TYPE)</th><th class=\"num\">THR</th>\
         </tr></thead><tbody>"
    );
    for r in rows.iter().take(120) {
        let p = r.proc;
        let mem_pct = if l.mem.total_kib > 0 {
            (r.display_rss_kib as f64 / l.mem.total_kib as f64) * 100.0
        } else {
            0.0
        };
        let host_cls = if mem_pct >= 15.0 {
            "hot-val"
        } else if mem_pct >= 5.0 {
            "warn-val"
        } else {
            ""
        };
        let cpu_cls = if r.display_cpu_pct >= 80.0 {
            "hot-val"
        } else if r.display_cpu_pct >= 25.0 {
            "warn-val"
        } else {
            ""
        };
        let gpu_cell = if r.display_gpu_mib > 0 {
            if r.display_gpu_kind.is_empty() {
                format!("<span class=\"gpu-val\">{}</span>", fmt_mib(r.display_gpu_mib))
            } else {
                format!(
                    "<span class=\"gpu-val\">{}</span> <span class=\"kbadge\">{}</span>",
                    fmt_mib(r.display_gpu_mib),
                    esc(&r.display_gpu_kind)
                )
            }
        } else {
            "<span class=\"muted\">-</span>".to_string()
        };
        let cnt_badge = if r.descendants > 0 {
            format!("<span class=\"tcnt\">+{}</span>", r.descendants)
        } else {
            String::new()
        };
        let host_tip = match p.pss_kib {
            Some(pss) if p.rss_kib > pss => format!("PSS {} (RSS {})", fmt_kib(pss), fmt_kib(p.rss_kib)),
            Some(pss) => format!("PSS {}", fmt_kib(pss)),
            None => format!("RSS {}", fmt_kib(p.rss_kib)),
        };
        let _ = write!(
            out,
            "<tr class=\"mono\"><td class=\"num muted\">{}</td><td class=\"muted\">{}</td>\
             <td><details><summary><span class=\"muted\">{}</span><b>{}</b>{cnt_badge}</summary>\
             <div class=\"muted\" style=\"font-size:10px;padding:3px 0;word-break:break-all\">\
             mem: {}<br>cwd: {}<br>cmd: {}</div></details></td>\
             <td class=\"num {host_cls}\" title=\"{}\">{} <span class=\"muted\">{mem_pct:.1}%</span></td>\
             <td class=\"num muted\">{}</td>\
             <td class=\"num {cpu_cls}\">{:.1}</td>\
             <td class=\"num\">{gpu_cell}</td>\
             <td class=\"num muted\">{}</td></tr>",
            p.pid,
            esc(&p.user),
            esc(&r.prefix),
            esc(&p.comm),
            esc(&host_tip),
            if p.cwd.is_empty() { "(unavailable)".into() } else { esc(&p.cwd) },
            esc(&p.cmdline),
            esc(&host_tip),
            fmt_kib(r.display_rss_kib),
            if p.swap_kib > 0 { fmt_kib(p.swap_kib) } else { "-".into() },
            r.display_cpu_pct,
            p.threads
        );
    }
    out.push_str("</tbody></table></div>");
}

fn render_flat_table(out: &mut String, l: &LocalSnapshot, sort: &str, filter: &str) {
    let ql = filter.trim().to_ascii_lowercase();
    let mut procs: Vec<_> = l
        .processes
        .iter()
        .filter(|p| {
            ql.is_empty()
                || p.comm.to_ascii_lowercase().contains(&ql)
                || p.cmdline.to_ascii_lowercase().contains(&ql)
                || p.cwd.to_ascii_lowercase().contains(&ql)
                || p.pid.to_string().contains(&ql)
        })
        .collect();
    match sort {
        "cpu" => procs.sort_by(|a, b| b.cpu_pct.total_cmp(&a.cpu_pct)),
        "gpu" => procs.sort_by_key(|p| std::cmp::Reverse(p.gpu_mem_mib)),
        "pid" => procs.sort_by_key(|p| p.pid),
        _ => procs.sort_by(|a, b| {
            let ta = a
                .host_mem_kib()
                .saturating_add(a.gpu_mem_mib.saturating_mul(1024));
            let tb = b
                .host_mem_kib()
                .saturating_add(b.gpu_mem_mib.saturating_mul(1024));
            tb.cmp(&ta)
        }),
    }

    let host_col = if l.processes.iter().any(|p| p.pss_kib.is_some()) {
        "HOST(PSS)"
    } else {
        "HOST"
    };
    let _ = write!(
        out,
        "<div class=\"twrap\"><table><thead><tr><th class=\"num\">PID</th><th>USER</th>\
         <th>COMMAND</th><th class=\"num\">{host_col}</th><th class=\"num\">SWAP</th>\
         <th class=\"num\">CPU%</th><th class=\"num\">GPU (TYPE)</th><th class=\"num\">THR</th>\
         </tr></thead><tbody>"
    );
    for p in procs.iter().take(120) {
        let gpu_cell = if p.gpu_mem_mib > 0 {
            format!(
                "<span class=\"gpu-val\">{}</span> <span class=\"kbadge\">{}</span>",
                fmt_mib(p.gpu_mem_mib),
                esc(&p.gpu_kind)
            )
        } else {
            "<span class=\"muted\">-</span>".to_string()
        };
        let host_tip = match p.pss_kib {
            Some(pss) if p.rss_kib > pss => format!("PSS {} (RSS {})", fmt_kib(pss), fmt_kib(p.rss_kib)),
            Some(pss) => format!("PSS {}", fmt_kib(pss)),
            None => format!("RSS {}", fmt_kib(p.rss_kib)),
        };
        let _ = write!(
            out,
            "<tr class=\"mono\"><td class=\"num muted\">{}</td><td class=\"muted\">{}</td>\
             <td title=\"{}\"><b>{}</b> <span class=\"muted\">{}</span></td>\
             <td class=\"num\" title=\"{}\">{} <span class=\"muted\">{:.1}%</span></td>\
             <td class=\"num muted\">{}</td>\
             <td class=\"num\">{:.1}</td>\
             <td class=\"num\">{gpu_cell}</td>\
             <td class=\"num muted\">{}</td></tr>",
            p.pid,
            esc(&p.user),
            esc(&p.cmdline),
            esc(&p.comm),
            esc(&p.cmdline.chars().take(72).collect::<String>()),
            esc(&host_tip),
            fmt_kib(p.host_mem_kib()),
            p.mem_pct,
            if p.swap_kib > 0 { fmt_kib(p.swap_kib) } else { "-".into() },
            p.cpu_pct,
            p.threads
        );
    }
    out.push_str("</tbody></table></div>");
}

fn render_storage_table(out: &mut String, storage: &[StorageMount], filter: &str) {
    let ql = filter.trim().to_ascii_lowercase();
    out.push_str(
        "<div class=\"twrap\"><table><thead><tr><th>MOUNT</th><th>FS</th>\
         <th>USAGE</th><th class=\"num\">USED / TOTAL</th><th class=\"num\">FREE</th>\
         <th>DEVICE</th></tr></thead><tbody>",
    );
    let mut shown = 0usize;
    for m in storage {
        if !ql.is_empty()
            && !m.mount.to_ascii_lowercase().contains(&ql)
            && !m.source.to_ascii_lowercase().contains(&ql)
            && !m.fs_type.to_ascii_lowercase().contains(&ql)
        {
            continue;
        }
        shown += 1;
        let pct = m.used_pct as f64;
        let (fill, pcls) = if pct >= 85.0 {
            ("fill-hot", "hot-val")
        } else if pct >= 70.0 {
            ("fill-warn", "warn-val")
        } else {
            ("fill-ok", "ok-val")
        };
        let _ = write!(
            out,
            "<tr class=\"mono\"><td><b>{}</b></td>\
             <td><span class=\"fspill\">{}</span></td>\
             <td style=\"min-width:140px\"><div style=\"display:flex;align-items:center;gap:6px\">\
             <div class=\"track\" style=\"flex:1\"><div class=\"{fill}\" style=\"width:{:.1}%\"></div></div>\
             <span class=\"{pcls}\">{pct:.1}%</span></div></td>\
             <td class=\"num\"><b>{}</b> <span class=\"muted\">/ {}</span></td>\
             <td class=\"num muted\">{}</td><td class=\"muted\">{}</td></tr>",
            esc(&m.mount),
            esc(&m.fs_type),
            pct.clamp(0.0, 100.0),
            fmt_kib(m.used_kib),
            fmt_kib(m.total_kib),
            fmt_kib(m.avail_kib),
            esc(&m.source)
        );
    }
    if shown == 0 {
        out.push_str("<tr><td colspan=\"6\" class=\"muted\">No storage mounts reported</td></tr>");
    }
    out.push_str("</tbody></table></div>");
}

fn render_cluster_overview(out: &mut String, snap: &DashboardSnapshot, q: &PageQuery) {
    let _ = write!(
        out,
        "<section class=\"panel\"><div class=\"head\"><span>CLUSTER OVERVIEW (LOCAL + SSH)</span>\
         <span class=\"mono\">{} remote hosts</span></div>\
         <div class=\"twrap\"><table><thead><tr><th>NODE</th><th>STATUS</th>\
         <th class=\"num\">RTT</th><th class=\"num\">CPU%</th><th class=\"num\">HOST MEM</th>\
         <th>GPU SUMMARY</th><th>TOP MEMORY COMMAND</th></tr></thead><tbody>",
        snap.nodes.len()
    );
    let local_href = q.href(None, "tree", &q.sort, "", q.refresh);
    let lgpu = if snap.gpus.is_empty() {
        "-".to_string()
    } else {
        let u: u64 = snap.gpus.iter().map(|g| g.mem_used_mib).sum();
        let t: u64 = snap.gpus.iter().map(|g| g.mem_total_mib).sum();
        format!("{}x {}/{}", snap.gpus.len(), fmt_mib(u), fmt_mib(t))
    };
    let ltop = snap
        .local
        .command_groups
        .first()
        .map(|g| format!("{} H:{}", g.name, fmt_kib(g.host_mem_kib())))
        .unwrap_or_else(|| "-".into());
    let _ = write!(
        out,
        "<tr class=\"mono\"><td><a href=\"{}\"><span class=\"dot\"></span> <b>{} [LOCAL]</b></a></td>\
         <td class=\"ok-val\">online</td><td class=\"num\">0ms</td>\
         <td class=\"num\">{:.1}%</td><td class=\"num\">{}/{}</td>\
         <td class=\"gpu-val\">{}</td><td>{}</td></tr>",
        esc(&local_href),
        esc(&snap.local.hostname),
        snap.local.cpu_total_pct,
        fmt_kib(snap.local.mem.used_kib),
        fmt_kib(snap.local.mem.total_kib),
        esc(&lgpu),
        esc(&ltop)
    );
    for n in &snap.nodes {
        let nhref = q.href(Some(&n.alias), "tree", &q.sort, "", q.refresh);
        let dot = match n.status.as_str() {
            "online" => "",
            "probing" => " warn",
            "offline" => " hot",
            _ => " idle",
        };
        let gpu_s = if n.gpus.is_empty() {
            "-".to_string()
        } else {
            let u: u64 = n.gpus.iter().map(|g| g.mem_used_mib).sum();
            let t: u64 = n.gpus.iter().map(|g| g.mem_total_mib).sum();
            format!("{}x {}/{}", n.gpus.len(), fmt_mib(u), fmt_mib(t))
        };
        let mem_s = if n.mem_total_kib > 0 {
            format!("{}/{}", fmt_kib(n.mem_used_kib), fmt_kib(n.mem_total_kib))
        } else {
            "-".into()
        };
        let top_s = n
            .command_groups
            .first()
            .map(|g| format!("{} H:{}", g.name, fmt_kib(g.host_mem_kib())))
            .or_else(|| n.error.clone())
            .unwrap_or_else(|| "-".into());
        let _ = write!(
            out,
            "<tr class=\"mono\"><td><a href=\"{}\"><span class=\"dot{dot}\"></span> <b>{}</b></a></td>\
             <td>{}</td><td class=\"num\">{}</td><td class=\"num\">{:.1}%</td>\
             <td class=\"num\">{}</td><td class=\"gpu-val\">{}</td><td class=\"muted\">{}</td></tr>",
            esc(&nhref),
            esc(&n.alias),
            esc(&n.status),
            if n.latency_ms > 0 { format!("{}ms", n.latency_ms) } else { "-".into() },
            n.cpu_pct,
            esc(&mem_s),
            esc(&gpu_s),
            esc(&top_s)
        );
    }
    out.push_str("</tbody></table></div></section>");
}

pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

fn url_encode_into(out: &mut String, s: &str) {
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
}

fn url_decode_simple(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::procfs::MemInfo;

    #[test]
    fn ssr_escapes_html_and_renders_zero_js_views() {
        let snap = DashboardSnapshot {
            timestamp_ms: 1_700_000_000_000,
            interval_ms: 1000,
            self_rss_kib: 3072,
            local: LocalSnapshot {
                hostname: "<script>alert(1)</script>".into(),
                kernel: "6.8.0".into(),
                cpu_model: "Test CPU".into(),
                uptime_sec: 7200,
                load_1: 1.0,
                load_5: 0.5,
                load_15: 0.25,
                cpu_total_pct: 25.0,
                cpu_cores_pct: vec![10.0, 40.0],
                mem: MemInfo {
                    total_kib: 16 * 1024 * 1024,
                    used_kib: 4 * 1024 * 1024,
                    available_kib: 12 * 1024 * 1024,
                    cached_kib: 2 * 1024 * 1024,
                    buffers_kib: 0,
                    swap_total_kib: 0,
                    swap_used_kib: 0,
                },
                proc_total: 10,
                proc_running: 1,
                command_groups: vec![],
                processes: vec![],
                storage: vec![StorageMount {
                    mount: "/data".into(),
                    source: "/dev/sda1".into(),
                    fs_type: "ext4".into(),
                    total_kib: 1000 * 1024 * 1024,
                    used_kib: 500 * 1024 * 1024,
                    avail_kib: 500 * 1024 * 1024,
                    used_pct: 50.0,
                }],
            },
            gpus: vec![],
            nodes: vec![],
        };

        let q = PageQuery::from_query("view=storage&refresh=5", None);
        let html = render_dashboard_html(&snap, &q, true, true);
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(!html.contains("<script>"));
        assert!(html.contains("READ-ONLY"));
        assert!(html.contains("AUTH"));
        assert!(html.contains("STORAGE (DF)"));
        assert!(html.contains("/data"));
        assert!(html.contains("http-equiv=\"refresh\" content=\"5\""));
    }
}
