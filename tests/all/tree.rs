use std::collections::HashSet;

use ncue::procfs::ProcessInfo;
use ncue::tree::{
    build_process_tree, build_process_tree_filtered, build_process_tree_picked,
    process_matches_query, ProcPick, TreeSort,
};

fn mk_proc(pid: u32, ppid: u32, comm: &str, rss_kib: u64) -> ProcessInfo {
    ProcessInfo {
        pid,
        ppid,
        user: "alice".to_string(),
        comm: comm.to_string(),
        cmdline: comm.to_string(),
        cwd: "/work".to_string(),
        state: 'S',
        threads: 1,
        rss_kib,
        pss_kib: None,
        swap_kib: 0,
        mem_pct: 1.0,
        cpu_pct: 1.0,
        gpu_mem_mib: 0,
        gpu_kind: String::new(),
        gpu_devs: String::new(),
    }
}

fn with_meta(mut p: ProcessInfo, user: &str, cmdline: &str, cwd: &str, cpu_pct: f64) -> ProcessInfo {
    p.user = user.to_string();
    p.cmdline = cmdline.to_string();
    p.cwd = cwd.to_string();
    p.cpu_pct = cpu_pct;
    p
}

fn with_gpu(mut p: ProcessInfo, gpu_mem_mib: u64, gpu_kind: &str) -> ProcessInfo {
    p.gpu_mem_mib = gpu_mem_mib;
    p.gpu_kind = gpu_kind.to_string();
    if gpu_mem_mib > 0 {
        p.gpu_devs = "G0".to_string();
    }
    p
}

#[test]
fn tree_collapsed_rollup_and_gpu_kind_merge() {
    let procs = vec![
        with_meta(mk_proc(100, 1, "launcher", 100_000), "alice", "launcher --serve", "/work", 2.0),
        with_gpu(
            with_meta(mk_proc(101, 100, "worker_c", 250_000), "alice", "python3 train.py", "/work/ml", 40.0),
            4096,
            "C",
        ),
        with_gpu(
            with_meta(mk_proc(102, 100, "worker_g", 150_000), "alice", "viewer --gl", "/work/ui", 10.0),
            512,
            "G",
        ),
    ];

    // Collapsed root rolls up RSS, CPU, GPU VRAM, and merges C + G -> C+G
    let collapsed = build_process_tree(&procs, TreeSort::Mem, &HashSet::new(), false, None);
    assert_eq!(collapsed.len(), 1);
    let root = &collapsed[0];
    assert_eq!(root.proc.pid, 100);
    assert!(root.has_children);
    assert!(!root.is_expanded);
    assert_eq!(root.descendants, 2);
    assert_eq!(root.display_rss_kib, 500_000);
    assert_eq!(root.display_gpu_mib, 4608);
    assert_eq!(root.display_gpu_kind, "C+G");
    assert!((root.display_cpu_pct - 52.0).abs() < 0.01);

    // Expanding shows own values on root and children at depth 1
    let expanded_set = HashSet::from([100]);
    let expanded = build_process_tree(&procs, TreeSort::Mem, &expanded_set, false, None);
    let pids_and_depths: Vec<(u32, usize)> = expanded.iter().map(|r| (r.proc.pid, r.depth)).collect();
    assert_eq!(pids_and_depths, vec![(100, 0), (101, 1), (102, 1)]);
    assert_eq!(expanded[0].display_rss_kib, 100_000);
    assert_eq!(expanded[0].display_gpu_mib, 0);
}

#[test]
fn tree_prefers_pss_for_self_and_collapsed_subtree() {
    let mut parent = mk_proc(500, 1, "browser", 400_000);
    parent.pss_kib = Some(250_000);
    let mut child1 = mk_proc(501, 500, "browser", 300_000);
    child1.pss_kib = Some(120_000);
    // Fallback child with unreadable PSS uses RSS
    let child2 = mk_proc(502, 500, "browser", 80_000);
    let procs = vec![parent, child1, child2];

    // Collapsed subtree sums PSS (250k + 120k) + RSS fallback (80k) = 450k (not inflated 780k)
    let collapsed = build_process_tree(&procs, TreeSort::Mem, &HashSet::new(), false, None);
    assert_eq!(collapsed.len(), 1);
    assert_eq!(collapsed[0].display_rss_kib, 450_000);

    // Expanded rows display own PSS (and RSS fallback for child2)
    let expanded = build_process_tree(&procs, TreeSort::Mem, &HashSet::from([500]), false, None);
    assert_eq!(expanded[0].display_rss_kib, 250_000);
    assert_eq!(expanded[1].display_rss_kib, 120_000);
    assert_eq!(expanded[2].display_rss_kib, 80_000);
}

