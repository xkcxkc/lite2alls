use lite2alls_rust::core::{
    hotkey::ShortcutParser,
    icon_cache::IconCacheStore,
    migrators::*,
    models::*,
    paths::AppPaths,
    store::AtomicConfigStore,
    update_logic::{UpdateLogic as Update, REQUIRED_PAYLOAD_FILES},
    version::AppVersion,
};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

struct Temp(PathBuf);
impl std::ops::Deref for Temp {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).expect("清理测试副本");
    }
}
fn tmp() -> Temp {
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(".build")
        .join("tmp");
    fs::create_dir_all(&root).unwrap();
    let dir = root.join(format!(
        "parity-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    fs::create_dir(&dir).unwrap();
    Temp(dir)
}

mod input {
    use lite2alls_rust::core::{dtw::DtwRecognizer, file_types::*, hotkey::*, models::*};
    use std::fs;
    use std::path::Path;
    use QuickSwitchWindow::*;

    const LEFT: i32 = 0xa2;
    const INTERVAL: i64 = 360;

    fn tap(d: &DoubleCtrlDetector, release: i64, key: i32) -> bool {
        assert!(
            !d.on_key(key, true, release - 20, INTERVAL),
            "按下时不应触发"
        );
        d.on_key(key, false, release, INTERVAL)
    }

    #[test]
    fn 双击_ctrl_恰好达到间隔上限时第二次松开触发() {
        for key in [LEFT, 0xa3] {
            let d = DoubleCtrlDetector::default();
            assert!(!tap(&d, 1000, key));
            assert!(tap(&d, 1000 + INTERVAL, key));
        }
    }

    #[test]
    fn 双击_ctrl_超时从最近一次松开重新计数() {
        let d = DoubleCtrlDetector::default();
        assert!(!tap(&d, 1000, LEFT));
        assert!(!tap(&d, 1001 + INTERVAL, LEFT));
        assert!(tap(&d, 1500, LEFT));
    }

    #[test]
    fn 双击_ctrl_排除复制组合键() {
        let d = DoubleCtrlDetector::default();
        assert!(!tap(&d, 1000, LEFT));
        for (key, down, time) in [
            (LEFT, true, 1100),
            (67, true, 1120),
            (67, false, 1140),
            (LEFT, false, 1160),
        ] {
            assert!(!d.on_key(key, down, time, INTERVAL));
        }
        assert!(!tap(&d, 1250, LEFT));
    }

    #[test]
    fn 双击_ctrl_中间输入字母中断计数() {
        let d = DoubleCtrlDetector::default();
        assert!(!tap(&d, 1000, LEFT));
        assert!(!d.on_key(65, true, 1030, INTERVAL));
        assert!(!d.on_key(65, false, 1050, INTERVAL));
        assert!(!tap(&d, 1100, LEFT));
    }

    #[test]
    fn 双击_ctrl_重复按下不重置长按起点() {
        let d = DoubleCtrlDetector::default();
        assert!(!d.on_key(LEFT, true, 1000, INTERVAL));
        assert!(!d.on_key(LEFT, true, 1300, INTERVAL));
        assert!(!d.on_key(LEFT, false, 1351, INTERVAL));
        assert!(!tap(&d, 1450, LEFT));
    }

    #[test]
    fn 双击_ctrl_鼠标活动取消候选并使当前按键失效() {
        let d = DoubleCtrlDetector::default();
        assert!(!tap(&d, 1000, LEFT));
        std::thread::scope(|scope| {
            scope.spawn(|| d.on_mouse_activity());
        });
        assert!(!tap(&d, 1100, LEFT));
        assert!(!d.on_key(LEFT, true, 1150, INTERVAL));
        d.on_mouse_activity();
        assert!(!d.on_key(LEFT, false, 1200, INTERVAL));
        assert!(!tap(&d, 1300, LEFT));
    }

    #[test]
    fn 双击_ctrl_按住其他键时禁止触发且兼容通用键码() {
        let d = DoubleCtrlDetector::default();
        d.on_key(16, true, 100, INTERVAL);
        assert!(!tap(&d, 160, LEFT));
        assert!(!tap(&d, 250, LEFT));
        d.on_key(16, false, 300, INTERVAL);
        assert!(!tap(&d, 400, 0x11));
        assert!(tap(&d, 500, 0x11));
    }

    #[test]
    fn 双击_ctrl_防抖期间不重复触发随后恢复() {
        let d = DoubleCtrlDetector::default();
        for (time, expected) in [
            (1000, false),
            (1100, true),
            (1200, false),
            (1349, false),
            (2000, false),
            (2100, true),
        ] {
            assert_eq!(tap(&d, time, LEFT), expected, "松开时刻 {time}");
        }
    }

    const SOURCE: &str = r"F:\杂\原目录";
    const TARGET: &str = r"F:\杂\目标目录";
    fn start() -> QuickSwitchTracker {
        let mut t = QuickSwitchTracker::default();
        assert!(t.observe(FileDialog, 101, SOURCE, 1000).is_none());
        t
    }

    fn visit() -> QuickSwitchTracker {
        let mut t = start();
        assert!(t.observe(Explorer, 202, TARGET, 1100).is_none());
        t
    }

    #[test]
    fn 快速切换_返回原对话框请求目标目录() {
        let request = visit().observe(FileDialog, 101, SOURCE, 1200).unwrap();
        assert_eq!(request.dialog, 101);
        assert_eq!(request.path, TARGET);
    }

    #[test]
    fn 快速切换_任务栏与切换器不中断候选() {
        let mut t = start();
        assert!(t.observe(TaskbarOrSwitcher, 303, "", 1050).is_none());
        assert!(t.observe(Explorer, 202, TARGET, 1100).is_none());
        assert!(t.observe(TaskbarOrSwitcher, 303, "", 1150).is_none());
        let request = t.observe(FileDialog, 101, SOURCE, 1200).unwrap();
        assert_eq!(request.dialog, 101);
        assert_eq!(request.path, TARGET);
    }

    #[test]
    fn 快速切换_十五秒内有效超时失效() {
        assert!(visit().observe(FileDialog, 101, SOURCE, 16000).is_some());
        assert!(visit().observe(FileDialog, 101, SOURCE, 16001).is_none());
    }

    #[test]
    fn 快速切换_路径相同或返回其他对话框时不切换() {
        let mut t = start();
        t.observe(Explorer, 202, &format!("{}\\", SOURCE.to_lowercase()), 1100);
        assert!(t.observe(FileDialog, 101, SOURCE, 1200).is_none());
        assert!(visit().observe(FileDialog, 404, SOURCE, 1200).is_none());
    }

    #[test]
    fn 快速切换_无关应用或重置取消候选() {
        let mut t = visit();
        assert!(t.observe(Other, 505, "", 1150).is_none());
        assert!(t.observe(FileDialog, 101, SOURCE, 1200).is_none());
        let mut t = visit();
        t.reset();
        assert!(t.observe(FileDialog, 101, SOURCE, 1200).is_none());
    }

    #[test]
    fn 快速切换_请求只消费一次() {
        let mut t = visit();
        assert!(t.observe(FileDialog, 101, SOURCE, 1200).is_some());
        assert!(t.observe(FileDialog, 101, SOURCE, 1250).is_none());
        assert!(t.observe(FileDialog, 101, TARGET, 1300).is_none());
    }

    #[test]
    fn 手势_全屏默认豁免浏览器并支持自定义与清空() {
        let mut s = default_state();
        assert!(!s.gesture.should_ignore_full_screen("chrome.exe"));
        assert!(!s.gesture.should_ignore_full_screen("Chrome.exe"));
        assert!(s.gesture.should_ignore_full_screen("game.exe"));
        s.gesture = serde_json::from_str(r#"{"FullScreenAllowProcesses":null}"#).unwrap();
        s.normalize();
        assert_eq!(s.gesture.full_screen_allow_processes, ["chrome.exe"]);
        s.gesture = serde_json::from_str(
            r#"{"FullScreenAllowProcesses":[" Edge.exe ","edge.exe",null," "]}"#,
        )
        .unwrap();
        s.normalize();
        assert_eq!(s.gesture.full_screen_allow_processes, ["Edge.exe"]);
        assert!(!s.gesture.should_ignore_full_screen("EDGE.EXE"));
        assert!(s.gesture.should_ignore_full_screen("chrome.exe"));
        s.gesture.full_screen_allow_processes.clear();
        s.normalize();
        assert!(s.gesture.full_screen_allow_processes.is_empty());
        assert!(s.gesture.should_ignore_full_screen("chrome.exe"));
        s.gesture.ignore_full_screen = false;
        assert!(!s.gesture.should_ignore_full_screen("game.exe"));
    }

    #[test]
    fn 手势_全屏排除桌面最大化窗口和非全屏客户端() {
        let mut g = default_state().gesture;
        let popup = 0x80000000;
        let maximized = 0x01000000 | 0x00c00000 | 0x00040000;
        let screen = [0, 0, 1920, 1080];
        let check = |cls, process, style, rect, shell| {
            FullScreenPolicy::is_full_screen_window(cls, process, style, rect, screen, shell, &g)
        };
        for cls in ["Progman", "WorkerW", "workerw"] {
            assert!(!check(cls, "explorer.exe", popup, screen, false));
        }
        assert!(!check("Other", "explorer.exe", popup, screen, true));
        assert!(!check("App", "app.exe", maximized, screen, false));
        assert!(!check(
            "Chrome_WidgetWin_1",
            "LeagueClientUx.exe",
            popup,
            [320, 180, 1600, 900],
            false
        ));
        assert!(check("Game", "League of Legends.exe", popup, screen, false));
        assert!(!check(
            "Chrome_WidgetWin_1",
            "chrome.exe",
            popup,
            screen,
            false
        ));
        assert!(FullScreenPolicy::is_system_ignored_class("Shell_TrayWnd"));
        assert!(!FullScreenPolicy::is_system_ignored_class(
            "Chrome_WidgetWin_1"
        ));
        assert!(FullScreenPolicy::is_full_screen(
            "Game",
            popup,
            [-1921, 0, 0, 1080],
            [-1920, 0, 0, 1080],
            false,
            true,
            false
        ));
        g.ignore_full_screen = false;
        assert!(!FullScreenPolicy::is_full_screen_window(
            "Game", "game.exe", popup, screen, screen, false, &g
        ));
    }

    #[test]
    fn 手势_dtw_匹配与快速预览动作校验() {
        let mut g = default_state().gesture;
        assert!(ShortcutParser::validate_action(
            "QuickPeekSelected",
            "",
            "*"
        ));
        let stroke = [(100., 0.), (50., 0.), (0., 0.)];
        let m = DtwRecognizer::match_rule(&stroke, "*", &g).unwrap();
        assert_eq!(m.action_type, "ToggleLauncher");
        let mut app_rule = m.clone();
        app_rule.app = "Test.exe".into();
        app_rule.action_type = "OpenSettings".into();
        g.rules.push(app_rule);
        let detail = DtwRecognizer::match_detailed_i32(&[(100, 0), (0, 0)], "TEST.EXE", &g);
        assert_eq!(detail.rule.unwrap().action_type, "OpenSettings");
        assert_eq!(detail.sign, Some("LEFT"));
        assert!(
            detail.best_score <= detail.threshold
                && detail.second_score - detail.best_score >= 0.024
        );
        assert_eq!(
            DtwRecognizer::match_rule(&stroke, "other.exe", &g)
                .unwrap()
                .action_type,
            "ToggleLauncher"
        );
        assert!(DtwRecognizer::match_rule(&[(0., 0.); 2], "*", &g).is_none());
        let left = g
            .templates
            .iter()
            .find(|x| x.sign == "LEFT")
            .unwrap()
            .clone();
        g.templates.push(left);
        assert!(
            DtwRecognizer::match_rule(&stroke, "*", &g).is_none(),
            "同分无法判定"
        );
    }

    #[test]
    fn 文件分类_独立识别_html() {
        for (path, expected) in [
            ("a.html", "Html"),
            ("b.HTM", "Html"),
            ("c.png", "Image"),
            ("d.docx", "WordDocx"),
            ("e.xlsx", "OfficeNative"),
        ] {
            assert_eq!(FileTypeClassifier::classify(path).kind, expected);
        }
        assert_eq!(classify("CMakeLists.txt").language, "cmake");
        assert_eq!(classify(".env").language, "ini");
        assert_eq!(get_mime_type("x.mjs"), "text/javascript");
    }

    #[test]
    fn 快捷键解析() {
        assert!(HotkeySpec::parse("Space")
            .unwrap()
            .matches(32, false, false, false, false));
        assert!(HotkeySpec::parse("A").is_err());
        assert_eq!(
            HotkeySpec::parse("Win+Ctrl+7").unwrap().display_label,
            "Ctrl + Win + 7"
        );
        assert!(HotkeySpec::parse("Ctrl+Control+A").is_err());
        assert!(HotkeySpec::parse("Ctrl+65").is_err());
        assert!(ShortcutParser::validate_action(
            "Shortcut",
            "274 40022",
            "CHROME.exe"
        ));
        assert!(!ShortcutParser::validate_action(
            "Shortcut",
            "274 40022",
            "*"
        ));
        assert_eq!(
            ShortcutParser::keys_for("Ctrl+Shift+Esc").unwrap(),
            [17, 16, 27]
        );
        assert_eq!(
            ShortcutParser::try_parse_chrome_message("274  -123"),
            Some((274, -123))
        );
        assert_eq!(ShortcutParser::try_parse_chrome_message("+274 40022"), None);
        assert_eq!(
            ShortcutParser::keys_for("WIN+NumPad0+F24").unwrap(),
            [91, 96, 135]
        );
        assert!(!ShortcutParser::validate_action(
            "Shortcut", "Ctrl+A,B", "*"
        ));
        assert!(!ShortcutParser::validate_action(
            "Shortcut", "Ctrl+256", "*"
        ));
        assert!(!ShortcutParser::validate_action(
            "Shortcut",
            "Ctrl+None",
            "*"
        ));
    }

    #[test]
    fn 同目录文件和文件夹自然排序切换() {
        let dir = crate::tmp();
        for i in [10, 2, 1] {
            fs::write(dir.join(format!("img{i}.png")), [1]).unwrap();
            fs::create_dir(dir.join(format!("dir{i}"))).unwrap();
        }
        let mut nav = SiblingNavigator::default();
        assert_eq!(nav.sync_to_file(dir.join("img1.png")).unwrap().total, 3);
        assert_eq!(nav.step(1), Some(dir.join("img2.png")));
        assert_eq!(nav.step(1), Some(dir.join("img10.png")));
        assert_eq!(nav.step(1), None);
        #[cfg(windows)]
        {
            use windows::{
                core::HSTRING,
                Win32::Storage::FileSystem::{SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN},
            };
            let hidden = dir.join("dirHidden");
            fs::create_dir(&hidden).unwrap();
            unsafe {
                SetFileAttributesW(&HSTRING::from(hidden.as_os_str()), FILE_ATTRIBUTE_HIDDEN)
                    .unwrap()
            };
        }
        assert_eq!(nav.sync_to_directory(dir.join("dir1")).unwrap().total, 3);
        assert_eq!(nav.step(1), Some(dir.join("dir2")));
        assert_eq!(nav.step(1), Some(dir.join("dir10")));
        assert_eq!(nav.step(1), None);
    }

    #[test]
    fn 同目录跟随资源管理器排序切换() {
        let dir = crate::tmp();
        let [a, b, c, temp, missing, da, db, dc] = [
            "a.txt",
            "b.txt",
            "c.txt",
            "~$temp.docx",
            "missing.txt",
            "dirA",
            "dirB",
            "dirC",
        ]
        .map(|s| dir.join(s));
        for file in [&a, &b, &c, &temp] {
            fs::write(file, []).unwrap();
        }
        for path in [&da, &db, &dc] {
            fs::create_dir(path).unwrap();
        }
        let mut nav = SiblingNavigator::default();
        let upper = a.to_string_lossy().to_uppercase();
        let ordered: &[&Path] = &[
            &c,
            &temp,
            &missing,
            &da,
            Path::new(""),
            Path::new(" "),
            Path::new("a.txt"),
            &a,
            Path::new(&upper),
            &b,
        ];
        assert_eq!(
            nav.sync_with_ordered_paths(&c, false, ordered)
                .unwrap()
                .total,
            3
        );
        assert!(nav.is_custom_order());
        assert!(!nav.current().unwrap().can_prev);
        assert_eq!(nav.step(1), Some(a.clone()));
        assert_eq!(nav.step(1), Some(b.clone()));
        assert!(!nav.current().unwrap().can_next);
        assert_eq!(nav.try_select_existing(&a, false).unwrap().index, 1);
        assert_eq!(nav.step(-1), Some(c.clone()));
        fs::remove_file(&a).unwrap();
        assert_eq!(nav.step(1), Some(b.clone()));
        assert_eq!(nav.step(1), None);
        assert_eq!(nav.current().unwrap().total, 2);
        assert_eq!(nav.step(-1), Some(c.clone()));
        fs::write(&a, []).unwrap();
        let descending = nav
            .sync_with_ordered_paths(&b, false, &[&c, &b, &a])
            .unwrap();
        assert!(descending.can_prev && descending.can_next);
        assert_eq!(nav.step(-1), Some(c.clone()));
        assert_eq!(nav.step(1), Some(b.clone()));
        fs::remove_file(&a).unwrap();
        assert_eq!(nav.step(1), None);
        assert_eq!(nav.current().unwrap().index, 1);
        assert_eq!(nav.step(-1), Some(c.clone()));
        fs::write(&a, []).unwrap();
        assert_eq!(
            nav.sync_with_ordered_paths(&temp, false, &[&temp, &c])
                .unwrap()
                .total,
            2
        );
        assert_eq!(
            nav.sync_with_ordered_paths(&a, false, &[]).unwrap().index,
            0
        );
        assert_eq!(nav.step(1), Some(b.clone()));
        assert!(!nav.is_custom_order());
        assert!(nav.try_select_existing(&b, false).is_none());
        assert_eq!(
            nav.sync_with_ordered_paths(&c, false, &[&b, &a])
                .unwrap()
                .index,
            2
        );
        assert!(!nav.is_custom_order());
        assert_eq!(nav.step(-1), Some(b.clone()));
        assert_eq!(
            nav.sync_with_ordered_paths(dc.join(""), true, &[&dc, &da.join(""), &b, &db])
                .unwrap()
                .total,
            3
        );
        assert!(nav.is_custom_order());
        assert_eq!(nav.step(1), Some(da.clone()));
        assert_eq!(nav.step(1), Some(db));
        let shared = da.join("shared.txt");
        fs::write(&shared, []).unwrap();
        nav.sync_with_ordered_paths(&c, false, &[&c, &shared, &a]);
        assert_eq!(nav.step(1), Some(shared.clone()));
        assert!(nav.try_select_existing(&shared, false).is_some());
        assert_eq!(nav.step(1), Some(a));
        nav.clear();
        assert!(!nav.is_custom_order());
    }

    #[test]
    fn 快览跟随文件列表的修改时间顺序() {
        use std::fs::{File, FileTimes};
        use std::time::{Duration, UNIX_EPOCH};

        let dir = crate::tmp();
        let files = ["a.txt", "b.txt", "c.txt"].map(|name| dir.join(name));
        for (path, offset) in files.iter().zip([20, 10, 30]) {
            let modified = UNIX_EPOCH + Duration::from_secs(1_700_000_000 + offset);
            File::create(path)
                .unwrap()
                .set_times(FileTimes::new().set_modified(modified))
                .unwrap();
        }

        let listing = FolderInspector::inspect_direct(&*dir, "modified", true, 500);
        let order: Vec<&Path> = listing
            .items
            .iter()
            .map(|item| item.full_path.as_path())
            .collect();
        let [a, b, c] = files;
        let mut nav = SiblingNavigator::default();
        let info = nav.sync_with_ordered_paths(&a, false, &order).unwrap();
        assert!(nav.is_custom_order());
        assert_eq!((info.index, info.total), (1, 3));
        assert_eq!(nav.step(-1), Some(c));
        assert_eq!(nav.step(1), Some(a));
        assert_eq!(nav.step(1), Some(b));
    }

    #[test]
    fn 内容自适应窗口尺寸() {
        let glass = GlassSettings {
            peek_width: 960,
            peek_height: 680,
            ..Default::default()
        };
        let size = |kind, w, h, auto| {
            WindowSizePlanner::compute_size(kind, w, h, (1920, 1040), 1., Some(&glass), auto)
        };
        assert_eq!(size("Image", 400, 300, true), (520, 420));
        assert!(size("Pdf", 0, 0, true).1 >= 900);
        assert!(size("Cad", 0, 0, true).0 >= 1000);
        assert_eq!(size("Audio", 0, 0, true), (540, 470));
        assert_eq!(size("InfoOnly", 0, 0, true), (660, 560));
        assert_eq!(size("Pdf", 0, 0, false), (960, 680));
        assert_eq!(
            WindowSizePlanner::compute_size("Pdf", 0, 0, (960, 720), 2., None, true),
            (480, 360)
        );
        #[cfg(windows)]
        {
            let dir = crate::tmp();
            let path = dir.join("测试尺寸.png");
            let mut encoded = Vec::new();
            let encoder = png::Encoder::new(&mut encoded, 3, 2);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&[0; 6])
                .unwrap();
            fs::write(&path, encoded).unwrap();
            assert_eq!(
                WindowSizePlanner::try_read_image_dimensions(&path),
                Some((3, 2))
            );
            fs::write(&path, []).unwrap();
            assert_eq!(WindowSizePlanner::try_read_image_dimensions(&path), None);
        }
    }

    #[test]
    fn 目录浏览与统计() {
        let dir = crate::tmp();
        fs::write(dir.join("a.txt"), [0; 12]).unwrap();
        fs::create_dir(dir.join("sub")).unwrap();
        let list = FolderInspector::inspect_direct(&*dir, "name", false, 500);
        assert_eq!(list.items.len(), 2);
        assert!(list.items[0].is_directory);
        let stats = FolderInspector::compute_stats(&*dir, || false, 50000).unwrap();
        assert_eq!(
            (stats.total_files, stats.total_bytes, stats.total_folders),
            (1, 12, 1)
        );
        let partial = FolderInspector::inspect_direct(&*dir, "size", true, 1);
        assert_eq!(
            (
                partial.total_direct_items,
                partial.items.len(),
                partial.truncated
            ),
            (2, 1, true)
        );
        assert!(partial.items[0].is_directory);
        assert!(
            FolderInspector::compute_stats(&*dir, || false, 1)
                .unwrap()
                .capped
        );
        assert!(FolderInspector::compute_stats(&*dir, || true, 50000).is_err());
        fs::write(dir.join("sub").join("b.txt"), [0; 8]).unwrap();
        let recursive = FolderInspector::compute_stats(&*dir, || false, 3).unwrap();
        assert_eq!(
            (
                recursive.total_files,
                recursive.total_bytes,
                recursive.capped
            ),
            (2, 20, false)
        );
        let empty = FolderInspector::inspect_direct(&*dir, "modified", false, 0);
        assert!(empty.items.is_empty() && empty.truncated);
        assert_eq!(empty.total_direct_items, 2);
        assert_eq!(
            FolderInspector::inspect_direct(dir.join("missing"), "name", false, 500)
                .inaccessible_count,
            1
        );
    }
}
mod preview {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use lite2alls_rust::core::{
        cad_parser::CadPreviewParser, docx_parser::DocxFastParser, text_reader::TextEncodingReader,
    };
    use std::fs::{self, File};
    use std::io::{Cursor, Write};
    use std::path::Path;

    #[test]
    fn text_utf8_and_gb18030() {
        let dir = crate::tmp();
        let path = dir.join("gb.txt");
        let s = "中文测试123";
        fs::write(&path, encoding_rs::GB18030.encode(s).0).unwrap();
        let result = TextEncodingReader::read(&path).unwrap();
        assert_eq!(result.text, s);
        assert_eq!(result.encoding_name, "GB18030");
        fs::write(&path, s).unwrap();
        let result = TextEncodingReader::read(&path).unwrap();
        assert_eq!(result.text, s);
        assert_eq!(result.encoding_name, "UTF-8");
    }

    #[test]
    fn text_chunks_bom_binary_and_late_gb() {
        let dir = crate::tmp();
        let path = dir.join("mixed.tsv");
        let s = "文😀\r\nA\rB\n";
        let mut le = vec![255, 254];
        let mut be = vec![254, 255];
        for unit in s.encode_utf16() {
            le.extend(unit.to_le_bytes());
            be.extend(unit.to_be_bytes());
        }
        for (bytes, name) in [
            (le, "UTF-16 LE"),
            (be, "UTF-16 BE"),
            (format!("\u{feff}{s}").into_bytes(), "UTF-8"),
            (encoding_rs::GB18030.encode(s).0.into_owned(), "GB18030"),
        ] {
            fs::write(&path, &bytes).unwrap();
            let mut offset = 0;
            let mut text = String::new();
            loop {
                let result = TextEncodingReader::read_chunk(&path, offset, 1).unwrap();
                assert!(result.is_csv && !result.is_binary);
                assert_eq!(result.encoding_name, name);
                assert!(result.next_offset > offset);
                assert_eq!(result.next_offset - offset, result.read_bytes as u64);
                offset = result.next_offset;
                text.push_str(&result.text);
                if !result.has_more {
                    break;
                }
            }
            assert_eq!(text, s);
            assert_eq!(offset, bytes.len() as u64);
            assert_eq!(TextEncodingReader::read(&path).unwrap().line_count, 4);
        }
        let mut bytes = vec![b'a'; 8192];
        bytes.extend([0xd6, 0xd0, b'x', b'y', b'z']);
        fs::write(&path, bytes).unwrap();
        assert_eq!(
            TextEncodingReader::read_chunk(&path, 8192, 2).unwrap().text,
            "中"
        );
        assert_eq!(
            TextEncodingReader::read_chunk(&path, 8194, 3)
                .unwrap()
                .encoding_name,
            "GB18030"
        );
        fs::write(&path, b"A\0B").unwrap();
        assert!(TextEncodingReader::read(&path).unwrap().is_binary);
        assert!(TextEncodingReader::read_chunk(&path, 0, 0).is_err());
    }

    fn dwg(code: &[u8; 6], kind: u8, image: &[u8]) -> Vec<u8> {
        let mut file = vec![0; 64];
        file[..6].copy_from_slice(code);
        file[13] = 64;
        file.extend([
            0x1f, 0x25, 0x6d, 0x07, 0xd4, 0x36, 0x28, 0x28, 0x9d, 0x57, 0xca, 0x3f, 0x9d, 0x44,
            0x10, 0x2b,
        ]);
        file.extend((9 + image.len() as u32).to_le_bytes());
        file.extend([1, kind]);
        file.extend(94u32.to_le_bytes());
        file.extend((image.len() as u32).to_le_bytes());
        file.extend(image);
        file
    }

    #[test]
    fn cad_preview_dwg_and_dxf() {
        let dir = crate::tmp();
        let path = dir.join("drawing.dwg");
        let mut png = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut png, 8, 6);
            enc.set_color(png::ColorType::Rgb);
            enc.write_header()
                .unwrap()
                .write_image_data(&[100, 149, 237].repeat(48))
                .unwrap();
        }
        let mut dib = vec![0; 40];
        dib[0] = 40;
        dib[4] = 8;
        dib[8] = 6;
        dib[12] = 1;
        dib[14] = 24;
        dib.extend([237, 149, 100].repeat(48));
        for (code, kind, data) in [(b"AC1032", 6, &png), (b"AC1018", 2, &dib)] {
            fs::write(&path, dwg(code, kind, data)).unwrap();
            let r = CadPreviewParser::parse(&path);
            assert!(
                r.has_preview && r.version.contains(std::str::from_utf8(code).unwrap()),
                "{r:?}"
            );
            assert_eq!(r.format, "DWG");
            assert_eq!((r.width, r.height), (8, 6));
            let bytes = STANDARD
                .decode(
                    r.image_data_url
                        .strip_prefix("data:image/png;base64,")
                        .unwrap(),
                )
                .unwrap();
            let mut reader = png::Decoder::new(Cursor::new(bytes)).read_info().unwrap();
            let mut pixels = vec![0; reader.output_buffer_size()];
            reader.next_frame(&mut pixels).unwrap();
            assert_eq!(pixels, [100, 149, 237].repeat(48));
        }
        let mut none = vec![0; 32];
        none[..6].copy_from_slice(b"AC1027");
        fs::write(&path, none).unwrap();
        let r = CadPreviewParser::parse(&path);
        assert!(!r.has_preview && r.version.contains("AC1027") && !r.notice.is_empty());
        dib[8..12].copy_from_slice(&i32::MIN.to_le_bytes());
        fs::write(&path, dwg(b"AC1018", 2, &dib)).unwrap();
        assert!(!CadPreviewParser::parse(&path).has_preview);
        let path = dir.join("sample.dxf");
        fs::write(&path,concat!(
        "0\nSECTION\n2\nENTITIES\n0\nLINE\n8\nWALL\n62\n1\n10\n0\n20\n0\n11\n10\n21\n0\n",
        "0\nCIRCLE\n8\nDOOR\n62\n3\n10\n5\n20\n5\n40\n2\n",
        "0\nARC\n8\nDOOR\n62\n4\n10\n0\n20\n0\n40\n3\n50\n0\n51\n90\n",
        "0\nLWPOLYLINE\n8\nGRID\n70\n1\n10\n0\n20\n0\n10\n10\n20\n0\n10\n10\n20\n10\n0\nENDSEC\n0\nEOF\n"
    )).unwrap();
        let r = CadPreviewParser::parse(&path);
        assert!(r.has_preview && r.format == "DXF");
        assert_eq!((r.entity_count, r.layer_count), (4, 3));
        for tag in ["<svg", "<line", "<circle", "<path", "<polygon"] {
            assert!(r.svg_markup.contains(tag));
        }
        fs::write(&path,concat!(
        "0\nSECTION\n2\nENTITIES\n0\nPOLYLINE\n8\nA\n0\nVERTEX\n10\n1\n20\n2\n0\nVERTEX\n10\n3\n20\n4\n0\nSEQEND\n",
        "0\nELLIPSE\n8\na\n11\n2\n21\n1\n40\n0.5\n0\nPOINT\n0\nSOLID\n12\n2\n22\n4\n0\n3DFACE\n0\nENDSEC\n"
    )).unwrap();
        let r = CadPreviewParser::parse(&path);
        assert_eq!((r.entity_count, r.layer_count), (5, 1));
        assert!(r.svg_markup.contains("<polyline points=\"1,-2 3,-4\""));
        assert!(r.svg_markup.contains("<ellipse"));
        assert_eq!(r.svg_markup.matches("<polygon").count(), 2);
    }

    fn write_docx(path: &Path, xml: &str, parts: &[(&str, &[u8])]) {
        let mut archive = zip::ZipWriter::new(File::create(path).unwrap());
        for (name, data) in
            std::iter::once(("word/document.xml", xml.as_bytes())).chain(parts.iter().copied())
        {
            archive
                .start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            archive.write_all(data).unwrap();
        }
        archive.finish().unwrap();
    }

    #[test]
    fn docx_styles_lists_and_table() {
        let dir = crate::tmp();
        let path = dir.join("demo.docx");
        let w = "http://purl.oclc.org/ooxml/wordprocessingml/main";
        let xml = format!(
            r#"<w:document xmlns:w="{w}"><w:body>
    <w:p><w:pPr><w:pStyle w:val="Top"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>He</w:t></w:r><w:r><w:t>llo 世界 &amp; &lt;</w:t></w:r></w:p>
    <w:p><w:pPr><w:numPr><w:numId w:val="3"/></w:numPr></w:pPr><w:r><w:t>A</w:t></w:r></w:p>
    <w:tbl><w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p/></w:tc></w:tr></w:tbl>
    </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{w}"><w:style w:styleId="Top"><w:basedOn w:val="标题 2"/></w:style></w:styles>"#
        );
        let nums = format!(
            r#"<w:numbering xmlns:w="{w}"><w:num w:numId="3"><w:abstractNumId w:val="1"/></w:num><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/></w:lvl></w:abstractNum></w:numbering>"#
        );
        write_docx(
            &path,
            &xml,
            &[
                ("word/styles.xml", styles.as_bytes()),
                ("word/numbering.xml", nums.as_bytes()),
            ],
        );
        let r = DocxFastParser::parse(&path).unwrap();
        assert_eq!((r.paragraph_count, r.word_count, r.table_count), (3, 4, 1));
        assert_eq!(r.html,"<h2><strong>He</strong>llo 世界 &amp; &lt;</h2><ol><li>A</li></ol><table><tr><td colspan=\"2\"><p></p></td></tr></table>");
    }

    #[test]
    fn docx_safety_and_images() {
        let dir = crate::tmp();
        let path = dir.join("media.docx");
        let r = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let drawings = r#"<a:blip r:embed="good"/>"#.repeat(21);
        let xml = format!(
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="{r}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><w:body><w:p>
    <w:hyperlink r:id="bad"><w:r><w:t>保留</w:t></w:r></w:hyperlink>
    <w:hyperlink r:id="ok"><w:r><w:t>链接</w:t></w:r></w:hyperlink>
    <w:r><w:drawing><a:blip r:embed="escape"/><a:blip r:embed="outside"/>{drawings}</w:drawing></w:r>
    </w:p></w:body></w:document>"#
        );
        let rels = format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
    <Relationship Id="bad" Type="{r}/hyperlink" Target="javascript:alert(1)"/>
    <Relationship Id="ok" Type="{r}/hyperlink" Target="https://example.org/"/>
    <Relationship Id="escape" Type="{r}/image" Target="media/%2e%2e/private.png"/>
    <Relationship Id="outside" Type="{r}/image" Target="media/img.png" TargetMode="External"/>
    <Relationship Id="good" Type="{r}/image" Target="media/img.png"/>
    </Relationships>"#
        );
        write_docx(
            &path,
            &xml,
            &[
                ("word/_rels/document.xml.rels", rels.as_bytes()),
                ("word/media/img.png", b"\x89PNG\r\n\x1a\n"),
                ("word/private.png", b"\x89PNG\r\n\x1a\nsecret"),
            ],
        );
        let doc = DocxFastParser::parse(&path).unwrap();
        assert!(
            doc.html.contains("保留")
                && doc.html.contains("https://example.org/")
                && !doc.html.contains("javascript:")
        );
        assert_eq!(doc.image_count, 20);
        assert_eq!(doc.warnings.len(), 2);
        assert_eq!(
            doc.html
                .matches("data:image/png;base64,iVBORw0KGgo=")
                .count(),
            20
        );
        write_docx(&path, &format!("<!DOCTYPE document>{xml}"), &[]);
        assert!(DocxFastParser::parse(&path)
            .unwrap_err()
            .to_string()
            .contains("DTD"));
        write_docx(
            &path,
            &xml,
            &[("word/styles.xml", b"<!DOCTYPE style><style/>")],
        );
        assert!(DocxFastParser::parse(&path).is_err());
    }

    #[test]
    fn preview_limits_and_binary_dxf() {
        let dir = crate::tmp();
        let path = dir.join("large.dxf");
        File::create(&path)
            .unwrap()
            .set_len(32 * 1024 * 1024 + 1)
            .unwrap();
        assert!(CadPreviewParser::parse(&path).notice.contains("32 MB"));
        fs::write(&path, b"AutoCAD Binary DXF\r\n\x1a\0").unwrap();
        let cad = CadPreviewParser::parse(&path);
        assert!(!cad.has_preview && cad.version == "Binary DXF");

        let path = dir.join("deep.docx");
        let xml = format!(
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{}<w:p/>{}</w:body></w:document>"#,
            "<w:ins>".repeat(49),
            "</w:ins>".repeat(49)
        );
        write_docx(&path, &xml, &[]);
        assert!(DocxFastParser::parse(&path)
            .unwrap_err()
            .to_string()
            .contains("嵌套过深"));
    }
}
mod search_parity {
    use crate::tmp;
    use chrono::{DateTime, Duration, TimeZone, Utc};
    use lite2alls_rust::core::{
        models::{AppEntry, CategoryItem, LauncherState, SearchSettings},
        pinyin::PinyinSearch,
        search_engine::{search, SearchHit, SearchQueryEngine},
        search_index::{list_direct_entries, read_fingerprint, scan, CompactFileIndex},
    };
    use std::{
        env, fs,
        path::{Path, PathBuf},
        time::Instant,
    };

