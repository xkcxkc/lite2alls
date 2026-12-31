use lite2alls_rust::core::hotkey::DoubleCtrlDetector;
use lite2alls_rust::core::models::{default_state, GlassSettings, SearchSettings};
use lite2alls_rust::core::paths::AppPaths;
use lite2alls_rust::core::store::AtomicConfigStore;
use lite2alls_rust::host::controller::resolve_primary_startup_args;
use lite2alls_rust::host::launcher_host::compute_launcher_rect;
use lite2alls_rust::host::search_host::{
    compute_search_rect, search_corner_radius, SearchLayoutMode,
};
use lite2alls_rust::native::backdrop::{
    compute_luminance_from_bgra, BackdropCapture, ScreenRect,
};
use lite2alls_rust::native::explorer::{paths_equal_ci, same_directory};
use lite2alls_rust::native::file_dialog::is_save_dialog_label;
use lite2alls_rust::native::ipc::{valid_args, SingleInstanceIpc};
use lite2alls_rust::native::keyboard_hook::should_intercept_search_peek;
use lite2alls_rust::native::launcher::has_lnk_run_as_user;
use lite2alls_rust::native::office::resolve_clsid;
use lite2alls_rust::native::overlay::render_hud_bgra;
use lite2alls_rust::native::range_stream::RangeFileStreamer;
use lite2alls_rust::native::scanner::{
    has_excluded_parent, list_direct_entries, scan_roots, DirectoryIndexProvider,
};
use std::fs;
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::RECT;

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "lite2alls_rust_nt_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let _ = fs::create_dir_all(&d);
    d
}

#[test]
fn search_peek_requires_plain_ctrl_space_in_active_foreground_search() {
    const CTRL: u8 = 1 << 0;
    const ALT: u8 = 1 << 1;
    const SHIFT: u8 = 1 << 2;
    const WIN: u8 = 1 << 3;
    const SEARCH_ACTIVE: u8 = 1 << 4;
    const SEARCH_COMPOSING: u8 = 1 << 5;
    const SEARCH_FOREGROUND: u8 = 1 << 6;

    for vk in [0x20, 0x41] {
        for flags in 0..=0b111_1111 {
            let has = |flag| flags & flag != 0;
            let expected = vk == 0x20 && flags == (CTRL | SEARCH_ACTIVE | SEARCH_FOREGROUND);
            assert_eq!(
                should_intercept_search_peek(
                    vk,
                    has(CTRL),
                    has(ALT),
                    has(SHIFT),
                    has(WIN),
                    has(SEARCH_ACTIVE),
                    has(SEARCH_COMPOSING),
                    has(SEARCH_FOREGROUND),
                ),
                expected,
                "按键 {vk:#x}，状态 {flags:07b}"
            );
        }
    }
}

#[test]
fn ctrl_space_interrupts_pending_double_ctrl() {
    const CTRL: i32 = 0xA2;
    const SPACE: i32 = 0x20;
    const INTERVAL_MS: i64 = 300;

    for intercepted in [false, true] {
        let detector = DoubleCtrlDetector::default();
        assert!(!detector.on_key(CTRL, true, 10, INTERVAL_MS));
        assert!(!detector.on_key(CTRL, false, 40, INTERVAL_MS));

        assert!(!detector.on_key(CTRL, true, 100, INTERVAL_MS));
        assert!(!detector.on_key(SPACE, true, 120, INTERVAL_MS));
        if intercepted {
            detector.reset();
        }
        assert!(!detector.on_key(SPACE, false, 140, INTERVAL_MS));
        assert!(!detector.on_key(CTRL, false, 160, INTERVAL_MS));

        assert!(!detector.on_key(CTRL, true, 200, INTERVAL_MS));
        assert!(!detector.on_key(CTRL, false, 240, INTERVAL_MS));
        assert!(!detector.on_key(CTRL, true, 280, INTERVAL_MS));
        assert!(detector.on_key(CTRL, false, 320, INTERVAL_MS));
    }
}

