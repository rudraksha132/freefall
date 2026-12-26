//! Native Win32 desktop app for Freefall on Windows — designed to match the
//! macOS Freefall experience:
//! - System tray icon with custom Drop mark (click toggles popover, right-click menu).
//! - Persistent floating chat popover anchored near the taskbar (dark/light
//!   auto-theme, exact `Theme.swift` colors, rounded Win11 corners, draggable).
//! - Warm bundled Python brain + persistent multi-turn WebSocket session so
//!   you can keep chatting continuously without restarting Python or re-consenting.
//! - Mode segmented control (`Dry run` | `Background` | `Drive` with explicit consent).
//! - Settings dialog for API keys (`HKCU\Environment`), provider/model, Private
//!   app window picker, and overlay toggle.
//! - Transparent click-through flying Drop companion overlay (`overlay.rs`) with
//!   arc flights, trail, click ripples, speech bubble, `ink.draw`, and Stop/Confirm pills.

use std::cell::RefCell;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use freefall_client_core::privacy::CaptureScope;
use freefall_client_core::protocol::{ConfirmRequest, DEFAULT_BRAIN_URL, Mode};
use freefall_client_core::session::{Client, ClientConfig, SessionNotice};
use freefall_client_core::transport::WsTransport;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateBitmap, CreateSolidBrush, DeleteObject, EndPaint, HBRUSH, HGDIOBJ, InvalidateRect, PAINTSTRUCT,
    SetBkColor, SetTextColor,
};
use windows::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Controls::EM_SETCUEBANNER;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, SetFocus, UnregisterHotKey, VK_ESCAPE, VK_RETURN,
    VK_SPACE,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, BS_PUSHBUTTON, CB_ADDSTRING, CB_GETCURSEL, CB_SETCURSEL,
    CBS_DROPDOWNLIST, CallWindowProcW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, ES_AUTOHSCROLL, ES_PASSWORD, GWLP_WNDPROC, GetCursorPos,
    GetForegroundWindow, GetMessageW, GetSystemMetrics, GetWindowTextLengthW, GetWindowTextW, HICON, HTCAPTION,
    ICON_BIG, ICON_SMALL, ICONINFO, IDC_ARROW, IDC_HAND, LoadCursorW, MB_DEFBUTTON2, MB_ICONERROR, MB_ICONWARNING,
    MB_OK, MB_YESNO, MF_CHECKED, MF_SEPARATOR, MF_STRING, MSG, MessageBoxW, PostMessageW, PostQuitMessage,
    RegisterClassW, RegisterWindowMessageW, SM_CXSCREEN, SM_CYSCREEN, SPI_GETWORKAREA, SW_HIDE, SW_SHOW,
    SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos,
    SetWindowTextW, ShowWindow, SystemParametersInfoW, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RIGHTBUTTON, TrackPopupMenu,
    TranslateMessage, WM_APP, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_CTLCOLORBTN, WM_CTLCOLOREDIT, WM_CTLCOLORSTATIC,
    WM_DESTROY, WM_HOTKEY, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEWHEEL, WM_NCHITTEST, WM_PAINT,
    WM_RBUTTONUP, WM_SETCURSOR, WM_SETICON, WM_TIMER, WNDCLASSW, WNDPROC, WS_BORDER, WS_CAPTION, WS_CHILD,
    WS_CLIPCHILDREN, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_OVERLAPPED, WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
    WS_VSCROLL,
};
use windows::core::{PCWSTR, w};

use crate::brain::{self, StartedBrain};
use crate::canvas::Canvas;
use crate::companion::{
    ActiveTask, BuddyState, Color, ConfirmOverlay, HistoryItem, Palette, Point2, StepStatus, TaskStep, format_elapsed,
    mode_note,
};
use crate::gui_config::{self, GuiConfig};
use crate::win;
use crate::win::env::{
    app_log_path, append_log, blit_canvas, copy_text_to_clipboard, draw_text_alpha, font_weight, get_env,
    is_dark_theme, list_running_app_names, make_font, measure_text, set_user_env, wide,
};
use crate::win::overlay::{CompanionOverlay, OverlayAction};

const WM_TRAY: u32 = WM_APP + 1;
const WM_WORKER: u32 = WM_APP + 2;
const WM_SUBMIT_INPUT: u32 = WM_APP + 3;
const TIMER_OVERLAY: usize = 1;
const HOTKEY_SUMMON: i32 = 1;
const HOTKEY_SUMMON_ALT: i32 = 2;

const ID_TRAY_SHOW: usize = 1001;
const ID_TRAY_DRY: usize = 1002;
const ID_TRAY_BG: usize = 1003;
const ID_TRAY_DRIVE: usize = 1004;
const ID_TRAY_SETTINGS: usize = 1005;
const ID_TRAY_RESTART: usize = 1006;
const ID_TRAY_QUIT: usize = 1007;

const ID_EDIT_ASK: usize = 2001;
const ID_SET_PROVIDER: usize = 3001;
const ID_SET_KEY: usize = 3002;
const ID_SET_SCOPE: usize = 3003;
const ID_SET_OVERLAY: usize = 3004;
const ID_SET_SAVE: usize = 3005;
const ID_SET_CANCEL: usize = 3006;

const POPOVER_W: f64 = 388.0;
const POPOVER_H: f64 = 606.0;

#[derive(Debug, Clone)]
enum WorkerCmd {
    Connect {
        mode: Mode,
        drive_consent: bool,
        private_app: Option<String>,
        provider: String,
        force_restart: bool,
    },
    Submit {
        text: String,
        mode: Mode,
        drive_consent: bool,
        private_app: Option<String>,
        provider: String,
    },
    Stop,
    InsertAnswer(String),
    Shutdown,
}

#[derive(Default)]
struct ConfirmMailbox {
    reply: Option<(String, bool)>,
    cancelled: bool,
}

type ConfirmSlot = Arc<(Mutex<ConfirmMailbox>, Condvar)>;

#[derive(Debug, Clone)]
enum WorkerEvent {
    BrainStatus(BrainStatus),
    Session(SessionNotice),
    TurnDone {
        title: String,
        landed: bool,
        summary: String,
        duration_s: u32,
        mode: Mode,
    },
    Mapping {
        region: [f64; 4],
        frame: [u32; 2],
    },
    Fatal(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum BrainStatus {
    Starting,
    Ready { url: String, verified: bool },
    Error(String),
}

#[derive(Default)]
struct HitMap {
    settings_btn: Option<RECT>,
    hide_btn: Option<RECT>,
    send_btn: Option<RECT>,
    add_key_btn: Option<RECT>,
    retry_btn: Option<RECT>,
    mode_dry: Option<RECT>,
    mode_bg: Option<RECT>,
    mode_drive: Option<RECT>,
    stop_btn: Option<RECT>,
    confirm_cancel: Option<RECT>,
    confirm_now: Option<RECT>,
    ans_copy: Option<RECT>,
    ans_insert: Option<RECT>,
    ans_dismiss: Option<RECT>,
    footer_clear: Option<RECT>,
    footer_settings: Option<RECT>,
    footer_restart: Option<RECT>,
    footer_quit: Option<RECT>,
    recent_rows: Vec<(RECT, String)>,
}

struct SettingsControls {
    hwnd: HWND,
    provider_edit: HWND,
    key_edit: HWND,
    scope_combo: HWND,
    overlay_check: HWND,
    scope_items: Vec<Option<String>>,
    font: HGDIOBJ,
}

struct AppState {
    hwnd: HWND,
    edit_hwnd: HWND,
    edit_font: HGDIOBJ,
    edit_brush: HBRUSH,
    surface_brush: HBRUSH,
    last_edit_rect: (i32, i32, i32, i32),
    last_popover_paint: Instant,
    tray_icon: HICON,
    small_icon: HICON,
    show_msg: u32,
    start: Instant,
    dpi_scale: f64,
    palette: Palette,
    cfg: GuiConfig,
    cfg_path: Option<std::path::PathBuf>,
    popover_visible: bool,
    brain_status: BrainStatus,
    buddy_state: BuddyState,
    active_task: Option<ActiveTask>,
    answer: Option<String>,
    answer_is_problem: bool,
    answer_note: Option<String>,
    pending_confirm: Option<ConfirmOverlay>,
    last_region: Option<[f64; 4]>,
    last_frame: Option<[u32; 2]>,
    scroll_y: i32,
    hits: HitMap,
    overlay: CompanionOverlay,
    worker_tx: Sender<WorkerCmd>,
    worker_rx: Receiver<WorkerEvent>,
    confirm_slot: ConfirmSlot,
    worker_thread: Option<JoinHandle<()>>,
    settings: Option<SettingsControls>,
}

thread_local! {
    static APP_CTX: RefCell<Option<AppState>> = const { RefCell::new(None) };
    static ORIG_EDIT_PROC: RefCell<WNDPROC> = const { RefCell::new(None) };
}

fn elapsed_now(start: Instant) -> f64 {
    start.elapsed().as_secs_f64()
}

fn report_fatal_dialog(title: &str, message: &str) {
    let log_note = app_log_path()
        .map(|p| format!("\n\nDetails saved to: {}", p.display()))
        .unwrap_or_default();
    append_log(&format!("[{title}] {message}"));
    let body = wide(&format!("{message}{log_note}"));
    let caption = wide(title);
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(body.as_ptr()),
            PCWSTR(caption.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

pub fn run_gui() -> Result<(), String> {
    std::panic::set_hook(Box::new(|info| {
        let msg = format!("Freefall encountered an unexpected error:\n{info}");
        report_fatal_dialog("Freefall error", &msg);
    }));
    let res = run_gui_inner();
    if let Err(ref e) = res {
        report_fatal_dialog("Freefall could not start", e);
    }
    res
}

fn run_gui_inner() -> Result<(), String> {
    win::init()?;

    // Hide console window if launched standalone (double-click in Explorer); keep shell intact when run from PowerShell.
    unsafe {
        let mut pids = [0u32; 4];
        if GetConsoleProcessList(&mut pids) == 1 {
            let _ = FreeConsole();
        }
    }
    append_log("starting Freefall desktop app");

    let show_msg = unsafe { RegisterWindowMessageW(w!("FreefallShowPopoverWindow")) };
    let _mutex = unsafe { CreateMutexW(None, false, w!("Local\\FreefallWindowsDesktopApp")) };
    if let Ok(h) = &_mutex
        && unsafe { windows::Win32::Foundation::GetLastError() } == windows::Win32::Foundation::ERROR_ALREADY_EXISTS
    {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(*h);
            let _ = PostMessageW(Some(HWND(0xFFFF as *mut _)), show_msg, WPARAM(0), LPARAM(0));
        }
        return Ok(());
    }

    let dark = is_dark_theme();
    let palette = Palette::for_theme(dark);
    let surface_brush = unsafe { CreateSolidBrush(COLORREF(palette.surface.to_colorref())) };

    let hinst = unsafe { GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW: {e}"))? };
    let cls = w!("FreefallPopoverWindow");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(app_wndproc),
        hInstance: hinst.into(),
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
        hbrBackground: surface_brush,
        lpszClassName: cls,
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassW(&wc);
    }

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            cls,
            w!("Freefall"),
            WS_POPUP | WS_CLIPCHILDREN,
            100,
            100,
            POPOVER_W as i32,
            POPOVER_H as i32,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .map_err(|e| format!("popover window: {e}"))?
    };

    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as f64;
    let scale = dpi / 96.0;
    let pw = (POPOVER_W * scale).round() as i32;
    let ph = (POPOVER_H * scale).round() as i32;

    // Position bottom-right above the taskbar work area.
    let mut work = RECT::default();
    let _ = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&mut work as *mut RECT).cast()),
            Default::default(),
        )
    };
    let x = if work.right > work.left {
        work.right - pw - (16.0 * scale) as i32
    } else {
        (unsafe { GetSystemMetrics(SM_CXSCREEN) }) - pw - (16.0 * scale) as i32
    };
    let y = if work.bottom > work.top {
        work.bottom - ph - (12.0 * scale) as i32
    } else {
        (unsafe { GetSystemMetrics(SM_CYSCREEN) }) - ph - (60.0 * scale) as i32
    };
    unsafe {
        let _ = SetWindowPos(hwnd, None, x, y, pw, ph, SWP_NOACTIVATE);
        let round = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            std::ptr::from_ref(&round).cast(),
            std::mem::size_of_val(&round) as u32,
        );
    }

    // Native borderless EDIT box for input (copy/paste, IME, selection, placeholder).
    let init_edit_rect = (
        (26.0 * scale) as i32,
        (76.0 * scale) as i32,
        ((POPOVER_W - 80.0) * scale) as i32,
        (22.0 * scale) as i32,
    );
    let edit_hwnd = unsafe {
        CreateWindowExW(
            Default::default(),
            w!("EDIT"),
            w!(""),
            WS_CHILD
                | WS_VISIBLE
                | WS_TABSTOP
                | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            init_edit_rect.0,
            init_edit_rect.1,
            init_edit_rect.2,
            init_edit_rect.3,
            Some(hwnd),
            Some(windows::Win32::UI::WindowsAndMessaging::HMENU(ID_EDIT_ASK as *mut _)),
            Some(hinst.into()),
            None,
        )
        .map_err(|e| format!("edit box: {e}"))?
    };

    let edit_font = make_font((15.5 * scale).round() as i32, font_weight("normal"), "Segoe UI");
    let cue = wide("Ask Freefall to do something");
    unsafe {
        SendMessageW(
            edit_hwnd,
            windows::Win32::UI::WindowsAndMessaging::WM_SETFONT,
            Some(WPARAM(edit_font.0 as usize)),
            Some(LPARAM(1)),
        );
        SendMessageW(
            edit_hwnd,
            EM_SETCUEBANNER,
            Some(WPARAM(1)),
            Some(LPARAM(cue.as_ptr() as isize)),
        );
    }
    let orig_proc_ptr = unsafe { SetWindowLongPtrW(edit_hwnd, GWLP_WNDPROC, edit_subclass_proc as *const () as isize) };
    let orig_edit_proc: WNDPROC = if orig_proc_ptr != 0 {
        unsafe { std::mem::transmute::<isize, WNDPROC>(orig_proc_ptr) }
    } else {
        None
    };
    ORIG_EDIT_PROC.with(|c| *c.borrow_mut() = orig_edit_proc);

    let edit_brush = unsafe { CreateSolidBrush(COLORREF(palette.surface_sunken.to_colorref())) };

    // System tray & window icons using the default Freefall favicon.
    let tray_icon = create_drop_hicon(32)?;
    let small_icon = create_drop_hicon(16)?;
    unsafe {
        SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_BIG as usize)),
            Some(LPARAM(tray_icon.0 as isize)),
        );
        SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_SMALL as usize)),
            Some(LPARAM(small_icon.0 as isize)),
        );
    }
    add_tray_icon(hwnd, tray_icon);

    let cfg_path = gui_config::default_config_path();
    let cfg = GuiConfig::load(cfg_path.as_deref());
    let overlay = CompanionOverlay::new(cfg.show_overlay, scale)?;

    let (worker_tx, worker_cmd_rx) = mpsc::channel::<WorkerCmd>();
    let (worker_evt_tx, worker_rx) = mpsc::channel::<WorkerEvent>();
    let confirm_slot: ConfirmSlot = Arc::new((Mutex::new(ConfirmMailbox::default()), Condvar::new()));
    let worker_confirm_slot = Arc::clone(&confirm_slot);
    let hwnd_raw = hwnd.0 as isize;
    let worker_thread = std::thread::Builder::new()
        .name("freefall-gui-worker".into())
        .spawn(move || worker_main(hwnd_raw, worker_cmd_rx, worker_evt_tx, worker_confirm_slot))
        .map_err(|e| format!("worker thread: {e}"))?;

    let initial_connect = WorkerCmd::Connect {
        mode: cfg.parsed_mode(),
        drive_consent: cfg.drive_consent,
        private_app: cfg.private_app.clone(),
        provider: cfg.provider.clone(),
        force_restart: false,
    };
    let _ = worker_tx.send(initial_connect);

    APP_CTX.with(|cell| {
        *cell.borrow_mut() = Some(AppState {
            hwnd,
            edit_hwnd,
            edit_font,
            edit_brush,
            surface_brush,
            last_edit_rect: init_edit_rect,
            last_popover_paint: Instant::now(),
            tray_icon,
            small_icon,
            show_msg,
            start: Instant::now(),
            dpi_scale: scale,
            palette,
            cfg,
            cfg_path,
            popover_visible: true,
            brain_status: BrainStatus::Starting,
            buddy_state: BuddyState::Idle,
            active_task: None,
            answer: None,
            answer_is_problem: false,
            answer_note: None,
            pending_confirm: None,
            last_region: None,
            last_frame: None,
            scroll_y: 0,
            hits: HitMap::default(),
            overlay,
            worker_tx,
            worker_rx,
            confirm_slot,
            worker_thread: Some(worker_thread),
            settings: None,
        });
    });

    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(edit_hwnd));
        let _ = SetTimer(Some(hwnd), TIMER_OVERLAY, 16, None);
        let _ = RegisterHotKey(
            Some(hwnd),
            HOTKEY_SUMMON,
            MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT,
            VK_SPACE.0 as u32,
        );
        let _ = RegisterHotKey(
            Some(hwnd),
            HOTKEY_SUMMON_ALT,
            MOD_ALT | MOD_SHIFT | MOD_NOREPEAT,
            VK_SPACE.0 as u32,
        );
    }

    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    let thread = APP_CTX.with(|cell| {
        if let Some(mut st) = cell.borrow_mut().take() {
            cancel_confirm_slot(&st.confirm_slot);
            let _ = st.worker_tx.send(WorkerCmd::Shutdown);
            unsafe {
                let _ = UnregisterHotKey(Some(st.hwnd), HOTKEY_SUMMON);
                let _ = UnregisterHotKey(Some(st.hwnd), HOTKEY_SUMMON_ALT);
            }
            remove_tray_icon(st.hwnd);
            if let Some(sc) = st.settings.take() {
                unsafe {
                    let _ = DestroyWindow(sc.hwnd);
                    let _ = DeleteObject(sc.font);
                }
            }
            unsafe {
                let _ = DestroyIcon(st.tray_icon);
                let _ = DestroyIcon(st.small_icon);
                let _ = DeleteObject(st.edit_font);
                let _ = DeleteObject(HGDIOBJ(st.edit_brush.0));
                let _ = DeleteObject(HGDIOBJ(st.surface_brush.0));
            }
            st.worker_thread.take()
        } else {
            None
        }
    });
    if let Some(t) = thread {
        let _ = t.join();
    }
    Ok(())
}

