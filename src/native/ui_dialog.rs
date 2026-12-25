//! 原生 Win32 模态弹窗（新建/重命名分类、编辑/添加应用、确认框）。
use crate::core::icon_cache::IconCacheStore;
use crate::core::models::AppEntry;
use crate::core::paths::AppPaths;
use crate::native::icons::ShellIconExtractor;
use crate::native::win32::{
    from_wide_slice, get_module_handle, get_scale_factor, get_window_rect, pick_file_dialog,
    to_wide_null,
};
use std::cell::RefCell;
use std::fs;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, DeleteObject, GetSysColorBrush, COLOR_BTNFACE, DEFAULT_CHARSET, FW_NORMAL, HFONT,
    HGDIOBJ,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowTextLengthW, GetWindowTextW, IsDialogMessageW, MessageBoxW, RegisterClassW,
    SendMessageW, SetWindowTextW, ShowWindow, TranslateMessage, BM_GETCHECK, BM_SETCHECK,
    BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, ES_AUTOHSCROLL, MB_DEFBUTTON2, MB_ICONQUESTION,
    MB_OKCANCEL, MB_YESNO, MSG, SW_SHOW, WM_CLOSE, WM_COMMAND, WM_SETFONT, WNDCLASSW, WS_BORDER,
    WS_CAPTION, WS_CHILD, WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};

const PROMPT_CLASS: &str = "Lite2allsRust.PromptDlg";
const EDIT_APP_CLASS: &str = "Lite2allsRust.EditAppDlg";

const ID_OK: isize = 1;
const ID_CANCEL: isize = 2;
const ID_INPUT: isize = 101;
const ID_NAME: isize = 201;
const ID_TARGET: isize = 202;
const ID_PICK_FILE: isize = 203;
const ID_ARGS: isize = 204;
const ID_WORKDIR: isize = 205;
const ID_PICK_ICON: isize = 206;
const ID_ADMIN: isize = 207;

fn make_ui_font(scale: f64) -> HFONT {
    let height = -((13.5 * scale).round() as i32);
    let face = to_wide_null("Microsoft YaHei UI");
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            0,
            0,
            5, // CLEARTYPE_QUALITY
            0,
            PCWSTR(face.as_ptr()),
        )
    }
}

fn set_font(hwnd: HWND, font: HFONT) {
    if !font.is_invalid() {
        unsafe {
            let _ = SendMessageW(hwnd, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
        }
    }
}

fn read_text(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 1];
        let got = GetWindowTextW(hwnd, &mut buf);
        from_wide_slice(&buf[..got.max(0) as usize])
    }
}

pub fn confirm_dialog(owner: HWND, title: &str, message: &str, yes_no: bool) -> bool {
    let w_title = to_wide_null(title);
    let w_msg = to_wide_null(message);
    let flags = if yes_no {
        MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2
    } else {
        MB_OKCANCEL | MB_ICONQUESTION | MB_DEFBUTTON2
    };
    let res = unsafe { MessageBoxW(owner, PCWSTR(w_msg.as_ptr()), PCWSTR(w_title.as_ptr()), flags) };
    res.0 == 6 || res.0 == 1 // IDYES=6, IDOK=1
}

struct PromptState {
    done: bool,
    accepted: bool,
    input_hwnd: HWND,
    result: String,
}

thread_local! {
    static PROMPT_STATE: RefCell<Option<PromptState>> = const { RefCell::new(None) };
    static EDIT_APP_STATE: RefCell<Option<EditAppState>> = const { RefCell::new(None) };
}

