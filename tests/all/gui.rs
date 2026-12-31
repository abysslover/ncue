use ncue::gui::{parse_caller_xy, select_target_monitor, MonitorRect};

#[test]
fn multi_monitor_selection_picks_other_screen_when_two_or_more() {
    assert_eq!(parse_caller_xy("960,540"), Some((960, 540)));
    assert_eq!(parse_caller_xy(" -400 , 200 "), Some((-400, 200)));
    assert_eq!(parse_caller_xy("bad"), None);
    assert_eq!(parse_caller_xy(""), None);

    let m0 = MonitorRect {
        x: 0,
        y: 0,
        w: 1920,
        h: 1080,
        primary: true,
    };
    let m1 = MonitorRect {
        x: 1920,
        y: 0,
        w: 2560,
        h: 1440,
        primary: false,
    };
    let m2 = MonitorRect {
        x: -1280,
        y: 0,
        w: 1280,
        h: 1024,
        primary: false,
    };

    // 0 monitors -> None
    assert_eq!(select_target_monitor(&[], Some((960, 540))), None);

    // 1 monitor -> stays on that monitor
    assert_eq!(select_target_monitor(&[m0], Some((960, 540))), Some(m0));

    // 2 monitors: caller on left (m0) -> opens on right (m1)
    assert_eq!(select_target_monitor(&[m0, m1], Some((960, 540))), Some(m1));
    // 2 monitors: caller on right (m1) -> opens on left (m0)
    assert_eq!(select_target_monitor(&[m0, m1], Some((2800, 600))), Some(m0));
    // 2 monitors: caller_xy None -> caller assumed primary (m0), opens on m1
    assert_eq!(select_target_monitor(&[m0, m1], None), Some(m1));

    // 3 monitors: caller on primary (m0) -> picks largest other monitor (m1)
    assert_eq!(
        select_target_monitor(&[m0, m1, m2], Some((960, 540))),
        Some(m1)
    );
    // 3 monitors: caller on m1 -> prefers primary monitor (m0)
    assert_eq!(
        select_target_monitor(&[m0, m1, m2], Some((2500, 700))),
        Some(m0)
    );
    // Caller coordinate slightly outside bounds falls back to nearest monitor as caller
    assert_eq!(
        select_target_monitor(&[m0, m1], Some((-50, 500))),
        Some(m1)
    );
}

#[cfg(unix)]
mod unix_gui_tests {
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;
    use std::time::{SystemTime, UNIX_EPOCH};

    use ncue::x11_gui::{
        compute_initial_window_size, parse_lock_metadata, probe_existing_gui_at,
        sanitize_display_tag, ExistingGuiInstance, GuiInstanceLock, GuiLockAcquire,
    };

    fn unique_lock_path(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "ncue-test-{label}-{}-{nanos}.lock",
            std::process::id()
        ))
    }

    #[test]
    fn x11_display_tag_and_metadata_parsing() {
        assert_eq!(sanitize_display_tag(":0"), "d0");
        assert_eq!(sanitize_display_tag(":0.0"), "d0");
        assert_eq!(sanitize_display_tag(":99.0"), "d99");
        assert_eq!(sanitize_display_tag("localhost:10.0"), "dlocalhost_10");
        assert_eq!(sanitize_display_tag(""), "default");

        assert_eq!(
            parse_lock_metadata("pid=4242\nwin=1048576\n"),
            ExistingGuiInstance {
                pid: 4242,
                win: 1_048_576,
            }
        );
        assert_eq!(
            parse_lock_metadata(""),
            ExistingGuiInstance { pid: 0, win: 0 }
        );
    }

    #[test]
    fn initial_window_size_scales_comfortably() {
        assert_eq!(compute_initial_window_size(1920, 1080), (1760, 992));
        assert_eq!(compute_initial_window_size(2560, 1440), (1760, 1020));
        // Multi-monitor virtual desktop width must not span across two screens before maximize
        assert_eq!(compute_initial_window_size(3840, 1080), (1760, 992));
        assert_eq!(compute_initial_window_size(1280, 720), (1216, 632));
        assert_eq!(compute_initial_window_size(0, 0), (1760, 992));
    }

    #[test]
    fn gui_single_instance_lock_blocks_duplicates_and_releases_on_drop() {
        let lock_path = unique_lock_path("singleton");
        let _ = fs::remove_file(&lock_path);

        assert_eq!(probe_existing_gui_at(&lock_path), None);

        let mut lock = match GuiInstanceLock::try_acquire_at(&lock_path).expect("acquire lock") {
            GuiLockAcquire::Acquired(guard) => guard,
            GuiLockAcquire::AlreadyRunning(other) => {
                panic!("expected clean lock acquisition, saw {other:?}")
            }
        };
        lock.record_window(0x2a00_0001);

        let expected = ExistingGuiInstance {
            pid: std::process::id(),
            win: 0x2a00_0001,
        };
        assert_eq!(probe_existing_gui_at(&lock_path), Some(expected.clone()));

        match GuiInstanceLock::try_acquire_at(&lock_path).expect("second acquire") {
            GuiLockAcquire::AlreadyRunning(existing) => assert_eq!(existing, expected),
            GuiLockAcquire::Acquired(_) => panic!("second lock acquisition must fail while held"),
        }

        // Subprocess `ncue --fg` with the same lock path must exit 0 immediately without creating a duplicate window
        let bin = env!("CARGO_BIN_EXE_ncue");
        let dup_fg = Command::new(bin)
            .arg("--fg")
            .env("DISPLAY", ":99")
            .env("NCUE_GUI_LOCK_PATH", &lock_path)
            .output()
            .expect("run duplicate ncue --fg");
        assert_eq!(dup_fg.status.code(), Some(0));
        let stderr = String::from_utf8_lossy(&dup_fg.stderr);
        assert!(
            stderr.contains("already running"),
            "expected duplicate --fg notice on stderr, got: {stderr:?}"
        );

        // Detached `ncue` with the same lock path also exits 0 immediately without spawning a duplicate child
        let dup_det = Command::new(bin)
            .env("DISPLAY", ":99")
            .env("NCUE_GUI_LOCK_PATH", &lock_path)
            .output()
            .expect("run duplicate detached ncue");
        assert_eq!(dup_det.status.code(), Some(0));
        let stdout = String::from_utf8_lossy(&dup_det.stdout);
        assert!(
            stdout.contains("already running"),
            "expected duplicate detached notice on stdout, got: {stdout:?}"
        );

        drop(lock);
        assert_eq!(probe_existing_gui_at(&lock_path), None);

        let reacquired = GuiInstanceLock::try_acquire_at(&lock_path).expect("reacquire after drop");
        assert!(matches!(reacquired, GuiLockAcquire::Acquired(_)));
        drop(reacquired);
        let _ = fs::remove_file(&lock_path);
    }
}
