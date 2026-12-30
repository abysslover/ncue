import { afterEach, describe, expect, test } from "bun:test";
import {
  remoteAsLocal,
  renderClusterView,
  renderLocalDashboard,
  renderNodeSpecCardHtml,
  renderNodeStrip,
  renderRemoteBanner,
  renderSlurmBand,
  type UiState,
} from "../../web/src/render.ts";
import type { DashboardSnapshot, GpuInfo, LocalSnapshot, ProcessInfo, RemoteNodeSnapshot, StorageMount } from "../../web/src/types.ts";

class FakeElement {
  textContent = "";
  innerHTML = "";
  hidden = false;
  className = "";
  style: { width: string } = { width: "" };
}

class FakeDocument {
  elements = new Map<string, FakeElement>();
  getElementById(id: string): FakeElement {
    let el = this.elements.get(id);
    if (!el) {
      el = new FakeElement();
      this.elements.set(id, el);
    }
    return el;
  }
}

const origDocument = (globalThis as unknown as { document?: unknown }).document;

function installFakeDom(): FakeDocument {
  const doc = new FakeDocument();
  (globalThis as unknown as { document: FakeDocument }).document = doc;
  return doc;
}

afterEach(() => {
  (globalThis as unknown as { document?: unknown }).document = origDocument;
});

function mkProc(overrides: Partial<ProcessInfo> = {}): ProcessInfo {
  return {
    pid: 100,
    ppid: 1,
    user: "alice",
    comm: "python3",
    cmdline: "python3 train.py",
    cwd: "/work/train",
    state: "R",
    threads: 4,
    rss_kib: 500_000,
    swap_kib: 0,
    mem_pct: 6.2,
    cpu_pct: 42.0,
    gpu_mem_mib: 4096,
    gpu_kind: "C",
    gpu_devs: "G0",
    ...overrides,
  };
}

function mkMount(overrides: Partial<StorageMount> = {}): StorageMount {
  return {
    mount: "/",
    source: "/dev/nvme0n1p2",
    fs_type: "ext4",
    total_kib: 917 * 1024 * 1024,
    used_kib: 400 * 1024 * 1024,
    avail_kib: 517 * 1024 * 1024,
    used_pct: 43.6,
    ...overrides,
  };
}

function mkRemote(overrides: Partial<RemoteNodeSnapshot> = {}): RemoteNodeSnapshot {
  return {
    alias: "gpu-01",
    target: "10.0.0.10",
    jump_host: null,
    user: "alice",
    source: "config",
    active_sessions: 2,
    status: "online",
    latency_ms: 14,
    hostname: "gpu01.cluster",
    kernel: "6.8.0",
    uptime_sec: 7200,
    load_1: 1.5,
    load_5: 1.2,
    load_15: 0.9,
    cpu_pct: 33.4,
    cpu_count: 64,
    mem_used_kib: 32 * 1024 * 1024,
    mem_total_kib: 128 * 1024 * 1024,
    mem_available_kib: 96 * 1024 * 1024,
    mem_cached_kib: 8 * 1024 * 1024,
    swap_used_kib: 0,
    swap_total_kib: 0,
    proc_total: 2,
    proc_running: 1,
    gpus: [],
    slurm: null,
    command_groups: [],
    processes: [],
    top_procs: [{ pid: 99, user: "alice", cpu_pct: 50, rss_kib: 2_000_000, comm: "vllm", cmdline: "vllm serve" }],
    storage: [mkMount({ mount: "/scratch", source: "/dev/nvme1n1", fs_type: "xfs", used_pct: 78.2 })],
    error: null,
    updated_ms: 1_700_000_000_000,
    ...overrides,
  };
}