    fn modified() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap()
    }
    fn add(index: &mut CompactFileIndex, path: &str, dir: bool) {
        index.add_path(path, dir, modified()).unwrap();
    }
    fn hits(index: &CompactFileIndex, query: &str) -> Vec<SearchHit> {
        search(
            index,
            None,
            &SearchSettings::default(),
            query,
            "all",
            None,
            &[],
        )
    }
    fn only(index: &CompactFileIndex, query: &str) -> SearchHit {
        let mut items = hits(index, query);
        assert_eq!(items.len(), 1);
        items.pop().unwrap()
    }
    fn path(p: &Path) -> &str {
        p.to_str().unwrap()
    }

    #[test]
    fn pinyin_initials() {
        assert_eq!(PinyinSearch::initials("微信"), "wx");
        assert!(PinyinSearch::score("wx", "微信", "", "") > 0);
        assert!(PinyinSearch::score("wx", "记事本", "", "") <= 0);
        assert_eq!(PinyinSearch::score("yy", "UU加速器", "", ""), 750);
    }

    #[test]
    fn unordered_case_insensitive_and() {
        let mut index = CompactFileIndex::default();
        let target = r"C:\docs\Alpha-Beta.txt";
        for p in [target, r"C:\docs\alpha.txt", r"C:\docs\beta.txt"] {
            add(&mut index, p, false);
        }
        assert_eq!(only(&index, "beta  ALPHA").full_path, target);
        assert!(hits(&index, "alpha missing").is_empty());
    }
    #[test]
    fn chinese_name_ranges_and_pinyin() {
        let mut index = CompactFileIndex::default();
        let target = r"C:\docs\微信.txt";
        add(&mut index, target, false);
        add(&mut index, r"C:\docs\记事本.txt", false);
        let hit = only(&index, "微信");
        assert_eq!(hit.full_path, target);
        assert_eq!(hit.match_ranges, [[0, 2]]);
        assert_eq!(only(&index, "wx").full_path, target);
    }
    #[test]
    fn chinese_directory_by_name_or_initials() {
        let mut index = CompactFileIndex::default();
        let target = r"C:\docs\毕业材料";
        add(&mut index, target, true);
        add(&mut index, r"C:\docs\毕业设计", true);
        let hit = only(&index, "毕业材料");
        assert_eq!(hit.full_path, target);
        assert_eq!(hit.kind, "folder");
        assert_eq!(only(&index, "bycl").full_path, target);
    }
    #[test]
    fn context_boost_respects_path_boundaries() {
        let mut index = CompactFileIndex::default();
        let context = r"C:\docs\毕业材料";
        let direct = r"C:\docs\毕业材料\报告.pdf";
        let nested = r"C:\docs\毕业材料\初稿\附件\报告.pdf";
        let sibling = r"C:\docs\毕业材料备份\报告.pdf";
        for p in [sibling, nested, direct] {
            add(&mut index, p, false);
        }
        let base = hits(&index, "报告");
        let results = search(
            &index,
            None,
            &SearchSettings::default(),
            "报告",
            "all",
            Some(context),
            &[],
        );
        assert_eq!(base.len(), 3);
        assert_eq!(results.len(), 3);
        for (hit, (name, bonus)) in results
            .iter()
            .zip([(direct, 500), (nested, 300), (sibling, 0)])
        {
            assert_eq!(hit.full_path, name);
            assert_eq!(
                hit.score - base.iter().find(|v| v.full_path == name).unwrap().score,
                bonus
            );
        }
    }
    #[test]
    fn recent_duplicate_basename_rises_to_first() {
        let mut index = CompactFileIndex::default();
        for p in [r"C:\one\report.txt", r"C:\two\report.txt"] {
            add(&mut index, p, false);
        }
        let mut settings = SearchSettings::default();
        let before = hits(&index, "report");
        assert_eq!(before.len(), 2);
        assert_ne!(before[0].full_path, before[1].full_path);
        settings.recent_opened.push(before[1].full_path.clone());
        let after = search(&index, None, &settings, "report", "all", None, &[]);
        assert_eq!(after.len(), 2);
        assert_eq!(before[1].full_path, after[0].full_path);
    }
    #[test]
    fn binary_fingerprint_and_chinese_hierarchy() {
        let dir = tmp();
        let mut index = CompactFileIndex::default();
        let root = index.add_entry(-1, r"C:\docs", true, modified()).unwrap();
        let folder = index.add_entry(root, "项目", true, modified()).unwrap();
        index
            .add_entry(folder, "预算表.xlsx", false, modified())
            .unwrap();
        let cache = dir.join("search-index.bin");
        index.save_binary(&cache, "roots-a").unwrap();
        // 独立列出 BinaryWriter 的预期字节，防止读写两端同时偏离原版格式。
        let mut expected = b"L2SI\x01\0\0\0\x07roots-a\x1b\0\0\0".to_vec();
        expected.extend(r"C:\docs项目预算表.xlsx".as_bytes());
        expected.extend(b"\x09\0\0\0xmysbxlsx\x03\0\0\0");
        expected.extend([
            255, 255, 255, 255, 0, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 1, 0, 0x19, 0x25, 0, 0, 0, 0, 7,
            0, 0, 0, 6, 0, 0, 0, 0, 0, 2, 5, 1, 0x19, 0x25, 1, 0, 0, 0, 13, 0, 0, 0, 14, 0, 2, 0,
            0, 0, 7, 4, 2, 0x19, 0x25,
        ]);
        assert_eq!(fs::read(&cache).unwrap(), expected);
        let mut loaded = CompactFileIndex::default();
        assert!(!loaded.try_load_binary(&cache, "roots-b"));
        assert!(loaded.empty());
        assert!(loaded.try_load_binary(&cache, "roots-a"));
        assert!(!loaded.empty());
        let target = r"C:\docs\项目\预算表.xlsx";
        assert_eq!(only(&loaded, "预算表").full_path, target);

        // 破坏父记录编号，加载失败时仍保留上一次有效索引。
        let mut bytes = fs::read(&cache).unwrap();
        let pos = bytes.len() - 19;
        bytes[pos..pos + 4].copy_from_slice(&2i32.to_le_bytes());
        fs::write(&cache, bytes).unwrap();
        assert!(!loaded.try_load_binary(&cache, "roots-a"));
        assert_eq!(only(&loaded, "预算表").full_path, target);
    }
    #[test]
    fn incremental_rename_remove_recreate() {
        let mut index = CompactFileIndex::default();
        let (src, dst) = (r"C:\docs\draft.txt", r"C:\docs\final.txt");
        add(&mut index, src, false);
        assert_eq!(only(&index, "draft").full_path, src);
        assert!(index.rename_entry(src, dst));
        assert!(hits(&index, "draft").is_empty());
        assert_eq!(only(&index, "final").full_path, dst);
        assert!(index.mark_deleted(dst));
        assert!(hits(&index, "final").is_empty());
        index
            .add_path(dst, false, modified() + Duration::hours(1))
            .unwrap();
        assert_eq!(only(&index, "final").full_path, dst);
    }
    #[test]
    fn path_fragment_folder_move_and_recursive_removal() {
        let mut index = CompactFileIndex::default();
        let root = index.add_entry(-1, r"C:\docs", true, modified()).unwrap();
        let folder = index.add_entry(root, "宣传部", true, modified()).unwrap();
        let sub = index.add_entry(folder, "images", true, modified()).unwrap();
        index.add_entry(sub, "海报.png", false, modified()).unwrap();
        assert_eq!(only(&index, "images/海报").name, "海报.png");
        assert_eq!(only(&index, "宣传 海报").name, "海报.png");
        assert!(index.rename_entry(r"C:\docs\宣传部", r"C:\docs\宣传组"));
        assert_eq!(
            only(&index, "海报").full_path,
            r"C:\docs\宣传组\images\海报.png"
        );
        assert!(index.mark_deleted(r"C:\docs\宣传组"));
        assert_eq!(index.file_count(), 0);
    }
    #[test]
    fn empty_query_common_apps_and_filter() {
        let mut index = CompactFileIndex::default();
        let file = r"C:\docs\report.pdf";
        add(&mut index, file, false);
        let mut settings = SearchSettings::default();
        settings.recent_opened.push(file.into());
        let mut launcher = LauncherState::default();
        let mut category = CategoryItem::default();
        for (name, target, count) in [("记事本", "notepad.exe", 0), ("画图", "mspaint.exe", 80)]
        {
            category.items.push(AppEntry {
                name: name.into(),
                target_path: target.into(),
                launch_count: count,
                ..Default::default()
            });
        }
        launcher.categories.push(category);
        let run = |s: &SearchSettings, mode: &str| {
            SearchQueryEngine::search(&index, Some(&launcher), s, "", mode, None, &[])
        };
        let results = run(&settings, "all");
        assert_eq!(results.len(), 3);
        assert_eq!(results[0].full_path, file);
        assert_eq!(results[1].name, "画图");
        assert_eq!(run(&settings, "app").len(), 2);
        settings.include_apps = false;
        assert_eq!(run(&settings, "all").len(), 1);
    }
    #[test]
    fn include_folders_off() {
        let mut index = CompactFileIndex::default();
        add(&mut index, r"C:\docs\archive", true);
        add(&mut index, r"C:\docs\archive.zip", false);
        assert_eq!(hits(&index, "archive").len(), 2);
        let s = SearchSettings {
            include_folders: false,
            ..Default::default()
        };
        let files = search(&index, None, &s, "archive", "all", None, &[]);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].full_path, r"C:\docs\archive.zip");
    }

    fn options(a: &Path, b: &Path, cap: i32) -> SearchSettings {
        SearchSettings {
            custom_roots: vec![path(a).into(), path(b).into()],
            max_indexed_files: cap,
            ..Default::default()
        }
    }
    #[test]
    fn round_robin_over_flat_large_root() {
        let root = tmp();
        let (a, b) = (root.join("平铺A"), root.join("平铺B"));
        let target = b.join("小根目录");
        fs::create_dir_all(&target).unwrap();
        fs::create_dir_all(&a).unwrap();
        fs::write(b.join("乙样本.txt"), "B").unwrap();
        for i in 0..12 {
            fs::write(a.join(format!("甲样本{i}.txt")), "A").unwrap();
        }
        let s = options(&a, &b, 6);
        let index = scan(&s.custom_roots, &s).unwrap();
        assert_eq!(index.file_count(), 6);
        assert_eq!(hits(&index, "甲样本").len(), 5);
        assert_eq!(hits(&index, "乙样本").len(), 1);
        assert_eq!(only(&index, "小根目录").full_path, path(&target));
    }
    #[test]
    fn multi_root_breadth_first_and_unlimited_scan() {
        let root = tmp();
        let (a, b) = (root.join("A"), root.join("B"));
        let target = b.join("毕业材料");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("小根样本.txt"), "B").unwrap();
        for i in 0..4 {
            let leaf = a.join(format!("分支{i}")).join(format!("二级目录{i}"));
            fs::create_dir_all(&leaf).unwrap();
            for j in 0..12 {
                fs::write(leaf.join(format!("大根样本{j}.txt")), "A").unwrap();
            }
        }
        let mut s = options(&a, &b, 8);
        let index = scan(&s.custom_roots, &s).unwrap();
        assert_eq!(index.file_count(), 8);
        assert_eq!(only(&index, "毕业材料").full_path, path(&target));
        assert_eq!(hits(&index, "小根样本").len(), 1);
        assert_eq!(hits(&index, "大根样本").len(), 7);
        assert_eq!(hits(&index, "二级目录").len(), 4);
        s.max_indexed_files = 0;
        let unlimited = scan(&s.custom_roots, &s).unwrap();
        assert_eq!(unlimited.file_count(), 49);
        assert_eq!(only(&unlimited, "毕业材料").full_path, path(&target));
    }
    #[test]
    fn explorer_direct_first_dedup_and_fallback() {
        let root = tmp();
        let (local, other) = (root.join("exp_local"), root.join("exp_other"));
        fs::create_dir_all(local.join("nested")).unwrap();
        fs::create_dir_all(&other).unwrap();
        let first = local.join("照片_001.jpg");
        let second = other.join("照片_002.jpg");
        for file in [&first, &second, &local.join("nested/照片_003.jpg")] {
            fs::write(file, [0u8; 4]).unwrap();
        }
        let direct = list_direct_entries(path(&local), false);
        assert_eq!(direct.len(), 2);
        assert!(direct.iter().any(|e| e.name == "照片_001.jpg"));
        assert!(direct.iter().any(|e| e.name == "nested" && e.is_directory));
        let mut index = CompactFileIndex::default();
        add(&mut index, path(&first), false);
        add(&mut index, path(&second), false);
        let run = |q, m| {
            search(
                &index,
                None,
                &SearchSettings::default(),
                q,
                m,
                Some(path(&local)),
                &direct,
            )
        };
        let hits = run("照片", "all");
        assert_eq!(hits.len(), 2);
        assert!(hits[0].name == "照片_001.jpg" && hits[0].in_current_folder);
        assert!(hits[1].name == "照片_002.jpg" && !hits[1].in_current_folder);
        let py = run("zp", "file");
        assert!(py[0].name == "照片_001.jpg" && py[0].in_current_folder);
        let fallback = run("002", "file");
        assert_eq!(fallback.len(), 1);
        assert!(fallback[0].name == "照片_002.jpg" && !fallback[0].in_current_folder);
    }

    #[test]
    fn real_search_index() {
        let base = env::var_os("LOCALAPPDATA").unwrap();
        let source = PathBuf::from(base).join("Lite2alls").join("search.idx");
        assert!(source.is_file());
        let root = tmp();
        let copy = root.join("copy.idx");
        let roundtrip = root.join("roundtrip.idx");
        let bytes = fs::copy(&source, &copy).unwrap();
        let fingerprint = read_fingerprint(&copy).unwrap();
        let mut index = CompactFileIndex::default();
        let start = Instant::now();
        assert!(index.try_load_binary(&copy, &fingerprint));
        let load_ms = start.elapsed().as_millis();
        let settings = SearchSettings::default();
        let start = Instant::now();
        let result = search(&index, None, &settings, "txt", "all", None, &[]);
        let query_ms = start.elapsed().as_millis();
        let returned = result.len();
        assert!(returned > 0 && returned <= settings.max_results as usize);
        index.save_binary(&roundtrip, &fingerprint).unwrap();
        drop(result);
        let files = index.file_count();
        let folders = index.folder_count();
        drop(index);
        // 避免失败时输出文件名或缓存正文，按块核对每一个字节。
        use std::io::Read;
        let mut a = fs::File::open(&copy).unwrap();
        let mut b = fs::File::open(&roundtrip).unwrap();
        assert_eq!(a.metadata().unwrap().len(), b.metadata().unwrap().len());
        let (mut left, mut right) = (vec![0u8; 65536], vec![0u8; 65536]);
        loop {
            let n = a.read(&mut left).unwrap();
            if n == 0 {
                break;
            }
            b.read_exact(&mut right[..n]).unwrap();
            assert!(left[..n] == right[..n]);
        }
        drop((a, b));
        fs::remove_file(&copy).unwrap();
        fs::remove_file(&roundtrip).unwrap();
        println!("{bytes} {files} {folders} {load_ms} {query_ms} {returned}");
    }

    #[test]
    fn chunked_pool_boundary_truncate_and_streaming_roundtrip() {
        let mut index = CompactFileIndex::default();
        let now = Utc::now();
        let root_id = index.add_entry(-1, r"F:\PoolTest", true, now).unwrap();

        // 写入足够多的长 ASCII 文件名跨越 1 MiB 边界，并穿插重复插入触发 truncate 回退。
        let mut long_names = Vec::new();
        for i in 0..4200 {
            let name = format!("f{i:04}_{}.txt", "a".repeat(260));
            let id = index.add_entry(root_id, &name, false, now).unwrap();
            let dup = index.add_entry(root_id, &name, false, now).unwrap();
            assert_eq!(id, dup);
            if i < 5 || i >= 4195 {
                long_names.push((id, name));
            }
        }
        // 同时验证非 ASCII 空/有效拼音以及零长读取边界。
        let ascii_id = index.add_entry(root_id, "pure_ascii.log", false, now).unwrap();
        let zh_id = index.add_entry(root_id, "测试文档.txt", false, now).unwrap();
        assert_eq!(index.file_count(), 4202);

        let dir = tmp();
        let idx_path = dir.join("chunked.idx");
        index.save_binary(&idx_path, "fp/chunked").unwrap();
        // 确认无残留 .tmp 文件
        let tmp_leftovers: Vec<_> = fs::read_dir(&*dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("tmp"))
            .collect();
        assert!(tmp_leftovers.is_empty());

        let mut loaded = CompactFileIndex::default();
        assert!(loaded.try_load_binary(&idx_path, "fp/chunked"));
        assert_eq!(loaded.file_count(), 4202);
        for (id, expected_name) in &long_names {
            assert_eq!(loaded.get_full_path(*id), format!(r"F:\PoolTest\{expected_name}"));
        }
        assert!(loaded.get_full_path(ascii_id).ends_with("pure_ascii.log"));
        assert!(loaded.get_full_path(zh_id).ends_with("测试文档.txt"));

        // 二次流式保存应逐字节一致
        let idx_path_2 = dir.join("chunked2.idx");
        loaded.save_binary(&idx_path_2, "fp/chunked").unwrap();
        assert_eq!(fs::read(&idx_path).unwrap(), fs::read(&idx_path_2).unwrap());

        // 损坏尾随多余字节必须拒绝加载
        let mut corrupt = fs::read(&idx_path).unwrap();
        corrupt.push(0x42);
        let corrupt_path = dir.join("corrupt.idx");
        fs::write(&corrupt_path, &corrupt).unwrap();
        let mut bad = CompactFileIndex::default();
        assert!(!bad.try_load_binary(&corrupt_path, "fp/chunked"));

        let _ = fs::remove_file(&idx_path);
        let _ = fs::remove_file(&idx_path_2);
        let _ = fs::remove_file(&corrupt_path);
    }
}

