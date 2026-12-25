use lite2alls_rust::core::models::SearchSettings;
use lite2alls_rust::native::backdrop::{
    compute_luminance_from_bgra, BackdropCapture, ScreenRect,
};
use lite2alls_rust::native::ipc::{valid_args, SingleInstanceIpc};
use lite2alls_rust::native::launcher::has_lnk_run_as_user;
use lite2alls_rust::native::office::resolve_clsid;
use lite2alls_rust::native::overlay::render_hud_bgra;
use lite2alls_rust::native::range_stream::RangeFileStreamer;
use lite2alls_rust::native::scanner::{list_direct_entries, scan_roots};
use std::fs;
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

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