fn create_drop_hicon(size: u32) -> Result<HICON, String> {
    let bgra = Canvas::tray_icon_bgra(size);
    let mask_bytes = vec![0u8; (size as usize).div_ceil(8) * (size as usize)];
    unsafe {
        let color_bmp = CreateBitmap(size as i32, size as i32, 1, 32, Some(bgra.as_ptr().cast()));
        let mask_bmp = CreateBitmap(size as i32, size as i32, 1, 1, Some(mask_bytes.as_ptr().cast()));
        if color_bmp.is_invalid() || mask_bmp.is_invalid() {
            return Err("could not create Drop tray icon bitmaps".into());
        }
        let info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let icon = CreateIconIndirect(&info).map_err(|e| format!("CreateIconIndirect: {e}"));
        let _ = DeleteObject(HGDIOBJ(color_bmp.0));
        let _ = DeleteObject(HGDIOBJ(mask_bmp.0));
        icon
    }
}

fn add_tray_icon(hwnd: HWND, icon: HICON) {
    let mut tip = [0u16; 128];
    let text = wide("Freefall (Ctrl+Shift+Space)");
    for (i, &c) in text.iter().take(127).enumerate() {
        tip[i] = c;
    }
    let nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: icon,
        szTip: tip,
        ..Default::default()
    };
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

fn remove_tray_icon(hwnd: HWND) {
    let nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    };
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