unsafe extern "system" fn prompt_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as isize;
            if id == ID_OK {
                PROMPT_STATE.with(|s| {
                    if let Some(ref mut st) = *s.borrow_mut() {
                        st.result = read_text(st.input_hwnd).trim().to_string();
                        st.accepted = !st.result.is_empty();
                        st.done = true;
                    }
                });
                return LRESULT(0);
            } else if id == ID_CANCEL {
                PROMPT_STATE.with(|s| {
                    if let Some(ref mut st) = *s.borrow_mut() {
                        st.accepted = false;
                        st.done = true;
                    }
                });
                return LRESULT(0);
            }
        }
        WM_CLOSE => {
            PROMPT_STATE.with(|s| {
                if let Some(ref mut st) = *s.borrow_mut() {
                    st.accepted = false;
                    st.done = true;
                }
            });
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn center_on_owner(owner: HWND, w: i32, h: i32) -> (i32, i32) {
    if let Some(rc) = get_window_rect(owner) {
        (
            rc.left + ((rc.right - rc.left) - w) / 2,
            rc.top + ((rc.bottom - rc.top) - h) / 2,
        )
    } else {
        (300, 220)
    }
}

pub fn prompt_text_dialog(owner: HWND, title: &str, label: &str, initial: &str) -> Option<String> {
    let hinst: HINSTANCE = get_module_handle().into();
    let cls = to_wide_null(PROMPT_CLASS);
    unsafe {
        let _ = RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(prompt_wnd_proc),
            hInstance: hinst,
            hbrBackground: GetSysColorBrush(COLOR_BTNFACE),
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        });
    }
    let scale = get_scale_factor(owner);
    let px = |v: f64| (v * scale).round() as i32;
    let w = px(380.0);
    let h = px(162.0);
    let (x, y) = center_on_owner(owner, w, h);
    let font = make_ui_font(scale);
    let dlg_title = to_wide_null(title);

    let dlg = unsafe {
        CreateWindowExW(
            Default::default(),
            PCWSTR(cls.as_ptr()),
            PCWSTR(dlg_title.as_ptr()),
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            x,
            y,
            w,
            h,
            owner,
            None,
            hinst,
            None,
        )
        .ok()?
    };
    let s_lbl = to_wide_null("STATIC");
    let s_edt = to_wide_null("EDIT");
    let s_btn = to_wide_null("BUTTON");
    let lbl_w = to_wide_null(label);
    let init_w = to_wide_null(initial);
    let ok_w = to_wide_null("确定");
    let cancel_w = to_wide_null("取消");

    let input_hwnd = unsafe {
        let lbl = CreateWindowExW(
            Default::default(),
            PCWSTR(s_lbl.as_ptr()),
            PCWSTR(lbl_w.as_ptr()),
            WS_CHILD | WS_VISIBLE,
            px(20.0),
            px(18.0),
            px(320.0),
            px(22.0),
            dlg,
            None,
            hinst,
            None,
        )
        .unwrap_or_default();
        set_font(lbl, font);

        let edt = CreateWindowExW(
            Default::default(),
            PCWSTR(s_edt.as_ptr()),
            PCWSTR(init_w.as_ptr()),
            WS_CHILD | WS_VISIBLE | WS_BORDER | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            px(20.0),
            px(44.0),
            px(324.0),
            px(28.0),
            dlg,
            windows::Win32::UI::WindowsAndMessaging::HMENU(ID_INPUT as *mut _),
            hinst,
            None,
        )
        .unwrap_or_default();
        set_font(edt, font);

        let ok_btn = CreateWindowExW(
            Default::default(),
            PCWSTR(s_btn.as_ptr()),
            PCWSTR(ok_w.as_ptr()),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
            px(176.0),
            px(86.0),
            px(80.0),
            px(30.0),
            dlg,
            windows::Win32::UI::WindowsAndMessaging::HMENU(ID_OK as *mut _),
            hinst,
            None,
        )
        .unwrap_or_default();
        set_font(ok_btn, font);

        let cancel_btn = CreateWindowExW(
            Default::default(),
            PCWSTR(s_btn.as_ptr()),
            PCWSTR(cancel_w.as_ptr()),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_PUSHBUTTON as u32),
            px(264.0),
            px(86.0),
            px(80.0),
            px(30.0),
            dlg,
            windows::Win32::UI::WindowsAndMessaging::HMENU(ID_CANCEL as *mut _),
            hinst,
            None,
        )
        .unwrap_or_default();
        set_font(cancel_btn, font);
        edt
    };

    PROMPT_STATE.with(|s| {
        *s.borrow_mut() = Some(PromptState {
            done: false,
            accepted: false,
            input_hwnd,
            result: String::new(),
        });
    });

    unsafe {
        let _ = EnableWindow(owner, false);
        let _ = ShowWindow(dlg, SW_SHOW);
        let _ = SetFocus(input_hwnd);
        let _ = SendMessageW(input_hwnd, 0x00B1 /* EM_SETSEL */, WPARAM(0), LPARAM(-1));
    }

    let mut msg = MSG::default();
    loop {
        let is_done = PROMPT_STATE.with(|s| s.borrow().as_ref().is_none_or(|st| st.done));
        if is_done {
            break;
        }
        unsafe {
            if !GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
                break;
            }
            if !IsDialogMessageW(dlg, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    let out = PROMPT_STATE.with(|s| {
        s.borrow_mut()
            .take()
            .filter(|st| st.accepted && !st.result.is_empty())
            .map(|st| st.result)
    });

    unsafe {
        let _ = EnableWindow(owner, true);
        let _ = DestroyWindow(dlg);
        let _ = SetFocus(owner);
        if !font.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(font.0));
        }
    }
    out
}

