use ncue::ssh::{
    extract_ssh_session, extract_ssh_target, first_slurm_node, is_valid_probe_target,
    is_valid_ssh_host, parse_remote_probe_output, parse_ssh_config, resolve_active_session_alias,
    ActiveSshSession, RemoteNodeSnapshot, SshManager,
};

fn blank_remote(alias: &str) -> RemoteNodeSnapshot {
    RemoteNodeSnapshot {
        alias: alias.to_string(),
        target: alias.to_string(),
        jump_host: None,
        user: None,
        source: "cli".to_string(),
        active_sessions: 0,
        status: "idle".to_string(),
        latency_ms: 0,
        hostname: String::new(),
        os: String::new(),
        arch: String::new(),
        kernel: String::new(),
        cpu_model: String::new(),
        uptime_sec: 0,
        load_1: 0.0,
        load_5: 0.0,
        load_15: 0.0,
        cpu_pct: 0.0,
        cpu_count: 1,
        mem_used_kib: 0,
        mem_total_kib: 0,
        mem_available_kib: 0,
        mem_cached_kib: 0,
        swap_used_kib: 0,
        swap_total_kib: 0,
        proc_total: 0,
        proc_running: 0,
        gpus: Vec::new(),
        slurm: None,
        command_groups: Vec::new(),
        processes: Vec::new(),
        top_procs: Vec::new(),
        storage: Vec::new(),
        error: None,
        updated_ms: 0,
    }
}

#[test]
fn ssh_host_and_probe_target_validation() {
    assert!(is_valid_ssh_host("gpu-01"));
    assert!(is_valid_ssh_host("alice@cluster.local:22"));
    assert!(is_valid_probe_target("head/gpu-01"));

    // Reject option injection, spaces, shell metacharacters, empty, >128 chars, multi-slash
    assert!(!is_valid_ssh_host(""));
    assert!(!is_valid_ssh_host("-oProxyCommand=id"));
    assert!(!is_valid_ssh_host("host name"));
    assert!(!is_valid_ssh_host("host;id"));
    assert!(!is_valid_ssh_host("host$(id)"));
    assert!(!is_valid_ssh_host(&"a".repeat(129)));
    assert!(!is_valid_probe_target("head/-oEvil"));
    assert!(!is_valid_probe_target("a/b/c"));
    assert!(!is_valid_probe_target("/node"));
    assert!(!is_valid_probe_target("head/"));
}

#[test]
fn ssh_config_parser_handles_multi_alias_comments_match_and_skips() {
    let cfg = "\
# Global defaults
Host *
    ServerAliveInterval 60

Host github.com gitlab.com localhost 127.0.0.1
    User git

Host gpu-a gpu-b # compute nodes
    HostName 10.0.0.10
    User researcher
    Port 2222

Match host gpu-*
    User ignored_match_user

Host gpu-a
    HostName 10.0.0.99
";
    let parsed = parse_ssh_config(cfg);
    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed[0].alias, "gpu-a");
    assert_eq!(parsed[0].hostname.as_deref(), Some("10.0.0.10"));
    assert_eq!(parsed[0].user.as_deref(), Some("researcher"));
    assert_eq!(parsed[0].port, Some(2222));
    assert_eq!(parsed[1].alias, "gpu-b");
    assert_eq!(parsed[1].user.as_deref(), Some("researcher"));
}