fn paint_popover(st: &mut AppState) -> (i32, i32, i32, i32) {
    let mut rc = RECT::default();
    let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::GetClientRect(st.hwnd, &mut rc) };
    let w = (rc.right - rc.left).max(1) as u32;
    let h = (rc.bottom - rc.top).max(1) as u32;
    let s = st.dpi_scale;
    let p = st.palette;
    let sc = |v: f64| (v * s).round() as i32;

    let mut canvas = Canvas::new(w, h);
    canvas.clear(p.surface);
    canvas.stroke_round_rect(
        0.5,
        0.5,
        w as f64 - 1.0,
        h as f64 - 1.0,
        12.0 * s,
        1.0,
        p.hairline_strong,
    );

    let mut hits = HitMap::default();
    let pad = 14.0 * s;
    let inner_w = w as f64 - pad * 2.0;

    // ---------------- Header (DropMark + Freefall + status + gear + hide)
    canvas.draw_drop(
        pad - 2.0 * s,
        10.0 * s,
        24.0 * s,
        st.buddy_state,
        &p,
        0.0,
        elapsed_now(st.start),
        false,
    );
    draw_text_alpha(
        &mut canvas,
        "Freefall",
        (pad + 27.0 * s) as i32,
        sc(11.5),
        sc(130.0),
        sc(26.0),
        sc(17.0),
        font_weight("semibold"),
        p.ink,
        false,
    );

    let (status_label, status_col) = match &st.brain_status {
        BrainStatus::Starting => ("Starting…", p.hold),
        BrainStatus::Error(_) => ("Offline", p.cutaway),
        BrainStatus::Ready { .. } => match st.buddy_state {
            BuddyState::Idle => ("Ready", p.landed),
            other => (other.word(), other.dot_color(&p)),
        },
    };
    let (slw, slh) = measure_text(status_label, sc(140.0), sc(13.0), font_weight("medium"), false);
    let hide_x = w as f64 - pad - 24.0 * s;
    let gear_x = hide_x - 28.0 * s;
    let status_right = gear_x - 10.0 * s;
    canvas.fill_circle(status_right - slw as f64 - 8.0 * s, 22.0 * s, 3.5 * s, status_col);
    draw_text_alpha(
        &mut canvas,
        status_label,
        (status_right - slw as f64) as i32,
        (22.0 * s - slh as f64 * 0.5) as i32,
        slw + 4,
        slh + 4,
        sc(13.0),
        font_weight("medium"),
        p.ink2,
        false,
    );
    canvas.draw_gear(gear_x + 12.0 * s, 22.0 * s, 7.5 * s, p.ink2);
    canvas.draw_line(hide_x + 6.0 * s, 22.0 * s, hide_x + 18.0 * s, 22.0 * s, 2.0 * s, p.ink2);
    hits.settings_btn = Some(rect_f(gear_x, 10.0 * s, 24.0 * s, 24.0 * s));
    hits.hide_btn = Some(rect_f(hide_x, 10.0 * s, 24.0 * s, 24.0 * s));

    // ---------------- Sending / missing-key banner
    let mut y = 46.0 * s;
    let missing_key = st.cfg.env_key_for_provider().filter(|k| get_env(k).is_none());
    if let BrainStatus::Error(err) = &st.brain_status {
        let short: String = err.chars().take(72).collect();
        let bh = 40.0 * s;
        canvas.fill_round_rect(pad, y, inner_w, bh, 8.0 * s, p.surface_sunken);
        canvas.stroke_round_rect(pad, y, inner_w, bh, 8.0 * s, 1.0, p.cutaway.with_alpha(190));
        draw_text_alpha(
            &mut canvas,
            &short,
            (pad + 10.0 * s) as i32,
            (y + 6.0 * s) as i32,
            (inner_w - 64.0 * s) as i32,
            (bh - 10.0 * s) as i32,
            sc(12.5),
            font_weight("normal"),
            p.ink2,
            true,
        );
        let rbx = pad + inner_w - 50.0 * s;
        draw_text_alpha(
            &mut canvas,
            "Retry",
            rbx as i32,
            (y + 11.0 * s) as i32,
            sc(46.0),
            sc(22.0),
            sc(13.0),
            font_weight("semibold"),
            p.canopy,
            false,
        );
        hits.retry_btn = Some(rect_f(rbx - 4.0 * s, y + 4.0 * s, 50.0 * s, 30.0 * s));
        y += bh + 8.0 * s;
    } else if let Some(key_name) = missing_key {
        let bh = 36.0 * s;
        canvas.fill_round_rect(pad, y, inner_w, bh, 8.0 * s, p.surface_sunken);
        canvas.stroke_round_rect(pad, y, inner_w, bh, 8.0 * s, 1.0, p.hold.with_alpha(190));
        draw_text_alpha(
            &mut canvas,
            &format!("{key_name} not set"),
            (pad + 10.0 * s) as i32,
            (y + 9.0 * s) as i32,
            (inner_w - 94.0 * s) as i32,
            sc(22.0),
            sc(13.0),
            font_weight("medium"),
            p.ink,
            false,
        );
        let abx = pad + inner_w - 82.0 * s;
        canvas.fill_round_rect(abx, y + 6.0 * s, 76.0 * s, 24.0 * s, 6.0 * s, p.canopy);
        let (akw, akh) = measure_text("Add Key", sc(76.0), sc(12.5), font_weight("semibold"), false);
        draw_text_alpha(
            &mut canvas,
            "Add Key",
            (abx + (76.0 * s - akw as f64) * 0.5) as i32,
            (y + 6.0 * s + (24.0 * s - akh as f64) * 0.5) as i32,
            akw + 4,
            akh + 4,
            sc(12.5),
            font_weight("semibold"),
            Color::rgba(255, 255, 255, 255),
            false,
        );
        hits.add_key_btn = Some(rect_f(abx, y + 6.0 * s, 76.0 * s, 24.0 * s));
        y += bh + 8.0 * s;
    } else {
        let scope_txt = match &st.cfg.private_app {
            Some(app) => format!("Private: {app}"),
            None => "Full screen (display 1)".into(),
        };
        let line = format!("{scope_txt} · {}", st.cfg.provider_label());
        canvas.fill_circle(pad + 4.0 * s, y + 8.5 * s, 3.2 * s, p.canopy);
        draw_text_alpha(
            &mut canvas,
            &line,
            (pad + 13.0 * s) as i32,
            y as i32,
            (inner_w - 15.0 * s) as i32,
            sc(22.0),
            sc(12.5),
            font_weight("normal"),
            p.ink2,
            false,
        );
        y += 23.0 * s;
    }

    // ---------------- Ask input box + native EDIT target rect (moved outside WM_PAINT!) + Send/Stop button
    let field_h = 44.0 * s;
    canvas.fill_round_rect(pad, y, inner_w, field_h, 10.0 * s, p.surface_sunken);
    canvas.stroke_round_rect(pad, y, inner_w, field_h, 10.0 * s, 1.4, p.canopy.with_alpha(190));

    let send_cx = pad + inner_w - 22.0 * s;
    let send_cy = y + field_h * 0.5;
    let busy = st.active_task.is_some();
    canvas.fill_circle(send_cx, send_cy, 14.0 * s, if busy { p.cutaway } else { p.canopy });
    if busy {
        let sq = 8.5 * s;
        canvas.fill_round_rect(
            send_cx - sq * 0.5,
            send_cy - sq * 0.5,
            sq,
            sq,
            1.8 * s,
            Color::rgba(255, 255, 255, 255),
        );
    } else {
        // Upward arrow glyph matching macOS send button.
        let white = Color::rgba(255, 255, 255, 255);
        canvas.draw_line(send_cx, send_cy + 5.5 * s, send_cx, send_cy - 5.5 * s, 2.2 * s, white);
        canvas.draw_line(
            send_cx,
            send_cy - 5.5 * s,
            send_cx - 4.2 * s,
            send_cy - 1.2 * s,
            2.2 * s,
            white,
        );
        canvas.draw_line(
            send_cx,
            send_cy - 5.5 * s,
            send_cx + 4.2 * s,
            send_cy - 1.2 * s,
            2.2 * s,
            white,
        );
    }
    hits.send_btn = Some(rect_f(send_cx - 16.0 * s, send_cy - 16.0 * s, 32.0 * s, 32.0 * s));

    let edit_rect = (
        (pad + 12.0 * s) as i32,
        (y + 11.0 * s) as i32,
        (inner_w - 54.0 * s).max(40.0) as i32,
        (22.0 * s).max(18.0) as i32,
    );
    y += field_h + 10.0 * s;

    // ---------------- Mode segmented control
    let seg_h = 34.0 * s;
    let seg_w = inner_w / 3.0;
    let active_mode = st.cfg.parsed_mode();
    canvas.fill_round_rect(pad, y, inner_w, seg_h, 8.0 * s, p.surface_sunken);
    canvas.stroke_round_rect(pad, y, inner_w, seg_h, 8.0 * s, 1.0, p.hairline_strong);

    let modes = [
        (Mode::DryRun, "Dry run", 0),
        (Mode::Background, "Background", 1),
        (Mode::Drive, "Drive", 2),
    ];
    for (m, label, idx) in modes {
        let sx = pad + idx as f64 * seg_w;
        let selected = active_mode == m;
        if selected {
            let bg = if m == Mode::Drive { p.canopy } else { p.surface };
            canvas.fill_round_rect(sx + 2.5 * s, y + 2.5 * s, seg_w - 5.0 * s, seg_h - 5.0 * s, 6.0 * s, bg);
            if m != Mode::Drive {
                canvas.stroke_round_rect(
                    sx + 2.5 * s,
                    y + 2.5 * s,
                    seg_w - 5.0 * s,
                    seg_h - 5.0 * s,
                    6.0 * s,
                    1.1,
                    p.canopy.with_alpha(175),
                );
            }
        }
        let tc = if selected && m == Mode::Drive {
            Color::rgba(255, 255, 255, 255)
        } else if selected {
            p.ink
        } else {
            p.ink2
        };
        let (lw, lh) = measure_text(
            label,
            seg_w as i32,
            sc(13.5),
            font_weight(if selected { "semibold" } else { "medium" }),
            false,
        );
        draw_text_alpha(
            &mut canvas,
            label,
            (sx + (seg_w - lw as f64) * 0.5) as i32,
            (y + (seg_h - lh as f64) * 0.5) as i32,
            lw + 4,
            lh + 4,
            sc(13.5),
            font_weight(if selected { "semibold" } else { "medium" }),
            tc,
            false,
        );
        let r = rect_f(sx, y, seg_w, seg_h);
        match m {
            Mode::DryRun => hits.mode_dry = Some(r),
            Mode::Background => hits.mode_bg = Some(r),
            Mode::Drive => hits.mode_drive = Some(r),
            Mode::Guide => {}
        }
    }
    y += seg_h + 7.0 * s;

    draw_text_alpha(
        &mut canvas,
        mode_note(active_mode),
        pad as i32,
        y as i32,
        inner_w as i32,
        sc(28.0),
        sc(12.5),
        font_weight("normal"),
        p.ink2,
        true,
    );
    y += 23.0 * s;

    let footer_h = 40.0 * s;
    let body_bottom = h as f64 - footer_h;

    // Divider line.
    canvas.fill_round_rect(0.0, y, w as f64, 1.0, 0.0, p.hairline);
    y += 10.0 * s;

    // ---------------- Interactive Confirm Card (synced with Drop ConfirmPill)
    if let Some(conf) = &st.pending_confirm {
        let now = elapsed_now(st.start);
        let rem = conf.remaining(now);
        let secs = rem.ceil() as u64;
        let frac = if conf.total > 0.0 { rem / conf.total } else { 0.0 };
        let ch = 88.0 * s;
        canvas.fill_round_rect(pad, y, inner_w, ch, 10.0 * s, p.surface_sunken);
        canvas.stroke_round_rect(pad, y, inner_w, ch, 10.0 * s, 1.3, p.hold);
        canvas.stroke_circle(pad + 20.0 * s, y + 26.0 * s, 11.5 * s, 2.4 * s, p.hairline_strong);
        canvas.stroke_arc(pad + 20.0 * s, y + 26.0 * s, 11.5 * s, 2.4 * s, frac, p.hold);
        let ss = secs.to_string();
        let (nw, nh) = measure_text(&ss, sc(30.0), sc(12.0), font_weight("bold"), false);
        draw_text_alpha(
            &mut canvas,
            &ss,
            (pad + 20.0 * s - nw as f64 * 0.5) as i32,
            (y + 26.0 * s - nh as f64 * 0.5) as i32,
            nw + 4,
            nh + 4,
            sc(12.0),
            font_weight("bold"),
            p.ink,
            false,
        );
        draw_text_alpha(
            &mut canvas,
            &conf.summary,
            (pad + 42.0 * s) as i32,
            (y + 11.0 * s) as i32,
            (inner_w - 52.0 * s) as i32,
            sc(36.0),
            sc(13.5),
            font_weight("semibold"),
            p.ink,
            true,
        );

        let bw = 78.0 * s;
        let bh = 28.0 * s;
        let by = y + ch - bh - 10.0 * s;
        canvas.fill_round_rect(pad + 12.0 * s, by, bw, bh, 6.0 * s, p.ink);
        let (cw, cth) = measure_text("Cancel", sc(78.0), sc(13.0), font_weight("semibold"), false);
        draw_text_alpha(
            &mut canvas,
            "Cancel",
            (pad + 12.0 * s + (bw - cw as f64) * 0.5) as i32,
            (by + (bh - cth as f64) * 0.5) as i32,
            cw + 4,
            cth + 4,
            sc(13.0),
            font_weight("semibold"),
            p.surface,
            false,
        );
        let apx = pad + 12.0 * s + bw + 8.0 * s;
        canvas.fill_round_rect(apx, by, bw, bh, 6.0 * s, p.canopy);
        let (aw, ath) = measure_text("Approve", sc(78.0), sc(13.0), font_weight("semibold"), false);
        draw_text_alpha(
            &mut canvas,
            "Approve",
            (apx + (bw - aw as f64) * 0.5) as i32,
            (by + (bh - ath as f64) * 0.5) as i32,
            aw + 4,
            ath + 4,
            sc(13.0),
            font_weight("semibold"),
            Color::rgba(255, 255, 255, 255),
            false,
        );
        hits.confirm_cancel = Some(rect_f(pad + 12.0 * s, by, bw, bh));
        hits.confirm_now = Some(rect_f(apx, by, bw, bh));
        y += ch + 10.0 * s;
    }

    // ---------------- Answer / Problem Card
    if let Some(ans) = &st.answer {
        let max_tw = (inner_w - 20.0 * s) as i32;
        let (_, th) = measure_text(ans, max_tw, sc(13.5), font_weight("normal"), true);
        let text_h = (th as f64).min(92.0 * s);
        let ch = 28.0 * s + text_h + 38.0 * s;
        if y + ch < body_bottom + 40.0 * s {
            canvas.fill_round_rect(pad, y, inner_w, ch, 10.0 * s, p.surface_sunken);
            if st.answer_is_problem {
                canvas.stroke_round_rect(pad, y, inner_w, ch, 10.0 * s, 1.1, p.cutaway.with_alpha(180));
            }
            let heading = if st.answer_is_problem {
                "WHAT HAPPENED"
            } else {
                "ANSWER"
            };
            draw_text_alpha(
                &mut canvas,
                heading,
                (pad + 10.0 * s) as i32,
                (y + 8.0 * s) as i32,
                sc(160.0),
                sc(18.0),
                sc(11.5),
                font_weight("semibold"),
                p.ink3,
                false,
            );
            draw_text_alpha(
                &mut canvas,
                "Dismiss",
                (pad + inner_w - 58.0 * s) as i32,
                (y + 7.0 * s) as i32,
                sc(54.0),
                sc(20.0),
                sc(12.5),
                font_weight("medium"),
                p.ink2,
                false,
            );
            hits.ans_dismiss = Some(rect_f(pad + inner_w - 60.0 * s, y + 4.0 * s, 56.0 * s, 22.0 * s));

            draw_text_alpha(
                &mut canvas,
                ans,
                (pad + 10.0 * s) as i32,
                (y + 25.0 * s) as i32,
                max_tw,
                text_h as i32 + 4,
                sc(13.5),
                font_weight("normal"),
                p.ink,
                true,
            );

            let by = y + ch - 31.0 * s;
            let bh = 24.0 * s;
            canvas.fill_round_rect(pad + 10.0 * s, by, 56.0 * s, bh, 5.0 * s, p.surface);
            canvas.stroke_round_rect(pad + 10.0 * s, by, 56.0 * s, bh, 5.0 * s, 0.9, p.hairline_strong);
            let (cpw, cph) = measure_text("Copy", sc(56.0), sc(12.5), font_weight("medium"), false);
            draw_text_alpha(
                &mut canvas,
                "Copy",
                (pad + 10.0 * s + (56.0 * s - cpw as f64) * 0.5) as i32,
                (by + (bh - cph as f64) * 0.5) as i32,
                cpw + 4,
                cph + 4,
                sc(12.5),
                font_weight("medium"),
                p.ink,
                false,
            );
            hits.ans_copy = Some(rect_f(pad + 10.0 * s, by, 56.0 * s, bh));

            if !st.answer_is_problem {
                canvas.fill_round_rect(pad + 72.0 * s, by, 58.0 * s, bh, 5.0 * s, p.surface);
                canvas.stroke_round_rect(pad + 72.0 * s, by, 58.0 * s, bh, 5.0 * s, 0.9, p.hairline_strong);
                let (inw, inh) = measure_text("Insert", sc(58.0), sc(12.5), font_weight("medium"), false);
                draw_text_alpha(
                    &mut canvas,
                    "Insert",
                    (pad + 72.0 * s + (58.0 * s - inw as f64) * 0.5) as i32,
                    (by + (bh - inh as f64) * 0.5) as i32,
                    inw + 4,
                    inh + 4,
                    sc(12.5),
                    font_weight("medium"),
                    p.ink,
                    false,
                );
                hits.ans_insert = Some(rect_f(pad + 72.0 * s, by, 58.0 * s, bh));
            }
            if let Some(note) = &st.answer_note {
                draw_text_alpha(
                    &mut canvas,
                    note,
                    (pad + 138.0 * s) as i32,
                    (by + 4.0 * s) as i32,
                    sc(120.0),
                    sc(20.0),
                    sc(12.0),
                    font_weight("normal"),
                    p.landed,
                    false,
                );
            }
            y += ch + 10.0 * s;
        }
    }

    // ---------------- Now Card (Active task + live steps)
    if let Some(task) = &st.active_task {
        let elapsed_s = elapsed_now(st.start) - task.started;
        let max_steps = 5;
        let shown: Vec<&TaskStep> = task.steps.iter().rev().take(max_steps).collect();
        let shown_len = shown.len().max(1);
        let ch = 38.0 * s + shown_len as f64 * 24.0 * s + 10.0 * s;
        canvas.fill_round_rect(pad, y, inner_w, ch, 10.0 * s, p.surface_sunken);
        draw_text_alpha(
            &mut canvas,
            "NOW",
            (pad + 10.0 * s) as i32,
            (y + 8.0 * s) as i32,
            sc(50.0),
            sc(18.0),
            sc(11.5),
            font_weight("semibold"),
            p.canopy,
            false,
        );
        let el_str = format_elapsed(elapsed_s);
        draw_text_alpha(
            &mut canvas,
            &el_str,
            (pad + inner_w - 106.0 * s) as i32,
            (y + 8.0 * s) as i32,
            sc(44.0),
            sc(18.0),
            sc(12.5),
            font_weight("medium"),
            p.ink2,
            false,
        );
        // Stop capsule.
        let sbx = pad + inner_w - 58.0 * s;
        canvas.fill_round_rect(sbx, y + 6.0 * s, 50.0 * s, 22.0 * s, 11.0 * s, p.surface);
        canvas.stroke_round_rect(sbx, y + 6.0 * s, 50.0 * s, 22.0 * s, 11.0 * s, 0.9, p.hairline_strong);
        canvas.fill_round_rect(sbx + 8.0 * s, y + 13.5 * s, 7.0 * s, 7.0 * s, 1.5 * s, p.cutaway);
        draw_text_alpha(
            &mut canvas,
            "Stop",
            (sbx + 19.0 * s) as i32,
            (y + 9.0 * s) as i32,
            sc(30.0),
            sc(18.0),
            sc(12.0),
            font_weight("semibold"),
            p.ink,
            false,
        );
        hits.stop_btn = Some(rect_f(sbx, y + 6.0 * s, 50.0 * s, 22.0 * s));

        draw_text_alpha(
            &mut canvas,
            &task.title,
            (pad + 44.0 * s) as i32,
            (y + 7.5 * s) as i32,
            (inner_w - 154.0 * s) as i32,
            sc(22.0),
            sc(13.5),
            font_weight("semibold"),
            p.ink,
            false,
        );

        let mut sy = y + 34.0 * s;
        if task.steps.is_empty() {
            let dot_col = p.canopy;
            canvas.stroke_arc(pad + 17.0 * s, sy + 10.0 * s, 5.2 * s, 1.8 * s, 0.72, dot_col);
            draw_text_alpha(
                &mut canvas,
                "Thinking…",
                (pad + 30.0 * s) as i32,
                (sy + 1.0 * s) as i32,
                (inner_w - 40.0 * s) as i32,
                sc(22.0),
                sc(13.0),
                font_weight("normal"),
                p.ink2,
                false,
            );
        } else {
            for step in shown.into_iter().rev() {
                let cx = pad + 17.0 * s;
                let cy = sy + 10.0 * s;
                match step.status {
                    StepStatus::Done => {
                        canvas.fill_circle(cx, cy, 5.5 * s, p.landed);
                        canvas.draw_checkmark(cx, cy, 5.8 * s, 1.5 * s, Color::rgba(255, 255, 255, 255));
                    }
                    StepStatus::Failed => {
                        canvas.fill_circle(cx, cy, 5.5 * s, p.cutaway);
                        canvas.draw_line(
                            cx - 2.3 * s,
                            cy - 2.3 * s,
                            cx + 2.3 * s,
                            cy + 2.3 * s,
                            1.4 * s,
                            Color::rgba(255, 255, 255, 255),
                        );
                        canvas.draw_line(
                            cx + 2.3 * s,
                            cy - 2.3 * s,
                            cx - 2.3 * s,
                            cy + 2.3 * s,
                            1.4 * s,
                            Color::rgba(255, 255, 255, 255),
                        );
                    }
                    _ => {
                        canvas.stroke_circle(cx, cy, 5.0 * s, 1.6 * s, p.hairline_strong);
                        canvas.stroke_arc(cx, cy, 5.0 * s, 1.8 * s, 0.45, p.canopy);
                    }
                }
                let txt = if let Some(err) = &step.error {
                    format!("{} ({})", step.text, err)
                } else {
                    step.text.clone()
                };
                draw_text_alpha(
                    &mut canvas,
                    &txt,
                    (pad + 30.0 * s) as i32,
                    (sy + 1.0 * s) as i32,
                    (inner_w - 40.0 * s) as i32,
                    sc(22.0),
                    sc(13.0),
                    font_weight("normal"),
                    if step.status == StepStatus::Failed {
                        p.cutaway
                    } else {
                        p.ink
                    },
                    false,
                );
                sy += 24.0 * s;
            }
        }
        y += ch + 10.0 * s;
    }

    // ---------------- Recent / Chat History
    draw_text_alpha(
        &mut canvas,
        "RECENT",
        pad as i32,
        y as i32,
        sc(80.0),
        sc(18.0),
        sc(11.5),
        font_weight("semibold"),
        p.ink3,
        false,
    );
    y += 20.0 * s;
    if st.cfg.recent.is_empty() {
        draw_text_alpha(
            &mut canvas,
            "Nothing yet. Type a task above to start chatting.",
            pad as i32,
            (y + 4.0 * s) as i32,
            inner_w as i32,
            sc(40.0),
            sc(13.0),
            font_weight("normal"),
            p.ink2,
            true,
        );
    } else {
        let mut ry = y - st.scroll_y as f64;
        for item in &st.cfg.recent {
            let rh = 48.0 * s;
            if ry >= y - 1.0 && ry + rh <= body_bottom + 4.0 {
                let row_r = rect_f(pad, ry, inner_w, rh - 5.0 * s);
                canvas.fill_round_rect(pad, ry, inner_w, rh - 5.0 * s, 8.0 * s, p.surface_sunken);
                let dot = if item.landed { p.landed } else { p.cutaway };
                canvas.fill_circle(pad + 12.0 * s, ry + 14.5 * s, 3.8 * s, dot);
                draw_text_alpha(
                    &mut canvas,
                    &item.title,
                    (pad + 23.0 * s) as i32,
                    (ry + 5.0 * s) as i32,
                    (inner_w - 92.0 * s) as i32,
                    sc(20.0),
                    sc(13.5),
                    font_weight("medium"),
                    p.ink,
                    false,
                );
                let meta = format!("{} · {}s", item.mode, item.duration_s);
                draw_text_alpha(
                    &mut canvas,
                    &meta,
                    (pad + inner_w - 68.0 * s) as i32,
                    (ry + 6.0 * s) as i32,
                    sc(64.0),
                    sc(18.0),
                    sc(11.5),
                    font_weight("normal"),
                    p.ink3,
                    false,
                );
                if !item.summary.is_empty() {
                    draw_text_alpha(
                        &mut canvas,
                        &item.summary,
                        (pad + 23.0 * s) as i32,
                        (ry + 24.0 * s) as i32,
                        (inner_w - 34.0 * s) as i32,
                        sc(18.0),
                        sc(12.0),
                        font_weight("normal"),
                        p.ink2,
                        false,
                    );
                }
                hits.recent_rows.push((row_r, item.title.clone()));
            }
            ry += rh;
        }
    }

    // ---------------- Footer bar (opaque backdrop over scrolled content)
    canvas.fill_round_rect(0.0, body_bottom, w as f64, footer_h, 0.0, p.surface);
    canvas.fill_round_rect(0.0, body_bottom, w as f64, 1.0, 0.0, p.hairline);
    let fy = body_bottom + 11.0 * s;
    draw_text_alpha(
        &mut canvas,
        "Clear",
        pad as i32,
        fy as i32,
        sc(48.0),
        sc(22.0),
        sc(13.0),
        font_weight("medium"),
        p.ink2,
        false,
    );
    draw_text_alpha(
        &mut canvas,
        "Settings",
        (pad + 50.0 * s) as i32,
        fy as i32,
        sc(64.0),
        sc(22.0),
        sc(13.0),
        font_weight("medium"),
        p.ink2,
        false,
    );
    draw_text_alpha(
        &mut canvas,
        "Restart Brain",
        (pad + 120.0 * s) as i32,
        fy as i32,
        sc(102.0),
        sc(22.0),
        sc(13.0),
        font_weight("medium"),
        p.ink2,
        false,
    );
    draw_text_alpha(
        &mut canvas,
        "Quit",
        (w as f64 - pad - 32.0 * s) as i32,
        fy as i32,
        sc(38.0),
        sc(22.0),
        sc(13.0),
        font_weight("medium"),
        p.ink2,
        false,
    );

    hits.footer_clear = Some(rect_f(pad - 2.0, body_bottom + 4.0, 46.0 * s, 30.0 * s));
    hits.footer_settings = Some(rect_f(pad + 48.0 * s, body_bottom + 4.0, 66.0 * s, 30.0 * s));
    hits.footer_restart = Some(rect_f(pad + 118.0 * s, body_bottom + 4.0, 102.0 * s, 30.0 * s));
    hits.footer_quit = Some(rect_f(w as f64 - pad - 36.0 * s, body_bottom + 4.0, 40.0 * s, 30.0 * s));

    st.hits = hits;

    let mut ps = PAINTSTRUCT::default();
    let hdc = unsafe { BeginPaint(st.hwnd, &mut ps) };
    blit_canvas(hdc, &canvas);
    unsafe {
        let _ = EndPaint(st.hwnd, &ps);
    }
    edit_rect
}