#[test]
fn tree_unwraps_virtual_containers_and_handles_cycles_safely() {
    // 7 virtual containers between root (100) and leaf (200) -> attaches at hop 7
    let mut chain7 = vec![with_meta(
        mk_proc(100, 1, "sshd", 20_000),
        "alice",
        "sshd: alice",
        "/",
        1.0,
    )];
    for i in 1..=7_u32 {
        chain7.push(with_meta(
            mk_proc(100 + i, 100 + i - 1, "systemd", 5_000),
            "alice",
            "/lib/systemd/systemd --user",
            "/",
            0.0,
        ));
    }
    chain7.push(with_meta(
        mk_proc(200, 107, "worker", 100_000),
        "alice",
        "worker --run",
        "/work",
        5.0,
    ));

    let rows7 = build_process_tree(&chain7, TreeSort::Mem, &HashSet::new(), false, None);
    assert_eq!(rows7.len(), 1);
    assert_eq!(rows7[0].proc.pid, 100);
    assert_eq!(rows7[0].descendants, 1);
    assert_eq!(rows7[0].display_rss_kib, 120_000);

    // 8 virtual containers exceeds 8-hop unwrap limit -> worker becomes independent root
    let mut chain8 = chain7[..8].to_vec();
    chain8.push(with_meta(
        mk_proc(108, 107, "systemd", 5_000),
        "alice",
        "/lib/systemd/systemd --user",
        "/",
        0.0,
    ));
    chain8.push(with_meta(
        mk_proc(200, 108, "worker", 100_000),
        "alice",
        "worker --run",
        "/work",
        5.0,
    ));
    let rows8 = build_process_tree(&chain8, TreeSort::Mem, &HashSet::new(), false, None);
    let root_pids: Vec<u32> = rows8.iter().map(|r| r.proc.pid).collect();
    assert_eq!(root_pids, vec![200, 100]);

    // Cycle safety: self-parenting and 2-node cycle must not hang or panic
    let cyclic = vec![
        mk_proc(300, 300, "selfloop", 10_000),
        mk_proc(301, 302, "cyc_a", 20_000),
        mk_proc(302, 301, "cyc_b", 30_000),
    ];
    let cyc_rows = build_process_tree(&cyclic, TreeSort::Pid, &HashSet::new(), true, None);
    assert!(cyc_rows.iter().any(|r| r.proc.pid == 300));
}

#[test]
fn tree_sorting_modes_and_search_group_filters() {
    let procs = vec![
        with_meta(mk_proc(10, 1, "bash", 10_000), "alice", "bash", "/home/alice", 1.0),
        with_gpu(
            with_meta(mk_proc(11, 10, "python3", 200_000), "alice", "python3 eval.py", "/work/exp", 15.0),
            6000,
            "C",
        ),
        with_meta(mk_proc(20, 1, "rustc", 800_000), "bob", "rustc --release", "/work/ncue", 220.0),
        with_meta(mk_proc(30, 1, "nginx", 50_000), "carol", "nginx -g daemon", "/etc/nginx", 0.5),
    ];

    let by_cpu: Vec<u32> = build_process_tree(&procs, TreeSort::Cpu, &HashSet::new(), false, None)
        .iter()
        .map(|r| r.proc.pid)
        .collect();
    assert_eq!(by_cpu, vec![20, 10, 30]);

    let by_gpu: Vec<u32> = build_process_tree(&procs, TreeSort::Gpu, &HashSet::new(), false, None)
        .iter()
        .map(|r| r.proc.pid)
        .collect();
    assert_eq!(by_gpu, vec![10, 20, 30]);

    let by_pid: Vec<u32> = build_process_tree(&procs, TreeSort::Pid, &HashSet::new(), false, None)
        .iter()
        .map(|r| r.proc.pid)
        .collect();
    assert_eq!(by_pid, vec![10, 20, 30]);

    // Search query auto-expands ancestor `bash` to reveal matching child `python3` and prunes others
    let filtered = build_process_tree_filtered(&procs, TreeSort::Mem, &HashSet::new(), false, None, "eval.py");
    let filtered_pids: Vec<(u32, bool)> = filtered
        .iter()
        .map(|r| (r.proc.pid, r.matches_filter))
        .collect();
    assert_eq!(filtered_pids, vec![(10, false), (11, true)]);

    // Group filter matches exact comm
    let grouped = build_process_tree(&procs, TreeSort::Mem, &HashSet::new(), false, Some("python3"));
    assert_eq!(
        grouped.iter().map(|r| r.proc.pid).collect::<Vec<_>>(),
        vec![10, 11]
    );

    // Query helper checks comm, cmdline, cwd, user, and pid
    assert!(process_matches_query(&procs[1], "python3"));
    assert!(process_matches_query(&procs[1], "eval.py"));
    assert!(process_matches_query(&procs[1], "/work/exp"));
    assert!(process_matches_query(&procs[1], "alice"));
    assert!(process_matches_query(&procs[1], "11"));
    assert!(!process_matches_query(&procs[1], "carol"));
}

#[test]
fn gpu_pick_keeps_only_processes_on_that_gpu_and_their_ancestors() {
    let on = |mut p: ProcessInfo, devs: &str| {
        p.gpu_devs = devs.to_string();
        p
    };
    let procs = vec![
        mk_proc(10, 1, "launcher", 1_000),
        on(mk_proc(11, 10, "train", 2_000), "G1,G3"),
        on(mk_proc(12, 10, "other", 3_000), "G10"),
        mk_proc(13, 10, "idle", 4_000),
        on(mk_proc(20, 1, "serve", 5_000), "G0"),
    ];
    let pids = |gpu: u32, group: Option<&str>| {
        let pick = ProcPick {
            group,
            gpu: Some(gpu),
        };
        build_process_tree_picked(&procs, TreeSort::Pid, &HashSet::new(), false, pick, "")
            .iter()
            .map(|r| r.proc.pid)
            .collect::<Vec<_>>()
    };

    // Ancestor is auto-expanded; `G1` must not match `G10`.
    assert_eq!(pids(1, None), vec![10, 11]);
    assert_eq!(pids(3, None), vec![10, 11]);
    assert_eq!(pids(10, None), vec![10, 12]);
    assert_eq!(pids(0, None), vec![20]);
    assert_eq!(pids(1, Some("serve")), Vec::<u32>::new());
}