#[test]
fn explorer_paths_compare_slashes_case_and_drive_roots() {
    for (left, right, expected) in [
        (r"C:\Work\项目\report.TXT", "c:/work/项目/REPORT.txt", true),
        (r"C:\Work\项目\", "c:/work/项目", true),
        (r"C:\", "c:/", true),
        (r"C:\", "C:", false),
        (r"C:\Work\one.txt", r"C:\Work\two.txt", false),
        (r"C:\Work", r"C:\Work2", false),
        ("", "", false),
    ] {
        assert_eq!(paths_equal_ci(left, right), expected, "{left:?} / {right:?}");
        assert_eq!(same_directory(left, right), expected, "{left:?} / {right:?}");
    }
    assert!(paths_equal_ci("C://", r"c:\"));
    assert!(!paths_equal_ci("C://", "C:"));
}

#[test]
fn file_dialog_save_vs_open_label_detection() {
    for (button, title, expected) in [
        ("打&开(O)", "保存", false),
        ("&Open", "Save As", false),
        ("上&传(U)", "另存为", false),
        ("Up&load", "SAVE AS", false),
        ("选&择(S)", "保存", false),
        ("&SELECT", "Save As", false),
        ("插&入(I)", "另存为", false),
        ("In&sert", "Save As", false),
        ("导&入(I)", "保存", false),
        ("&Import", "Save As", false),
        ("保&存(S)", "打开", true),
        ("Sa&ve", "Open", true),
        ("&SAVE AS", "Upload", true),
        ("确定", "另存&为", true),
        ("", "保存文件", true),
        ("&OK", "&SAVE AS", true),
        ("确定", "打开", false),
        ("", "", false),
    ] {
        assert_eq!(is_save_dialog_label(button, title), expected, "{button:?} / {title:?}");
    }
}

#[test]
fn range_streamer_slice_200_206_416() {
    let payload: Vec<u8> = (0u8..=255).cycle().take(1024).collect();
    let mut cur = Cursor::new(&payload);

    let r200 = RangeFileStreamer::slice_reader(&mut cur, payload.len() as u64, "application/octet-stream", None).unwrap();
    assert_eq!(r200.status, 200);
    assert_eq!(r200.data.len(), 1024);

    let r206 = RangeFileStreamer::slice_reader(&mut cur, payload.len() as u64, "application/octet-stream", Some("bytes=10-19")).unwrap();
    assert_eq!(r206.status, 206);
    assert_eq!(r206.data, &payload[10..20]);
    assert!(r206.headers.contains("bytes 10-19/1024"));

    let r_suffix = RangeFileStreamer::slice_reader(&mut cur, payload.len() as u64, "application/octet-stream", Some("bytes=-16")).unwrap();
    assert_eq!(r_suffix.status, 206);
    assert_eq!(r_suffix.data, &payload[1008..1024]);

    let r416 = RangeFileStreamer::slice_reader(&mut cur, payload.len() as u64, "application/octet-stream", Some("bytes=2000-3000")).unwrap();
    assert_eq!(r416.status, 416);
    assert!(r416.data.is_empty());
}

#[test]
fn range_streamer_issue_revoke_and_paged() {
    let dir = temp_dir("range");
    let file = dir.join("big.bin");
    let data = vec![0xABu8; 4 * 1024 * 1024 + 512];
    fs::write(&file, &data).unwrap();

    let streamer = RangeFileStreamer::new();
    let tok = streamer.issue(&file).unwrap();
    assert!(streamer.resolve(&tok).is_some());

    let paged = streamer.read(&tok, None).unwrap();
    assert_eq!(paged.status, 200);
    assert!(paged.is_paged_full);
    let tail = streamer.read_page(&tok, 4 * 1024 * 1024, 1024).unwrap();
    assert_eq!(tail.len(), 512);
    assert!(tail.iter().all(|&b| b == 0xAB));

    streamer.revoke();
    assert!(streamer.resolve(&tok).is_none());
    assert!(streamer.read(&tok, Some("bytes=0-10")).is_none());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn ipc_roundtrip_and_validation() {
    assert!(valid_args(&["--show".into()]));
    assert!(valid_args(&["--preview".into(), r"C:\test.txt".into()]));
    assert!(!valid_args(&["--preview".into()]));
    assert!(!valid_args(&["--bogus".into()]));

    let suffix = format!(".test.{}.{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos());
    let server = SingleInstanceIpc::with_suffix(&suffix);
    assert!(server.is_primary());

    let got = Arc::new(AtomicUsize::new(0));
    let got_c = got.clone();
    server.start(move |args| {
        if args == vec!["--preview".to_string(), r"F:\a.png".to_string()] {
            got_c.fetch_add(1, Ordering::SeqCst);
        }
    });

    let client = SingleInstanceIpc::with_suffix(&suffix);
    assert!(!client.is_primary());
    let sent = client.send_with_timeout(&["--preview".into(), r"F:\a.png".into()], Duration::from_secs(2));
    assert!(sent);

    let deadline = Instant::now() + Duration::from_secs(2);
    while got.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(got.load(Ordering::SeqCst), 1);
    server.stop();
}

#[test]
fn backdrop_synthetic_slice_clamp_and_luminance() {
    let w = 10;
    let h = 10;
    let mut bgra = vec![0u8; (w * h * 4) as usize];
    for p in bgra.chunks_exact_mut(4) {
        p[0] = 255;
        p[1] = 255;
        p[2] = 255;
        p[3] = 255;
    }
    assert!((compute_luminance_from_bgra(&bgra, w, h, 0) - 1.0).abs() < 1e-6);

    let cap = BackdropCapture::new();
    cap.set_synthetic_screen(bgra, ScreenRect { x: 0, y: 0, width: w, height: h }).unwrap();
    let snap = cap.slice_region(ScreenRect { x: -2, y: -2, width: 8, height: 8 }).unwrap();
    assert_eq!(snap.width, 8);
    assert_eq!(snap.height, 8);
    assert_eq!(&snap.bmp_bytes[0..2], b"BM");
    assert_eq!(snap.bmp_bytes.len(), 54 + 8 * 8 * 4);
    assert!((snap.luminance - 1.0).abs() < 1e-6);
}

#[test]
fn overlay_hud_renders_premultiplied_alpha() {
    let (buf, w, h) = render_hud_bgra("复制", Some("Ctrl+C"), true, "#F59E42", 18.0, 800);
    assert!(w > 80 && h > 46);
    assert_eq!(buf.len(), (w * h * 4) as usize);
    let non_zero_alpha = buf.chunks_exact(4).filter(|p| p[3] > 20).count();
    assert!(non_zero_alpha > 500);
}

#[test]
fn overlay_hud_bottom_shadow_has_no_hollow_white_gap() {
    let (buf, w, h) = render_hud_bgra("面板", None, true, "#F59E42", 18.0, 1920);
    let margin = 18i32;
    let bottom = h - margin;
    let cx = w / 2;
    let stride = w as usize * 4;
    // Immediately below the dark capsule bottom edge (1..=4px), shadow must be filled continuously
    // and never drop to a hollow transparent gap or bright white fringe.
    for dy in 1..=4 {
        let y = (bottom + dy) as usize;
        let off = y * stride + cx as usize * 4;
        let (b, g, r, a) = (buf[off], buf[off + 1], buf[off + 2], buf[off + 3]);
        assert!(
            a > 40,
            "expected continuous shadow alpha at dy={dy} below capsule, got rgba=({r},{g},{b},{a})"
        );
        // Premultiplied dark shadow rgb=(6,10,19) must remain dark, never white-fringed
        assert!(
            r < 40 && g < 40 && b < 45,
            "unexpected bright fringe at dy={dy}: premul rgba=({r},{g},{b},{a})"
        );
    }
}

#[test]
fn scanner_bfs_and_exclusions() {
    let dir = temp_dir("scan");
    let keep = dir.join("project");
    let nm = dir.join("node_modules");
    fs::create_dir_all(&keep).unwrap();
    fs::create_dir_all(&nm).unwrap();
    fs::write(keep.join("main.rs"), "fn main(){}").unwrap();
    fs::write(nm.join("ignored.js"), "x").unwrap();

    let mut cfg = SearchSettings::default();
    cfg.enabled = true;
    cfg.exclude_dir_names = vec!["node_modules".into()];
    let cancel = AtomicBool::new(false);
    let (idx, truncated) = scan_roots(&[dir.to_string_lossy().to_string()], &cfg, &cancel, None);
    assert!(!truncated);
    assert!(idx.file_count() >= 1);
    assert_eq!(idx.file_count(), 1); // node_modules excluded

    let direct = list_direct_entries(&keep.to_string_lossy(), false);
    assert_eq!(direct.len(), 1);
    assert_eq!(direct[0].name, "main.rs");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn lnk_run_as_user_header_detection() {
    let dir = temp_dir("lnk");
    let lnk = dir.join("elevated.lnk");
    let mut header = [0u8; 24];
    header[0..4].copy_from_slice(&0x4Cu32.to_le_bytes());
    let clsid: [u8; 16] = [
        0x01, 0x14, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00,
        0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
    ];
    header[4..20].copy_from_slice(&clsid);
    header[20..24].copy_from_slice(&0x0000_2000u32.to_le_bytes());
    fs::write(&lnk, header).unwrap();
    assert!(has_lnk_run_as_user(&lnk.to_string_lossy()));

    header[20..24].copy_from_slice(&0u32.to_le_bytes());
    let normal = dir.join("normal.lnk");
    fs::write(&normal, header).unwrap();
    assert!(!has_lnk_run_as_user(&normal.to_string_lossy()));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn office_resolve_clsid_fallbacks() {
    assert!(resolve_clsid(".xlsx").is_some());
    assert!(resolve_clsid(".pptx").is_some());
    assert!(resolve_clsid(".docx").is_some());
    assert!(resolve_clsid(".unknown_ext_xyz").is_none());
}

#[test]
fn launcher_window_position_memory_and_clamping() {
    let defaults = GlassSettings::default();
    assert_eq!(defaults.window_x, None);
    assert_eq!(defaults.window_y, None);
    assert_eq!(defaults.saved_window_position(), None);
    let json = serde_json::to_value(&defaults).unwrap();
    assert!(json.get("WindowX").is_none());
    assert!(json.get("WindowY").is_none());

    let mut partial = GlassSettings {
        window_x: Some(10),
        window_y: None,
        ..Default::default()
    };
    partial.normalize();
    assert_eq!(partial.window_x, None);
    assert_eq!(partial.window_y, None);
    assert_eq!(partial.saved_window_position(), None);

    let dir = temp_dir("pos_mem");
    let store = AtomicConfigStore::new(AppPaths::new(&dir));
    let mut state = default_state();
    state.glass.window_x = Some(0);
    state.glass.window_y = Some(0);
    store.save(&mut state).unwrap();
    let loaded = store.load().unwrap();
    assert_eq!(loaded.glass.saved_window_position(), Some((0, 0)));
    let _ = fs::remove_dir_all(&dir);

    let primary = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };
    let centered = compute_launcher_rect(primary, 1.0, 940, 620, None);
    assert_eq!((centered.left, centered.top), (490, 210));
    assert_eq!((centered.right - centered.left, centered.bottom - centered.top), (940, 620));

    let top_left = compute_launcher_rect(primary, 1.0, 940, 620, Some((0, 0)));
    assert_eq!((top_left.left, top_left.top), (0, 0));

    let left_mon = RECT { left: -1920, top: 0, right: 0, bottom: 1040 };
    let neg_pos = compute_launcher_rect(left_mon, 1.0, 940, 620, Some((-1920, 0)));
    assert_eq!((neg_pos.left, neg_pos.top), (-1920, 0));

    let clamped_low = compute_launcher_rect(primary, 1.0, 940, 620, Some((-500, -200)));
    assert_eq!((clamped_low.left, clamped_low.top), (0, 0));

    let clamped_high = compute_launcher_rect(primary, 1.0, 940, 620, Some((5000, 5000)));
    assert_eq!((clamped_high.left, clamped_high.top), (1920 - 940, 1040 - 620));
}

#[test]
fn primary_startup_defaults_to_silent_background() {
    assert_eq!(resolve_primary_startup_args(&[]), vec!["--background".to_string()]);
    assert_eq!(
        resolve_primary_startup_args(&["--relaunch".to_string()]),
        vec!["--show".to_string()]
    );
    assert_eq!(
        resolve_primary_startup_args(&["--show".to_string()]),
        vec!["--show".to_string()]
    );
    assert_eq!(
        resolve_primary_startup_args(&["--settings".to_string()]),
        vec!["--settings".to_string()]
    );
}

#[test]
fn search_dialog_upward_dock_and_corner_radius() {
    assert_eq!(search_corner_radius(24, false, true), 10);
    assert_eq!(search_corner_radius(24, true, false), 10);
    assert_eq!(search_corner_radius(24, false, false), 14);
    assert_eq!(search_corner_radius(6, false, false), 6);

    let area = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };
    let dlg = RECT { left: 500, top: 300, right: 1300, bottom: 780 };
    let compact = compute_search_rect(SearchLayoutMode::DialogCompact, area, dlg, 1.0, 42);
    assert_eq!((compact.top, compact.bottom), (784, 826));
    assert_eq!(compact.right - compact.left, 640);

    let expanded = compute_search_rect(SearchLayoutMode::DialogExpanded, area, dlg, 1.0, 260);
    assert_eq!(expanded.bottom, 826);
    assert_eq!(expanded.top, 566);
    assert_eq!(expanded.right - expanded.left, 640);

    let low_dlg = RECT { left: 500, top: 400, right: 1300, bottom: 1020 };
    let low_compact = compute_search_rect(SearchLayoutMode::DialogCompact, area, low_dlg, 1.0, 42);
    let low_expanded = compute_search_rect(SearchLayoutMode::DialogExpanded, area, low_dlg, 1.0, 260);
    assert_eq!(low_compact.bottom, 396);
    assert_eq!(low_expanded.bottom, 396);
    assert_eq!(low_expanded.top, 136);

    let global = compute_search_rect(SearchLayoutMode::Global, area, area, 1.0, 58);
    assert_eq!(global.right - global.left, 640);
    assert_eq!(global.bottom - global.top, 58);
    assert_eq!(global.left, (1920 - 640) / 2);
}

#[test]
fn backdrop_clear_releases_latest_snapshot() {
    let bgra = vec![255u8; 4 * 4 * 4];
    let cap = BackdropCapture::new();
    cap.set_synthetic_screen(bgra, ScreenRect { x: 0, y: 0, width: 4, height: 4 })
        .unwrap();
    assert!(cap.has_screen_snapshot());
    assert!(cap.slice_region(ScreenRect { x: 0, y: 0, width: 2, height: 2 }).is_some());
    assert!(cap.latest().is_some());

    cap.clear_screen_snapshot();
    assert!(!cap.has_screen_snapshot());
    assert!(cap.latest().is_none());
}

#[test]
fn excluded_parent_filtering_handles_roots_and_segments() {
    let mut cfg = SearchSettings::default();
    cfg.exclude_dir_names = vec![".git".into(), "node_modules".into(), "Temp".into()];

    assert!(!has_excluded_parent(r"D:\", r"D:\project\src\main.rs", &cfg));
    assert!(!has_excluded_parent(r"D:\", r"D:\project\.git", &cfg));
    assert!(has_excluded_parent(r"D:\", r"D:\project\.GIT\objects\ab", &cfg));
    assert!(has_excluded_parent(r"D:\work", r"D:\work\node_modules\pkg\index.js", &cfg));
    assert!(has_excluded_parent(r"D:\work", r"D:\work\sub\temp\cache.bin", &cfg));
    assert!(!has_excluded_parent(r"D:\work", r"D:\work\sub\temperature\file.txt", &cfg));
    assert!(has_excluded_parent(r"D:\work", r"D:\other\file.txt", &cfg));
    assert!(!has_excluded_parent(r"C:\中文目录", r"C:\中文目录\notes.txt", &cfg));
    assert!(has_excluded_parent(r"C:\中文目录", r"C:\中文目录\.git\HEAD", &cfg));
}

#[test]
fn directory_provider_updates_snapshot_in_place() {
    let dir = temp_dir("inplace");
    let root = dir.join("root");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("alpha.txt"), "a").unwrap();

    let mut cfg = SearchSettings::default();
    cfg.enabled = true;
    cfg.custom_roots = vec![root.to_string_lossy().to_string()];

    let paths = AppPaths::new(&dir);
    let _ = paths.ensure_directories();
    let provider = DirectoryIndexProvider::new(&paths);
    provider.start(cfg);

    let deadline = Instant::now() + Duration::from_secs(5);
    while provider.status().scanning && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(25));
    }
    let snap_before = provider.snapshot();
    assert_eq!(snap_before.read().unwrap().file_count(), 1);

    let beta = root.join("beta.txt");
    let gamma = root.join("gamma.txt");
    fs::write(&beta, "b").unwrap();

    let deadline_create = Instant::now() + Duration::from_secs(4);
    while snap_before.read().unwrap().file_count() < 2 && Instant::now() < deadline_create {
        std::thread::sleep(Duration::from_millis(50));
    }
    let snap_after_create = provider.snapshot();
    assert!(
        Arc::ptr_eq(&snap_before, &snap_after_create),
        "expected in-place incremental update without cloning Arc<RwLock<CompactFileIndex>>"
    );
    assert_eq!(snap_after_create.read().unwrap().file_count(), 2);

    fs::rename(&beta, &gamma).unwrap();
    std::thread::sleep(Duration::from_millis(1200));
    let snap_after_rename = provider.snapshot();
    assert!(Arc::ptr_eq(&snap_before, &snap_after_rename));
    assert_eq!(snap_after_rename.read().unwrap().file_count(), 2);
    assert!(snap_after_rename.read().unwrap().contains_file(&gamma.to_string_lossy()));

    fs::remove_file(&gamma).unwrap();
    let deadline_del = Instant::now() + Duration::from_secs(4);
    while snap_before.read().unwrap().file_count() > 1 && Instant::now() < deadline_del {
        std::thread::sleep(Duration::from_millis(50));
    }
    let snap_after_del = provider.snapshot();
    assert!(Arc::ptr_eq(&snap_before, &snap_after_del));
    assert_eq!(snap_after_del.read().unwrap().file_count(), 1);

    provider.stop();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn d2d_blur_bgra_half_preserves_solid_and_guards_empty() {
    use lite2alls_rust::native::d2d::blur_bgra_half;
    let (empty, ew, eh) = blur_bgra_half(&[], 0, 0, 16.0);
    assert!(empty.is_empty() && ew == 0 && eh == 0);

    let (sw, sh) = (16i32, 12i32);
    let mut bgra = vec![0u8; (sw * sh * 4) as usize];
    for p in bgra.chunks_exact_mut(4) {
        p[0] = 40;
        p[1] = 120;
        p[2] = 200;
        p[3] = 255;
    }
    let (out, ow, oh) = blur_bgra_half(&bgra, sw, sh, 16.0);
    assert_eq!((ow, oh), (8, 6));
    assert_eq!(out.len(), (ow * oh * 4) as usize);
    for p in out.chunks_exact(4) {
        assert!((p[0] as i32 - 40).abs() <= 2);
        assert!((p[1] as i32 - 120).abs() <= 2);
        assert!((p[2] as i32 - 200).abs() <= 2);
        assert_eq!(p[3], 255);
    }
}

#[test]
fn resolve_category_icon_matches_web_groups_and_geekdesk_fallback() {
    use lite2alls_rust::native::d2d::{resolve_category_icon, CategoryIcon::*};

    for (key, expected) in [
        ("small-MONITOR-outline", System),
        ("WRENCH", Tool),
        ("social", Chat),
        ("dev", Code),
        ("work", Office),
        ("play", Media),
        ("game", Game),
        ("favorite", Star),
        ("design", Layers),
        ("unknown", Folder),
    ] {
        assert_eq!(resolve_category_icon(key, "其它"), expected, "{key}");
    }
    for (name, expected) in [("系统", System), ("实用工具", Tool), ("社交", Chat)] {
        assert_eq!(resolve_category_icon("M76.8 12.4L50.2 22.1Z", name), expected);
    }
    assert_eq!(resolve_category_icon("workspace", "系统"), Office);
    assert_eq!(resolve_category_icon("game-monitor", "工具"), System);
}

#[test]
fn render_liquid_glass_bgra_guards_empty_and_refracts_edges() {
    use lite2alls_rust::core::models::GlassSettings;
    use lite2alls_rust::native::d2d::render_liquid_glass_bgra;

    let liquid = GlassSettings {
        material_mode: "LIQUID".into(),
        appearance: "dark".into(),
        blur_radius: 0,
        refraction_strength: 1.0,
        dispersion_strength: 1.0,
        tint_opacity: 0.4,
        ..GlassSettings::default()
    };
    let (w, h) = (96u32, 80u32);
    let render = |src, sw, sh, glass| render_liquid_glass_bgra(src, sw, sh, w, h, 1.0, 12.0, glass, 0.35);
    assert!(render_liquid_glass_bgra(&[], 0, 0, 0, h, 1.0, 12.0, &liquid, 0.35).is_empty());
    let fallback = render(&[], 0, 0, &liquid);
    assert_eq!(fallback.len(), (w * h * 4) as usize);
    assert_eq!(fallback, render(&[0, 0], 10, 10, &liquid));

    let mut source = Vec::new();
    for y in 0..h {
        for x in 0..w {
            source.extend_from_slice(&[(x * 2) as u8, (y * 3) as u8, (x ^ y) as u8, 255]);
        }
    }
    let frosted = GlassSettings { material_mode: "frosted".into(), tint_opacity: 0.345, ..liquid.clone() };
    let flat_lens = GlassSettings { refraction_strength: 0.0, dispersion_strength: 0.0, ..liquid.clone() };
    let optical = render(&source, w as i32, h as i32, &liquid);
    let frosted = render(&source, w as i32, h as i32, &frosted);
    let flat_lens = render(&source, w as i32, h as i32, &flat_lens);
    assert_eq!(optical.len(), fallback.len());
    assert!(optical.chunks_exact(4).all(|pixel| pixel[3] == 255));
    let center = ((h / 2 * w + w / 2) * 4) as usize;
    assert_eq!(optical[center..center + 4], frosted[center..center + 4]);
    let top_band = (w * 10 * 4) as usize;
    assert_ne!(optical[..top_band], frosted[..top_band]);
    assert_ne!(optical[..top_band], flat_lens[..top_band]);
}

#[test]
fn native_text_input_editing_selection_and_utf8() {
    use lite2alls_rust::native::ui_input::NativeTextInput;
    let mut inp = NativeTextInput::new(14.0);
    inp.insert_str("你好abc");
    assert_eq!(inp.text, "你好abc");
    assert_eq!(inp.cursor, 5);
    assert!(inp.backspace());
    assert_eq!(inp.text, "你好ab");
    inp.move_cursor(2, true);
    assert_eq!(inp.selected_text().as_deref(), Some("ab"));
    inp.insert_str("世界");
    assert_eq!(inp.text, "你好世界");
    inp.move_cursor(0, false);
    assert!(inp.delete_forward());
    assert_eq!(inp.text, "好世界");
    inp.select_all();
    assert_eq!(inp.selected_text().as_deref(), Some("好世界"));
    inp.clear();
    assert!(inp.text.is_empty());
    assert_eq!(inp.cursor, 0);
}

#[test]
fn webview_env_count_starts_at_zero() {
    assert_eq!(lite2alls_rust::host::webview::active_webview_env_count(), 0);
    assert_eq!(lite2alls_rust::host::webview::active_webview_lease_count(), 0);
}