fn rect_f(x: f64, y: f64, w: f64, h: f64) -> RECT {
    RECT {
        left: x as i32,
        top: y as i32,
        right: (x + w) as i32,
        bottom: (y + h) as i32,
    }
}

fn pt_in(pt: POINT, r: RECT) -> bool {
    pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom
}

fn request_repaint(hwnd: HWND) {
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

fn read_window_text(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; len as usize + 1];
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn reset_confirm_slot(slot: &ConfirmSlot) {
    if let Ok(mut m) = slot.0.lock() {
        m.reply = None;
        m.cancelled = false;
    }
}

fn cancel_confirm_slot(slot: &ConfirmSlot) {
    if let Ok(mut m) = slot.0.lock() {
        m.cancelled = true;
    }
    slot.1.notify_all();
}

fn reply_confirm(st: &mut AppState, confirm_id: String, approved: bool) {
    st.pending_confirm = None;
    st.overlay.model.confirm = None;
    if let Ok(mut m) = st.confirm_slot.0.lock() {
        m.reply = Some((confirm_id, approved));
    }
    st.confirm_slot.1.notify_all();
    request_repaint(st.hwnd);
}

enum UiDeferred {
    AskDriveConsentForSubmit(HWND),
    AskDriveConsentForSwitch(HWND),
    OpenSettings,
    ShowPopover(bool),
}

fn submit_edit_text(st: &mut AppState) -> Option<UiDeferred> {
    if st.active_task.is_some() {
        cancel_confirm_slot(&st.confirm_slot);
        let _ = st.worker_tx.send(WorkerCmd::Stop);
        return None;
    }
    let text = read_window_text(st.edit_hwnd).trim().to_string();
    if text.is_empty() {
        return None;
    }
    let mode = st.cfg.parsed_mode();
    if mode == Mode::Background && st.cfg.private_app.is_none() {
        st.answer = Some(
            "Background mode needs a target app selected in Settings. Pick one, or switch to Drive mode to control your whole screen."
                .into(),
        );
        st.answer_is_problem = true;
        st.answer_note = None;
        request_repaint(st.hwnd);
        return Some(UiDeferred::OpenSettings);
    }
    if mode == Mode::Drive && !st.cfg.drive_consent {
        return Some(UiDeferred::AskDriveConsentForSubmit(st.hwnd));
    }
    let empty = wide("");
    unsafe {
        let _ = SetWindowTextW(st.edit_hwnd, PCWSTR(empty.as_ptr()));
    }
    let now = elapsed_now(st.start);
    st.answer = None;
    st.answer_note = None;
    st.pending_confirm = None;
    st.active_task = Some(ActiveTask {
        title: text.clone(),
        started: now,
        steps: Vec::new(),
    });
    st.buddy_state = BuddyState::Thinking;
    st.overlay.model.set_state(BuddyState::Thinking, "Thinking", now);
    let _ = st.worker_tx.send(WorkerCmd::Submit {
        text,
        mode,
        drive_consent: st.cfg.drive_consent,
        private_app: st.cfg.private_app.clone(),
        provider: st.cfg.provider.clone(),
    });
    request_repaint(st.hwnd);
    None
}

fn ask_drive_consent(owner: HWND) -> bool {
    let text = wide(
        "DRIVE mode moves your real mouse and types on this computer.\n\n\
         Press Esc twice at any time to stop everything.\n\n\
         Allow Freefall to use Drive mode?",
    );
    let title = wide("Enable Drive mode?");
    let ans = unsafe {
        MessageBoxW(
            Some(owner),
            PCWSTR(text.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        )
    };
    ans == windows::Win32::UI::WindowsAndMessaging::IDYES
}

fn switch_mode(st: &mut AppState, mode: Mode) -> Option<UiDeferred> {
    if mode == Mode::Drive && !st.cfg.drive_consent {
        return Some(UiDeferred::AskDriveConsentForSwitch(st.hwnd));
    }
    if mode == Mode::Background && st.cfg.private_app.is_none() {
        st.cfg.set_mode(mode);
        st.cfg.save(st.cfg_path.as_deref());
        request_repaint(st.hwnd);
        return Some(UiDeferred::OpenSettings);
    }
    st.cfg.set_mode(mode);
    st.cfg.save(st.cfg_path.as_deref());
    let _ = st.worker_tx.send(WorkerCmd::Connect {
        mode,
        drive_consent: st.cfg.drive_consent,
        private_app: st.cfg.private_app.clone(),
        provider: st.cfg.provider.clone(),
        force_restart: false,
    });
    request_repaint(st.hwnd);
    None
}

fn run_deferred_ui(hwnd: HWND, deferred: Option<UiDeferred>) {
    let Some(action) = deferred else { return };
    match action {
        UiDeferred::AskDriveConsentForSubmit(owner) => {
            if ask_drive_consent(owner) {
                APP_CTX.with(|c| {
                    if let Some(st) = c.borrow_mut().as_mut() {
                        st.cfg.drive_consent = true;
                        st.cfg.save(st.cfg_path.as_deref());
                        let _ = submit_edit_text(st);
                    }
                });
            }
        }
        UiDeferred::AskDriveConsentForSwitch(owner) => {
            if ask_drive_consent(owner) {
                APP_CTX.with(|c| {
                    if let Some(st) = c.borrow_mut().as_mut() {
                        st.cfg.drive_consent = true;
                        let _ = switch_mode(st, Mode::Drive);
                    }
                });
            }
        }
        UiDeferred::OpenSettings => {
            open_settings_window();
        }
        UiDeferred::ShowPopover(visible) => {
            unsafe {
                if visible {
                    let _ = ShowWindow(hwnd, SW_SHOW);
                    let _ = SetForegroundWindow(hwnd);
                } else {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
            }
            if visible {
                let edit = APP_CTX.with(|c| c.try_borrow().ok().and_then(|g| g.as_ref().map(|st| st.edit_hwnd)));
                if let Some(eh) = edit {
                    unsafe {
                        let _ = SetFocus(Some(eh));
                    }
                }
            }
        }
    }
}

fn open_settings_window() {
    let snapshot = APP_CTX.with(|c| {
        let guard = c.try_borrow().ok()?;
        let st = guard.as_ref()?;
        if let Some(existing) = &st.settings {
            return Some(Err(existing.hwnd));
        }
        Some(Ok((
            st.hwnd,
            st.dpi_scale,
            st.surface_brush,
            st.tray_icon,
            st.small_icon,
            st.cfg.provider.clone(),
            st.cfg.env_key_for_provider().unwrap_or("OPENROUTER_API_KEY"),
            st.cfg.private_app.clone(),
            st.cfg.show_overlay,
        )))
    });
    let (owner, s, surface_brush, tray_icon, small_icon, provider, key_name, private_app, show_overlay) = match snapshot
    {
        Some(Err(existing_hwnd)) => {
            unsafe {
                let _ = ShowWindow(existing_hwnd, SW_SHOW);
                let _ = SetForegroundWindow(existing_hwnd);
            }
            return;
        }
        Some(Ok(v)) => v,
        None => return,
    };

    let hinst = match unsafe { GetModuleHandleW(None) } {
        Ok(h) => h,
        Err(_) => return,
    };
    let cls = w!("FreefallSettingsDialog");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(settings_wndproc),
        hInstance: hinst.into(),
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
        hbrBackground: surface_brush,
        lpszClassName: cls,
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassW(&wc);
    }

    let dw = (430.0 * s) as i32;
    let dh = (340.0 * s) as i32;
    let sw = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let sh = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    let hwnd = match unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST,
            cls,
            w!("Freefall Settings"),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            (sw - dw) / 2,
            (sh - dh) / 2,
            dw,
            dh,
            Some(owner),
            None,
            Some(hinst.into()),
            None,
        )
    } {
        Ok(h) => h,
        Err(_) => return,
    };

    unsafe {
        SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_BIG as usize)),
            Some(LPARAM(tray_icon.0 as isize)),
        );
        SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_SMALL as usize)),
            Some(LPARAM(small_icon.0 as isize)),
        );
    }

    let font = make_font((14.5 * s).round() as i32, font_weight("normal"), "Segoe UI");
    let add_label = |text: &str, y: f64| {
        let tw = wide(text);
        let lbl = unsafe {
            CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                PCWSTR(tw.as_ptr()),
                WS_CHILD | WS_VISIBLE,
                (18.0 * s) as i32,
                (y * s) as i32,
                (370.0 * s) as i32,
                (20.0 * s) as i32,
                Some(hwnd),
                None,
                Some(hinst.into()),
                None,
            )
        };
        if let Ok(h) = lbl {
            unsafe {
                SendMessageW(
                    h,
                    windows::Win32::UI::WindowsAndMessaging::WM_SETFONT,
                    Some(WPARAM(font.0 as usize)),
                    Some(LPARAM(1)),
                );
            }
        }
    };

    add_label(
        "Model / Provider (e.g. openrouter:anthropic/claude-haiku-5.5, fake:demo):",
        16.0,
    );
    let prov_w = wide(&provider);
    let provider_edit = unsafe {
        CreateWindowExW(
            Default::default(),
            w!("EDIT"),
            PCWSTR(prov_w.as_ptr()),
            WS_CHILD
                | WS_VISIBLE
                | WS_BORDER
                | WS_TABSTOP
                | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            (18.0 * s) as i32,
            (38.0 * s) as i32,
            (366.0 * s) as i32,
            (26.0 * s) as i32,
            Some(hwnd),
            Some(windows::Win32::UI::WindowsAndMessaging::HMENU(
                ID_SET_PROVIDER as *mut _,
            )),
            Some(hinst.into()),
            None,
        )
        .unwrap_or_default()
    };

    add_label(&format!("API Key ({key_name} — saved in Windows User Env):"), 76.0);
    let existing_key = get_env(key_name).unwrap_or_default();
    let key_w = wide(&existing_key);
    let key_edit = unsafe {
        CreateWindowExW(
            Default::default(),
            w!("EDIT"),
            PCWSTR(key_w.as_ptr()),
            WS_CHILD
                | WS_VISIBLE
                | WS_BORDER
                | WS_TABSTOP
                | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE((ES_AUTOHSCROLL | ES_PASSWORD) as u32),
            (18.0 * s) as i32,
            (98.0 * s) as i32,
            (366.0 * s) as i32,
            (26.0 * s) as i32,
            Some(hwnd),
            Some(windows::Win32::UI::WindowsAndMessaging::HMENU(ID_SET_KEY as *mut _)),
            Some(hinst.into()),
            None,
        )
        .unwrap_or_default()
    };

    add_label("Capture Scope (required for Background mode):", 136.0);
    let scope_combo = unsafe {
        CreateWindowExW(
            Default::default(),
            w!("COMBOBOX"),
            w!(""),
            WS_CHILD
                | WS_VISIBLE
                | WS_TABSTOP
                | WS_VSCROLL
                | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(CBS_DROPDOWNLIST as u32),
            (18.0 * s) as i32,
            (158.0 * s) as i32,
            (366.0 * s) as i32,
            (180.0 * s) as i32,
            Some(hwnd),
            Some(windows::Win32::UI::WindowsAndMessaging::HMENU(ID_SET_SCOPE as *mut _)),
            Some(hinst.into()),
            None,
        )
        .unwrap_or_default()
    };
    let mut scope_items: Vec<Option<String>> = vec![None];
    let full_w = wide("Full screen (display 1)");
    unsafe {
        SendMessageW(
            scope_combo,
            CB_ADDSTRING,
            Some(WPARAM(0)),
            Some(LPARAM(full_w.as_ptr() as isize)),
        );
    }
    let mut selected_idx = 0usize;
    for app in list_running_app_names() {
        let label = format!("Private app: {app}");
        let lw = wide(&label);
        unsafe {
            SendMessageW(
                scope_combo,
                CB_ADDSTRING,
                Some(WPARAM(0)),
                Some(LPARAM(lw.as_ptr() as isize)),
            );
        }
        if private_app.as_deref().is_some_and(|p| p.eq_ignore_ascii_case(&app)) {
            selected_idx = scope_items.len();
        }
        scope_items.push(Some(app));
    }
    unsafe {
        SendMessageW(scope_combo, CB_SETCURSEL, Some(WPARAM(selected_idx)), Some(LPARAM(0)));
    }

    let overlay_check = unsafe {
        CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("Show flying Drop companion && overlay"),
            WS_CHILD
                | WS_VISIBLE
                | WS_TABSTOP
                | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
            (18.0 * s) as i32,
            (198.0 * s) as i32,
            (360.0 * s) as i32,
            (24.0 * s) as i32,
            Some(hwnd),
            Some(windows::Win32::UI::WindowsAndMessaging::HMENU(ID_SET_OVERLAY as *mut _)),
            Some(hinst.into()),
            None,
        )
        .unwrap_or_default()
    };
    unsafe {
        SendMessageW(
            overlay_check,
            BM_SETCHECK,
            Some(WPARAM(if show_overlay { 1 } else { 0 })),
            Some(LPARAM(0)),
        );
    }

    let save_btn = unsafe {
        CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("Save && Restart Brain"),
            WS_CHILD
                | WS_VISIBLE
                | WS_TABSTOP
                | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_PUSHBUTTON as u32),
            (142.0 * s) as i32,
            (242.0 * s) as i32,
            (156.0 * s) as i32,
            (30.0 * s) as i32,
            Some(hwnd),
            Some(windows::Win32::UI::WindowsAndMessaging::HMENU(ID_SET_SAVE as *mut _)),
            Some(hinst.into()),
            None,
        )
        .unwrap_or_default()
    };
    let cancel_btn = unsafe {
        CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("Cancel"),
            WS_CHILD
                | WS_VISIBLE
                | WS_TABSTOP
                | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_PUSHBUTTON as u32),
            (308.0 * s) as i32,
            (242.0 * s) as i32,
            (76.0 * s) as i32,
            (30.0 * s) as i32,
            Some(hwnd),
            Some(windows::Win32::UI::WindowsAndMessaging::HMENU(ID_SET_CANCEL as *mut _)),
            Some(hinst.into()),
            None,
        )
        .unwrap_or_default()
    };

    for h in [
        provider_edit,
        key_edit,
        scope_combo,
        overlay_check,
        save_btn,
        cancel_btn,
    ] {
        unsafe {
            SendMessageW(
                h,
                windows::Win32::UI::WindowsAndMessaging::WM_SETFONT,
                Some(WPARAM(font.0 as usize)),
                Some(LPARAM(1)),
            );
        }
    }

    APP_CTX.with(|c| {
        if let Ok(mut guard) = c.try_borrow_mut()
            && let Some(st) = guard.as_mut()
        {
            st.settings = Some(SettingsControls {
                hwnd,
                provider_edit,
                key_edit,
                scope_combo,
                overlay_check,
                scope_items,
                font,
            });
        } else {
            unsafe {
                let _ = DestroyWindow(hwnd);
                let _ = DeleteObject(font);
            }
        }
    });
}