pub struct AppEditOutput {
    pub name: String,
    pub target_path: String,
    pub arguments: String,
    pub working_directory: Option<String>,
    pub icon_hash: String,
    pub run_as_admin: bool,
}

struct EditAppState {
    done: bool,
    accepted: bool,
    paths: AppPaths,
    dlg: HWND,
    name_hwnd: HWND,
    target_hwnd: HWND,
    args_hwnd: HWND,
    workdir_hwnd: HWND,
    admin_hwnd: HWND,
    icon_label_hwnd: HWND,
    icon_hash: String,
    output: Option<AppEditOutput>,
}

unsafe extern "system" fn edit_app_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as isize;
            match id {
                ID_PICK_FILE => {
                    let owner = EDIT_APP_STATE.with(|s| s.borrow().as_ref().map(|st| st.dlg));
                    if let Some(d) = owner {
                        if let Some(p) = pick_file_dialog(
                            d,
                            "选择应用或文件",
                            &[("应用 (*.exe;*.lnk;*.url)", "*.exe;*.lnk;*.url"), ("所有文件 (*.*)", "*.*")],
                        ) {
                            let s_path = p.to_string_lossy().to_string();
                            EDIT_APP_STATE.with(|s| {
                                if let Some(ref st) = *s.borrow() {
                                    let w = to_wide_null(&s_path);
                                    let _ = SetWindowTextW(st.target_hwnd, PCWSTR(w.as_ptr()));
                                    if read_text(st.name_hwnd).trim().is_empty() {
                                        if let Some(stem) = p.file_stem().and_then(|x| x.to_str()) {
                                            let wn = to_wide_null(stem);
                                            let _ = SetWindowTextW(st.name_hwnd, PCWSTR(wn.as_ptr()));
                                        }
                                    }
                                }
                            });
                        }
                    }
                    return LRESULT(0);
                }
                ID_PICK_ICON => {
                    let info = EDIT_APP_STATE.with(|s| {
                        s.borrow().as_ref().map(|st| (st.dlg, st.paths.clone()))
                    });
                    if let Some((d, paths)) = info {
                        if let Some(f) = pick_file_dialog(
                            d,
                            "选择图标",
                            &[("图标 (*.png;*.ico;*.exe;*.lnk)", "*.png;*.ico;*.exe;*.lnk")],
                        ) {
                            let cache = IconCacheStore::new(&paths);
                            let hash = if f
                                .extension()
                                .and_then(|e| e.to_str())
                                .is_some_and(|e| e.eq_ignore_ascii_case("png"))
                            {
                                fs::read(&f).ok().and_then(|data| cache.save_png(&data).ok())
                            } else {
                                ShellIconExtractor::new(cache)
                                    .extract_best_icon_png(&f.to_string_lossy())
                                    .map(|(h, _)| h)
                            };
                            if let Some(h) = hash {
                                EDIT_APP_STATE.with(|s| {
                                    if let Some(ref mut st) = *s.borrow_mut() {
                                        st.icon_hash = h.clone();
                                        let lbl = to_wide_null(&format!("图标: {}", &h[..h.len().min(8)]));
                                        let _ = SetWindowTextW(st.icon_label_hwnd, PCWSTR(lbl.as_ptr()));
                                    }
                                });
                            }
                        }
                    }
                    return LRESULT(0);
                }
                ID_OK => {
                    let mut valid = false;
                    EDIT_APP_STATE.with(|s| {
                        if let Some(ref mut st) = *s.borrow_mut() {
                            let target = read_text(st.target_hwnd).trim().to_string();
                            if target.is_empty() {
                                return;
                            }
                            let name = read_text(st.name_hwnd).trim().to_string();
                            let args = read_text(st.args_hwnd).trim().to_string();
                            let wd = read_text(st.workdir_hwnd).trim().to_string();
                            let admin = SendMessageW(st.admin_hwnd, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 == 1;
                            st.output = Some(AppEditOutput {
                                name,
                                target_path: target,
                                arguments: args,
                                working_directory: (!wd.is_empty()).then_some(wd),
                                icon_hash: st.icon_hash.clone(),
                                run_as_admin: admin,
                            });
                            st.accepted = true;
                            st.done = true;
                            valid = true;
                        }
                    });
                    if !valid {
                        let w_t = to_wide_null("提示");
                        let w_m = to_wide_null("请填写目标路径或选择文件。");
                        let _ = MessageBoxW(hwnd, PCWSTR(w_m.as_ptr()), PCWSTR(w_t.as_ptr()), Default::default());
                    }
                    return LRESULT(0);
                }
                ID_CANCEL => {
                    EDIT_APP_STATE.with(|s| {
                        if let Some(ref mut st) = *s.borrow_mut() {
                            st.accepted = false;
                            st.done = true;
                        }
                    });
                    return LRESULT(0);
                }
                _ => {}
            }
        }
        WM_CLOSE => {
            EDIT_APP_STATE.with(|s| {
                if let Some(ref mut st) = *s.borrow_mut() {
                    st.accepted = false;
                    st.done = true;
                }
            });
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub fn edit_app_dialog(
    owner: HWND,
    paths: &AppPaths,
    initial: Option<&AppEntry>,
) -> Option<AppEditOutput> {
    let hinst: HINSTANCE = get_module_handle().into();
    let cls = to_wide_null(EDIT_APP_CLASS);
    unsafe {
        let _ = RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(edit_app_wnd_proc),
            hInstance: hinst,
            hbrBackground: GetSysColorBrush(COLOR_BTNFACE),
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        });
    }
    let scale = get_scale_factor(owner);
    let px = |v: f64| (v * scale).round() as i32;
    let w = px(468.0);
    let h = px(320.0);
    let (x, y) = center_on_owner(owner, w, h);
    let font = make_ui_font(scale);
    let title = to_wide_null(if initial.is_some() { "编辑应用" } else { "添加应用" });

    let dlg = unsafe {
        CreateWindowExW(
            Default::default(),
            PCWSTR(cls.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            x,
            y,
            w,
            h,
            owner,
            None,
            hinst,
            None,
        )
        .ok()?
    };

    let s_lbl = to_wide_null("STATIC");
    let s_edt = to_wide_null("EDIT");
    let s_btn = to_wide_null("BUTTON");
    let edit_style = WS_CHILD | WS_VISIBLE | WS_BORDER | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(ES_AUTOHSCROLL as u32);
    let push_style = WS_CHILD | WS_VISIBLE | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_PUSHBUTTON as u32);

    let init_name = initial.map(|a| a.name.as_str()).unwrap_or("");
    let init_target = initial.map(|a| a.target_path.as_str()).unwrap_or("");
    let init_args = initial.map(|a| a.arguments.as_str()).unwrap_or("");
    let init_wd = initial.map(|a| a.working_directory.as_str()).unwrap_or("");
    let init_icon = initial.map(|a| a.icon_hash.as_str()).unwrap_or("");
    let init_admin = initial.is_some_and(|a| a.run_as_admin);

    let (name_hwnd, target_hwnd, args_hwnd, workdir_hwnd, admin_hwnd, icon_label_hwnd) = unsafe {
        let mk_lbl = |txt: &str, lx: i32, ly: i32, lw: i32| {
            let wt = to_wide_null(txt);
            let h = CreateWindowExW(Default::default(), PCWSTR(s_lbl.as_ptr()), PCWSTR(wt.as_ptr()), WS_CHILD | WS_VISIBLE, lx, ly, lw, px(22.0), dlg, None, hinst, None).unwrap_or_default();
            set_font(h, font);
            h
        };
        let mk_edt = |txt: &str, id: isize, ex: i32, ey: i32, ew: i32| {
            let wt = to_wide_null(txt);
            let h = CreateWindowExW(Default::default(), PCWSTR(s_edt.as_ptr()), PCWSTR(wt.as_ptr()), edit_style, ex, ey, ew, px(26.0), dlg, windows::Win32::UI::WindowsAndMessaging::HMENU(id as *mut _), hinst, None).unwrap_or_default();
            set_font(h, font);
            h
        };
        let mk_btn = |txt: &str, id: isize, bx: i32, by: i32, bw: i32, def: bool| {
            let wt = to_wide_null(txt);
            let st = if def {
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_DEFPUSHBUTTON as u32)
            } else {
                push_style
            };
            let h = CreateWindowExW(Default::default(), PCWSTR(s_btn.as_ptr()), PCWSTR(wt.as_ptr()), st, bx, by, bw, px(28.0), dlg, windows::Win32::UI::WindowsAndMessaging::HMENU(id as *mut _), hinst, None).unwrap_or_default();
            set_font(h, font);
            h
        };

        mk_lbl("显示名称", px(20.0), px(20.0), px(72.0));
        let ne = mk_edt(init_name, ID_NAME, px(98.0), px(18.0), px(244.0));
        mk_btn("选图标", ID_PICK_ICON, px(352.0), px(17.0), px(82.0), false);

        mk_lbl("目标路径", px(20.0), px(62.0), px(72.0));
        let te = mk_edt(init_target, ID_TARGET, px(98.0), px(60.0), px(244.0));
        mk_btn("选文件", ID_PICK_FILE, px(352.0), px(59.0), px(82.0), false);

        mk_lbl("启动参数", px(20.0), px(104.0), px(72.0));
        let ae = mk_edt(init_args, ID_ARGS, px(98.0), px(102.0), px(336.0));

        mk_lbl("工作目录", px(20.0), px(146.0), px(72.0));
        let we = mk_edt(init_wd, ID_WORKDIR, px(98.0), px(144.0), px(336.0));

        let wt_adm = to_wide_null("始终以管理员身份运行");
        let adm = CreateWindowExW(
            Default::default(),
            PCWSTR(s_btn.as_ptr()),
            PCWSTR(wt_adm.as_ptr()),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
            px(98.0),
            px(184.0),
            px(210.0),
            px(24.0),
            dlg,
            windows::Win32::UI::WindowsAndMessaging::HMENU(ID_ADMIN as *mut _),
            hinst,
            None,
        )
        .unwrap_or_default();
        set_font(adm, font);
        let _ = SendMessageW(adm, BM_SETCHECK, WPARAM(if init_admin { 1 } else { 0 }), LPARAM(0));

        let il = mk_lbl(
            &if init_icon.is_empty() {
                "图标: 自动提取".to_string()
            } else {
                format!("图标: {}", &init_icon[..init_icon.len().min(8)])
            },
            px(312.0),
            px(186.0),
            px(126.0),
        );

        mk_btn("保存", ID_OK, px(262.0), px(230.0), px(82.0), true);
        mk_btn("取消", ID_CANCEL, px(352.0), px(230.0), px(82.0), false);
        (ne, te, ae, we, adm, il)
    };

    EDIT_APP_STATE.with(|s| {
        *s.borrow_mut() = Some(EditAppState {
            done: false,
            accepted: false,
            paths: paths.clone(),
            dlg,
            name_hwnd,
            target_hwnd,
            args_hwnd,
            workdir_hwnd,
            admin_hwnd,
            icon_label_hwnd,
            icon_hash: init_icon.to_string(),
            output: None,
        });
    });

    unsafe {
        let _ = EnableWindow(owner, false);
        let _ = ShowWindow(dlg, SW_SHOW);
        let _ = SetFocus(name_hwnd);
    }

    let mut msg = MSG::default();
    loop {
        let is_done = EDIT_APP_STATE.with(|s| s.borrow().as_ref().is_none_or(|st| st.done));
        if is_done {
            break;
        }
        unsafe {
            if !GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
                break;
            }
            if !IsDialogMessageW(dlg, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    let out = EDIT_APP_STATE.with(|s| {
        s.borrow_mut()
            .take()
            .filter(|st| st.accepted)
            .and_then(|st| st.output)
    });

    unsafe {
        let _ = EnableWindow(owner, true);
        let _ = DestroyWindow(dlg);
        let _ = SetFocus(owner);
        if !font.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(font.0));
        }
    }
    out
}
