use ncue::procfs::{
    compute_storage_used_pct, finalize_storage_mounts, is_ignored_storage_mount,
    unescape_mount_path, StorageMount,
};

fn mk_mount(mount: &str, source: &str, fs_type: &str, total_kib: u64) -> StorageMount {
    let used_kib = total_kib / 2;
    let avail_kib = total_kib.saturating_sub(used_kib);
    StorageMount {
        mount: mount.to_string(),
        source: source.to_string(),
        fs_type: fs_type.to_string(),
        total_kib,
        used_kib,
        avail_kib,
        used_pct: compute_storage_used_pct(used_kib, avail_kib),
    }
}

#[test]
fn storage_used_pct_boundary_and_large_tib_values() {
    assert_eq!(compute_storage_used_pct(0, 0), 0.0);
    assert_eq!(compute_storage_used_pct(0, 100), 0.0);
    assert_eq!(compute_storage_used_pct(100, 0), 100.0);

    // df-style math uses used / (used + avail), accounting for reserved blocks
    let pct = compute_storage_used_pct(400, 550);
    assert!((pct - 42.105_263).abs() < 0.01, "got {pct}");

    // Multi-TiB values must not overflow
    let tib = 1024_u64 * 1024 * 1024;
    let large = compute_storage_used_pct(12 * tib, 4 * tib);
    assert!((large - 75.0).abs() < 0.001, "got {large}");
}

#[test]
fn storage_unescape_mount_path_octal_and_passthrough() {
    assert_eq!(unescape_mount_path("/work/plain"), "/work/plain");
    assert_eq!(
        unescape_mount_path(r"/mnt/My\040Drive\011Tab\134Dir"),
        "/mnt/My Drive\tTab\\Dir"
    );
    // Out-of-range octal or truncated backslash stays verbatim
    assert_eq!(unescape_mount_path(r"/mnt/\999\12"), r"/mnt/\999\12");
}

#[test]
fn storage_ignored_mount_filter_rules() {
    // Explicitly allowed mounts
    assert!(!is_ignored_storage_mount("/", "/dev/nvme0n1p2", "ext4"));
    assert!(!is_ignored_storage_mount("/mnt/storage", "/dev/sda1", "xfs"));
    assert!(!is_ignored_storage_mount("/dev/shm", "tmpfs", "tmpfs"));
    assert!(!is_ignored_storage_mount("/mnt/cloud", "gdrive:", "fuse.rclone"));
    assert!(!is_ignored_storage_mount("/mnt/nas", "nas:/share", "nfs4"));

    // Filtered noise mounts & pseudo filesystems
    assert!(is_ignored_storage_mount("", "/dev/sda1", "ext4"));
    assert!(is_ignored_storage_mount("/dev", "udev", "devtmpfs"));
    assert!(is_ignored_storage_mount("/dev/pts", "devpts", "devpts"));
    assert!(is_ignored_storage_mount("/proc", "proc", "proc"));
    assert!(is_ignored_storage_mount("/sys/fs/cgroup", "cgroup2", "cgroup2"));
    assert!(is_ignored_storage_mount("/run/user/1000", "tmpfs", "tmpfs"));
    assert!(is_ignored_storage_mount("/snap/core22/1", "/dev/loop0", "squashfs"));
    assert!(is_ignored_storage_mount("/tmp/.mount_Obsidi123", "Obsidian.AppImage", "fuse.Obsidian.AppImage"));
    assert!(is_ignored_storage_mount("/mnt/app", "tool", "fuse.Tool.appimage"));
    assert!(is_ignored_storage_mount("/var/lib/docker/overlay2/abc", "overlay", "overlay"));
    assert!(is_ignored_storage_mount("/mnt/unknown", "udev", ""));
    assert!(is_ignored_storage_mount("/mnt/unknown2", "Cursor.AppImage", ""));
}

#[test]
fn storage_finalize_dedups_bind_mounts_drops_zero_and_sorts() {
    let mounts = vec![
        mk_mount("/zero", "/dev/loop9", "ext4", 0),
        mk_mount("/mnt/nfs_b", "nas:/b", "nfs4", 5_000_000),
        mk_mount("/mnt/nfs_a", "nas:/a", "nfs4", 1_000_000),
        mk_mount("/mnt/root-bind", "/dev/nvme0n1p2", "ext4", 900_000_000),
        mk_mount("/", "/dev/nvme0n1p2", "ext4", 900_000_000),
        mk_mount("/nvme/sub", "/dev/nvme1n1p1", "ext4", 2_000_000_000),
        mk_mount("/nvme", "/dev/nvme1n1p1", "ext4", 2_000_000_000),
        mk_mount("/big", "/dev/sda1", "xfs", 15_000_000_000),
        mk_mount("/unkeyed", "", "fuse.custom", 42_000),
    ];

    let out = finalize_storage_mounts(mounts);
    let paths: Vec<&str> = out.iter().map(|m| m.mount.as_str()).collect();
    assert_eq!(
        paths,
        vec!["/", "/big", "/nvme", "/mnt/nfs_a", "/mnt/nfs_b", "/unkeyed"]
    );
}