fn handle_worker_event(st: &mut AppState, evt: WorkerEvent) {
    let now = elapsed_now(st.start);
    match evt {
        WorkerEvent::BrainStatus(status) => {
            st.brain_status = status;
        }
        WorkerEvent::Mapping { region, frame } => {
            st.last_region = Some(region);
            st.last_frame = Some(frame);
        }
        WorkerEvent::Session(notice) => match notice {
            SessionNotice::SessionCreated { .. } => {}
            SessionNotice::Label(label) => {
                let bs = BuddyState::from_label(&label);
                st.buddy_state = bs;
                if bs == BuddyState::Idle {
                    st.overlay.model.set_state(BuddyState::Idle, "", now);
                } else {
                    st.overlay.model.set_state(bs, bs.word(), now);
                }
            }
            SessionNotice::Say(text) => {
                st.answer = Some(text.clone());
                st.answer_is_problem = false;
                st.answer_note = None;
                st.overlay.model.show_bubble(text, now);
            }
            SessionNotice::Error { code, message } => {
                let msg = format!("{code}: {message}");
                st.answer = Some(msg.clone());
                st.answer_is_problem = true;
                st.answer_note = None;
                st.buddy_state = BuddyState::Error;
                st.overlay.model.set_state(BuddyState::Error, "Error", now);
                st.overlay.model.show_bubble(msg, now);
            }
            SessionNotice::TaskUpdated { state, .. } => {
                if state == "done" {
                    st.buddy_state = BuddyState::Done;
                    st.overlay.model.set_state(BuddyState::Done, "Done", now);
                } else if state == "stopped" {
                    st.buddy_state = BuddyState::Paused;
                    st.overlay.model.set_state(BuddyState::Paused, "Stopped", now);
                }
            }
            SessionNotice::CommandStarted {
                cmd_id,
                line,
                screen_point,
            } => {
                if let Some(pt) = screen_point {
                    st.overlay.model.fly_to(
                        Point2::new(pt[0], pt[1]),
                        now,
                        line.starts_with("click") || line.starts_with("double"),
                    );
                }
                if let Some(task) = &mut st.active_task {
                    task.steps.push(TaskStep {
                        cmd_id,
                        text: line,
                        status: StepStatus::Active,
                        error: None,
                    });
                }
            }
            SessionNotice::CommandFinished { cmd_id, ok, error } => {
                if let Some(task) = &mut st.active_task
                    && let Some(step) = task.steps.iter_mut().find(|s| s.cmd_id == cmd_id)
                {
                    step.status = if ok { StepStatus::Done } else { StepStatus::Failed };
                    step.error = error;
                }
            }
            SessionNotice::ConfirmStarted(req) => {
                let ov = ConfirmOverlay {
                    confirm_id: req.confirm_id,
                    summary: req.summary,
                    started: now,
                    total: req.countdown_s.max(5.0),
                };
                st.popover_visible = true;
                st.pending_confirm = Some(ov.clone());
                st.buddy_state = BuddyState::Waiting;
                st.overlay.model.confirm = Some(ov);
                st.overlay.model.set_state(BuddyState::Waiting, "Waiting for you", now);
            }
            SessionNotice::ConfirmEnded { .. } => {
                st.pending_confirm = None;
                st.overlay.model.confirm = None;
                st.buddy_state = BuddyState::Working;
                st.overlay.model.set_state(BuddyState::Working, "Working", now);
            }
            SessionNotice::InkDraw(data) => {
                st.overlay
                    .model
                    .add_ink_from_json(&data, st.last_region, st.last_frame, now);
            }
            SessionNotice::UserStopped => {
                st.buddy_state = BuddyState::Paused;
                st.overlay.model.set_state(BuddyState::Paused, "Stopped", now);
                st.overlay.model.confirm = None;
                st.pending_confirm = None;
            }
        },
        WorkerEvent::TurnDone {
            title,
            landed,
            summary,
            duration_s,
            mode,
        } => {
            st.active_task = None;
            st.pending_confirm = None;
            st.overlay.model.confirm = None;
            st.buddy_state = if landed { BuddyState::Done } else { BuddyState::Error };
            st.overlay
                .model
                .set_state(st.buddy_state, if landed { "Done" } else { "Stopped" }, now);
            if !landed && !summary.is_empty() {
                st.answer = Some(summary.clone());
                st.answer_is_problem = true;
            }
            let mode_str = match mode {
                Mode::DryRun => "dry-run",
                Mode::Guide => "guide",
                Mode::Background => "background",
                Mode::Drive => "drive",
            };
            st.cfg.push_history(HistoryItem {
                title,
                summary,
                landed,
                mode: mode_str.into(),
                duration_s,
            });
            st.cfg.save(st.cfg_path.as_deref());
        }
        WorkerEvent::Fatal(err) => {
            st.active_task = None;
            st.brain_status = BrainStatus::Error(err.clone());
            st.answer = Some(err);
            st.answer_is_problem = true;
            st.buddy_state = BuddyState::Error;
        }
    }
    request_repaint(st.hwnd);
}