function mkSnapshot(): DashboardSnapshot {
  const p1 = mkProc({ pid: 100, ppid: 1, comm: "launcher", cmdline: "launcher --run", rss_kib: 200_000, cpu_pct: 5, gpu_mem_mib: 0, gpu_kind: "" });
  const p2 = mkProc({ pid: 101, ppid: 100, comm: "python3", cmdline: "python3 train.py", cwd: "/work/exp", rss_kib: 800_000, cpu_pct: 90, gpu_mem_mib: 8192, gpu_kind: "C" });
  const p3 = mkProc({ pid: 200, ppid: 1, user: "bob", comm: "rustc", cmdline: "rustc main.rs", cwd: "/work/ncue", rss_kib: 300_000, cpu_pct: 180, gpu_mem_mib: 0, gpu_kind: "" });

  const local: LocalSnapshot = {
    hostname: "workstation",
    kernel: "6.8.0-ncue",
    uptime_sec: 90_060,
    load_1: 2.1,
    load_5: 1.8,
    load_15: 1.4,
    cpu_total_pct: 55.2,
    cpu_cores_pct: [10, 45, 72, 95],
    mem: {
      total_kib: 32 * 1024 * 1024,
      used_kib: 16 * 1024 * 1024,
      available_kib: 16 * 1024 * 1024,
      cached_kib: 4 * 1024 * 1024,
      buffers_kib: 512 * 1024,
      swap_total_kib: 8 * 1024 * 1024,
      swap_used_kib: 256 * 1024,
    },
    proc_total: 3,
    proc_running: 2,
    command_groups: [
      {
        name: "python3",
        count: 1,
        rss_kib: 800_000,
        swap_kib: 0,
        mem_pct: 2.5,
        cpu_pct: 90,
        gpu_mem_mib: 8192,
        gpu_kind: "C",
        gpu_devs: "G0",
        top_pid: 101,
        sample_cmd: "python3 train.py",
        sample_cwd: "/work/exp",
      },
    ],
    processes: [p1, p2, p3],
    storage: [
      mkMount({ mount: "/", source: "/dev/nvme0n1p2", fs_type: "ext4", used_pct: 43.6 }),
      mkMount({ mount: "/data", source: "/dev/sda1", fs_type: "xfs", total_kib: 15 * 1024 * 1024 * 1024, used_kib: 11 * 1024 * 1024 * 1024, avail_kib: 4 * 1024 * 1024 * 1024, used_pct: 73.3 }),
      mkMount({ mount: "/hot", source: "/dev/sdb1", fs_type: "btrfs", total_kib: 2 * 1024 * 1024 * 1024, used_kib: 1_900_000_000, avail_kib: 100_000_000, used_pct: 91.5 }),
    ],
  };

  const gpu: GpuInfo = {
    index: 0,
    name: "RTX 4090",
    util_pct: 78,
    mem_util_pct: 33,
    mem_used_mib: 8192,
    mem_total_mib: 24564,
    temp_c: 65,
    power_w: 280,
    power_limit_w: 450,
    fan_pct: 50,
    processes: [{ pid: 101, user: "alice", comm: "python3", kind: "C", mem_mib: 8192 }],
  };

  return {
    ts: 1_700_000_000_000,
    interval_ms: 1000,
    self_rss_kib: 2048,
    local,
    gpus: [gpu],
    nodes: [mkRemote()],
  };
}

function mkState(overrides: Partial<UiState> = {}): UiState {
  return {
    activeTab: "local",
    sortBy: "mem",
    query: "",
    groupFilter: null,
    paused: false,
    viewMode: "tree",
    expandAll: false,
    expandedPids: new Set(),
    ...overrides,
  };
}