fn check_v3(x: &SearchSettings) {
    assert!(x.explorer_type_to_search && x.file_dialog_dock && x.quick_switch);
    assert_eq!(x.max_indexed_files, 2000000);
    for name in [
        "site-packages",
        "Code Cache",
        "GPUCache",
        "Crashpad",
        "Service Worker",
        "CacheStorage",
        "Temp",
        "tmp",
        ".gradle",
        ".m2",
        ".cargo",
        "target",
        ".nuget",
    ] {
        assert!(x.is_excluded_directory(name))
    }
    assert_eq!(
        x.exclude_dir_names
            .iter()
            .map(|s| s.to_lowercase())
            .collect::<std::collections::HashSet<_>>()
            .len(),
        x.exclude_dir_names.len()
    );
}
#[test]
fn search_defaults() {
    let x = SearchSettings::default();
    check_v3(&x);
    assert!(x.enabled && x.include_apps && x.include_folders && !x.show_hidden && x.close_on_blur);
    assert_eq!((x.double_ctrl_interval_ms, x.max_results), (360, 40));
    assert!(
        x.is_excluded_directory(".git")
            && x.is_excluded_directory("NODE_MODULES")
            && !x.is_excluded_directory("node_modules_backup")
    );
}
#[test]
fn search_bounds() {
    for (a, b, c, expected) in [
        (149, 9, 49999, (150, 10, 50000)),
        (801, 101, 5000001, (800, 100, 5000000)),
        (360, 40, 0, (360, 40, 0)),
    ] {
        let mut s = SearchSettings {
            double_ctrl_interval_ms: a,
            max_results: b,
            max_indexed_files: c,
            ..Default::default()
        };
        s.normalize();
        assert_eq!(
            (
                s.double_ctrl_interval_ms,
                s.max_results,
                s.max_indexed_files
            ),
            expected
        );
    }
}
#[test]
fn migrate_v2_default_and_keep_v3_overrides() {
    let d = tmp();
    let store = AtomicConfigStore::new(AppPaths::new(&*d));
    fs::write(&store.paths.config_path,r#"{"SchemaVersion":2,"Search":{"MaxIndexedFiles":500000,"ExcludeDirNames":["自定义","TEMP","temp"]}}"#).unwrap();
    let mut s = store.load().unwrap();
    assert_eq!(s.schema_version, 3);
    check_v3(&s.search);
    assert!(s.search.is_excluded_directory("自定义"));
    let written: AppState =
        serde_json::from_slice(&fs::read(&store.paths.config_path).unwrap()).unwrap();
    assert_eq!(written.schema_version, 3);
    check_v3(&written.search);
    let x = &mut s.search;
    x.max_indexed_files = 500000;
    x.exclude_dir_names.clear();
    x.explorer_type_to_search = false;
    x.file_dialog_dock = false;
    x.quick_switch = false;
    store.save(&mut s).unwrap();
    let y = store.load().unwrap().search;
    assert_eq!(y.max_indexed_files, 500000);
    assert!(
        y.exclude_dir_names.is_empty()
            && !y.explorer_type_to_search
            && !y.file_dialog_dock
            && !y.quick_switch
    );
}
#[test]
fn migrate_v2_custom_cap() {
    let mut state = AppState {
        schema_version: 2,
        ..Default::default()
    };
    state.search.max_indexed_files = 750000;
    state.normalize();
    assert_eq!(
        (state.schema_version, state.search.max_indexed_files),
        (3, 750000)
    );
}
#[test]
fn clean_lists_and_limit_history() {
    let mut x:SearchSettings=serde_json::from_str(r#"{"CustomRoots":[null,"C:\\docs"," ","C:\\docs"],"ExcludeDirNames":["","temp","temp"],"RecentOpened":[null,"C:\\docs\\0.txt"," "]}"#).unwrap();
    x.recent_opened
        .extend((0..70).map(|i| format!(r"C:\docs\{i}.txt")));
    x.normalize();
    assert_eq!(x.custom_roots, [r"C:\docs"]);
    assert_eq!(x.exclude_dir_names, ["temp"]);
    assert!(x.is_excluded_directory("temp"));
    assert_eq!(x.recent_opened.len(), 64);
    assert_eq!(x.recent_opened[0], r"C:\docs\0.txt");
    assert_eq!(x.recent_opened[63], r"C:\docs\63.txt");
}
#[test]
fn toggle_search_without_arguments() {
    assert_eq!(GestureActionType::TOGGLE_QUICK_SEARCH, "ToggleQuickSearch");
    assert!(ShortcutParser::validate_action(
        GestureActionType::TOGGLE_QUICK_SEARCH,
        "",
        "*"
    ));
}
#[test]
fn geekdesk_preview() {
    fn str7(b: &mut Vec<u8>, s: &str) {
        b.push(s.len() as u8);
        b.extend(s.as_bytes())
    }
    fn obj(b: &mut Vec<u8>, id: i32, name: &str, fields: &[&str]) {
        b.push(4);
        b.extend(id.to_le_bytes());
        str7(b, name);
        b.extend((fields.len() as i32).to_le_bytes());
        for f in fields {
            str7(b, f)
        }
        b.extend(vec![2; fields.len()]);
    }
    fn list(b: &mut Vec<u8>, id: i32) {
        obj(b, id, "List", &["_size", "_items"]);
        b.extend([8, 8, 1, 0, 0, 0, 16]);
        b.extend((id + 1).to_le_bytes());
        b.extend(1i32.to_le_bytes());
    }
    let mut b = vec![0];
    for i in [1i32, -1, 1, 0] {
        b.extend(i.to_le_bytes())
    }
    obj(&mut b, 1, "Root", &["menuList"]);
    list(&mut b, 2);
    obj(&mut b, 4, "Menu", &["menuName", "iconList"]);
    b.extend([6, 5, 0, 0, 0]);
    str7(&mut b, "测试分类");
    list(&mut b, 6);
    obj(&mut b, 8, "Icon", &["name"]);
    b.extend([6, 9, 0, 0, 0]);
    str7(&mut b, "测试应用");
    b.push(11);
    let d = tmp();
    let path = d.join("sample.nrbf");
    fs::write(&path, &b).unwrap();
    let r = GeekDeskNrbfReader::preview(&path).unwrap();
    assert_eq!(r.categories.len(), 1);
    assert_eq!(r.categories[0].name, "测试分类");
    assert_eq!((r.categories[0].app_count, r.total_apps), (1, 1));
    assert_eq!(fs::read(&path).unwrap(), b);
    let cache = IconCacheStore::new(&AppPaths::new(&*d));
    let mut state = AppState::default();
    for (overwrite, expected) in [(false, (1, 0, 0)), (false, (0, 0, 1)), (true, (0, 1, 1))] {
        let r =
            GeekDeskNrbfReader::import_into_state(&path, &mut state, &cache, overwrite).unwrap();
        assert_eq!(
            (r.imported_apps, r.updated_apps, r.duplicate_count),
            expected
        );
    }
}
#[test]
fn geekdesk_invalid_header() {
    let d = tmp();
    let p = d.join("invalid.nrbf");
    fs::write(&p, [255]).unwrap();
    assert!(GeekDeskNrbfReader::preview(&p).is_err());
}
#[test]
fn defaults_rotation_and_v1() {
    let d = tmp();
    let store = AtomicConfigStore::new(AppPaths::new(&*d));
    let mut s = default_state();
    let p = &s.peek;
    assert!(
        p.enabled
            && !p.close_on_blur
            && p.auto_size_by_content
            && p.html_default_rendered
            && p.trigger_hotkey == "Space"
    );
    assert_eq!(
        (s.schema_version, s.glass.window_width, s.glass.peek_width),
        (3, 940, 960)
    );
    assert_eq!(s.search.exclude_dir_names.len(), 32);
    assert!(!s.search.is_excluded_directory(".rustup"));
    assert_eq!(
        (
            s.launcher.categories.len(),
            s.gesture.rules.len(),
            s.gesture.templates.len()
        ),
        (3, 9, 8)
    );
    for i in 1..=7 {
        s.glass.window_width = 900 + i;
        s.peek.trigger_hotkey = if i == 7 { "Ctrl+Space" } else { "Space" }.into();
        store.save(&mut s).unwrap();
    }
    let x = store.load().unwrap();
    assert_eq!(x.glass.window_width, 907);
    assert_eq!(x.peek.trigger_hotkey, "Ctrl+Space");
    assert_eq!(store.paths.backups_dir.read_dir().unwrap().count(), 5);
    let v1 = AtomicConfigStore::new(AppPaths::new(d.join("v1")));
    v1.paths.ensure_directories().unwrap();
    fs::write(
        &v1.paths.config_path,
        r#"{"SchemaVersion":1,"Peek":{"CloseOnBlur":true,"TriggerHotkey":"Space"}}"#,
    )
    .unwrap();
    let mut s = v1.load().unwrap();
    assert_eq!(s.schema_version, 3);
    assert!(!s.peek.close_on_blur);
    s.peek.close_on_blur = true;
    v1.save(&mut s).unwrap();
    assert!(v1.load().unwrap().peek.close_on_blur);
}
#[test]
fn legacy_suite() {
    let d = tmp();
    let desk = d.join("rd");
    let peek = d.join("rp");
    fs::create_dir(&desk).unwrap();
    fs::create_dir(&peek).unwrap();
    let mut s = default_state();
    s.launcher.categories[0].items.push(AppEntry {
        name: "测试程序".into(),
        target_path: r"C:\Windows\notepad.exe".into(),
        ..Default::default()
    });
    let a = serde_json::to_vec(&s).unwrap();
    let b = r#"{"Enabled":true,"TriggerHotkey":"Alt+Space","WordPreviewMode":"office","AutoSizeByContent":true,"HtmlDefaultRendered":false,"Glass":{"MaterialMode":"frosted","WindowWidth":1100,"WindowHeight":780}}"#;
    fs::write(desk.join("config.json"), &a).unwrap();
    fs::write(peek.join("config.json"), b).unwrap();
    let mut x = default_state();
    let cache = IconCacheStore::new(&AppPaths::new(d.join("cache")));
    assert_eq!(
        LegacySuiteMigrator::import_right_desk(&desk, &mut x, Some(&cache), false)
            .unwrap()
            .apps_added,
        1
    );
    let r = LegacySuiteMigrator::import_right_peek(&peek, &mut x, true).unwrap();
    assert_eq!(x.peek.trigger_hotkey, "Alt+Space");
    assert_eq!(x.peek.word_preview_mode, "office");
    assert!(!x.peek.html_default_rendered && r.glass_settings_imported);
    assert_eq!(x.glass.material_mode, "frosted");
    assert_eq!(x.glass.peek_width, 1100);
    assert_eq!(fs::read(desk.join("config.json")).unwrap(), a);
    assert_eq!(fs::read(peek.join("config.json")).unwrap(), b.as_bytes());
}

#[test]
fn semver() {
    assert_eq!(Update::try_parse_sem_ver("v1.2.3"), Some([1, 2, 3]));
    assert_eq!(Update::try_parse_sem_ver("1.2"), Some([1, 2, 0]));
    for s in ["bad", "1.-2.0"] {
        assert_eq!(Update::try_parse_sem_ver(s), None)
    }
    assert!(Update::is_newer("v1.10.0", "1.2.0"));
    assert!(!Update::is_newer("v1.2.0", "1.2.0") && !Update::is_newer("v1.1.9", "1.2.0"));
}
#[test]
fn release_hash_and_mirror() {
    let sha = "3A945B896E6DF4B8CA366E1587CC6630DC1589D744F99DB3E4567E342BE04FAE";
    for s in [
        format!("- SHA-256：\x60{}\x60", sha.to_lowercase()),
        format!("SHA256: {sha}"),
    ] {
        assert_eq!(Update::extract_sha256(&s).as_deref(), Some(sha))
    }
    assert!(Update::extract_sha256("无校验码").is_none());
    assert_eq!(
        Update::normalize_mirror_prefix("mirror.example.com", false).unwrap(),
        "https://mirror.example.com/"
    );
    assert_eq!(
        Update::normalize_mirror_prefix("ftp://bad.host", true).unwrap(),
        ""
    );
    assert!(Update::normalize_mirror_prefix("javascript:alert(1)", false).is_err());
    let url = AppVersion::LATEST_RELEASE_API_URL;
    assert!(
        Update::is_allowed_official_host(url)
            && !Update::is_allowed_official_host("https://evil.example.com/file.zip")
    );
    assert_eq!(
        Update::build_request_url(url, "mirror.example.com").unwrap(),
        format!("https://mirror.example.com/{url}")
    );
}
fn archive(p: &Path, entries: &[(&str, &[u8])]) {
    let mut z = zip::ZipWriter::new(fs::File::create(p).unwrap());
    for &(name, data) in entries {
        z.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        z.write_all(data).unwrap();
    }
    z.finish().unwrap();
}
#[test]
fn safe_update_zip() {
    let d = tmp();
    let zip = d.join("good.zip");
    let names = REQUIRED_PAYLOAD_FILES.map(|s| format!("Lite2allsRust/{s}"));
    archive(
        &zip,
        &names.each_ref().map(|n| (n.as_str(), b"ok".as_slice())),
    );
    let payload = Update::safe_extract_zip(&zip, d.join("stage")).unwrap();
    Update::validate_staged_payload(&payload).unwrap();
    let sha = Update::compute_file_sha256(&zip).unwrap();
    assert_eq!(sha.len(), 64);
    assert!(Update::verify_sha256(&zip, &sha).unwrap());
    fs::rename(
        payload.join("Lite2allsRust.exe"),
        payload.join("Lite2alls.exe"),
    )
    .unwrap();
    assert!(Update::validate_staged_payload(&payload).is_err());
    for (i, name) in ["../escape.txt", r"..\escape.txt", "file:stream", "NUL.txt"]
        .into_iter()
        .enumerate()
    {
        archive(&zip, &[(name, b"bad")]);
        assert!(Update::safe_extract_zip(&zip, d.join(format!("evil{i}"))).is_err());
    }
    assert!(!d.join("escape.txt").exists());
}
#[test]
fn update_settings_and_script() {
    let mut s = AppState::default();
    s.update.mirror_prefix = "invalid host with spaces".into();
    s.normalize();
    assert_eq!(s.update.mirror_prefix, "");
    let script = Update::build_apply_script(
        1234,
        r"F:\杂\Lite2alls's",
        r"F:\stage\Lite2allsRust",
        r"F:\stage",
        r"F:\dl.zip",
        r"F:\log.txt",
        r"F:\done.txt",
        "1.2.0",
    );
    for needle in [
        r"'F:\杂\Lite2alls''s'",
        "Rollback failed",
        "$markerPath",
        "Lite2allsRust.exe",
        "WebView2Loader.dll",
    ] {
        assert!(script.contains(needle))
    }
    assert!(!script.contains("WinForms.dll"));
}

#[test]
fn real_config() {
    let d = tmp();
    let store = AtomicConfigStore::new(AppPaths::new(&*d));
    let dest = &store.paths.config_path;
    fs::copy(AppPaths::default().config_path, dest).unwrap();
    let raw = fs::read(dest).unwrap();
    let json: serde_json::Value =
        serde_json::from_slice(raw.strip_prefix(&[239, 187, 191]).unwrap_or(&raw)).unwrap();
    let s = store.load().unwrap();
    assert_eq!(s.schema_version, 3);
    assert_eq!(json["SchemaVersion"], 3);
    let (c, r, t) = (
        s.launcher.categories.len(),
        s.gesture.rules.len(),
        s.gesture.templates.len(),
    );
    assert_eq!(c, json["Launcher"]["Categories"].as_array().unwrap().len());
    assert_eq!(r, json["Gesture"]["Rules"].as_array().unwrap().len());
    assert_eq!(t, json["Gesture"]["Templates"].as_array().unwrap().len());
    assert!(fs::read(dest).unwrap() == raw);
    assert!(!store.paths.log_path.exists());
    let v = serde_json::to_value(&s).unwrap();
    assert!(json.as_object().unwrap().keys().all(|k| v.get(k).is_some()));
    for (i, cat) in s.launcher.categories.iter().enumerate() {
        let items = json["Launcher"]["Categories"][i]["Items"]
            .as_array()
            .unwrap();
        assert_eq!(cat.items.len(), items.len());
        for (app, original) in cat.items.iter().zip(items) {
            assert!(original["Id"].as_str() == Some(app.id.as_str()));
            assert!(original["TargetPath"].as_str().unwrap_or("") == app.target_path);
        }
    }
    fn compare(a: &serde_json::Value, b: &serde_json::Value, counts: &mut [usize; 4]) {
        use serde_json::Value::*;
        match (a, b) {
            (Object(x), Object(y)) => {
                for (k, v) in x {
                    if let Some(w) = y.get(k) {
                        compare(v, w, counts)
                    } else {
                        counts[0] += 1
                    }
                }
            }
            (Array(x), Array(y)) if x.len() == y.len() => {
                for (v, w) in x.iter().zip(y) {
                    compare(v, w, counts)
                }
            }
            (Null, String(v)) if v.is_empty() => counts[1] += 1,
            (Number(v), Number(w)) if v.as_f64() == w.as_f64() => counts[2] += 1,
            _ if a == b => (),
            _ => counts[3] += 1,
        }
    }
    assert_eq!(
        json["Search"]["ExcludeDirNames"].as_array().unwrap().len(),
        s.search.exclude_dir_names.len()
    );
    let mut counts = [0; 4];
    compare(&json, &v, &mut counts);
    assert_eq!(counts[0] + counts[1] + counts[3], 0);
    let mut roundtrip = s.clone();
    store.save(&mut roundtrip).unwrap();
    assert!(serde_json::to_value(store.load().unwrap()).unwrap() == v);
    println!("3 {c} {r} {t}");
}
#[test]
fn dates_and_pascal_case() {
    for date in [
        r#""\/Date(1704067200000)\/""#,
        r#""\/Date(1704067200000+0800)\/""#,
        r#""2024-01-01T08:00:00+08:00""#,
    ] {
        let app: AppEntry = serde_json::from_str(&format!(
            r#"{{"CreatedUtc":{date},"LastLaunchedUtc":null}}"#
        ))
        .unwrap();
        assert!(app.last_launched_utc.is_none());
        assert_eq!(app.created_utc.unwrap().timestamp_millis(), 1704067200000);
        let mut s = default_state();
        s.launcher.categories[0].items.push(app);
        let d = tmp();
        let store = AtomicConfigStore::new(AppPaths::new(&*d));
        store.save(&mut s).unwrap();
        assert!(fs::read_to_string(&store.paths.config_path)
            .unwrap()
            .contains(r#""CreatedUtc": "\/Date(1704067200000)\/""#));
        assert_eq!(
            store.load().unwrap().launcher.categories[0].items[0].created_utc,
            s.launcher.categories[0].items[0].created_utc
        );
    }
}
#[test]
fn sharing_violation_and_backup_recovery() {
    use std::os::windows::fs::OpenOptionsExt;
    let d = tmp();
    let store = AtomicConfigStore::new(AppPaths::new(&*d));
    let mut s = default_state();
    for i in 900..903 {
        s.glass.window_width = i;
        store.save(&mut s).unwrap()
    }
    let file = &store.paths.config_path;
    let raw = fs::read(file).unwrap();
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(file)
        .unwrap();
    assert!(store.load().is_err());
    assert!(store.save(&mut s).is_err());
    drop(lock);
    assert!(fs::read(file).unwrap() == raw);
    fs::write(file, [0xff]).unwrap();
    fs::write(store.paths.backups_dir.join("config.bak.1"), b"{").unwrap();
    let x = store.load().unwrap();
    assert_eq!(x.glass.window_width, 900);
    assert_eq!(store.load().unwrap().glass.window_width, 900);
    assert_eq!(
        fs::read(store.paths.backups_dir.join("config.bak.1")).unwrap(),
        b"{"
    );
}
#[test]
fn ink_zip_and_overwrite() {
    let d = tmp();
    let zip = d.join("ink.zip");
    archive(&zip,&[("nested/RightInk.json",br#"{"Rules":[{"Sign":"UP","ActionValue":"Settings"}],"Templates":[{"Sign":"UP","Data":[0,1,2,3]}]}"#)]);
    let mut s = default_state();
    let id = s.gesture.rules[0].id.clone();
    RightInkMigrator::import_into_state(&zip, &mut s, false).unwrap();
    assert_eq!(s.gesture.rules[0].action_type, "Shortcut");
    RightInkMigrator::import_into_state(&zip, &mut s, true).unwrap();
    assert_eq!(s.gesture.rules[0].action_type, "OpenSettings");
    assert_eq!(s.gesture.rules[0].id, id);
    assert_eq!(s.gesture.templates[0].data, [0., 1., 2., 3.]);
}
#[test]
fn logs_and_png_cache() {
    use lite2alls_rust::core::logger::RollingLogger;
    let d = tmp();
    let paths = AppPaths::new(&*d);
    paths.ensure_directories().unwrap();
    let logger = RollingLogger::new(&paths);
    for n in 0..2 {
        fs::File::create(&paths.log_path)
            .unwrap()
            .set_len(5242880)
            .unwrap();
        logger.write(&n.to_string()).unwrap();
    }
    assert_eq!(
        paths
            .log_path
            .with_extension("log.2")
            .metadata()
            .unwrap()
            .len(),
        5242880
    );
    let cache = IconCacheStore::new(&paths);
    let data = b"\x89PNG\r\n\x1a\n";
    assert!(cache.save_png(b"bad").is_err());
    let hash = cache.save_png(data).unwrap();
    assert_eq!(hash, &IconCacheStore::hash(data)[..16]);
    let file = paths.icons_dir.join(format!("{hash}.png"));
    fs::write(&file, [0; 8]).unwrap();
    cache.save_png(data).unwrap();
    assert_eq!(fs::read(file).unwrap(), data);
}

#[test]
fn distinct_directory_keys() {
    use lite2alls_rust::core::search_index::{within, CompactFileIndex};
    let mut idx = CompactFileIndex::default();
    let a = idx
        .add_path(r"F:\Straße", true, chrono::Utc::now())
        .unwrap();
    let b = idx
        .add_path(r"F:\Strasse", true, chrono::Utc::now())
        .unwrap();
    assert_ne!(a, b);
    assert!(!within(r"F:\Straße\file", r"F:\Strasse"));
    assert!(within(r"F:\strasse\file", r"F:\Strasse"));
}

#[test]
fn update_archive_limits() {
    let d = tmp();
    let zip = d.join("entries.zip");
    let names = (0..501).map(|i| format!("{i}.txt")).collect::<Vec<_>>();
    archive(
        &zip,
        &names
            .iter()
            .map(|s| (s.as_str(), &b"x"[..]))
            .collect::<Vec<_>>(),
    );
    assert!(Update::safe_extract_zip(&zip, d.join("many")).is_err());
    archive(&zip, &[("one", b"x")]);
    let mut bytes = fs::read(&zip).unwrap();
    let start = bytes.windows(4).position(|b| b == b"PK\x01\x02").unwrap();
    bytes[start + 24..start + 28].copy_from_slice(&(100u32 * 1024 * 1024 + 1).to_le_bytes());
    fs::write(&zip, bytes).unwrap();
    assert!(Update::safe_extract_zip(&zip, d.join("large")).is_err());
}
#[test]
fn normalization_boundaries() {
    let mut s:AppState=serde_json::from_str(r#"{"Launcher":{"SortMode":"?","Columns":31,"IconSize":1,"Categories":[null,{"Id":"","Items":[null,{"Id":" ","LaunchCount":-4}]}]},"Glass":{"MaterialMode":"unknown","Appearance":"unknown","BlurRadius":-1,"CornerRadius":257,"WindowWidth":479,"WindowHeight":0,"PeekWidth":0,"PeekHeight":16385,"TintOpacity":-1},"Gesture":{"Sensitive":101,"TrailWidth":0,"HudOffset":-1,"Rules":[null,{"Sign":" "}],"Templates":[{"Sign":"a","Data":[1,2,3]}]},"Peek":{"TriggerHotkey":"!bad","WordPreviewMode":"OFFICE","MaxTextPreviewBytes":4194305}}"#).unwrap();
    s.glass.dispersion_strength = f64::NAN;
    s.glass.refraction_strength = 2.;
    s.normalize();
    let app = &s.launcher.categories[0].items[0];
    assert!(!app.id.is_empty());
    assert_eq!(app.launch_count, 0);
    assert_eq!(
        (
            s.launcher.columns,
            s.launcher.icon_size,
            s.launcher.sort_mode.as_str()
        ),
        (5, 52, "Manual")
    );
    let g = s.glass;
    assert_eq!(
        (
            g.material_mode.as_str(),
            g.appearance.as_str(),
            g.blur_radius,
            g.corner_radius
        ),
        ("liquid", "auto", 16, 24)
    );
    assert_eq!(
        (g.window_width, g.window_height, g.peek_width, g.peek_height),
        (940, 620, 960, 680)
    );
    assert_eq!(
        (g.tint_opacity, g.dispersion_strength, g.refraction_strength),
        (0., 0.28, 1.)
    );
    assert_eq!(
        (
            s.gesture.sensitive,
            s.gesture.trail_width,
            s.gesture.hud_offset
        ),
        (100, 3.5, 150)
    );
    assert!(s.gesture.rules.is_empty() && s.gesture.templates.is_empty());
    assert_eq!(
        (
            s.peek.trigger_hotkey.as_str(),
            s.peek.word_preview_mode.as_str(),
            s.peek.max_text_preview_bytes
        ),
        ("Space", "office", 524288)
    );
}

#[test]
fn read_only_config_is_preserved() {
    let d = tmp();
    let store = AtomicConfigStore::new(AppPaths::new(&*d));
    let mut state = default_state();
    store.save(&mut state).unwrap();
    let path = &store.paths.config_path;
    let raw = fs::read(path).unwrap();
    let permissions = path.metadata().unwrap().permissions();
    let mut locked = permissions.clone();
    locked.set_readonly(true);
    fs::set_permissions(path, locked).unwrap();
    state.search.enabled = false;
    let attempt = store.save(&mut state);
    fs::set_permissions(path, permissions).unwrap();
    assert!(attempt.is_err());
    assert!(fs::read(path).unwrap() == raw);
}