fn show_tray_menu(hwnd: HWND, mode: Mode) {
    let menu = match unsafe { CreatePopupMenu() } {
        Ok(m) => m,
        Err(_) => return,
    };
    let item = |id: usize, label: &str, checked: bool| {
        let lw = wide(label);
        let flags = if checked { MF_STRING | MF_CHECKED } else { MF_STRING };
        unsafe {
            let _ = AppendMenuW(menu, flags, id, PCWSTR(lw.as_ptr()));
        }
    };
    item(ID_TRAY_SHOW, "Open Freefall\tCtrl+Shift+Space", false);
    unsafe {
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    }
    item(ID_TRAY_DRY, "Dry run (safe)", mode == Mode::DryRun);
    item(ID_TRAY_BG, "Background mode", mode == Mode::Background);
    item(ID_TRAY_DRIVE, "Drive mode", mode == Mode::Drive);
    unsafe {
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    }
    item(ID_TRAY_SETTINGS, "Settings…", false);
    item(ID_TRAY_RESTART, "Restart Brain", false);
    item(ID_TRAY_QUIT, "Quit Freefall", false);

    let mut pt = POINT::default();
    let _ = unsafe { GetCursorPos(&mut pt) };
    unsafe {
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            Some(0),
            hwnd,
            None,
        );
        let _ = DestroyMenu(menu);
    }
}

unsafe extern "system" fn edit_subclass_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_KEYDOWN && wparam.0 == VK_RETURN.0 as usize {
        if let Some(parent) = unsafe { windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd).ok() } {
            unsafe {
                let _ = PostMessageW(Some(parent), WM_SUBMIT_INPUT, WPARAM(0), LPARAM(0));
            }
        }
        return LRESULT(0);
    }
    if msg == WM_CHAR && wparam.0 == '\r' as usize {
        return LRESULT(0);
    }
    let orig = ORIG_EDIT_PROC.with(|c| *c.borrow());
    if let Some(f) = orig {
        unsafe { CallWindowProcW(Some(f), hwnd, msg, wparam, lparam) }
    } else {
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }
}

