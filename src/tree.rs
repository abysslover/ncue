use std::collections::{HashMap, HashSet};

use crate::procfs::ProcessInfo;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TreeSort {
    Mem,
    Cpu,
    Gpu,
    Pid,
}

#[derive(Clone, Debug)]
pub struct TreeRow<'a> {
    pub proc: &'a ProcessInfo,
    pub depth: usize,
    pub prefix: String,
    pub has_children: bool,
    pub is_expanded: bool,
    pub descendants: usize,
    pub display_rss_kib: u64,
    pub display_gpu_mib: u64,
    pub display_gpu_kind: String,
    pub display_cpu_pct: f64,
    pub matches_filter: bool,
}

#[derive(Default)]
struct SubtreeStats {
    rss_kib: u64,
    gpu_mib: u64,
    cpu_pct: f64,
    has_c: bool,
    has_g: bool,
    descendants: usize,
    subtree_matches: bool,
}

fn is_virtual_container(p: &ProcessInfo) -> bool {
    if p.pid <= 2 {
        return true;
    }
    if p.comm == "systemd" && p.cmdline.contains("--user") {
        return true;
    }
    false
}

/// Builds a flattened collapsible process tree from a `ProcessInfo` slice.
///
/// - Initially collapsed when `expanded` is empty and `expand_all` is false.
/// - Unwraps PID 1 / `systemd --user` so session/app roots appear directly at depth 0.
/// - Collapsed nodes display aggregated subtree memory/GPU/CPU and `(+N)` descendant count.
/// - When `group_filter` is active, keeps branches containing matches and auto-expands ancestors.
pub fn process_matches_query(p: &ProcessInfo, query_lower: &str) -> bool {
    if query_lower.is_empty() {
        return true;
    }
    p.comm.to_ascii_lowercase().contains(query_lower)
        || p.cmdline.to_ascii_lowercase().contains(query_lower)
        || p.cwd.to_ascii_lowercase().contains(query_lower)
        || p.user.to_ascii_lowercase().contains(query_lower)
        || p.pid.to_string().contains(query_lower)
}

/// Click-selected restrictions: a command group and/or one GPU index.
#[derive(Clone, Copy, Default)]
pub struct ProcPick<'a> {
    pub group: Option<&'a str>,
    pub gpu: Option<u32>,
}

impl ProcPick<'_> {
    pub fn is_active(&self) -> bool {
        self.group.is_some() || self.gpu.is_some()
    }

    /// `gpu_devs` is the collector's `G0,G3` list; tokens must match exactly (`G1` != `G10`).
    pub fn accepts(&self, p: &ProcessInfo) -> bool {
        let group_ok = self.group.map(|f| p.comm == f).unwrap_or(true);
        let gpu_ok = self
            .gpu
            .map(|idx| {
                p.gpu_devs
                    .split(',')
                    .any(|d| d.strip_prefix('G').and_then(|n| n.parse().ok()) == Some(idx))
            })
            .unwrap_or(true);
        group_ok && gpu_ok
    }
}

fn proc_matches(p: &ProcessInfo, pick: ProcPick<'_>, query_lower: &str) -> bool {
    pick.accepts(p) && process_matches_query(p, query_lower)
}

pub fn build_process_tree<'a>(
    procs: &'a [ProcessInfo],
    sort: TreeSort,
    expanded: &HashSet<u32>,
    expand_all: bool,
    group_filter: Option<&str>,
) -> Vec<TreeRow<'a>> {
    build_process_tree_filtered(procs, sort, expanded, expand_all, group_filter, "")
}

pub fn build_process_tree_filtered<'a>(
    procs: &'a [ProcessInfo],
    sort: TreeSort,
    expanded: &HashSet<u32>,
    expand_all: bool,
    group_filter: Option<&str>,
    search_query: &str,
) -> Vec<TreeRow<'a>> {
    let pick = ProcPick {
        group: group_filter,
        gpu: None,
    };
    build_process_tree_picked(procs, sort, expanded, expand_all, pick, search_query)
}

