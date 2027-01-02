use ncue::gpu::{GpuInfo, GpuProcess};
use ncue::procfs::{CommandGroup, LocalSnapshot, MemInfo, ProcessInfo, StorageMount};
use ncue::ssh::RemoteNodeSnapshot;
use ncue::tui::{render_gpu_cli, render_snapshot, render_ssh_cli, render_top_cli, SortBy};
use ncue::DashboardSnapshot;

fn sample_dashboard() -> DashboardSnapshot {
    let proc_py = ProcessInfo {
        pid: 1010,
        ppid: 1,
        user: "alice".to_string(),
        comm: "python3".to_string(),
        cmdline: "python3 \"train\"\t--dir C:\\work".to_string(),
        cwd: "/work/exp".to_string(),
        state: 'R',
        threads: 8,
        rss_kib: 1_500_000,
        pss_kib: Some(1_200_000),
        swap_kib: 0,
        mem_pct: 9.2,
        cpu_pct: 145.5,
        gpu_mem_mib: 8192,
        gpu_kind: "C".to_string(),
        gpu_devs: "G0".to_string(),
    };
    let group_py = CommandGroup {
        name: "python3".to_string(),
        count: 1,
        rss_kib: 1_500_000,
        pss_kib: Some(1_200_000),
        swap_kib: 0,
        mem_pct: 9.2,
        cpu_pct: 145.5,
        gpu_mem_mib: 8192,
        gpu_kind: "C".to_string(),
        gpu_devs: "G0".to_string(),
        top_pid: 1010,
        sample_cmd: proc_py.cmdline.clone(),
        sample_cwd: "/work/exp".to_string(),
    };
    let local = LocalSnapshot {
        hostname: "dev-box".to_string(),
        kernel: "6.8.0-generic".to_string(),
        cpu_model: "AMD EPYC 7543".to_string(),
        uptime_sec: 90_060,
        load_1: 1.25,
        load_5: 0.95,
        load_15: 0.70,
        cpu_total_pct: 37.5,
        cpu_cores_pct: vec![20.0, 55.0],
        mem: MemInfo {
            total_kib: 16_000_000,
            used_kib: 6_000_000,
            available_kib: 10_000_000,
            cached_kib: 2_000_000,
            buffers_kib: 500_000,
            swap_total_kib: 4_000_000,
            swap_used_kib: 100_000,
        },
        proc_total: 120,
        proc_running: 2,
        command_groups: vec![group_py],
        processes: vec![proc_py],
        storage: vec![StorageMount {
            mount: "/mnt/storage".to_string(),
            source: "/dev/sda1".to_string(),
            fs_type: "xfs".to_string(),
            total_kib: 15 * 1024 * 1024 * 1024,
            used_kib: 11 * 1024 * 1024 * 1024,
            avail_kib: 4 * 1024 * 1024 * 1024,
            used_pct: 73.3,
        }],
    };
    let gpu = GpuInfo {
        index: 0,
        name: "NVIDIA RTX A6000".to_string(),
        util_pct: 84,
        mem_util_pct: 35,
        mem_used_mib: 8192,
        mem_total_mib: 49140,
        temp_c: 64,
        power_w: 195.0,
        power_limit_w: 300.0,
        fan_pct: Some(52),
        processes: vec![GpuProcess {
            pid: 1010,
            user: "alice".to_string(),
            comm: "python3".to_string(),
            kind: "C".to_string(),
            mem_mib: 8192,
        }],
    };
    let node = RemoteNodeSnapshot {
        alias: "gpu-node".to_string(),
        target: "10.0.0.5".to_string(),
        jump_host: None,
        user: Some("alice".to_string()),
        source: "config".to_string(),
        active_sessions: 1,
        status: "online".to_string(),
        latency_ms: 12,
        hostname: "gpu-node.internal".to_string(),
        os: "linux".to_string(),
        arch: "x86_64".to_string(),
        kernel: "6.6.0".to_string(),
        cpu_model: "Intel Xeon Gold 6330".to_string(),
        uptime_sec: 3600,
        load_1: 2.1,
        load_5: 1.8,
        load_15: 1.4,
        cpu_pct: 48.0,
        cpu_count: 32,
        mem_used_kib: 32_000_000,
        mem_total_kib: 128_000_000,
        mem_available_kib: 96_000_000,
        mem_cached_kib: 8_000_000,
        swap_used_kib: 0,
        swap_total_kib: 0,
        proc_total: 40,
        proc_running: 1,
        gpus: Vec::new(),
        slurm: None,
        command_groups: Vec::new(),
        processes: Vec::new(),
        top_procs: Vec::new(),
        storage: Vec::new(),
        error: None,
        updated_ms: 1_700_000_000_000,
    };

    DashboardSnapshot {
        timestamp_ms: 1_700_000_000_000,
        interval_ms: 1000,
        self_rss_kib: 2048,
        local,
        gpus: vec![gpu],
        nodes: vec![node],
    }
}

#[test]
fn dashboard_snapshot_to_json_emits_escaped_fields_and_storage() {
    let snap = sample_dashboard();
    let json = snap.to_json();

    assert!(json.starts_with("{\"ts\":1700000000000,\"interval_ms\":1000,\"self_rss_kib\":2048,"));
    assert!(json.ends_with('}'));
    assert!(json.contains("\"hostname\":\"dev-box\""));
    assert!(json.contains("\"rss_kib\":1500000,\"pss_kib\":1200000"));
    assert!(json.contains(r#"python3 \"train\"\t--dir C:\\work"#));
    assert!(json.contains("\"storage\":[{\"mount\":\"/mnt/storage\",\"source\":\"/dev/sda1\",\"fs_type\":\"xfs\""));
    assert!(json.contains("\"name\":\"NVIDIA RTX A6000\""));
    assert!(json.contains("\"alias\":\"gpu-node\""));
}

#[test]
fn tui_cli_renderers_produce_expected_sections() {
    let snap = sample_dashboard();

    let top_out = render_top_cli(&snap, 10);
    assert!(top_out.contains("dev-box"), "top_out: {top_out}");
    assert!(top_out.contains("python3"), "top_out: {top_out}");

    let gpu_out = render_gpu_cli(&snap);
    assert!(gpu_out.contains("NVIDIA RTX A6000"), "gpu_out: {gpu_out}");
    assert!(gpu_out.contains("8192"), "gpu_out: {gpu_out}");

    let ssh_all = render_ssh_cli(&snap, None);
    assert!(ssh_all.contains("gpu-node"), "ssh_all: {ssh_all}");

    let ssh_one = render_ssh_cli(&snap, Some("gpu-node"));
    assert!(ssh_one.contains("gpu-node"), "ssh_one: {ssh_one}");

    let once_out = render_snapshot(&snap, SortBy::Mem, false);
    assert!(once_out.contains("dev-box"), "once_out: {once_out}");
    assert!(once_out.contains("python3"), "once_out: {once_out}");
}