unsafe extern "system" fn app_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let show_msg = APP_CTX.with(|c| {
        c.try_borrow()
            .ok()
            .and_then(|g| g.as_ref().map(|s| s.show_msg))
            .unwrap_or(0)
    });
    if show_msg != 0 && msg == show_msg {
        APP_CTX.with(|c| {
            if let Ok(mut guard) = c.try_borrow_mut()
                && let Some(st) = guard.as_mut()
            {
                st.popover_visible = true;
            }
        });
        run_deferred_ui(hwnd, Some(UiDeferred::ShowPopover(true)));
        return LRESULT(0);
    }

    match msg {
        WM_PAINT => {
            let move_edit = APP_CTX.with(|c| {
                if let Ok(mut guard) = c.try_borrow_mut()
                    && let Some(st) = guard.as_mut()
                {
                    let rect = paint_popover(st);
                    if rect != st.last_edit_rect {
                        st.last_edit_rect = rect;
                        return Some((st.edit_hwnd, rect));
                    }
                    return None;
                }
                // Always validate the paint region even if re-entered.
                let mut ps = PAINTSTRUCT::default();
                let _ = unsafe { BeginPaint(hwnd, &mut ps) };
                let _ = unsafe { EndPaint(hwnd, &ps) };
                None
            });
            if let Some((edit_hwnd, (x, y, w, h))) = move_edit {
                unsafe {
                    let _ = SetWindowPos(edit_hwnd, None, x, y, w, h, SWP_NOACTIVATE | SWP_NOZORDER);
                }
            }
            LRESULT(0)
        }
        WM_CTLCOLOREDIT => {
            let ret = APP_CTX.with(|c| {
                if let Ok(guard) = c.try_borrow()
                    && let Some(st) = guard.as_ref()
                {
                    let hdc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut _);
                    unsafe {
                        SetTextColor(hdc, COLORREF(st.palette.ink.to_colorref()));
                        SetBkColor(hdc, COLORREF(st.palette.surface_sunken.to_colorref()));
                    }
                    return Some(st.edit_brush.0 as isize);
                }
                None
            });
            if let Some(b) = ret {
                return LRESULT(b);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_NCHITTEST => {
            let def = unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
            let mut pt = POINT {
                x: (lparam.0 & 0xFFFF) as i16 as i32,
                y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
            };
            let _ = unsafe { windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut pt) };
            let drag = APP_CTX.with(|c| {
                c.try_borrow().ok().is_some_and(|g| {
                    g.as_ref().is_some_and(|st| {
                        pt.y < (40.0 * st.dpi_scale) as i32
                            && !st.hits.settings_btn.is_some_and(|r| pt_in(pt, r))
                            && !st.hits.hide_btn.is_some_and(|r| pt_in(pt, r))
                    })
                })
            });
            if drag { LRESULT(HTCAPTION as isize) } else { def }
        }
        WM_SETCURSOR => {
            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                let _ = unsafe { windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut pt) };
                let hand = APP_CTX.with(|c| {
                    c.try_borrow().ok().is_some_and(|g| {
                        g.as_ref().is_some_and(|st| {
                            let h = &st.hits;
                            [
                                h.settings_btn,
                                h.hide_btn,
                                h.send_btn,
                                h.add_key_btn,
                                h.retry_btn,
                                h.mode_dry,
                                h.mode_bg,
                                h.mode_drive,
                                h.stop_btn,
                                h.confirm_cancel,
                                h.confirm_now,
                                h.ans_copy,
                                h.ans_insert,
                                h.ans_dismiss,
                                h.footer_clear,
                                h.footer_settings,
                                h.footer_restart,
                                h.footer_quit,
                            ]
                            .iter()
                            .any(|r| r.is_some_and(|r| pt_in(pt, r)))
                                || h.recent_rows.iter().any(|(r, _)| pt_in(pt, *r))
                        })
                    })
                });
                if hand && let Ok(cur) = unsafe { LoadCursorW(None, IDC_HAND) } {
                    unsafe {
                        windows::Win32::UI::WindowsAndMessaging::SetCursor(Some(cur));
                    }
                    return LRESULT(1);
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_LBUTTONDOWN => {
            let pt = POINT {
                x: (lparam.0 & 0xFFFF) as i16 as i32,
                y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
            };
            let mut fill_edit: Option<(HWND, String)> = None;
            let deferred = APP_CTX.with(|c| {
                if let Ok(mut guard) = c.try_borrow_mut()
                    && let Some(st) = guard.as_mut()
                {
                    if st.hits.settings_btn.is_some_and(|r| pt_in(pt, r))
                        || st.hits.add_key_btn.is_some_and(|r| pt_in(pt, r))
                        || st.hits.footer_settings.is_some_and(|r| pt_in(pt, r))
                    {
                        return Some(UiDeferred::OpenSettings);
                    } else if st.hits.hide_btn.is_some_and(|r| pt_in(pt, r)) {
                        st.popover_visible = false;
                        return Some(UiDeferred::ShowPopover(false));
                    } else if st.hits.send_btn.is_some_and(|r| pt_in(pt, r)) {
                        return submit_edit_text(st);
                    } else if st.hits.stop_btn.is_some_and(|r| pt_in(pt, r)) {
                        cancel_confirm_slot(&st.confirm_slot);
                        let _ = st.worker_tx.send(WorkerCmd::Stop);
                    } else if st.hits.retry_btn.is_some_and(|r| pt_in(pt, r))
                        || st.hits.footer_restart.is_some_and(|r| pt_in(pt, r))
                    {
                        st.brain_status = BrainStatus::Starting;
                        let _ = st.worker_tx.send(WorkerCmd::Connect {
                            mode: st.cfg.parsed_mode(),
                            drive_consent: st.cfg.drive_consent,
                            private_app: st.cfg.private_app.clone(),
                            provider: st.cfg.provider.clone(),
                            force_restart: true,
                        });
                        request_repaint(hwnd);
                    } else if st.hits.mode_dry.is_some_and(|r| pt_in(pt, r)) {
                        return switch_mode(st, Mode::DryRun);
                    } else if st.hits.mode_bg.is_some_and(|r| pt_in(pt, r)) {
                        return switch_mode(st, Mode::Background);
                    } else if st.hits.mode_drive.is_some_and(|r| pt_in(pt, r)) {
                        return switch_mode(st, Mode::Drive);
                    } else if let Some(conf) = st.pending_confirm.clone()
                        && st.hits.confirm_cancel.is_some_and(|r| pt_in(pt, r))
                    {
                        reply_confirm(st, conf.confirm_id, false);
                    } else if let Some(conf) = st.pending_confirm.clone()
                        && st.hits.confirm_now.is_some_and(|r| pt_in(pt, r))
                    {
                        reply_confirm(st, conf.confirm_id, true);
                    } else if st.hits.ans_dismiss.is_some_and(|r| pt_in(pt, r)) {
                        st.answer = None;
                        st.answer_note = None;
                        request_repaint(hwnd);
                    } else if st.hits.ans_copy.is_some_and(|r| pt_in(pt, r)) {
                        if let Some(ans) = st.answer.clone() {
                            st.answer_note = Some(match copy_text_to_clipboard(hwnd, &ans) {
                                Ok(()) => "Copied".into(),
                                Err(_) => "Copy failed".into(),
                            });
                            request_repaint(hwnd);
                        }
                    } else if st.hits.ans_insert.is_some_and(|r| pt_in(pt, r)) {
                        if let Some(ans) = st.answer.clone() {
                            let _ = st.worker_tx.send(WorkerCmd::InsertAnswer(ans));
                            st.answer_note = Some("Sent".into());
                            request_repaint(hwnd);
                        }
                    } else if st.hits.footer_clear.is_some_and(|r| pt_in(pt, r)) {
                        st.cfg.recent.clear();
                        st.answer = None;
                        st.scroll_y = 0;
                        st.cfg.save(st.cfg_path.as_deref());
                        request_repaint(hwnd);
                    } else if st.hits.footer_quit.is_some_and(|r| pt_in(pt, r)) {
                        unsafe {
                            PostQuitMessage(0);
                        }
                    } else if let Some((_, title)) = st.hits.recent_rows.iter().find(|(r, _)| pt_in(pt, *r)).cloned() {
                        fill_edit = Some((st.edit_hwnd, title));
                    }
                }
                None
            });
            if let Some((edit_hwnd, title)) = fill_edit {
                let tw = wide(&title);
                unsafe {
                    let _ = SetWindowTextW(edit_hwnd, PCWSTR(tw.as_ptr()));
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(edit_hwnd));
                }
            }
            run_deferred_ui(hwnd, deferred);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as i16) as i32;
            APP_CTX.with(|c| {
                if let Ok(mut guard) = c.try_borrow_mut()
                    && let Some(st) = guard.as_mut()
                {
                    let max_scroll = ((st.cfg.recent.len() as i32) * (48.0 * st.dpi_scale) as i32 - 140).max(0);
                    st.scroll_y = (st.scroll_y - delta / 3).clamp(0, max_scroll);
                    request_repaint(hwnd);
                }
            });
            LRESULT(0)
        }
        WM_SUBMIT_INPUT => {
            let deferred = APP_CTX.with(|c| {
                c.try_borrow_mut()
                    .ok()
                    .and_then(|mut g| g.as_mut().and_then(submit_edit_text))
            });
            run_deferred_ui(hwnd, deferred);
            LRESULT(0)
        }
        WM_WORKER => {
            let mut events = Vec::new();
            let mut show_popover = false;
            APP_CTX.with(|c| {
                if let Ok(mut guard) = c.try_borrow_mut()
                    && let Some(st) = guard.as_mut()
                {
                    while let Ok(evt) = st.worker_rx.try_recv() {
                        if matches!(evt, WorkerEvent::Session(SessionNotice::ConfirmStarted(_))) {
                            show_popover = true;
                        }
                        events.push(evt);
                    }
                    for evt in events {
                        handle_worker_event(st, evt);
                    }
                }
            });
            if show_popover {
                run_deferred_ui(hwnd, Some(UiDeferred::ShowPopover(true)));
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_OVERLAY => {
            APP_CTX.with(|c| {
                if let Ok(mut guard) = c.try_borrow_mut()
                    && let Some(st) = guard.as_mut()
                {
                    let now = elapsed_now(st.start);
                    st.overlay.tick(now, &st.palette);
                    for act in st.overlay.drain_actions() {
                        match act {
                            OverlayAction::StopTask => {
                                cancel_confirm_slot(&st.confirm_slot);
                                let _ = st.worker_tx.send(WorkerCmd::Stop);
                            }
                            OverlayAction::Confirm { confirm_id, approved } => {
                                reply_confirm(st, confirm_id, approved);
                            }
                        }
                    }
                    if (st.active_task.is_some() || st.pending_confirm.is_some())
                        && st.popover_visible
                        && st.last_popover_paint.elapsed() >= Duration::from_millis(200)
                    {
                        st.last_popover_paint = Instant::now();
                        request_repaint(hwnd);
                    }
                }
            });
            LRESULT(0)
        }
        WM_TRAY => {
            let evt = (lparam.0 & 0xFFFF) as u32;
            if evt == WM_LBUTTONUP {
                let deferred = APP_CTX.with(|c| {
                    if let Ok(mut guard) = c.try_borrow_mut()
                        && let Some(st) = guard.as_mut()
                    {
                        st.popover_visible = !st.popover_visible;
                        Some(UiDeferred::ShowPopover(st.popover_visible))
                    } else {
                        None
                    }
                });
                run_deferred_ui(hwnd, deferred);
            } else if evt == WM_RBUTTONUP {
                let mode = APP_CTX.with(|c| {
                    c.try_borrow()
                        .ok()
                        .and_then(|g| g.as_ref().map(|s| s.cfg.parsed_mode()))
                        .unwrap_or(Mode::DryRun)
                });
                show_tray_menu(hwnd, mode);
            }
            LRESULT(0)
        }
        WM_HOTKEY => {
            let fg = unsafe { GetForegroundWindow() };
            let deferred = APP_CTX.with(|c| {
                if let Ok(mut guard) = c.try_borrow_mut()
                    && let Some(st) = guard.as_mut()
                {
                    let is_active = st.popover_visible && (fg == hwnd || fg == st.edit_hwnd);
                    st.popover_visible = !is_active;
                    Some(UiDeferred::ShowPopover(st.popover_visible))
                } else {
                    None
                }
            });
            run_deferred_ui(hwnd, deferred);
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            let deferred = APP_CTX.with(|c| {
                if let Ok(mut guard) = c.try_borrow_mut()
                    && let Some(st) = guard.as_mut()
                {
                    match id {
                        ID_TRAY_SHOW => {
                            st.popover_visible = true;
                            return Some(UiDeferred::ShowPopover(true));
                        }
                        ID_TRAY_DRY => return switch_mode(st, Mode::DryRun),
                        ID_TRAY_BG => return switch_mode(st, Mode::Background),
                        ID_TRAY_DRIVE => return switch_mode(st, Mode::Drive),
                        ID_TRAY_SETTINGS => return Some(UiDeferred::OpenSettings),
                        ID_TRAY_RESTART => {
                            st.brain_status = BrainStatus::Starting;
                            let _ = st.worker_tx.send(WorkerCmd::Connect {
                                mode: st.cfg.parsed_mode(),
                                drive_consent: st.cfg.drive_consent,
                                private_app: st.cfg.private_app.clone(),
                                provider: st.cfg.provider.clone(),
                                force_restart: true,
                            });
                            request_repaint(hwnd);
                        }
                        ID_TRAY_QUIT => unsafe {
                            PostQuitMessage(0);
                        },
                        _ => {}
                    }
                }
                None
            });
            run_deferred_ui(hwnd, deferred);
            LRESULT(0)
        }
        WM_CLOSE => {
            APP_CTX.with(|c| {
                if let Ok(mut guard) = c.try_borrow_mut()
                    && let Some(st) = guard.as_mut()
                {
                    st.popover_visible = false;
                }
            });
            run_deferred_ui(hwnd, Some(UiDeferred::ShowPopover(false)));
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn settings_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
            let colors = APP_CTX.with(|c| {
                c.try_borrow().ok().and_then(|g| {
                    g.as_ref().map(|st| {
                        (
                            st.palette.ink.to_colorref(),
                            st.palette.surface.to_colorref(),
                            st.surface_brush.0 as isize,
                        )
                    })
                })
            });
            if let Some((fg, bg, br)) = colors {
                let hdc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut _);
                unsafe {
                    SetTextColor(hdc, COLORREF(fg));
                    SetBkColor(hdc, COLORREF(bg));
                }
                return LRESULT(br);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_CTLCOLOREDIT => {
            let colors = APP_CTX.with(|c| {
                c.try_borrow().ok().and_then(|g| {
                    g.as_ref().map(|st| {
                        (
                            st.palette.ink.to_colorref(),
                            st.palette.surface_sunken.to_colorref(),
                            st.edit_brush.0 as isize,
                        )
                    })
                })
            });
            if let Some((fg, bg, br)) = colors {
                let hdc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut _);
                unsafe {
                    SetTextColor(hdc, COLORREF(fg));
                    SetBkColor(hdc, COLORREF(bg));
                }
                return LRESULT(br);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            if id == ID_SET_SAVE {
                let save_info = APP_CTX.with(|c| {
                    if let Ok(mut guard) = c.try_borrow_mut()
                        && let Some(st) = guard.as_mut()
                        && let Some(sc) = st.settings.take()
                    {
                        let provider = read_window_text(sc.provider_edit).trim().to_string();
                        let api_key = read_window_text(sc.key_edit).trim().to_string();
                        let sel =
                            unsafe { SendMessageW(sc.scope_combo, CB_GETCURSEL, Some(WPARAM(0)), Some(LPARAM(0))) }.0
                                as usize;
                        let private_app = sc.scope_items.get(sel).cloned().flatten();
                        let show_overlay =
                            unsafe { SendMessageW(sc.overlay_check, BM_GETCHECK, Some(WPARAM(0)), Some(LPARAM(0))) }.0
                                == 1;

                        st.cfg.provider = if provider.is_empty() {
                            "openrouter:anthropic/claude-haiku-5.5".into()
                        } else {
                            provider
                        };
                        let env_key = st.cfg.env_key_for_provider().map(str::to_string);
                        st.cfg.private_app = private_app;
                        st.cfg.show_overlay = show_overlay;
                        st.overlay.set_enabled(show_overlay);
                        st.cfg.save(st.cfg_path.as_deref());
                        st.brain_status = BrainStatus::Starting;
                        let connect_cmd = WorkerCmd::Connect {
                            mode: st.cfg.parsed_mode(),
                            drive_consent: st.cfg.drive_consent,
                            private_app: st.cfg.private_app.clone(),
                            provider: st.cfg.provider.clone(),
                            force_restart: true,
                        };
                        let worker_tx = st.worker_tx.clone();
                        Some((sc.hwnd, sc.font, st.hwnd, env_key, api_key, worker_tx, connect_cmd))
                    } else {
                        None
                    }
                });
                if let Some((settings_hwnd, settings_font, popover_hwnd, env_key, api_key, worker_tx, connect_cmd)) =
                    save_info
                {
                    if let Some(key_name) = env_key
                        && let Err(e) = set_user_env(&key_name, &api_key)
                    {
                        let msg_w = wide(&e);
                        unsafe {
                            MessageBoxW(
                                Some(hwnd),
                                PCWSTR(msg_w.as_ptr()),
                                w!("Error saving key"),
                                MB_OK | MB_ICONERROR,
                            );
                        }
                    }
                    let _ = worker_tx.send(connect_cmd);
                    unsafe {
                        let _ = DestroyWindow(settings_hwnd);
                        let _ = DeleteObject(settings_font);
                    }
                    request_repaint(popover_hwnd);
                }
                return LRESULT(0);
            } else if id == ID_SET_CANCEL {
                let to_destroy = APP_CTX.with(|c| {
                    c.try_borrow_mut()
                        .ok()
                        .and_then(|mut g| g.as_mut().and_then(|st| st.settings.take()))
                });
                if let Some(sc) = to_destroy {
                    unsafe {
                        let _ = DestroyWindow(sc.hwnd);
                        let _ = DeleteObject(sc.font);
                    }
                }
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_CLOSE => {
            let to_destroy = APP_CTX.with(|c| {
                c.try_borrow_mut()
                    .ok()
                    .and_then(|mut g| g.as_mut().and_then(|st| st.settings.take()))
            });
            if let Some(sc) = to_destroy {
                unsafe {
                    let _ = DestroyWindow(sc.hwnd);
                    let _ = DeleteObject(sc.font);
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN if wparam.0 == VK_ESCAPE.0 as usize => {
            let to_destroy = APP_CTX.with(|c| {
                c.try_borrow_mut()
                    .ok()
                    .and_then(|mut g| g.as_mut().and_then(|st| st.settings.take()))
            });
            if let Some(sc) = to_destroy {
                unsafe {
                    let _ = DestroyWindow(sc.hwnd);
                    let _ = DeleteObject(sc.font);
                }
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

// ===================================================================== Worker thread

struct GuiSession {
    client: Client<WsTransport>,
    mode: Mode,
    drive_consent: bool,
    private_app: Option<String>,
    provider: String,
    brain_url: String,
}

fn worker_main(hwnd_raw: isize, rx: Receiver<WorkerCmd>, tx: Sender<WorkerEvent>, confirm_slot: ConfirmSlot) {
    // Initialize COM (MTA) on the worker thread for UI Automation and WinRT capture.
    if let Err(e) = win::init() {
        append_log(&format!("[worker COM init] {e}"));
    }
    let emit = |evt: WorkerEvent| {
        let _ = tx.send(evt);
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_WORKER, WPARAM(0), LPARAM(0));
        }
    };

    let mut owned_brain: Option<StartedBrain> = None;
    let mut brain_url = DEFAULT_BRAIN_URL.to_string();
    let mut owner_token: Option<String> = None;
    let mut session: Option<GuiSession> = None;

    let collect_brain_env = |provider: &str| -> Vec<(String, String)> {
        let mut out = Vec::new();
        for key in [
            "OPENROUTER_API_KEY",
            "OPENAI_API_KEY",
            "ANTHROPIC_API_KEY",
            "GEMINI_API_KEY",
        ] {
            if let Some(val) = get_env(key) {
                out.push((key.to_string(), val));
            }
        }
        if !provider.trim().is_empty() {
            out.push(("FREEFALL_PROVIDER".to_string(), provider.trim().to_string()));
        }
        out
    };

    let ensure_brain = |owned: &mut Option<StartedBrain>,
                        url: &mut String,
                        tok: &mut Option<String>,
                        provider: &str,
                        force_restart: bool|
     -> Result<(), String> {
        if force_restart {
            *owned = None;
            *tok = None;
            std::thread::sleep(Duration::from_millis(250));
        }
        if owned.as_mut().is_some_and(|b| b.exited().is_some()) {
            *owned = None;
            *tok = None;
        }
        if owned.is_none() || force_restart {
            emit(WorkerEvent::BrainStatus(BrainStatus::Starting));
            let exe = std::env::current_exe().unwrap_or_default();
            let extra = collect_brain_env(provider);
            let ensured = brain::ensure_with_env(DEFAULT_BRAIN_URL, &exe, brain::START_WAIT, None, &extra)?;
            *url = ensured.url;
            *tok = ensured.owner_token;
            *owned = ensured.started;
        }
        emit(WorkerEvent::BrainStatus(BrainStatus::Ready {
            url: url.clone(),
            verified: tok.is_some(),
        }));
        Ok(())
    };

    let connect_session = |url: &str,
                           tok: Option<String>,
                           mode: Mode,
                           drive_consent: bool,
                           private_app: Option<String>,
                           provider: String,
                           evt_tx: &Sender<WorkerEvent>,
                           slot: &ConfirmSlot|
     -> Result<GuiSession, String> {
        let target = private_app.as_deref().map(win::find_target).transpose()?;
        let backends = win::backends(target, mode == Mode::Background)?;
        let scope = match (private_app.as_ref(), target) {
            (Some(name), Some(binding)) => CaptureScope::Private {
                name: name.clone(),
                binding,
                display: 1,
            },
            _ => CaptureScope::FullScreen { display: 1 },
        };
        let transport = WsTransport::connect(url, Duration::from_secs(5))?;
        let cfg = ClientConfig {
            client_name: crate::CLIENT_NAME.into(),
            mode,
            scope,
            drive_consent,
            hide_password_managers: true,
            platform: Some("windows".into()),
            owner_token: tok,
            confirm: freefall_client_core::safety::ConfirmPolicy::Deny,
        };
        let mut client = Client::new(cfg, transport, backends);
        let monitor = win::monitor::Monitor::start()?;
        client.set_user_monitor(Box::new(move || monitor.drain()));

        let notice_tx = evt_tx.clone();
        client.set_notice_handler(Box::new(move |n| {
            let _ = notice_tx.send(WorkerEvent::Session(n));
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_WORKER, WPARAM(0), LPARAM(0));
            }
        }));

        let confirm_tx = evt_tx.clone();
        let confirm_slot = Arc::clone(slot);
        // Wait for UI confirmation reply, Stop, or Shutdown safely via Condvar.
        client.set_confirm_handler(Box::new(move |req: &ConfirmRequest| {
            let _ = confirm_tx.send(WorkerEvent::Session(SessionNotice::ConfirmStarted(req.clone())));
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_WORKER, WPARAM(0), LPARAM(0));
            }
            let deadline = Instant::now() + Duration::from_secs_f64(req.countdown_s.clamp(5.0, 60.0));
            let (lock, cvar) = &*confirm_slot;
            let Ok(mut mailbox) = lock.lock() else {
                return false;
            };
            loop {
                if mailbox.cancelled {
                    return false;
                }
                if let Some((id, approved)) = mailbox.reply.take() {
                    if id == req.confirm_id {
                        return approved;
                    }
                }
                let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                    return false;
                };
                if remaining.is_zero() {
                    return false;
                }
                match cvar.wait_timeout(mailbox, remaining) {
                    Ok((next, _)) => mailbox = next,
                    Err(_) => return false,
                }
            }
        }));

        let _ = client.start(Duration::from_secs(10))?;
        client.sync_state()?;
        Ok(GuiSession {
            client,
            mode,
            drive_consent,
            private_app,
            provider,
            brain_url: url.to_string(),
        })
    };

    loop {
        match rx.recv() {
            Ok(WorkerCmd::Shutdown) | Err(_) => break,
            Ok(WorkerCmd::Stop) => continue,
            Ok(WorkerCmd::InsertAnswer(text)) => {
                if let Some(s) = &mut session {
                    let _ = s.client.send_answer_insert(&text);
                }
            }
            Ok(WorkerCmd::Connect {
                mode,
                drive_consent,
                private_app,
                provider,
                force_restart,
            }) => {
                if force_restart {
                    session = None;
                }
                if let Err(e) = ensure_brain(
                    &mut owned_brain,
                    &mut brain_url,
                    &mut owner_token,
                    &provider,
                    force_restart,
                ) {
                    emit(WorkerEvent::BrainStatus(BrainStatus::Error(e)));
                    continue;
                }
                let needs_reconnect = session.as_ref().is_none_or(|s| {
                    s.mode != mode
                        || s.drive_consent != drive_consent
                        || s.private_app != private_app
                        || s.provider != provider
                        || s.brain_url != brain_url
                });
                if needs_reconnect {
                    session = None;
                    let _ = connect_session(
                        &brain_url,
                        owner_token.clone(),
                        mode,
                        drive_consent,
                        private_app,
                        provider,
                        &tx,
                        &confirm_slot,
                    )
                    .map(|s| session = Some(s))
                    .map_err(|e| emit(WorkerEvent::Fatal(e)));
                }
            }
            Ok(WorkerCmd::Submit {
                text,
                mode,
                drive_consent,
                private_app,
                provider,
            }) => {
                let started = Instant::now();
                reset_confirm_slot(&confirm_slot);
                if let Err(e) = ensure_brain(&mut owned_brain, &mut brain_url, &mut owner_token, &provider, false) {
                    emit(WorkerEvent::TurnDone {
                        title: text,
                        landed: false,
                        summary: e,
                        duration_s: started.elapsed().as_secs() as u32,
                        mode,
                    });
                    continue;
                }
                let needs_reconnect = session.as_ref().is_none_or(|s| {
                    s.mode != mode
                        || s.drive_consent != drive_consent
                        || s.private_app != private_app
                        || s.provider != provider
                        || s.brain_url != brain_url
                });
                if needs_reconnect {
                    session = None;
                    match connect_session(
                        &brain_url,
                        owner_token.clone(),
                        mode,
                        drive_consent,
                        private_app.clone(),
                        provider.clone(),
                        &tx,
                        &confirm_slot,
                    ) {
                        Ok(s) => session = Some(s),
                        Err(e) => {
                            emit(WorkerEvent::TurnDone {
                                title: text,
                                landed: false,
                                summary: e,
                                duration_s: started.elapsed().as_secs() as u32,
                                mode,
                            });
                            continue;
                        }
                    }
                }

                let Some(gs) = session.as_mut() else { continue };
                gs.client.reset_stop();

                let mut landed = false;
                let mut summary = String::new();
                let mut last_frame = Instant::now() - Duration::from_secs(2);
                let mut sent_prompt = false;

                match gs.client.capture_once() {
                    Ok(_) => {
                        if let Some(m) = gs.client.last_mapping() {
                            emit(WorkerEvent::Mapping {
                                region: m.region,
                                frame: m.frame,
                            });
                        }
                        if let Err(e) = gs.client.send_text(&text) {
                            summary = e;
                        } else {
                            sent_prompt = true;
                        }
                    }
                    Err(e) => summary = e,
                }

                if sent_prompt {
                    let deadline = Instant::now() + Duration::from_secs(180);
                    loop {
                        if Instant::now() >= deadline {
                            summary = "Timed out waiting for task to finish".into();
                            break;
                        }
                        // Check UI commands (Stop / Shutdown / Insert).
                        match rx.try_recv() {
                            Ok(WorkerCmd::Stop) => {
                                let _ = gs.client.stop_active_task();
                                summary = "Stopped by user".into();
                                break;
                            }
                            Ok(WorkerCmd::Shutdown) => {
                                let _ = gs.client.stop_active_task();
                                return;
                            }
                            Ok(WorkerCmd::InsertAnswer(t)) => {
                                let _ = gs.client.send_answer_insert(&t);
                            }
                            Ok(_) | Err(TryRecvError::Empty) => {}
                            Err(TryRecvError::Disconnected) => return,
                        }
                        if let Err(e) = gs.client.poll_user() {
                            summary = e;
                            session = None;
                            break;
                        }
                        if gs.client.stopped() {
                            summary = "Stopped with Esc twice".into();
                            break;
                        }
                        match gs.client.pump(Duration::from_millis(80)) {
                            Ok(Some(freefall_client_core::protocol::BrainEvent::TaskUpdated(t))) => {
                                if t.state == "done" {
                                    landed = true;
                                    summary = gs.client.said.last().cloned().unwrap_or_else(|| "Done".into());
                                    break;
                                } else if t.state == "stopped" {
                                    summary = "Task stopped".into();
                                    break;
                                }
                            }
                            Ok(Some(freefall_client_core::protocol::BrainEvent::Error(e))) => {
                                summary = e.message;
                                if matches!(e.code.as_str(), "missing_key" | "dry_run_only" | "bad_config") {
                                    break;
                                }
                            }
                            Ok(_) => {}
                            Err(e) => {
                                summary = e;
                                session = None;
                                break;
                            }
                        }
                        if last_frame.elapsed() >= Duration::from_secs(1) {
                            if gs.client.capture_once().is_ok()
                                && let Some(m) = gs.client.last_mapping()
                            {
                                emit(WorkerEvent::Mapping {
                                    region: m.region,
                                    frame: m.frame,
                                });
                            }
                            last_frame = Instant::now();
                        }
                        let _ = gs.client.sync_state();
                    }
                }
                emit(WorkerEvent::TurnDone {
                    title: text,
                    landed,
                    summary,
                    duration_s: started.elapsed().as_secs() as u32,
                    mode,
                });
            }
        }
    }
}