pub fn build_process_tree_picked<'a>(
    procs: &'a [ProcessInfo],
    sort: TreeSort,
    expanded: &HashSet<u32>,
    expand_all: bool,
    pick: ProcPick<'_>,
    search_query: &str,
) -> Vec<TreeRow<'a>> {
    let query_lower = search_query.trim().to_ascii_lowercase();
    let has_filter = pick.is_active() || !query_lower.is_empty();
    let by_pid: HashMap<u32, usize> = procs
        .iter()
        .enumerate()
        .map(|(idx, p)| (p.pid, idx))
        .collect();

    let mut children: HashMap<u32, Vec<usize>> = HashMap::with_capacity(procs.len());
    let mut roots: Vec<usize> = Vec::new();

    for (idx, p) in procs.iter().enumerate() {
        if is_virtual_container(p) {
            continue;
        }
        // Walk upward past virtual containers (systemd --user / init)
        let mut parent_pid = p.ppid;
        let mut attached = false;
        for _ in 0..8 {
            if let Some(&p_idx) = by_pid.get(&parent_pid) {
                if parent_pid == p.pid {
                    break;
                }
                if is_virtual_container(&procs[p_idx]) {
                    parent_pid = procs[p_idx].ppid;
                    continue;
                }
                children.entry(parent_pid).or_default().push(idx);
                attached = true;
                break;
            }
            break;
        }
        if !attached {
            roots.push(idx);
        }
    }

    // Compute subtree rollups bottom-up (cycle-safe via visiting set)
    let mut stats: Vec<SubtreeStats> = (0..procs.len()).map(|_| SubtreeStats::default()).collect();
    let mut computed: Vec<bool> = vec![false; procs.len()];
    let mut visiting: HashSet<usize> = HashSet::new();

    for i in 0..procs.len() {
        if !is_virtual_container(&procs[i]) {
            compute_stats(
                i,
                procs,
                &children,
                pick,
                &query_lower,
                &mut stats,
                &mut computed,
                &mut visiting,
            );
        }
    }

    // Sort roots and each children list by subtree metric
    let cmp_idx = |&a: &usize, &b: &usize| -> std::cmp::Ordering {
        let sa = &stats[a];
        let sb = &stats[b];
        match sort {
            TreeSort::Mem => {
                let ta = sa.rss_kib.saturating_add(sa.gpu_mib.saturating_mul(1024));
                let tb = sb.rss_kib.saturating_add(sb.gpu_mib.saturating_mul(1024));
                tb.cmp(&ta).then_with(|| procs[a].pid.cmp(&procs[b].pid))
            }
            TreeSort::Cpu => sb
                .cpu_pct
                .total_cmp(&sa.cpu_pct)
                .then_with(|| sb.rss_kib.cmp(&sa.rss_kib)),
            TreeSort::Gpu => sb
                .gpu_mib
                .cmp(&sa.gpu_mib)
                .then_with(|| sb.rss_kib.cmp(&sa.rss_kib)),
            TreeSort::Pid => procs[a].pid.cmp(&procs[b].pid),
        }
    };

    if has_filter {
        roots.retain(|&idx| stats[idx].subtree_matches);
    }
    roots.sort_by(cmp_idx);
    for list in children.values_mut() {
        if has_filter {
            list.retain(|&idx| stats[idx].subtree_matches);
        }
        list.sort_by(cmp_idx);
    }

    let mut out = Vec::with_capacity(procs.len());
    let mut visited_emit = HashSet::with_capacity(procs.len());
    let root_len = roots.len();
    for (pos, &root_idx) in roots.iter().enumerate() {
        emit_node(
            root_idx,
            0,
            pos + 1 == root_len,
            "",
            procs,
            &children,
            &stats,
            expanded,
            expand_all,
            pick,
            &query_lower,
            &mut visited_emit,
            &mut out,
        );
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn compute_stats(
    idx: usize,
    procs: &[ProcessInfo],
    children: &HashMap<u32, Vec<usize>>,
    pick: ProcPick<'_>,
    query_lower: &str,
    stats: &mut [SubtreeStats],
    computed: &mut [bool],
    visiting: &mut HashSet<usize>,
) {
    if computed[idx] || !visiting.insert(idx) {
        return;
    }
    let p = &procs[idx];
    let mut st = SubtreeStats {
        rss_kib: p.host_mem_kib(),
        gpu_mib: p.gpu_mem_mib,
        cpu_pct: p.cpu_pct,
        has_c: p.gpu_kind.contains('C'),
        has_g: p.gpu_kind.contains('G'),
        descendants: 0,
        subtree_matches: proc_matches(p, pick, query_lower),
    };

    if let Some(kids) = children.get(&p.pid) {
        for &k in kids {
            compute_stats(k, procs, children, pick, query_lower, stats, computed, visiting);
            let ks = &stats[k];
            st.rss_kib = st.rss_kib.saturating_add(ks.rss_kib);
            st.gpu_mib = st.gpu_mib.saturating_add(ks.gpu_mib);
            st.cpu_pct += ks.cpu_pct;
            st.has_c |= ks.has_c;
            st.has_g |= ks.has_g;
            st.descendants += 1 + ks.descendants;
            st.subtree_matches |= ks.subtree_matches;
        }
    }

    stats[idx] = st;
    computed[idx] = true;
    visiting.remove(&idx);
}

#[allow(clippy::too_many_arguments)]
fn emit_node<'a>(
    idx: usize,
    depth: usize,
    is_last: bool,
    parent_prefix: &str,
    procs: &'a [ProcessInfo],
    children: &HashMap<u32, Vec<usize>>,
    stats: &[SubtreeStats],
    expanded: &HashSet<u32>,
    expand_all: bool,
    pick: ProcPick<'_>,
    query_lower: &str,
    visited: &mut HashSet<usize>,
    out: &mut Vec<TreeRow<'a>>,
) {
    if !visited.insert(idx) {
        return;
    }
    let p = &procs[idx];
    let st = &stats[idx];
    let kids = children.get(&p.pid);
    let has_children = kids.map(|v| !v.is_empty()).unwrap_or(false);
    let has_filter = pick.is_active() || !query_lower.is_empty();
    let self_matches = proc_matches(p, pick, query_lower);
    // Auto-expand ancestors along filtered branches so matching children are immediately visible
    let filter_auto_expand = has_filter && has_children && st.subtree_matches;
    let is_expanded = has_children && (expand_all || filter_auto_expand || expanded.contains(&p.pid));

    let prefix = if depth == 0 {
        String::new()
    } else {
        format!("{parent_prefix}{}", if is_last { "`-" } else { "|-" })
    };

    // When collapsed with children, display aggregated subtree footprint; when expanded, own footprint
    let (display_rss_kib, display_gpu_mib, display_gpu_kind, display_cpu_pct) =
        if has_children && !is_expanded {
            let kind = match (st.has_c, st.has_g) {
                (true, true) => "C+G",
                (true, false) => "C",
                (false, true) => "G",
                (false, false) => "",
            }
            .to_string();
            (st.rss_kib, st.gpu_mib, kind, st.cpu_pct)
        } else {
            (p.host_mem_kib(), p.gpu_mem_mib, p.gpu_kind.clone(), p.cpu_pct)
        };

    out.push(TreeRow {
        proc: p,
        depth,
        prefix,
        has_children,
        is_expanded,
        descendants: st.descendants,
        display_rss_kib,
        display_gpu_mib,
        display_gpu_kind,
        display_cpu_pct,
        matches_filter: self_matches,
    });

    if is_expanded {
        if let Some(kids) = kids {
            let next_prefix = if depth == 0 {
                String::new()
            } else {
                format!("{parent_prefix}{}", if is_last { "  " } else { "| " })
            };
            let klen = kids.len();
            for (pos, &k_idx) in kids.iter().enumerate() {
                emit_node(
                    k_idx,
                    depth + 1,
                    pos + 1 == klen,
                    &next_prefix,
                    procs,
                    children,
                    stats,
                    expanded,
                    expand_all,
                    pick,
                    query_lower,
                    visited,
                    out,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(pid: u32, ppid: u32, comm: &str, rss: u64, gpu: u64, kind: &str) -> ProcessInfo {
        ProcessInfo {
            pid,
            ppid,
            user: "u".into(),
            comm: comm.into(),
            cmdline: format!("{comm} --arg"),
            cwd: "/work".into(),
            state: 'S',
            threads: 1,
            rss_kib: rss,
            pss_kib: None,
            swap_kib: 0,
            mem_pct: 1.0,
            cpu_pct: 1.0,
            gpu_mem_mib: gpu,
            gpu_kind: kind.into(),
            gpu_devs: if gpu > 0 { "G0".into() } else { "".into() },
        }
    }

    #[test]
    fn collapses_by_default_with_subtree_rollup_and_expands_on_toggle() {
        let procs = vec![
            mk(100, 1, "chrome", 200_000, 100, "G"),
            mk(101, 100, "chrome", 500_000, 900, "C+G"),
            mk(200, 1, "python", 100_000, 4096, "C"),
        ];
        let empty = HashSet::new();
        let rows = build_process_tree(&procs, TreeSort::Mem, &empty, false, None);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].proc.pid, 200);
        assert_eq!(rows[1].proc.pid, 100);
        assert!(rows[1].has_children);
        assert!(!rows[1].is_expanded);
        assert_eq!(rows[1].descendants, 1);
        assert_eq!(rows[1].display_rss_kib, 700_000);
        assert_eq!(rows[1].display_gpu_mib, 1000);
        assert_eq!(rows[1].display_gpu_kind, "C+G");

        let mut exp = HashSet::new();
        exp.insert(100);
        let rows2 = build_process_tree(&procs, TreeSort::Mem, &exp, false, None);
        assert_eq!(rows2.len(), 3);
        assert_eq!(rows2[1].proc.pid, 100);
        assert!(rows2[1].is_expanded);
        assert_eq!(rows2[1].display_rss_kib, 200_000);
        assert_eq!(rows2[2].proc.pid, 101);
        assert_eq!(rows2[2].depth, 1);
    }
}