#[test]
fn ssh_extract_target_handles_flags_uri_windows_and_git() {
    let mk = |parts: &[&str]| parts.iter().map(|s| s.to_string()).collect::<Vec<_>>();

    assert_eq!(
        extract_ssh_target(&mk(&["/usr/bin/ssh", "-p", "2222", "-i", "key", "alice@gpu1"])),
        Some("gpu1".to_string())
    );
    assert_eq!(
        extract_ssh_target(&mk(&["C:\\Windows\\System32\\OpenSSH\\ssh.exe", "ssh://bob@node-2:2200/home"])),
        Some("node-2".to_string())
    );
    assert_eq!(
        extract_ssh_target(&mk(&["ssh", "-J", "bastion", "--", "compute01", "nvidia-smi"])),
        Some("compute01".to_string())
    );
    // Git transport and non-ssh binaries must be ignored
    assert_eq!(
        extract_ssh_target(&mk(&["ssh", "my-git-mirror", "git-upload-pack 'repo.git'"])),
        None
    );
    assert_eq!(extract_ssh_target(&mk(&["ssh", "github.com"])), None);
    assert_eq!(extract_ssh_target(&mk(&["scp", "file", "gpu1:/tmp"])), None);
}

#[test]
fn ssh_extract_session_and_proxyjump_config_resolution() {
    let mk = |parts: &[&str]| parts.iter().map(|s| s.to_string()).collect::<Vec<_>>();

    // Tunnel using -J bastion user@ip must preserve jump_host and user
    let tunnel = extract_ssh_session(&mk(&[
        "/usr/bin/ssh",
        "-N",
        "-o",
        "BatchMode=yes",
        "-L",
        "127.0.0.1:28194:127.0.0.1:18194",
        "-J",
        "head",
        "alice@10.0.0.97",
    ]))
    .expect("parsed tunnel");
    assert_eq!(
        tunnel,
        ActiveSshSession {
            host: "10.0.0.97".into(),
            user: Some("alice".into()),
            jump_host: Some("head".into()),
        }
    );

    // -o ProxyJump=... and -l user and attached -J<jump>
    let opt_jump = extract_ssh_session(&mk(&[
        "ssh",
        "-o",
        "ProxyJump=hop1,hop2",
        "-l",
        "bob",
        "10.0.0.50",
    ]))
    .expect("parsed -o ProxyJump");
    assert_eq!(opt_jump.jump_host.as_deref(), Some("hop1,hop2"));
    assert_eq!(opt_jump.user.as_deref(), Some("bob"));
    assert!(is_valid_probe_target("hop1,hop2/10.0.0.50"));
    assert!(!is_valid_probe_target("hop1,-oEvil/10.0.0.50"));

    let attached = extract_ssh_session(&mk(&["ssh", "-Jhead", "-lbob", "10.0.0.51"]))
        .expect("parsed attached flags");
    assert_eq!(attached.jump_host.as_deref(), Some("head"));
    assert_eq!(attached.user.as_deref(), Some("bob"));

    // Config reverse-matching maps `-J head alice@10.0.0.97` back to `Host worker1`
    let cfg = parse_ssh_config(
        "\
Host head
    HostName 10.0.0.96
    User alice

Host worker1
    HostName 10.0.0.97
    User alice
    ProxyJump head

Host direct-a
    HostName 10.0.0.90
    User ops

Host direct-b
    HostName 10.0.0.90
    User alice
",
    );
    assert_eq!(cfg[1].proxy_jump.as_deref(), Some("head"));
    assert_eq!(
        resolve_active_session_alias(&tunnel, &cfg).as_deref(),
        Some("worker1")
    );

    // Even when -J passes head's IP instead of alias, hop matches config HostName
    let ip_jump = ActiveSshSession {
        host: "10.0.0.97".into(),
        user: Some("alice".into()),
        jump_host: Some("alice@10.0.0.96".into()),
    };
    assert_eq!(
        resolve_active_session_alias(&ip_jump, &cfg).as_deref(),
        Some("worker1")
    );

    // Different jump host does not collapse onto worker1
    let other_jump = ActiveSshSession {
        host: "10.0.0.97".into(),
        user: Some("alice".into()),
        jump_host: Some("other-bastion".into()),
    };
    assert_eq!(resolve_active_session_alias(&other_jump, &cfg), None);

    // Direct IP session matches config alias with matching user preference
    let direct = ActiveSshSession {
        host: "10.0.0.90".into(),
        user: Some("alice".into()),
        jump_host: None,
    };
    assert_eq!(
        resolve_active_session_alias(&direct, &cfg).as_deref(),
        Some("direct-b")
    );
}