describe("web render helpers", () => {
  test("renderNodeStrip renders local, cluster, SSH/SLURM tags and escapes HTML", () => {
    const snap = mkSnapshot();
    snap.local.hostname = "host<1>";
    snap.nodes = [
      mkRemote({ alias: "gpu-01", active_sessions: 2, status: "online" }),
      mkRemote({
        alias: "slurm-head",
        active_sessions: 0,
        status: "online",
        slurm: {
          total_cpus: 64,
          alloc_cpus: 32,
          avail_cpus: 32,
          total_mem_mib: 256_000,
          alloc_mem_mib: 128_000,
          avail_mem_mib: 128_000,
          total_gpus: 8,
          used_gpus: 4,
          avail_gpus: 4,
          running_jobs: 4,
          pending_jobs: 2,
          nodes: [],
          jobs: [],
        },
      }),
      mkRemote({ alias: "down-box", active_sessions: 0, status: "offline" }),
    ];

    const container = new FakeElement();
    renderNodeStrip(container as unknown as HTMLElement, snap, "cluster");

    expect(container.innerHTML).toContain("host&lt;1&gt;");
    expect(container.innerHTML).toContain('data-tab="cluster"');
    expect(container.innerHTML).toContain("2/3");
    expect(container.innerHTML).toContain("SSH×2");
    expect(container.innerHTML).toContain("SLURM");
    expect(container.innerHTML).toContain("0N · 4R/2PD");
    expect(container.innerHTML).toContain("down-box");
  });

  test("remoteAsLocal converts remote telemetry with fallbacks and storage passthrough", () => {
    const node = mkRemote({
      hostname: "",
      kernel: "",
      mem_available_kib: 0,
      mem_total_kib: 1000,
      mem_used_kib: 400,
      latency_ms: 23,
    });
    const local = remoteAsLocal(node);
    expect(local.hostname).toBe("gpu-01");
    expect(local.kernel).toBe("SSH · online · 23ms");
    expect(local.mem.available_kib).toBe(600);
    expect(local.storage?.map((m) => m.mount)).toEqual(["/scratch"]);
  });

  test("renderLocalDashboard storage tab renders volumes, severity levels, and search filtering", () => {
    const doc = installFakeDom();
    const snap = mkSnapshot();

    // Unfiltered storage view
    renderLocalDashboard(snap, mkState({ viewMode: "storage" }));
    expect(doc.getElementById("procPanelTitle").textContent).toBe("STORAGE (DF)");
    expect(doc.getElementById("procTableWrap").hidden).toBe(true);
    expect(doc.getElementById("storageView").hidden).toBe(false);
    expect(doc.getElementById("procPanelSub").hidden).toBe(false);
    expect(doc.getElementById("procPanelSub").textContent).toContain("3 vols");
    expect(doc.getElementById("clearFilterBtn").hidden).toBe(true);
    const htmlAll = doc.getElementById("storageView").innerHTML;
    expect(htmlAll).toContain('data-mount="/"');
    expect(htmlAll).toContain('data-mount="/data"');
    expect(htmlAll).toContain('data-mount="/hot"');
    expect(htmlAll).toContain("ok-val");
    expect(htmlAll).toContain("warn-val");
    expect(htmlAll).toContain("hot-val");

    // Search filter narrows mounts and shows clearFilterBtn
    renderLocalDashboard(snap, mkState({ viewMode: "storage", query: "XFS" }));
    expect(doc.getElementById("procPanelSub").textContent).toContain("1/3 vols");
    expect(doc.getElementById("clearFilterBtn").hidden).toBe(false);
    const htmlFiltered = doc.getElementById("storageView").innerHTML;
    expect(htmlFiltered).toContain('data-mount="/data"');
    expect(htmlFiltered).not.toContain('data-mount="/hot"');

    // Non-matching search shows escaped empty-filter message
    renderLocalDashboard(snap, mkState({ viewMode: "storage", query: "<nope>" }));
    expect(doc.getElementById("storageView").innerHTML).toContain("No mounts matching &quot;&lt;nope&gt;&quot;");

    // Empty mounts list
    snap.local.storage = [];
    renderLocalDashboard(snap, mkState({ viewMode: "storage" }));
    expect(doc.getElementById("storageView").innerHTML).toContain("No storage mounts reported");

    // Offline remote override in storage tab
    const offline = mkRemote({ status: "offline", storage: [] });
    renderLocalDashboard(snap, mkState({ viewMode: "storage" }), {
      local: remoteAsLocal(offline),
      gpus: [],
      remote: offline,
    });
    expect(doc.getElementById("procPanelSub").textContent).toBe("Host is offline");
    expect(doc.getElementById("storageView").innerHTML).toContain("Host is offline");
    expect(doc.getElementById("memPct").textContent).toBe("--%");
    expect(doc.getElementById("gpuSummary").textContent).toBe("offline");
  });

  test("renderLocalDashboard tree and flat views respect search, groupFilter, and expansion", () => {
    const doc = installFakeDom();
    const snap = mkSnapshot();

    // Tree mode collapsed by default rolls up child into launcher (+1)
    renderLocalDashboard(snap, mkState({ viewMode: "tree" }));
    expect(doc.getElementById("procPanelTitle").textContent).toBe("PROCESS TREE (CLICK TO EXPAND)");
    expect(doc.getElementById("procTableWrap").hidden).toBe(false);
    expect(doc.getElementById("storageView").hidden).toBe(true);
    expect(doc.getElementById("procPanelSub").hidden).toBe(true);
    const treeCollapsed = doc.getElementById("procBody").innerHTML;
    expect(treeCollapsed).toContain("launcher");
    expect(treeCollapsed).toContain("+1");
    expect(treeCollapsed).not.toContain('data-tip-title="PID 101 ');

    // Tree mode with search query auto-expands ancestor and prunes unrelated roots
    renderLocalDashboard(snap, mkState({ viewMode: "tree", query: "train.py" }));
    expect(doc.getElementById("clearFilterBtn").hidden).toBe(false);
    const treeFiltered = doc.getElementById("procBody").innerHTML;
    expect(treeFiltered).toContain("launcher");
    expect(treeFiltered).toContain("python3");
    expect(treeFiltered).not.toContain("rustc");

    // Flat mode with groupFilter & CPU sort
    renderLocalDashboard(snap, mkState({ viewMode: "flat", groupFilter: "rustc", sortBy: "cpu" }));
    expect(doc.getElementById("procPanelTitle").textContent).toBe("PROCESSES (FLAT)");
    expect(doc.getElementById("groupHint").textContent).toContain("Filtered: rustc");
    const flatBody = doc.getElementById("procBody").innerHTML;
    expect(flatBody).toContain("rustc");
    expect(flatBody).not.toContain("python3");
  });

  test("renderRemoteBanner, renderSlurmBand, and renderClusterView format remote/slurm/jump states", () => {
    const bannerEl = new FakeElement();
    const jumpNode = mkRemote({
      alias: "head/gpu02",
      target: "gpu02",
      jump_host: "head",
      status: "offline",
      top_procs: [],
      error: "Permission denied <ssh>",
    });
    renderRemoteBanner(bannerEl as unknown as HTMLElement, jumpNode);
    expect(bannerEl.innerHTML).toContain("via head");
    expect(bannerEl.innerHTML).toContain("← head");
    expect(bannerEl.innerHTML).toContain("ssh -o BatchMode=yes -J head gpu02 true");
    expect(bannerEl.innerHTML).toContain("Permission denied &lt;ssh&gt;");

    // Slurm band hidden when slurm is null
    const slurmEl = new FakeElement();
    renderSlurmBand(slurmEl as unknown as HTMLElement, jumpNode);
    expect(slurmEl.hidden).toBe(true);
    expect(slurmEl.innerHTML).toBe("");

    // Slurm band populated with bracketed nodelist and pending job
    const slurmNode = mkRemote({
      alias: "mds",
      slurm: {
        total_cpus: 128,
        alloc_cpus: 64,
        avail_cpus: 64,
        total_mem_mib: 512 * 1024,
        alloc_mem_mib: 256 * 1024,
        avail_mem_mib: 256 * 1024,
        total_gpus: 8,
        used_gpus: 4,
        avail_gpus: 4,
        running_jobs: 1,
        pending_jobs: 1,
        nodes: [
          {
            name: "gpu02",
            partitions: "gpu*",
            state: "MIXED",
            cpu_alloc: 32,
            cpu_total: 64,
            cpu_load: 12.5,
            mem_alloc_mib: 128 * 1024,
            mem_total_mib: 256 * 1024,
            mem_free_mib: 128 * 1024,
            gpu_used: 4,
            gpu_total: 8,
            gres: "gpu:a6000:8",
            ssh_ok: true,
          },
        ],
        jobs: [
          {
            job_id: "5001",
            name: "train_llm",
            user: "alice",
            partition: "gpu",
            state: "R",
            elapsed: "01:20:00",
            time_limit: "24:00:00",
            cpus: 16,
            mem: "64G",
            gpus: 4,
            nodelist: "gpu[02-04]",
            reason: "",
            work_dir: "/work",
          },
          {
            job_id: "5002",
            name: "eval_llm",
            user: "bob",
            partition: "gpu",
            state: "PD",
            elapsed: "0:00",
            time_limit: "02:00:00",
            cpus: 8,
            mem: "32G",
            gpus: 2,
            nodelist: "",
            reason: "Resources",
            work_dir: "/work",
          },
        ],
      },
    });
    renderSlurmBand(slurmEl as unknown as HTMLElement, slurmNode);
    expect(slurmEl.hidden).toBe(false);
    expect(slurmEl.innerHTML).toContain('data-jump-head="mds" data-jump-node="gpu02"');
    expect(slurmEl.innerHTML).toContain("warn-val");
    expect(slurmEl.innerHTML).toContain("(Resources)");
    expect(slurmEl.innerHTML).toContain('data-job-id="5001"');

    // Cluster overview renders LOCAL + remote nodes
    const clusterEl = new FakeElement();
    const snap = mkSnapshot();
    snap.nodes = [slurmNode, jumpNode];
    renderClusterView(clusterEl as unknown as HTMLElement, snap);
    expect(clusterEl.innerHTML).toContain("LOCAL");
    expect(clusterEl.innerHTML).toContain('data-node-tip="local"');
    expect(clusterEl.innerHTML).toContain('data-node-tip="mds"');
    expect(clusterEl.innerHTML).toContain("SLURM 1N (1R/1PD)");
    expect(clusterEl.innerHTML).toContain("Permission denied &lt;ssh&gt;");
    expect(clusterEl.innerHTML).toContain('data-probe="mds"');
  });

  test("renderNodeSpecCardHtml renders CPU, RAM, multi-GPU, Slurm, disk, and idle specs", () => {
    const snap = mkSnapshot();
    snap.local.cpu_model = "AMD Ryzen 9 7950X";
    const gpu8 = Array.from({ length: 8 }, (_, idx) => ({
      index: idx,
      name: "NVIDIA GeForce RTX 3090",
      util_pct: 70 + idx,
      mem_util_pct: 60,
      mem_used_mib: 18000,
      mem_total_mib: 24576,
      temp_c: 66,
      power_w: 240,
      power_limit_w: 350,
      fan_pct: 50,
      processes: [],
    }));
    snap.nodes = [
      mkRemote({
        alias: "gpu8",
        hostname: "gpu8.lab",
        cpu_model: "AMD EPYC 7763",
        cpu_count: 64,
        gpus: gpu8,
        storage: snap.local.storage,
      }),
      mkRemote({
        alias: "cold-box",
        status: "idle",
        error: null,
        gpus: [],
      }),
    ];

    const localCard = renderNodeSpecCardHtml(snap, "local");
    expect(localCard).toContain("AMD Ryzen 9 7950X");
    expect(localCard).toContain("RAM");
    expect(localCard).toContain("RTX 4090");
    expect(localCard).toContain("DISK");

    const gpu8Card = renderNodeSpecCardHtml(snap, "gpu8");
    expect(gpu8Card).toContain("AMD EPYC 7763 (64c)");
    expect(gpu8Card).toContain("8× RTX 3090");
    expect(gpu8Card).toContain("ns-gpu-grid");
    expect(gpu8Card).toContain("#7 77%");

    const idleCard = renderNodeSpecCardHtml(snap, "cold-box");
    expect(idleCard).toContain("IDLE");
    expect(idleCard).toContain("Not probed yet");
  });
});
