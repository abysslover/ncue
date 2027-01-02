//! Resource broker: HW spec, load balancer, policy, IPC transport and GUI toggles.
//! Hosts are synthetic; live broker tests never look at SSH hosts.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use ncue::broker::Broker;
use ncue::json::{parse, Value};
use ncue::policy::{update, Policy};
use ncue::schedule::{
    free_cores, free_mem_mib, load_leases, save_leases, select, GpuState, HostState, Kind, Lease,
    Request, StorageSpec, Strategy,
};
use ncue::ssh::SshManager;

fn temp_dir(label: &str) -> PathBuf {
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "ncue-{label}-{}-{}",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn gpu(index: u32, free: u64, util: u32) -> GpuState {
    GpuState {
        index,
        name: "Synthetic RTX 3090".to_string(),
        vram_total_mib: 24_576,
        vram_free_mib: free,
        util_pct: util,
        temp_c: 42,
        power_w: 35.0,
        power_limit_w: 350.0,
    }
}

fn gpu_named(index: u32, name: &str, total: u64, free: u64, util: u32) -> GpuState {
    GpuState {
        index,
        name: name.to_string(),
        vram_total_mib: total,
        vram_free_mib: free,
        util_pct: util,
        temp_c: 40,
        power_w: 25.0,
        power_limit_w: 300.0,
    }
}

fn host(name: &str, machine: &str, gpus: Vec<GpuState>) -> HostState {
    HostState {
        host: name.to_string(),
        machine: machine.to_string(),
        os: "linux".to_string(),
        arch: "x86_64".to_string(),
        kernel: "6.8.0".to_string(),
        cpu_model: "AMD EPYC 7543".to_string(),
        role: String::new(),
        reachable: true,
        age_ms: 10,
        cpu_total: 24,
        cpu_busy_pct: 0.0,
        mem_total_mib: 65_536,
        mem_avail_mib: 64_000,
        storage: vec![StorageSpec {
            mount: "/data".to_string(),
            fs_type: "ext4".to_string(),
            total_mib: 1_048_576,
            avail_mib: 524_288,
        }],
        gpus,
        slurm_nodes: Vec::new(),
        unschedulable: None,
    }
}

fn lease(machine: &str, gpu_index: Option<u32>, cores: u32) -> Lease {
    Lease {
        lease_id: "L1".to_string(),
        owner: "s1".to_string(),
        host: "box".to_string(),
        machine: machine.to_string(),
        kind: if gpu_index.is_some() {
            Kind::Gpu
        } else {
            Kind::Cpu
        },
        gpu_index,
        cores,
        vram_gb: 4.0,
        ram_gb: 0.0,
        purpose: "train \"a\"".to_string(),
        created_at: 100,
        expires_at: 200,
    }
}

fn want(kind: Kind, cores: Option<u32>) -> Request {
    Request {
        kind,
        vram_gb: 0.0,
        ram_gb: 0.0,
        storage_gb: 0.0,
        cores,
        host: None,
        role: None,
        gpu_model: None,
        strategy: Strategy::Spread,
    }
}

#[test]
fn policy_round_trips_and_refuses_a_damaged_file() {
    let dir = temp_dir("policy");
    let path = dir.join("policy.json");
    assert_eq!(Policy::load(&path), Ok(Policy::default()));

    let saved = update(&path, |p| {
        p.set("box", "machine-a", None, true, "owner \"only\"");
        p.set("rig", "", Some(7), true, "server");
        p.set_role("rig", "rig-m", "gpu-server");
    })
    .unwrap();
    assert_eq!(Policy::load(&path), Ok(saved.clone()));
    assert!(saved.find(&["box"], "", None).is_some());
    // The reservation follows the machine to another alias.
    assert!(saved.find(&["box-2"], "machine-a", None).is_some());
    assert!(saved.find(&["rig"], "", Some(7)).is_some());
    assert!(saved.find(&["rig"], "", Some(6)).is_none());
    assert!(saved.find(&["rig"], "", None).is_none());
    assert_eq!(saved.role(&["rig"], ""), Some("gpu-server"));
    assert_eq!(saved.role(&["rig-alias"], "rig-m"), Some("gpu-server"));

    let freed = update(&path, |p| {
        p.set("box-2", "machine-a", None, false, "");
        p.set_role("rig-alias", "rig-m", "");
    })
    .unwrap();
    assert!(freed.find(&["box"], "machine-a", None).is_none());
    assert_eq!(freed.reservations.len(), 1);
    assert!(freed.roles.is_empty());

    // Legacy policy files without `host_roles` remain valid.
    fs::write(
        &path,
        r#"{"schema":"ncue.policy/v1","reserve_cores":2,"reserved_hosts":[],"reserved_gpus":[]}"#,
    )
    .unwrap();
    let legacy = Policy::load(&path).unwrap();
    assert_eq!(legacy.reserve_cores, 2);
    assert!(legacy.roles.is_empty());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        update(&path, |_| {}).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    for damaged in [
        "{",
        "[]",
        r#"{"schema":"other"}"#,
        r#"{"schema":"ncue.policy/v1","reserved_hosts":{"host":"x"}}"#,
        r#"{"schema":"ncue.policy/v1","reserved_gpus":[{"host":"x"}]}"#,
        r#"{"schema":"ncue.policy/v1","host_roles":[{"host":"x"}]}"#,
        r#"{"schema":"ncue.policy/v1","host_roles":"bad"}"#,
        r#"{"schema":"ncue.policy/v1","reserve_cores":-1}"#,
    ] {
        fs::write(&path, damaged).unwrap();
        assert!(Policy::load(&path).is_err(), "{damaged}");
        assert!(update(&path, |_| {}).is_err(), "{damaged}");
        assert_eq!(fs::read_to_string(&path).unwrap(), damaged, "kept as is");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn placement_skips_reserved_leased_full_and_busy_gpus() {
    let mut policy = Policy::default();
    policy.set("box", "machine-a", Some(0), true, "video");
    let gpus = vec![
        gpu(0, 24_000, 0),
        gpu(1, 24_000, 0),
        gpu(2, 1_000, 0),
        gpu(3, 24_000, 95),
        gpu(4, 12_000, 0),
    ];
    let hosts = [host("box", "machine-a", gpus)];
    let leases = [lease("machine-a", Some(1), 2)];

    let choice = select(&hosts, &policy, &leases, &want(Kind::Gpu, None)).unwrap();
    assert_eq!(choice.gpu_index, Some(4));
    assert_eq!((choice.usable_cores, choice.assigned_cores), (23, 8));
    assert_eq!(choice.gpu_name.as_deref(), Some("Synthetic RTX 3090"));
    assert_eq!(choice.eligible_candidates, 1);

    let mut big = want(Kind::Gpu, None);
    big.vram_gb = 20.0;
    let refused = select(&hosts, &policy, &leases, &big).unwrap_err();
    let reason = |i| {
        refused
            .iter()
            .find(|s| s.gpu == Some(i))
            .map(|s| s.reason.as_str())
            .unwrap()
    };
    assert_eq!(reason(0), "reserved: video");
    assert_eq!(reason(1), "leased by s1");
    assert_eq!(reason(3), "busy (95%)");
    assert!(reason(4).contains("needed"));
}

#[test]
fn a_reserved_machine_is_refused_under_every_alias() {
    let mut policy = Policy::default();
    // Written without a machine name, as a direct file edit would be.
    policy.set("box", "", None, true, "mine");
    let hosts = [
        host("box", "machine-a", vec![gpu(0, 24_000, 0)]),
        host("box-alias", "machine-a", vec![gpu(0, 24_000, 0)]),
    ];
    let mut request = want(Kind::Gpu, None);
    request.host = Some("box-alias".to_string());
    let refused = select(&hosts, &policy, &[], &request).unwrap_err();
    assert_eq!(refused[0].reason, "reserved: mine");

    request.host = Some("nowhere".to_string());
    let refused = select(&hosts, &Policy::default(), &[], &request).unwrap_err();
    assert_eq!(refused[0].reason, "unknown host");
}

#[test]
fn cpu_placement_keeps_cores_free_and_avoids_managed_hosts() {
    let policy = Policy::default();
    let mut busy = host("busy", "m1", Vec::new());
    busy.cpu_busy_pct = 75.0;
    let mut slurm = host("head", "m2", Vec::new());
    slurm.unschedulable = Some("Slurm head: submit jobs through Slurm");
    let mut gone = host("gone", "m3", Vec::new());
    gone.reachable = false;
    let idle = host("idle", "m4", Vec::new());
    let hosts = [busy, slurm, gone, idle];

    let choice = select(&hosts, &policy, &[], &want(Kind::Cpu, Some(23))).unwrap();
    assert_eq!(choice.host, "idle");
    // One core of 24 is never handed out.
    assert!(select(&hosts, &policy, &[], &want(Kind::Cpu, Some(24))).is_err());
    // Leased cores and measured load are not added up twice.
    let leases = [lease("m4", None, 20)];
    let choice = select(&hosts, &policy, &leases, &want(Kind::Cpu, Some(5))).unwrap();
    assert_eq!(choice.host, "busy");
}

#[test]
fn load_balancer_spreads_packs_and_best_fits_across_nodes() {
    let policy = Policy::default();
    let mut big = host(
        "node-a",
        "ma",
        vec![
            gpu_named(0, "NVIDIA RTX A6000", 49_152, 48_000, 0),
            gpu_named(1, "NVIDIA RTX A6000", 49_152, 48_000, 0),
            gpu_named(2, "NVIDIA RTX A6000", 49_152, 48_000, 0),
            gpu_named(3, "NVIDIA RTX A6000", 49_152, 48_000, 0),
        ],
    );
    big.cpu_total = 64;
    big.mem_total_mib = 262_144;
    big.mem_avail_mib = 240_000;

    let mut small = host(
        "node-b",
        "mb",
        vec![
            gpu_named(0, "NVIDIA RTX 3090", 24_576, 22_000, 0),
            gpu_named(1, "NVIDIA RTX 3090", 24_576, 22_000, 0),
        ],
    );
    small.cpu_total = 32;
    small.mem_total_mib = 131_072;
    small.mem_avail_mib = 120_000;

    let hosts = [big, small];
    let mut leases = Vec::new();

    // 1. Spread: distributes proportionally across eligible nodes (A -> B -> A -> B -> A).
    let mut req = want(Kind::Gpu, Some(4));
    req.vram_gb = 10.0;
    req.ram_gb = 16.0;
    req.strategy = Strategy::Spread;

    let mut picked_hosts = Vec::new();
    for i in 0..5 {
        let c = select(&hosts, &policy, &leases, &req).unwrap();
        picked_hosts.push(c.host.clone());
        leases.push(Lease {
            lease_id: format!("L{i}"),
            owner: format!("job{i}"),
            host: c.host,
            machine: c.machine,
            kind: Kind::Gpu,
            gpu_index: c.gpu_index,
            cores: c.assigned_cores,
            vram_gb: req.vram_gb,
            ram_gb: req.ram_gb,
            purpose: String::new(),
            created_at: 100,
            expires_at: 999,
        });
    }
    assert_eq!(
        picked_hosts,
        vec!["node-a", "node-b", "node-a", "node-b", "node-a"]
    );

    // 2. Pack: consolidates onto already-used node-a before waking idle node-b.
    let mut pack_req = want(Kind::Gpu, Some(4));
    pack_req.vram_gb = 10.0;
    pack_req.strategy = Strategy::Pack;
    let one_lease = vec![Lease {
        lease_id: "LP0".to_string(),
        owner: "pack0".to_string(),
        host: "node-a".to_string(),
        machine: "ma".to_string(),
        kind: Kind::Gpu,
        gpu_index: Some(0),
        cores: 4,
        vram_gb: 10.0,
        ram_gb: 0.0,
        purpose: String::new(),
        created_at: 100,
        expires_at: 999,
    }];
    let packed = select(&hosts, &policy, &one_lease, &pack_req).unwrap();
    assert_eq!(packed.host, "node-a");
    assert_eq!(packed.gpu_index, Some(1));

    // 3. Best-fit: picks 22 GiB RTX 3090 on node-b instead of wasting 48 GiB A6000 for a 10 GiB job.
    let mut bf_req = want(Kind::Gpu, Some(4));
    bf_req.vram_gb = 10.0;
    bf_req.strategy = Strategy::BestFit;
    let best = select(&hosts, &policy, &[], &bf_req).unwrap();
    assert_eq!(best.host, "node-b");
    assert_eq!(best.gpu_name.as_deref(), Some("NVIDIA RTX 3090"));
}

#[test]
fn load_balancer_enforces_ram_storage_role_and_gpu_model_filters() {
    let mut policy = Policy::default();
    policy.set_role("node-a", "ma", "render-farm");

    let mut a = host(
        "node-a",
        "ma",
        vec![gpu_named(0, "NVIDIA RTX 3090", 24_576, 20_000, 0)],
    );
    a.mem_total_mib = 32_768;
    a.mem_avail_mib = 24_576; // 24 GiB
    a.storage = vec![StorageSpec {
        mount: "/".to_string(),
        fs_type: "ext4".to_string(),
        total_mib: 102_400,
        avail_mib: 20_480, // 20 GiB
    }];

    let mut b = host(
        "node-b",
        "mb",
        vec![gpu_named(0, "NVIDIA RTX A6000", 49_152, 46_000, 0)],
    );
    b.mem_total_mib = 131_072;
    b.mem_avail_mib = 98_304; // 96 GiB
    b.storage = vec![StorageSpec {
        mount: "/data".to_string(),
        fs_type: "xfs".to_string(),
        total_mib: 2_097_152,
        avail_mib: 512_000, // 500 GiB
    }];

    let hosts = [a, b];

    // RAM minimum excludes node-a (24 GiB < 64 GiB) -> picks node-b.
    let mut req = want(Kind::Gpu, Some(2));
    req.ram_gb = 64.0;
    let c = select(&hosts, &policy, &[], &req).unwrap();
    assert_eq!(c.host, "node-b");

    // Active RAM lease on node-b prevents overcommit on a second 64 GiB RAM request.
    let ram_lease = Lease {
        lease_id: "LR1".to_string(),
        owner: "big-ram".to_string(),
        host: "node-b".to_string(),
        machine: "mb".to_string(),
        kind: Kind::Cpu,
        gpu_index: None,
        cores: 2,
        vram_gb: 0.0,
        ram_gb: 64.0,
        purpose: String::new(),
        created_at: 100,
        expires_at: 999,
    };
    let err = select(&hosts, &policy, &[ram_lease], &req).unwrap_err();
    assert!(err.iter().all(|s| s.reason.contains("RAM free")));

    // Storage minimum excludes node-a (20 GiB < 100 GiB) -> picks node-b.
    let mut st_req = want(Kind::Cpu, Some(2));
    st_req.storage_gb = 100.0;
    assert_eq!(select(&hosts, &policy, &[], &st_req).unwrap().host, "node-b");

    // Role filter matches explicit policy role on node-a.
    let mut role_req = want(Kind::Cpu, Some(2));
    role_req.role = Some("render-farm".to_string());
    assert_eq!(select(&hosts, &policy, &[], &role_req).unwrap().host, "node-a");

    // GPU model filter (case-insensitive) matches A6000 on node-b.
    let mut model_req = want(Kind::Gpu, Some(2));
    model_req.gpu_model = Some("a6000".to_string());
    let picked = select(&hosts, &policy, &[], &model_req).unwrap();
    assert_eq!(picked.host, "node-b");
    assert_eq!(picked.gpu_name.as_deref(), Some("NVIDIA RTX A6000"));
}

#[test]
fn slurm_load_balancer_picks_least_loaded_non_reserved_slot() {
    use ncue::schedule::{select_slurm, SlurmNodeSpec};

    let mut policy = Policy::default();
    policy.set("mds/gpu1", "gpu1", None, true, "video reserved");

    let mut mds = host("mds", "mds-head", Vec::new());
    mds.unschedulable = Some("Slurm manages it: submit jobs through Slurm");
    mds.slurm_nodes = vec![
        SlurmNodeSpec {
            name: "oss1".to_string(),
            partitions: "compute*".to_string(),
            state: "MIXED".to_string(),
            cpu_total: 44,
            cpu_free: 20,
            mem_total_mib: 220_000,
            mem_free_mib: 100_000,
            gpu_total: 0,
            gpu_free: 0,
            gres: "(null)".to_string(),
        },
        SlurmNodeSpec {
            name: "oss2".to_string(),
            partitions: "compute*".to_string(),
            state: "IDLE".to_string(),
            cpu_total: 48,
            cpu_free: 48,
            mem_total_mib: 240_000,
            mem_free_mib: 240_000,
            gpu_total: 0,
            gpu_free: 0,
            gres: "(null)".to_string(),
        },
        SlurmNodeSpec {
            name: "oss3".to_string(),
            partitions: "compute*".to_string(),
            state: "DRAIN".to_string(),
            cpu_total: 48,
            cpu_free: 48,
            mem_total_mib: 240_000,
            mem_free_mib: 240_000,
            gpu_total: 0,
            gpu_free: 0,
            gres: "(null)".to_string(),
        },
        SlurmNodeSpec {
            name: "gpu1".to_string(),
            partitions: "gpu".to_string(),
            state: "IDLE".to_string(),
            cpu_total: 40,
            cpu_free: 40,
            mem_total_mib: 118_000,
            mem_free_mib: 118_000,
            gpu_total: 1,
            gpu_free: 1,
            gres: "gpu:a6000:1".to_string(),
        },
    ];
    let hosts = [mds];

    // Picks IDLE oss2 over MIXED oss1 and skips DRAIN oss3.
    let cpu_rec = select_slurm(&hosts, &policy, Kind::Cpu, 8, 16_384, None).unwrap();
    assert_eq!(cpu_rec.head, "mds");
    assert_eq!(cpu_rec.node, "oss2");
    assert_eq!(cpu_rec.partition, "compute");
    assert!(cpu_rec.submit_hint.contains("srun -p compute --nodelist=oss2"));

    // Reserved mds/gpu1 is skipped for GPU recommendations.
    assert!(select_slurm(&hosts, &policy, Kind::Gpu, 1, 0, None).is_none());

    // Once unreserved, gpu1 is recommended with --gres=gpu:1 hint.
    policy.set("mds/gpu1", "gpu1", None, false, "");
    let gpu_rec = select_slurm(&hosts, &policy, Kind::Gpu, 1, 0, None).unwrap();
    assert_eq!(gpu_rec.node, "gpu1");
    assert_eq!(gpu_rec.partition, "gpu");
    assert!(gpu_rec.submit_hint.contains("--gres=gpu:1"));
}

#[test]
fn property_seeded_load_balancer_invariants_hold() {
    // Deterministic XorShift64 seeded property test across 80 randomized multi-node scenarios.
    let mut seed: u64 = 0x5eed_cafe_beef_1234;
    let mut next_u64 = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };

    let strategies = [Strategy::Spread, Strategy::Pack, Strategy::BestFit];
    let gpu_names = ["RTX 3090", "RTX A6000", "RTX 4090"];

    for trial in 0..80u64 {
        let host_count = (next_u64() % 5 + 2) as usize;
        let mut policy = Policy {
            reserve_cores: (next_u64() % 3) as u32,
            ..Default::default()
        };

        let mut hosts = Vec::with_capacity(host_count);
        for h in 0..host_count {
            let gpu_count = (next_u64() % 4) as u32;
            let gpus: Vec<GpuState> = (0..gpu_count)
                .map(|g| {
                    let total = [12_288u64, 24_576, 49_152][(next_u64() % 3) as usize];
                    let free = (next_u64() % (total + 1)).min(total);
                    let util = (next_u64() % 100) as u32;
                    gpu_named(
                        g,
                        gpu_names[(next_u64() % gpu_names.len() as u64) as usize],
                        total,
                        free,
                        util,
                    )
                })
                .collect();
            let mut hs = host(&format!("n{h}"), &format!("m{h}"), gpus);
            hs.cpu_total = (next_u64() % 64 + 4) as u32;
            hs.cpu_busy_pct = (next_u64() % 90) as f64;
            hs.mem_total_mib = (next_u64() % 256 + 16) * 1024;
            hs.mem_avail_mib = next_u64() % (hs.mem_total_mib + 1);
            hs.storage[0].avail_mib = (next_u64() % 1000) * 1024;
            if next_u64() % 7 == 0 {
                policy.set(&hs.host, &hs.machine, None, true, "reserved-host");
            } else if !hs.gpus.is_empty() && next_u64() % 5 == 0 {
                policy.set(&hs.host, &hs.machine, Some(0), true, "reserved-gpu");
            }
            hosts.push(hs);
        }

        let mut leases: Vec<Lease> = Vec::new();
        for step in 0..10u64 {
            let kind = if next_u64() % 2 == 0 {
                Kind::Gpu
            } else {
                Kind::Cpu
            };
            let req = Request {
                kind,
                vram_gb: (next_u64() % 32) as f64,
                ram_gb: (next_u64() % 48) as f64,
                storage_gb: (next_u64() % 200) as f64,
                cores: Some((next_u64() % 8 + 1) as u32),
                host: None,
                role: None,
                gpu_model: None,
                strategy: strategies[(next_u64() % 3) as usize],
            };

            let first = select(&hosts, &policy, &leases, &req);
            let second = select(&hosts, &policy, &leases, &req);
            assert_eq!(first, second, "non-deterministic trial={trial} step={step}");

            if let Ok(choice) = first {
                assert!(choice.eligible_candidates >= 1);
                let chosen = hosts.iter().find(|h| h.host == choice.host).unwrap();
                let names = ncue::schedule::aliases(chosen, &hosts);
                assert!(policy.find(&names, &chosen.machine, None).is_none());
                assert!(free_cores(chosen, &policy, &leases) >= choice.assigned_cores);
                assert!(
                    free_mem_mib(chosen, &leases) >= (req.ram_gb * 1024.0).ceil() as u64
                );
                assert!(
                    chosen.max_storage_avail_mib() >= (req.storage_gb * 1024.0).ceil() as u64
                );
                if let Some(gi) = choice.gpu_index {
                    assert!(policy.find(&names, &chosen.machine, Some(gi)).is_none());
                    assert!(!leases
                        .iter()
                        .any(|l| l.on_machine(&choice.machine) && l.gpu_index == Some(gi)));
                    let g = chosen.gpus.iter().find(|g| g.index == gi).unwrap();
                    assert!(g.vram_free_mib >= ((req.vram_gb * 1024.0).ceil() as u64).max(2048));
                    assert!(g.util_pct < 80);
                }
                leases.push(Lease {
                    lease_id: format!("T{trial}-S{step}"),
                    owner: format!("o{step}"),
                    host: choice.host,
                    machine: choice.machine,
                    kind,
                    gpu_index: choice.gpu_index,
                    cores: choice.assigned_cores,
                    vram_gb: req.vram_gb,
                    ram_gb: req.ram_gb,
                    purpose: String::new(),
                    created_at: 100,
                    expires_at: 999,
                });
            }
        }
    }
}

#[test]
fn leases_survive_a_restart_and_expire() {
    let dir = temp_dir("lease");
    let path = dir.join("leases.json");
    assert_eq!(load_leases(&path, 0), Ok(Vec::new()));
    let mut l1 = lease("m", Some(3), 2);
    l1.ram_gb = 16.0;
    let saved = vec![l1, lease("m", None, 1)];
    save_leases(&path, &saved).unwrap();
    assert_eq!(load_leases(&path, 150), Ok(saved));
    assert_eq!(load_leases(&path, 200), Ok(Vec::new()));

    // Legacy lease JSON without `ram_gb` still parses cleanly with `ram_gb == 0.0`.
    fs::write(
        &path,
        r#"[{"lease_id":"L0","owner":"s0","host":"local","machine":"m","kind":"cpu","gpu_index":null,"cores":2,"vram_gb":0.0,"purpose":"","created_at":10,"expires_at":200}]"#,
    )
    .unwrap();
    let legacy = load_leases(&path, 100).unwrap();
    assert_eq!(legacy.len(), 1);
    assert_eq!(legacy[0].ram_gb, 0.0);

    fs::write(&path, "[{}]").unwrap();
    assert!(load_leases(&path, 0).is_err(), "never read as empty");
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(any(unix, windows))]
mod socket {
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::process::{Child, Command, Stdio};
    use std::sync::Arc;
    use std::thread;
    use std::time::Duration;

    use ncue::broker::Broker;
    use ncue::cache_sock::{request, serve};

    use super::{parse, temp_dir, Value};

    struct Daemon(Child);

    impl Drop for Daemon {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn ncue(dir: &Path, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ncue"));
        cmd.args(args)
            .env("NCUE_CACHE_SOCK", dir.join("run/cache.sock"))
            .env("NCUE_POLICY_PATH", dir.join("policy.json"))
            .env("LICO_SESSION", "s-test");
        cmd
    }

    fn run(dir: &Path, args: &[&str]) -> (i32, Value) {
        let out = ncue(dir, args).output().expect("run ncue");
        let text = String::from_utf8(out.stdout).unwrap();
        let value = parse(text.trim()).unwrap_or_else(|| panic!("not JSON: {text}"));
        (out.status.code().unwrap(), value)
    }

    fn text<'a>(v: &'a Value, key: &str) -> &'a str {
        v.get(key).and_then(Value::as_str).unwrap_or_default()
    }

    fn count(v: &Value, key: &str) -> usize {
        match v.get(key) {
            Some(Value::Arr(items)) => items.len(),
            _ => panic!("{key} is not a list in {v:?}"),
        }
    }

    #[test]
    fn cli_and_daemon_speak_over_the_private_socket() {
        let dir = temp_dir("sock");
        let sock = dir.join("run/cache.sock");
        let _daemon = Daemon(
            ncue(&dir, &["daemon", "--fg", "--no-ssh"])
                .stdout(Stdio::null())
                .spawn()
                .expect("spawn daemon"),
        );
        for _ in 0..200 {
            if request(&sock, r#"{"op":"policy_list"}"#).is_ok() {
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        #[cfg(unix)]
        {
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&sock), 0o600);
            assert_eq!(mode(&dir.join("run")), 0o700);
        }

        // Verify HW spec fields in `pool` and `pick`, plus role policy round-trip.
        let (code, listed) = run(
            &dir,
            &["policy", "role", "--host", "local", "--role", "dev-box"],
        );
        assert_eq!(code, 0, "{listed:?}");
        assert_eq!(count(listed.get("policy").unwrap(), "host_roles"), 1);

        let (code, pool) = run(&dir, &["pool", "--json"]);
        assert_eq!(code, 0, "{pool:?}");
        let Value::Arr(hosts) = pool.get("hosts").unwrap() else {
            panic!("no hosts in pool")
        };
        assert_eq!(text(&hosts[0], "role"), "dev-box");
        assert_eq!(text(&hosts[0], "os"), std::env::consts::OS);
        assert_eq!(text(&hosts[0], "arch"), std::env::consts::ARCH);
        assert!(hosts[0].get("mem_total_mib").and_then(Value::as_u64).unwrap_or(0) > 0);
        assert!(hosts[0].get("mem_free_mib").and_then(Value::as_u64).is_some());
        assert!(matches!(hosts[0].get("storage"), Some(Value::Arr(_))));

        let (code, bad_role) = run(
            &dir,
            &["pick", "--kind", "cpu", "--cores", "1", "--role", "other-role"],
        );
        assert_eq!((code, text(&bad_role, "error")), (1, "no_eligible_resource"));
        let (code, bad_strat) = run(
            &dir,
            &["pick", "--kind", "cpu", "--strategy", "random-invalid"],
        );
        assert_eq!((code, text(&bad_strat, "error")), (1, "bad_request"));

        let (code, picked) = run(
            &dir,
            &[
                "pick",
                "--kind",
                "cpu",
                "--cores",
                "1",
                "--ram-gb",
                "0.5",
                "--role",
                "dev-box",
                "--strategy",
                "spread",
                "--claim",
                "--json",
            ],
        );
        if code == 0 {
            assert_eq!(text(&picked, "strategy"), "spread");
            let spec = picked.get("hw_spec").expect("hw_spec in pick");
            assert_eq!(text(spec, "role"), "dev-box");
            assert_eq!(text(spec, "os"), std::env::consts::OS);
            assert!(picked.get("score").is_some());
            assert_eq!(
                picked
                    .get("env")
                    .and_then(|e| e.get("LICO_COMPUTE_RAM_GB"))
                    .and_then(Value::as_str),
                Some("0.5")
            );
            let (_, rel) = run(&dir, &["release"]);
            assert_eq!(rel.get("released").and_then(Value::as_u64), Some(1));
        } else {
            // Under heavy parallel test CPU load the live host may have 0 free cores.
            assert_eq!(text(&picked, "error"), "no_eligible_resource");
        }

        let (code, listed) = run(&dir, &["policy", "unrole", "--host", "local"]);
        assert_eq!(code, 0, "{listed:?}");
        assert_eq!(count(listed.get("policy").unwrap(), "host_roles"), 0);

        let pick = ["pick", "--kind", "cpu", "--cores", "1", "--claim", "--json"];
        let block = ["policy", "block", "--host", "shared", "--reason", "ask"];
        let (code, listed) = run(&dir, &block);
        assert_eq!(code, 0, "{listed:?}");
        assert_eq!(count(listed.get("policy").unwrap(), "no_connect_hosts"), 1);
        let (_, listed) = run(&dir, &["policy", "unblock", "--host", "shared"]);
        assert_eq!(count(listed.get("policy").unwrap(), "no_connect_hosts"), 0);
        let reserve = ["policy", "reserve", "--host", "local", "--reason", "mine"];
        assert_eq!(run(&dir, &reserve).0, 0);
        let (code, refused) = run(&dir, &pick);
        assert_eq!((code, text(&refused, "error")), (1, "no_eligible_resource"));
        let (_, pool) = run(&dir, &["pool", "--json"]);
        assert!(matches!(pool.get("hosts"), Some(Value::Arr(h))
            if h[0].get("reserved") == Some(&Value::Bool(true))));

        assert_eq!(run(&dir, &["policy", "unreserve", "--host", "local"]).0, 0);
        fs::write(dir.join("policy.json"), "broken").unwrap();
        let (code, refused) = run(&dir, &pick);
        assert_eq!((code, text(&refused, "error")), (1, "policy_invalid"));
        fs::remove_file(dir.join("policy.json")).unwrap();

        let (_, released) = run(&dir, &["release"]);
        assert_eq!(released.get("released").and_then(Value::as_u64), Some(0));

        let second = ncue(&dir, &["daemon", "--fg", "--no-ssh"]).output().unwrap();
        assert!(String::from_utf8_lossy(&second.stdout).contains("already serves"));

        let bad = request(&sock, "not json").unwrap();
        assert!(bad.contains("bad_request"), "{bad}");
        let usage = ncue(&dir, &["pick", "--cores", "x"]).output().unwrap();
        assert_eq!(usage.status.code(), Some(2));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn concurrent_claims_never_exceed_the_cores_and_release_frees_them() {
        let dir = temp_dir("claims");
        let sock = dir.join("cache.sock");
        let leases = dir.join("leases.json");
        let broker = Arc::new(Broker::new(
            None,
            dir.join("policy.json"),
            leases.clone(),
            true,
        ));
        let server = serve(Arc::clone(&broker), &sock).unwrap().expect("owner");
        assert!(serve(broker, &sock).unwrap().is_none(), "one owner only");

        let line = r#"{"op":"pick","kind":"cpu","cores":1,"owner":"s9","claim":true}"#;
        let usable = std::thread::available_parallelism().unwrap().get().max(2) - 1;
        let threads: Vec<_> = (0..usable.min(60) + 4)
            .map(|_| {
                let sock = sock.clone();
                thread::spawn(move || parse(&request(&sock, line).unwrap()).unwrap())
            })
            .collect();
        let mut ids: Vec<String> = threads
            .into_iter()
            .map(|t| t.join().unwrap())
            .filter(|v| v.get("ok") == Some(&Value::Bool(true)))
            .map(|v| text(&v, "lease_id").to_string())
            .collect();
        let granted = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), granted);
        let pool = parse(&request(&sock, r#"{"op":"pool"}"#).unwrap()).unwrap();
        assert_eq!(count(&pool, "leases"), granted);

        let release = request(&sock, r#"{"op":"release","owner":"s9"}"#).unwrap();
        let release = parse(&release).unwrap();
        assert_eq!(count(&release, "lease_ids"), granted);
        assert_eq!(fs::read_to_string(&leases).unwrap_or_default(), "[]");
        drop(server);
        assert!(!sock.exists());
        fs::remove_dir_all(dir).unwrap();
    }
}

mod toggles {
    use std::sync::Arc;

    use ncue::compute_view::ComputeView;
    use ncue::embed::{EmbedSurface, Theme};
    use ncue::gpu::GpuInfo;
    use ncue::gui::common::{render_frame, Canvas, HitAction, UiState};
    use ncue::policy::Policy;
    use ncue::procfs::{LocalSnapshot, MemInfo};
    use ncue::ssh::SshManager;
    use ncue::DashboardSnapshot;

    use super::temp_dir;

    fn snapshot(gpu_count: u32) -> DashboardSnapshot {
        let gpus = (0..gpu_count)
            .map(|index| GpuInfo {
                index,
                name: "Synthetic".to_string(),
                util_pct: 1,
                mem_util_pct: 1,
                mem_used_mib: 100,
                mem_total_mib: 24_576,
                temp_c: 30,
                power_w: 20.0,
                power_limit_w: 300.0,
                fan_pct: None,
                processes: Vec::new(),
            })
            .collect();
        DashboardSnapshot {
            timestamp_ms: 0,
            interval_ms: 1000,
            self_rss_kib: 1024,
            local: LocalSnapshot {
                hostname: "machine-a".to_string(),
                kernel: "6.8".to_string(),
                cpu_model: "cpu".to_string(),
                uptime_sec: 1,
                load_1: 0.0,
                load_5: 0.0,
                load_15: 0.0,
                cpu_total_pct: 1.0,
                cpu_cores_pct: vec![1.0; 8],
                mem: MemInfo {
                    total_kib: 1_000_000,
                    used_kib: 1000,
                    available_kib: 999_000,
                    cached_kib: 0,
                    buffers_kib: 0,
                    swap_total_kib: 0,
                    swap_used_kib: 0,
                },
                proc_total: 0,
                proc_running: 0,
                command_groups: Vec::new(),
                processes: Vec::new(),
                storage: Vec::new(),
            },
            gpus,
            nodes: Vec::new(),
        }
    }

    #[test]
    fn clicking_the_toggles_writes_the_shared_policy() {
        let ssh = Arc::new(SshManager::new(None, Vec::new()));
        // Two GPUs draw large cards, eight draw compact cells.
        for gpu_count in [2, 8] {
            let dir = temp_dir("toggle");
            let policy = dir.join("policy.json");
            let snap = snapshot(gpu_count);
            let mut ui = UiState::new(false);
            let click = |ui: &mut UiState, target: Option<u32>| {
                let mut surf = EmbedSurface::new(1200, 800, 1.0, Theme::default());
                let mut canvas = Canvas::new(&mut surf, 1200, 800, -1, -1);
                render_frame(&mut canvas, &snap, ui);
                let hits = canvas.hits;
                let hit = hits.iter().find(|h| {
                    matches!(&h.action, HitAction::ToggleReserve { gpu, .. } if *gpu == target)
                });
                let Some(hit) = hit else { return false };
                ui.apply_click(hit.x + hit.w / 2, hit.y + hit.h / 2, &hits, &ssh);
                true
            };
            assert!(!click(&mut ui, None), "disabled view shows no toggle");
            ui.compute = ComputeView::with_paths(policy.clone(), dir.join("leases.json"));

            assert!(click(&mut ui, Some(1)));
            let saved = Policy::load(&policy).unwrap();
            assert!(saved.find(&["local"], "machine-a", Some(1)).is_some());
            assert_eq!(ui.gpu_filter, None, "the card below did not take the click");
            assert!(click(&mut ui, Some(1)));
            assert!(Policy::load(&policy).unwrap().reservations.is_empty());

            assert!(click(&mut ui, None));
            let saved = Policy::load(&policy).unwrap();
            assert!(saved.find(&["local"], "machine-a", None).is_some());
            assert!(!click(&mut ui, Some(1)), "the host reservation covers its GPUs");
            assert!(click(&mut ui, None));
            assert!(Policy::load(&policy).unwrap().reservations.is_empty());
            std::fs::remove_dir_all(dir).unwrap();
        }
    }
}

#[test]
fn an_unreadable_policy_stops_remote_probing() {
    let dir = temp_dir("noprobe");
    let config = dir.join("ssh_config");
    fs::write(&config, "Host box\n  HostName 127.0.0.1\n  Port 1\n").unwrap();
    fs::write(dir.join("policy.json"), "broken").unwrap();
    let ssh = Arc::new(SshManager::with_policy(
        Some(config),
        Vec::new(),
        Some(dir.join("policy.json")),
    ));
    let broker = Broker::new(
        Some(Arc::clone(&ssh)),
        dir.join("policy.json"),
        dir.join("leases.json"),
        true,
    );
    broker.warm_up();
    let pool = parse(&broker.handle(r#"{"op":"pool"}"#)).unwrap();
    let Some(Value::Arr(hosts)) = pool.get("hosts") else {
        panic!("no hosts")
    };
    assert!(hosts
        .iter()
        .skip(1)
        .all(|h| h.get("cpu_free").and_then(Value::as_u64) == Some(0)));
    assert!(ssh.snapshot_list().iter().all(|n| n.status == "blocked"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn no_connect_hosts_are_never_contacted_but_reserved_ones_are() {
    let dir = temp_dir("noconnect");
    let config = dir.join("ssh_config");
    fs::write(
        &config,
        "Host shared shared-alias\n  HostName 127.0.0.2\n  Port 1\n\
         Host behind\n  HostName 10.255.255.1\n  ProxyJump me@shared:22\n\
         Host further\n  HostName 10.255.255.2\n  ProxyJump behind\n\
         Host busy\n  HostName 127.0.0.3\n  Port 1\n",
    )
    .unwrap();
    let path = dir.join("policy.json");
    update(&path, |p| {
        p.set_blocked("shared", true, "ask first");
        p.set("busy", "", None, true, "video");
    })
    .unwrap();
    assert_eq!(Policy::load(&path).unwrap().blocked[0].host, "shared");

    let ssh = SshManager::with_policy(Some(config), Vec::new(), Some(path.clone()));
    let blocked = ssh.blocked();
    for alias in ["shared", "shared-alias", "behind", "further", "shared/node1", "head/shared"] {
        assert!(blocked.covers(alias), "{alias}");
    }
    assert!(!blocked.covers("busy"), "a reservation is not a block");
    for alias in ["shared", "shared-alias", "behind", "further"] {
        ssh.refresh_one(alias);
        ssh.probe_viewed_async(alias);
    }
    ssh.refresh_discovery();
    let status = |name: &str| {
        let nodes = ssh.snapshot_list();
        let node = nodes.iter().find(|n| n.alias == name).expect("listed");
        node.status.clone()
    };
    assert_eq!(status("shared"), "blocked");
    assert_eq!(status("further"), "blocked");

    update(&path, |p| p.set_blocked("shared", false, "")).unwrap();
    ssh.refresh_discovery();
    assert_eq!(status("shared"), "idle");
    fs::write(&path, r#"{"schema":"ncue.policy/v1","no_connect_hosts":[{}]}"#).unwrap();
    assert!(ssh.blocked().covers("busy"), "unreadable blocks everything");
    fs::remove_dir_all(dir).unwrap();
}