#[test]
fn ssh_remote_probe_parser_handles_missing_meta_legacy_meta_and_df_storage() {
    let mut err_snap = blank_remote("bad");
    assert!(parse_remote_probe_output("NO_META_HERE\n", &mut err_snap).is_err());

    let sample = "\
META|legacy-box|7200|1.50|25.5|4000000|16000000
CPUMODEL|Intel(R) Xeon(R) Gold 6240R CPU @ 2.40GHz
GPU|0, RTX 4090, 60, 45, 12000, 24564, 58, 220.0, 450.0, 40
PMON|0|4242|C|12000
PROC2|4242|1|alice|R|8|95.0|2000000|python3|/work|python3 train.py --cfg a|b
DF\x1f/dev/nvme0n1p2\x1fext4\x1f900000000\x1f400000000\x1f450000000\x1f/
DF\x1f/dev/nvme0n1p2\x1fext4\x1f900000000\x1f400000000\x1f450000000\x1f/var/bind
DF\x1ftmpfs\x1ftmpfs\x1f8000000\x1f1000\x1f7999000\x1f/dev/shm
DF\x1ftmpfs\x1ftmpfs\x1f8000000\x1f1000\x1f7999000\x1f/run/lock
";
    let mut snap = blank_remote("legacy");
    parse_remote_probe_output(sample, &mut snap).expect("parse legacy probe");

    assert_eq!(snap.hostname, "legacy-box");
    assert_eq!(snap.cpu_model, "Intel Xeon Gold 6240R @ 2.40GHz");
    assert_eq!(snap.mem_available_kib, 12_000_000);
    assert_eq!(snap.gpus.len(), 1);
    assert_eq!(snap.gpus[0].processes.len(), 1);
    assert_eq!(snap.gpus[0].processes[0].comm, "python3");
    assert_eq!(snap.processes.len(), 1);
    assert_eq!(snap.processes[0].gpu_mem_mib, 12_000);
    assert_eq!(snap.processes[0].cmdline, "python3 train.py --cfg a|b");

    // Storage dedups `/var/bind` against `/`, keeps `/dev/shm`, drops `/run/lock`
    let mounts: Vec<&str> = snap.storage.iter().map(|m| m.mount.as_str()).collect();
    assert_eq!(mounts, vec!["/", "/dev/shm"]);
}

#[test]
fn ssh_first_slurm_node_and_manager_allowlist() {
    assert_eq!(first_slurm_node("gpu[01-04]"), Some("gpu01".to_string()));
    assert_eq!(first_slurm_node("node[3,7],node9"), Some("node3".to_string()));
    assert_eq!(first_slurm_node("compute-05"), Some("compute-05".to_string()));
    assert_eq!(first_slurm_node("(Resources)"), None);
    assert_eq!(first_slurm_node("N/A"), None);
    assert_eq!(first_slurm_node(""), None);

    let mgr = SshManager::new(
        Some(std::path::PathBuf::from("/nonexistent/ncue_ssh_config")),
        vec!["cli-node-1".to_string(), "-oBadHost".to_string()],
    );
    assert!(mgr.is_allowed_web_probe("cli-node-1"));
    assert!(!mgr.is_allowed_web_probe("-oBadHost"));
    assert!(!mgr.is_allowed_web_probe("unregistered-node"));

    assert!(!mgr.ensure_host("-oProxyCommand=id"));
    assert!(mgr.ensure_host("cli-node-1/gpu01"));
    assert!(mgr.is_allowed_web_probe("cli-node-1/gpu01"));
    assert_eq!(mgr.ensure_jump_node("cli-node-1", "gpu02"), "cli-node-1/gpu02");
    assert!(mgr.is_allowed_web_probe("cli-node-1/gpu02"));
}
