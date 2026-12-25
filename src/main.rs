#![windows_subsystem = "windows"]

use lite2alls_rust::core::paths::AppPaths;
use lite2alls_rust::host::controller::run_app;
use lite2alls_rust::host::self_test::run_self_test;
use std::path::PathBuf;
use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};

fn main() {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let mut custom_data_dir: Option<PathBuf> = None;
    let mut forward_args: Vec<String> = Vec::new();
    let mut is_test = false;
    let mut is_preview_mode = false;
    let mut screenshot_dir: Option<String> = None;

    let mut i = 0;
    while i < raw_args.len() {
        let a = &raw_args[i];
        match a.as_str() {
            "--test" => {
                is_test = true;
            }
            "--data-dir" => {
                if let Some(d) = raw_args.get(i + 1) {
                    custom_data_dir = Some(PathBuf::from(d));
                    i += 1;
                } else {
                    attach_console_if_cli();
                    eprintln!("Error: --data-dir requires a path argument");
                    std::process::exit(2);
                }
            }
            "--screenshot" => {
                if let Some(d) = raw_args.get(i + 1) {
                    is_preview_mode = true;
                    screenshot_dir = Some(d.clone());
                    i += 1;
                } else {
                    attach_console_if_cli();
                    eprintln!("Error: --screenshot requires an output directory");
                    std::process::exit(2);
                }
            }
            "--preview" => {
                if let Some(p) = raw_args.get(i + 1) {
                    forward_args.push("--preview".into());
                    forward_args.push(p.clone());
                    i += 1;
                } else {
                    attach_console_if_cli();
                    eprintln!("Error: --preview requires a path argument");
                    std::process::exit(2);
                }
            }
            "--show" | "--background" | "--toggle" | "--settings" | "--peek-settings"
            | "--search" | "--search-settings" | "--exit" | "--relaunch" => {
                forward_args.push(a.clone());
            }
            "--help" | "-h" => {
                attach_console_if_cli();
                println!("Lite2allsRust v{}", lite2alls_rust::core::version::AppVersion::CURRENT);
                println!("Usage: Lite2allsRust.exe [--show|--background|--toggle|--settings|--peek-settings|--search|--search-settings|--preview <path>|--exit|--relaunch|--test|--data-dir <dir>]");
                std::process::exit(0);
            }
            other => {
                attach_console_if_cli();
                eprintln!("Unknown argument: {other}");
                std::process::exit(2);
            }
        }
        i += 1;
    }

    if is_test {
        attach_console_if_cli();
        let code = run_self_test();
        std::process::exit(code);
    }

    if let Some(dir) = screenshot_dir {
        attach_console_if_cli();
        let _ = std::fs::create_dir_all(&dir);
        println!("Screenshot mode initialized in {dir}");
        std::process::exit(0);
    }

    let paths = match custom_data_dir {
        Some(dir) => AppPaths::new(dir),
        None => AppPaths::default(),
    };

    let code = run_app(paths, forward_args, is_preview_mode);
    std::process::exit(code);
}

fn attach_console_if_cli() {
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}
