use std::collections::HashSet;
use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::gpu::{GpuCollector, GpuInfo};
use crate::procfs::{self_rss_kib, LocalSnapshot, ProcCollector};
use crate::ssh::{first_slurm_node, RemoteNodeSnapshot, SlurmClusterInfo, SshManager};
use crate::tree::{build_process_tree_filtered, process_matches_query, TreeSort};
use crate::DashboardSnapshot;

type Hwnd = *mut c_void;
type Hdc = *mut c_void;
type Hinstance = *mut c_void;
type Hbrush = *mut c_void;
type Hpen = *mut c_void;
type Hfont = *mut c_void;
type Hbitmap = *mut c_void;
type Hicon = *mut c_void;
type Hcursor = *mut c_void;
type Hmenu = *mut c_void;
type Hgdiobj = *mut c_void;
type Wparam = usize;
type Lparam = isize;
type Lresult = isize;
type Bool = i32;
type Dword = u32;
type Uint = u32;
type ColorRef = u32;

const CS_HREDRAW: Uint = 0x0002;
const CS_VREDRAW: Uint = 0x0001;
const WS_OVERLAPPEDWINDOW: Dword = 0x00CF_0000;
const WS_VISIBLE: Dword = 0x1000_0000;
const CW_USEDEFAULT: i32 = -2_147_483_648;
const SW_SHOW: i32 = 5;
const IDC_ARROW: usize = 32512;
const IDC_HAND: usize = 32649;
const HTCLIENT: u16 = 1;

const WM_DESTROY: Uint = 0x0002;
const WM_SIZE: Uint = 0x0005;
const WM_PAINT: Uint = 0x000F;
const WM_ERASEBKGND: Uint = 0x0014;
const WM_SETCURSOR: Uint = 0x0020;
const WM_KEYDOWN: Uint = 0x0100;
const WM_CHAR: Uint = 0x0102;
const WM_TIMER: Uint = 0x0113;
const WM_MOUSEMOVE: Uint = 0x0200;
const WM_LBUTTONDOWN: Uint = 0x0201;
const WM_MOUSEWHEEL: Uint = 0x020A;
const WM_MOUSELEAVE: Uint = 0x02A3;

const VK_ESCAPE: usize = 0x1B;
const VK_PRIOR: usize = 0x21;
const VK_NEXT: usize = 0x22;
const VK_UP: usize = 0x26;
const VK_DOWN: usize = 0x28;

const TRANSPARENT: i32 = 1;
const SRCCOPY: Dword = 0x00CC_0020;
const PS_SOLID: i32 = 0;
const FW_NORMAL: i32 = 400;
const FW_BOLD: i32 = 700;
const CLEARTYPE_QUALITY: Dword = 5;
const FIXED_PITCH: Dword = 1;
const FF_MODERN: Dword = 0x30;
const DEFAULT_CHARSET: Dword = 1;
const OUT_DEFAULT_PRECIS: Dword = 0;
const CLIP_DEFAULT_PRECIS: Dword = 0;
const GWLP_USERDATA: i32 = -21;
const TME_LEAVE: Dword = 0x0000_0002;

#[repr(C)]
struct WndClassExW {
    cb_size: Uint,
    style: Uint,
    lpfn_wnd_proc: unsafe extern "system" fn(Hwnd, Uint, Wparam, Lparam) -> Lresult,
    cb_cls_extra: i32,
    cb_wnd_extra: i32,
    h_instance: Hinstance,
    h_icon: Hicon,
    h_cursor: Hcursor,
    hbr_background: Hbrush,
    lpsz_menu_name: *const u16,
    lpsz_class_name: *const u16,
    h_icon_sm: Hicon,
}

#[repr(C)]
#[derive(Default)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
#[derive(Default)]
struct Msg {
    hwnd: Hwnd,
    message: Uint,
    w_param: Wparam,
    l_param: Lparam,
    time: Dword,
    pt: Point,
    l_private: Dword,
}

#[repr(C)]
struct PaintStruct {
    hdc: Hdc,
    f_erase: Bool,
    rc_paint: Rect,
    f_restore: Bool,
    f_inc_update: Bool,
    rgb_reserved: [u8; 32],
}

#[repr(C)]
struct TrackMouseEventStruct {
    cb_size: Dword,
    dw_flags: Dword,
    hwnd_track: Hwnd,
    dw_hover_time: Dword,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> Hinstance;
}

#[link(name = "user32")]
extern "system" {
    fn SetProcessDPIAware() -> Bool;
    fn RegisterClassExW(wc: *const WndClassExW) -> u16;
    fn CreateWindowExW(
        ex_style: Dword,
        class_name: *const u16,
        window_name: *const u16,
        style: Dword,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: Hwnd,
        menu: Hmenu,
        instance: Hinstance,
        param: *mut c_void,
    ) -> Hwnd;
    fn ShowWindow(hwnd: Hwnd, n_cmd_show: i32) -> Bool;
    fn UpdateWindow(hwnd: Hwnd) -> Bool;
    fn GetMessageW(msg: *mut Msg, hwnd: Hwnd, min: Uint, max: Uint) -> Bool;
    fn TranslateMessage(msg: *const Msg) -> Bool;
    fn DispatchMessageW(msg: *const Msg) -> Lresult;
    fn DefWindowProcW(hwnd: Hwnd, msg: Uint, wp: Wparam, lp: Lparam) -> Lresult;
    fn PostQuitMessage(exit_code: i32);
    fn DestroyWindow(hwnd: Hwnd) -> Bool;
    fn InvalidateRect(hwnd: Hwnd, rect: *const Rect, erase: Bool) -> Bool;
    fn GetClientRect(hwnd: Hwnd, rect: *mut Rect) -> Bool;
    fn BeginPaint(hwnd: Hwnd, ps: *mut PaintStruct) -> Hdc;
    fn EndPaint(hwnd: Hwnd, ps: *const PaintStruct) -> Bool;
    fn FillRect(hdc: Hdc, rect: *const Rect, brush: Hbrush) -> i32;
    fn LoadCursorW(inst: Hinstance, name: *const u16) -> Hcursor;
    fn SetCursor(cursor: Hcursor) -> Hcursor;
    fn SetTimer(hwnd: Hwnd, id: usize, elapse: Uint, func: *mut c_void) -> usize;
    fn KillTimer(hwnd: Hwnd, id: usize) -> Bool;
    fn SetWindowLongPtrW(hwnd: Hwnd, index: i32, new_long: isize) -> isize;
    fn GetWindowLongPtrW(hwnd: Hwnd, index: i32) -> isize;
    fn TrackMouseEvent(tme: *mut TrackMouseEventStruct) -> Bool;
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateCompatibleDC(hdc: Hdc) -> Hdc;
    fn DeleteDC(hdc: Hdc) -> Bool;
    fn CreateCompatibleBitmap(hdc: Hdc, w: i32, h: i32) -> Hbitmap;
    fn SelectObject(hdc: Hdc, obj: Hgdiobj) -> Hgdiobj;
    fn DeleteObject(obj: Hgdiobj) -> Bool;
    fn BitBlt(
        dst: Hdc,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        src: Hdc,
        sx: i32,
        sy: i32,
        rop: Dword,
    ) -> Bool;
    fn CreateSolidBrush(color: ColorRef) -> Hbrush;
    fn CreatePen(style: i32, width: i32, color: ColorRef) -> Hpen;
    fn MoveToEx(hdc: Hdc, x: i32, y: i32, prev: *mut Point) -> Bool;
    fn LineTo(hdc: Hdc, x: i32, y: i32) -> Bool;
    fn SetBkMode(hdc: Hdc, mode: i32) -> i32;
    fn SetTextColor(hdc: Hdc, color: ColorRef) -> ColorRef;
    fn TextOutW(hdc: Hdc, x: i32, y: i32, s: *const u16, len: i32) -> Bool;
    fn CreateFontW(
        height: i32,
        width: i32,
        escapement: i32,
        orientation: i32,
        weight: i32,
        italic: Dword,
        underline: Dword,
        strikeout: Dword,
        charset: Dword,
        out_prec: Dword,
        clip_prec: Dword,
        quality: Dword,
        pitch_and_family: Dword,
        face: *const u16,
    ) -> Hfont;
}

const fn rgb(hex: u32) -> ColorRef {
    let r = (hex >> 16) & 0xff;
    let g = (hex >> 8) & 0xff;
    let b = hex & 0xff;
    r | (g << 8) | (b << 16)
}

// Theme palette matching Linux X11 & Web UI
const BG: ColorRef = rgb(0x0b0f14);
const PANEL: ColorRef = rgb(0x121821);
const PANEL2: ColorRef = rgb(0x171f2b);
const BORDER: ColorRef = rgb(0x253244);
const TEXT: ColorRef = rgb(0xe6edf5);
const MUTED: ColorRef = rgb(0x8b9bb0);
const ACCENT: ColorRef = rgb(0x38bdf8);
const ACCENT_BG: ColorRef = rgb(0x10293d);
const OK: ColorRef = rgb(0x22c55e);
const OK_BG: ColorRef = rgb(0x0f291c);
const WARN: ColorRef = rgb(0xf59e0b);
const HOT: ColorRef = rgb(0xef4444);
const GPU_CLR: ColorRef = rgb(0xa855f7);
const GPU_TEXT: ColorRef = rgb(0xd8b4fe);
const CACHED: ColorRef = rgb(0x2563eb);
const TRACK: ColorRef = rgb(0x1a2330);

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewTab {
    Local,
    Ssh,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortBy {
    Mem,
    Cpu,
    Gpu,
    Pid,
}

#[derive(Clone)]
enum HitAction {
    Tab(ViewTab),
    Sort(SortBy),
    ProbeAll,
    ProbeOne(String),
    TogglePause,
    OpenWeb,
    SelectGroup(String),
    ClearFilter,
    ToggleTreeNode(u32),
    ToggleTreeMode,
    ToggleExpandAll,
    FocusLocal,
    FocusRemote(String),
    FocusJump(String, String),
    ToggleHelp,
    StartSearch,
}

struct HitRect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    action: HitAction,
}

#[derive(Clone)]
struct HoverZone {
    id: u64,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    title: String,
    stats: String,
    cwd: String,
    cmdline: String,
}

#[derive(Clone, Copy, Default)]
struct ScrollRect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl ScrollRect {
    fn contains(self, px: i32, py: i32) -> bool {
        self.w > 0 && self.h > 0 && px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
}

struct UiState {
    tab: ViewTab,
    active_remote: Option<String>,
    sort: SortBy,
    paused: bool,
    group_filter: Option<String>,
    search_active: bool,
    search_query: String,
    show_help: bool,
    tree_mode: bool,
    expand_all: bool,
    expanded_pids: HashSet<u32>,
    proc_scroll: usize,
    group_scroll: usize,
    slurm_node_scroll: usize,
    slurm_job_scroll: usize,
    node_scroll: usize,
    group_rect: ScrollRect,
    slurm_node_rect: ScrollRect,
    slurm_job_rect: ScrollRect,
    mouse_x: i32,
    mouse_y: i32,
    hovered_id: Option<u64>,
    hovered_hit: Option<usize>,
    tracking_mouse: bool,
}

struct AppContext {
    snap: Arc<Mutex<DashboardSnapshot>>,
    dirty: Arc<AtomicBool>,
    paused_flag: Arc<AtomicBool>,
    focused_remote: Arc<Mutex<Option<String>>>,
    ssh_mgr: Arc<SshManager>,
    ui: UiState,
    hits: Vec<HitRect>,
    hovers: Vec<HoverZone>,
    font_reg: Hfont,
    font_bold: Hfont,
    font_big: Hfont,
    cursor_arrow: Hcursor,
    cursor_hand: Hcursor,
}

struct Canvas {
    hdc: Hdc,
    font_reg: Hfont,
    font_bold: Hfont,
    font_big: Hfont,
    mouse_x: i32,
    mouse_y: i32,
    hits: Vec<HitRect>,
    hovers: Vec<HoverZone>,
}

impl Canvas {
    fn fill(&self, x: i32, y: i32, w: i32, h: i32, color: ColorRef) {
        if w <= 0 || h <= 0 {
            return;
        }
        let rc = Rect {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        };
        unsafe {
            let br = CreateSolidBrush(color);
            FillRect(self.hdc, &rc, br);
            DeleteObject(br);
        }
    }

    fn stroke(&self, x: i32, y: i32, w: i32, h: i32, color: ColorRef) {
        if w <= 1 || h <= 1 {
            return;
        }
        unsafe {
            let pen = CreatePen(PS_SOLID, 1, color);
            let old = SelectObject(self.hdc, pen);
            let mut pt = Point::default();
            MoveToEx(self.hdc, x, y, &mut pt);
            LineTo(self.hdc, x + w - 1, y);
            LineTo(self.hdc, x + w - 1, y + h - 1);
            LineTo(self.hdc, x, y + h - 1);
            LineTo(self.hdc, x, y);
            SelectObject(self.hdc, old);
            DeleteObject(pen);
        }
    }

    fn hline(&self, x1: i32, x2: i32, y: i32, color: ColorRef) {
        unsafe {
            let pen = CreatePen(PS_SOLID, 1, color);
            let old = SelectObject(self.hdc, pen);
            let mut pt = Point::default();
            MoveToEx(self.hdc, x1, y, &mut pt);
            LineTo(self.hdc, x2, y);
            SelectObject(self.hdc, old);
            DeleteObject(pen);
        }
    }

    fn text(&self, x: i32, y_baseline: i32, s: &str, color: ColorRef, font: Hfont) {
        if s.is_empty() {
            return;
        }
        let wide: Vec<u16> = s.encode_utf16().collect();
        // Convert X11 baseline y to Win32 top-left y
        let y_top = if font == self.font_big {
            y_baseline - 20
        } else {
            y_baseline - 13
        };
        unsafe {
            SelectObject(self.hdc, font);
            SetTextColor(self.hdc, color);
            TextOutW(self.hdc, x, y_top, wide.as_ptr(), wide.len() as i32);
        }
    }

    fn is_hovered(&self, x: i32, y: i32, w: i32, h: i32) -> bool {
        self.mouse_x >= x
            && self.mouse_x <= x + w
            && self.mouse_y >= y
            && self.mouse_y <= y + h
    }

    #[allow(clippy::too_many_arguments)]
    fn text_trunc(
        &self,
        x: i32,
        y: i32,
        s: &str,
        max_px: i32,
        char_w: i32,
        color: ColorRef,
        font: Hfont,
    ) {
        if max_px <= char_w {
            return;
        }
        let max_chars = (max_px / char_w) as usize;
        let chars: Vec<char> = s.chars().collect();
        if chars.len() <= max_chars {
            self.text(x, y, s, color, font);
        } else if max_chars > 2 {
            let mut cut: String = chars[..max_chars - 2].iter().collect();
            cut.push_str("..");
            self.text(x, y, &cut, color, font);
        } else {
            let cut: String = chars[..max_chars].iter().collect();
            self.text(x, y, &cut, color, font);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn button(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        label: &str,
        active: bool,
        action: HitAction,
    ) {
        let hovered = self.is_hovered(x, y, w, h);
        let bg = if active {
            ACCENT
        } else if hovered {
            rgb(0x1f2b3c)
        } else {
            PANEL2
        };
        let fg = if active { rgb(0x04131c) } else { TEXT };
        let brd = if active {
            if hovered { TEXT } else { ACCENT }
        } else if hovered {
            ACCENT
        } else {
            BORDER
        };
        self.fill(x, y, w, h, bg);
        self.stroke(x, y, w, h, brd);
        let tw = (label.len() as i32) * 8;
        let tx = x + ((w - tw) / 2).max(4);
        self.text(tx, y + h - 6, label, fg, self.font_bold);
        self.hits.push(HitRect {
            x,
            y,
            w,
            h,
            action,
        });
    }

    fn bar(&self, x: i32, y: i32, w: i32, h: i32, pct: f64, fill_color: ColorRef) {
        self.fill(x, y, w, h, TRACK);
        let fw = ((pct.clamp(0.0, 100.0) / 100.0) * w as f64).round() as i32;
        if fw > 0 {
            self.fill(x, y, fw.min(w), h, fill_color);
        }
    }

    fn panel(&self, x: i32, y: i32, w: i32, h: i32, title: &str, right_label: &str) {
        self.fill(x, y, w, h, PANEL);
        self.stroke(x, y, w, h, BORDER);
        let rw = if right_label.is_empty() {
            0
        } else {
            (right_label.len() as i32) * 8 + 16
        };
        let title_max = (w - rw - 20).max(24);
        self.text_trunc(x + 12, y + 20, title, title_max, 8, MUTED, self.font_bold);
        if !right_label.is_empty() && w > rw + 48 {
            let rx = x + w - (right_label.len() as i32) * 8 - 12;
            self.text(rx, y + 20, right_label, MUTED, self.font_reg);
        }
    }

    fn scrollbar(&self, x: i32, y: i32, h: i32, scroll: usize, visible: usize, total: usize) {
        if h <= 16 || total <= visible || visible == 0 {
            return;
        }
        self.fill(x, y, 4, h, TRACK);
        let thumb_h = ((visible as f64 / total as f64) * h as f64)
            .round()
            .clamp(14.0, h as f64) as i32;
        let max_scroll = total.saturating_sub(visible).max(1);
        let ratio = (scroll.min(max_scroll) as f64) / (max_scroll as f64);
        let thumb_y = y + ((h - thumb_h) as f64 * ratio).round() as i32;
        self.fill(x, thumb_y, 4, thumb_h, ACCENT);
    }
}

pub fn run_native_win_gui(interval_ms: u64, ssh_mgr: Arc<SshManager>, probe_ssh: bool) -> Result<(), String> {
    unsafe {
        let _ = SetProcessDPIAware();
    }

    let mut proc = ProcCollector::new();
    let mut gpu = GpuCollector::new();
    proc.prime();
    if probe_ssh {
        ssh_mgr.probe_all_async();
    } else {
        ssh_mgr.probe_active_async();
    }
    thread::sleep(Duration::from_millis(90));
    let (init_gpus, init_gpu_pids) = gpu.sample();
    let init_local = proc.sample(&init_gpu_pids);
    let init_snap = DashboardSnapshot {
        timestamp_ms: now_ms(),
        interval_ms,
        self_rss_kib: self_rss_kib(),
        local: init_local,
        gpus: init_gpus,
        nodes: ssh_mgr.snapshot_list(),
    };

    let shared_snap = Arc::new(Mutex::new(init_snap));
    let dirty = Arc::new(AtomicBool::new(true));
    let paused_flag = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::new(AtomicBool::new(false));
    let focused_remote: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

    // Background telemetry sampler
    let sampler_snap = Arc::clone(&shared_snap);
    let sampler_dirty = Arc::clone(&dirty);
    let sampler_paused = Arc::clone(&paused_flag);
    let sampler_stop = Arc::clone(&stop_flag);
    let sampler_ssh = Arc::clone(&ssh_mgr);
    let sampler_remote = Arc::clone(&focused_remote);
    let sampler_handle = thread::Builder::new()
        .name("ncue-gui-poll".into())
        .stack_size(512 * 1024)
        .spawn(move || {
            let mut last_disc = Instant::now();
            let mut last_active_probe = Instant::now();
            let mut last_focused_probe = Instant::now() - Duration::from_secs(10);
            while !sampler_stop.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(interval_ms));
                if sampler_stop.load(Ordering::Relaxed) {
                    break;
                }
                if sampler_paused.load(Ordering::Relaxed) {
                    continue;
                }
                if last_disc.elapsed() >= Duration::from_secs(5) {
                    sampler_ssh.refresh_discovery();
                    last_disc = Instant::now();
                }
                if last_active_probe.elapsed() >= Duration::from_secs(12) {
                    sampler_ssh.probe_active_async();
                    last_active_probe = Instant::now();
                }
                if last_focused_probe.elapsed() >= Duration::from_secs(3) {
                    if let Some(ref alias) = *sampler_remote.lock().unwrap() {
                        sampler_ssh.probe_one_async(alias);
                    }
                    last_focused_probe = Instant::now();
                }
                let (gpus, gpu_pids) = gpu.sample();
                let local = proc.sample(&gpu_pids);
                let next = DashboardSnapshot {
                    timestamp_ms: now_ms(),
                    interval_ms,
                    self_rss_kib: self_rss_kib(),
                    local,
                    gpus,
                    nodes: sampler_ssh.snapshot_list(),
                };
                *sampler_snap.lock().unwrap() = next;
                sampler_dirty.store(true, Ordering::Release);
            }
        })
        .map_err(|e| format!("failed to spawn sampler: {e}"))?;

    let font_reg = make_mono_font(15, FW_NORMAL);
    let font_bold = make_mono_font(15, FW_BOLD);
    let font_big = make_mono_font(24, FW_BOLD);
    let cursor_arrow = unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW as *const u16) };
    let cursor_hand_raw = unsafe { LoadCursorW(std::ptr::null_mut(), IDC_HAND as *const u16) };
    let cursor_hand = if cursor_hand_raw.is_null() {
        cursor_arrow
    } else {
        cursor_hand_raw
    };

    let mut ctx = Box::new(AppContext {
        snap: shared_snap,
        dirty,
        paused_flag,
        focused_remote,
        ssh_mgr,
        ui: UiState {
            tab: ViewTab::Local,
            active_remote: None,
            sort: SortBy::Mem,
            paused: false,
            group_filter: None,
            search_active: false,
            search_query: String::new(),
            show_help: false,
            tree_mode: true,
            expand_all: false,
            expanded_pids: HashSet::new(),
            proc_scroll: 0,
            group_scroll: 0,
            slurm_node_scroll: 0,
            slurm_job_scroll: 0,
            node_scroll: 0,
            group_rect: ScrollRect::default(),
            slurm_node_rect: ScrollRect::default(),
            slurm_job_rect: ScrollRect::default(),
            mouse_x: -1,
            mouse_y: -1,
            hovered_id: None,
            hovered_hit: None,
            tracking_mouse: false,
        },
        hits: Vec::new(),
        hovers: Vec::new(),
        font_reg,
        font_bold,
        font_big,
        cursor_arrow,
        cursor_hand,
    });

    let class_name = to_wide("NcueNativeWindowClass");
    let title = to_wide("ncue - Node + CUE");
    let hinst = unsafe { GetModuleHandleW(std::ptr::null()) };

    let wc = WndClassExW {
        cb_size: std::mem::size_of::<WndClassExW>() as Uint,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfn_wnd_proc: wnd_proc,
        cb_cls_extra: 0,
        cb_wnd_extra: 0,
        h_instance: hinst,
        h_icon: std::ptr::null_mut(),
        h_cursor: cursor_arrow,
        hbr_background: std::ptr::null_mut(),
        lpsz_menu_name: std::ptr::null(),
        lpsz_class_name: class_name.as_ptr(),
        h_icon_sm: std::ptr::null_mut(),
    };

    if unsafe { RegisterClassExW(&wc) } == 0 {
        stop_flag.store(true, Ordering::Relaxed);
        unsafe {
            DeleteObject(ctx.font_reg);
            DeleteObject(ctx.font_bold);
            DeleteObject(ctx.font_big);
        }
        let _ = sampler_handle.join();
        return Err("RegisterClassExW failed".to_string());
    }

    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1320,
            820,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null_mut(),
        )
    };

    if hwnd.is_null() {
        stop_flag.store(true, Ordering::Relaxed);
        unsafe {
            DeleteObject(ctx.font_reg);
            DeleteObject(ctx.font_bold);
            DeleteObject(ctx.font_big);
        }
        let _ = sampler_handle.join();
        return Err("CreateWindowExW failed".to_string());
    }

    let ctx_ptr = Box::into_raw(ctx);
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ctx_ptr as isize);
        SetTimer(hwnd, 1, 100, std::ptr::null_mut());
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);
    }

    let mut msg = Msg::default();
    while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    stop_flag.store(true, Ordering::Relaxed);
    unsafe {
        let _ = KillTimer(hwnd, 1);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        ctx = Box::from_raw(ctx_ptr);
        DeleteObject(ctx.font_reg);
        DeleteObject(ctx.font_bold);
        DeleteObject(ctx.font_big);
    }
    let _ = sampler_handle.join();
    Ok(())
}

fn hit_index_at(hits: &[HitRect], mx: i32, my: i32) -> Option<usize> {
    if mx < 0 || my < 0 {
        return None;
    }
    hits.iter()
        .position(|h| mx >= h.x && mx <= h.x + h.w && my >= h.y && my <= h.y + h.h)
}

unsafe extern "system" fn wnd_proc(
    hwnd: Hwnd,
    msg: Uint,
    wp: Wparam,
    lp: Lparam,
) -> Lresult {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppContext;
    if ptr.is_null() {
        if msg == WM_DESTROY {
            PostQuitMessage(0);
            return 0;
        }
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let ctx = &mut *ptr;

    match msg {
        WM_ERASEBKGND => 1,
        WM_SETCURSOR => {
            let hit_test = ((lp as u32) & 0xffff) as u16;
            if hit_test == HTCLIENT {
                let over_hit = ctx.ui.hovered_hit.is_some();
                SetCursor(if over_hit {
                    ctx.cursor_hand
                } else {
                    ctx.cursor_arrow
                });
                return 1;
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_TIMER => {
            if ctx.dirty.swap(false, Ordering::Acquire) {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_SIZE => {
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_MOUSEMOVE => {
            let x = (lp as i32) & 0xffff;
            let y = ((lp as i32) >> 16) & 0xffff;
            let mx = (x as i16) as i32;
            let my = (y as i16) as i32;
            ctx.ui.mouse_x = mx;
            ctx.ui.mouse_y = my;
            if !ctx.ui.tracking_mouse {
                let mut tme = TrackMouseEventStruct {
                    cb_size: std::mem::size_of::<TrackMouseEventStruct>() as Dword,
                    dw_flags: TME_LEAVE,
                    hwnd_track: hwnd,
                    dw_hover_time: 0,
                };
                TrackMouseEvent(&mut tme);
                ctx.ui.tracking_mouse = true;
            }
            let next_hover = ctx
                .hovers
                .iter()
                .find(|z| mx >= z.x && mx <= z.x + z.w && my >= z.y && my <= z.y + z.h)
                .map(|z| z.id);
            let next_hit = hit_index_at(&ctx.hits, mx, my);
            if next_hit.is_some() != ctx.ui.hovered_hit.is_some() {
                SetCursor(if next_hit.is_some() {
                    ctx.cursor_hand
                } else {
                    ctx.cursor_arrow
                });
            }
            if next_hover != ctx.ui.hovered_id || next_hit != ctx.ui.hovered_hit {
                ctx.ui.hovered_id = next_hover;
                ctx.ui.hovered_hit = next_hit;
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_MOUSELEAVE => {
            ctx.ui.tracking_mouse = false;
            ctx.ui.mouse_x = -1;
            ctx.ui.mouse_y = -1;
            if ctx.ui.hovered_id.is_some() || ctx.ui.hovered_hit.is_some() {
                ctx.ui.hovered_id = None;
                ctx.ui.hovered_hit = None;
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_LBUTTONDOWN => {
            if ctx.ui.show_help {
                ctx.ui.show_help = false;
                ctx.ui.hovered_id = None;
                ctx.ui.hovered_hit = None;
                InvalidateRect(hwnd, std::ptr::null(), 0);
                return 0;
            }
            let mx = ((lp as i32) & 0xffff) as i16 as i32;
            let my = (((lp as i32) >> 16) & 0xffff) as i16 as i32;
            let mut chosen: Option<HitAction> = None;
            for h in &ctx.hits {
                if mx >= h.x && mx <= h.x + h.w && my >= h.y && my <= h.y + h.h {
                    chosen = Some(h.action.clone());
                    break;
                }
            }
            if let Some(act) = chosen {
                apply_action(ctx, act);
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_MOUSEWHEEL => {
            if ctx.ui.show_help {
                return 0;
            }
            let delta = ((wp >> 16) as u16) as i16;
            let mx = ctx.ui.mouse_x;
            let my = ctx.ui.mouse_y;
            if delta > 0 {
                if ctx.ui.tab == ViewTab::Local {
                    if ctx.ui.group_rect.contains(mx, my) {
                        ctx.ui.group_scroll = ctx.ui.group_scroll.saturating_sub(2);
                    } else if ctx.ui.slurm_node_rect.contains(mx, my) {
                        ctx.ui.slurm_node_scroll = ctx.ui.slurm_node_scroll.saturating_sub(2);
                    } else if ctx.ui.slurm_job_rect.contains(mx, my) {
                        ctx.ui.slurm_job_scroll = ctx.ui.slurm_job_scroll.saturating_sub(2);
                    } else {
                        ctx.ui.proc_scroll = ctx.ui.proc_scroll.saturating_sub(3);
                    }
                } else {
                    ctx.ui.node_scroll = ctx.ui.node_scroll.saturating_sub(2);
                }
            } else if delta < 0 {
                if ctx.ui.tab == ViewTab::Local {
                    if ctx.ui.group_rect.contains(mx, my) {
                        ctx.ui.group_scroll = ctx.ui.group_scroll.saturating_add(2);
                    } else if ctx.ui.slurm_node_rect.contains(mx, my) {
                        ctx.ui.slurm_node_scroll = ctx.ui.slurm_node_scroll.saturating_add(2);
                    } else if ctx.ui.slurm_job_rect.contains(mx, my) {
                        ctx.ui.slurm_job_scroll = ctx.ui.slurm_job_scroll.saturating_add(2);
                    } else {
                        ctx.ui.proc_scroll = ctx.ui.proc_scroll.saturating_add(3);
                    }
                } else {
                    ctx.ui.node_scroll = ctx.ui.node_scroll.saturating_add(2);
                }
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_KEYDOWN => {
            match wp {
                VK_ESCAPE => {
                    if ctx.ui.search_active {
                        ctx.ui.search_active = false;
                        ctx.ui.search_query.clear();
                        ctx.ui.proc_scroll = 0;
                        InvalidateRect(hwnd, std::ptr::null(), 0);
                        return 0;
                    }
                    if ctx.ui.show_help {
                        ctx.ui.show_help = false;
                        InvalidateRect(hwnd, std::ptr::null(), 0);
                        return 0;
                    }
                    DestroyWindow(hwnd);
                    return 0;
                }
                0x08 => {
                    // VK_BACK
                    if ctx.ui.search_active {
                        ctx.ui.search_query.pop();
                        ctx.ui.proc_scroll = 0;
                    } else if ctx.ui.group_filter.take().is_some() || !ctx.ui.search_query.is_empty() {
                        ctx.ui.search_query.clear();
                        ctx.ui.proc_scroll = 0;
                    } else if let Some(cur) = ctx.ui.active_remote.clone() {
                        if let Some((head, _)) = cur.split_once('/') {
                            apply_action(ctx, HitAction::FocusRemote(head.to_string()));
                        } else {
                            apply_action(ctx, HitAction::FocusLocal);
                        }
                    }
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                0x0D if ctx.ui.search_active => {
                    // VK_RETURN
                    ctx.ui.search_active = false;
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                VK_UP => {
                    if ctx.ui.tab == ViewTab::Local {
                        ctx.ui.proc_scroll = ctx.ui.proc_scroll.saturating_sub(1);
                    } else {
                        ctx.ui.node_scroll = ctx.ui.node_scroll.saturating_sub(1);
                    }
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                VK_DOWN => {
                    if ctx.ui.tab == ViewTab::Local {
                        ctx.ui.proc_scroll = ctx.ui.proc_scroll.saturating_add(1);
                    } else {
                        ctx.ui.node_scroll = ctx.ui.node_scroll.saturating_add(1);
                    }
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                VK_PRIOR => {
                    if ctx.ui.tab == ViewTab::Local {
                        ctx.ui.proc_scroll = ctx.ui.proc_scroll.saturating_sub(10);
                    } else {
                        ctx.ui.node_scroll = ctx.ui.node_scroll.saturating_sub(10);
                    }
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                VK_NEXT => {
                    if ctx.ui.tab == ViewTab::Local {
                        ctx.ui.proc_scroll = ctx.ui.proc_scroll.saturating_add(10);
                    } else {
                        ctx.ui.node_scroll = ctx.ui.node_scroll.saturating_add(10);
                    }
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                _ => {}
            }
            0
        }
        WM_CHAR => {
            let Some(ch) = u32::try_from(wp).ok().and_then(char::from_u32) else {
                return 0;
            };
            if ctx.ui.search_active {
                if !ch.is_control() && ctx.ui.search_query.chars().count() < 48 {
                    ctx.ui.search_query.push(ch);
                    ctx.ui.proc_scroll = 0;
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                return 0;
            }
            if wp > 0x7f || !ch.is_ascii() {
                return 0;
            }
            match ch {
                'q' | 'Q' => {
                    DestroyWindow(hwnd);
                    return 0;
                }
                '?' | 'h' | 'H' => apply_action(ctx, HitAction::ToggleHelp),
                '/' => {
                    ctx.ui.show_help = false;
                    ctx.ui.search_active = true;
                    ctx.ui.tab = ViewTab::Local;
                }
                '1' => apply_action(ctx, HitAction::FocusLocal),
                '2' => apply_action(ctx, HitAction::Tab(ViewTab::Ssh)),
                'm' | 'M' => apply_action(ctx, HitAction::Sort(SortBy::Mem)),
                'c' | 'C' => apply_action(ctx, HitAction::Sort(SortBy::Cpu)),
                'g' | 'G' => apply_action(ctx, HitAction::Sort(SortBy::Gpu)),
                'p' | 'P' => apply_action(ctx, HitAction::Sort(SortBy::Pid)),
                's' | 'S' => apply_action(ctx, HitAction::ProbeAll),
                ' ' => apply_action(ctx, HitAction::TogglePause),
                'w' | 'W' => apply_action(ctx, HitAction::OpenWeb),
                't' | 'T' => apply_action(ctx, HitAction::ToggleTreeMode),
                'e' | 'E' => apply_action(ctx, HitAction::ToggleExpandAll),
                _ => return 0,
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_PAINT => {
            let mut ps: PaintStruct = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            if hdc.is_null() {
                EndPaint(hwnd, &ps);
                return 0;
            }
            let mut rc = Rect::default();
            GetClientRect(hwnd, &mut rc);
            let w = (rc.right - rc.left).max(760);
            let h = (rc.bottom - rc.top).max(480);

            let mem_dc = CreateCompatibleDC(hdc);
            if mem_dc.is_null() {
                EndPaint(hwnd, &ps);
                return 0;
            }
            let bmp = CreateCompatibleBitmap(hdc, w, h);
            if bmp.is_null() {
                DeleteDC(mem_dc);
                EndPaint(hwnd, &ps);
                return 0;
            }
            let old_bmp = SelectObject(mem_dc, bmp);
            SetBkMode(mem_dc, TRANSPARENT);

            let snap = ctx.snap.lock().unwrap();
            let (render_mx, render_my) = if ctx.ui.show_help {
                (-1, -1)
            } else {
                (ctx.ui.mouse_x, ctx.ui.mouse_y)
            };
            let mut canvas = Canvas {
                hdc: mem_dc,
                font_reg: ctx.font_reg,
                font_bold: ctx.font_bold,
                font_big: ctx.font_big,
                mouse_x: render_mx,
                mouse_y: render_my,
                hits: Vec::with_capacity(96),
                hovers: Vec::with_capacity(96),
            };
            render_frame(&mut canvas, w, h, &snap, &mut ctx.ui);
            if ctx.ui.show_help {
                canvas.hits.clear();
                canvas.hovers.clear();
                canvas.mouse_x = ctx.ui.mouse_x;
                canvas.mouse_y = ctx.ui.mouse_y;
                draw_help_overlay(&mut canvas, w, h);
            } else if let Some(hid) = ctx.ui.hovered_id {
                if let Some(zone) = canvas.hovers.iter().find(|z| z.id == hid).cloned() {
                    draw_tooltip(&canvas, w, h, &zone, ctx.ui.mouse_x, ctx.ui.mouse_y);
                }
            }
            ctx.hits = canvas.hits;
            ctx.hovers = canvas.hovers;
            ctx.ui.hovered_hit = hit_index_at(&ctx.hits, ctx.ui.mouse_x, ctx.ui.mouse_y);
            drop(snap);

            BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
            SelectObject(mem_dc, old_bmp);
            DeleteObject(bmp);
            DeleteDC(mem_dc);
            EndPaint(hwnd, &ps);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn reset_host_view_state(ui: &mut UiState) {
    ui.group_filter = None;
    ui.search_query.clear();
    ui.search_active = false;
    ui.expanded_pids.clear();
    ui.proc_scroll = 0;
    ui.group_scroll = 0;
    ui.slurm_node_scroll = 0;
    ui.slurm_job_scroll = 0;
    ui.hovered_id = None;
}

fn apply_action(ctx: &mut AppContext, action: HitAction) {
    match action {
        HitAction::Tab(t) => ctx.ui.tab = t,
        HitAction::FocusLocal => {
            ctx.ui.tab = ViewTab::Local;
            ctx.ui.active_remote = None;
            reset_host_view_state(&mut ctx.ui);
            *ctx.focused_remote.lock().unwrap() = None;
        }
        HitAction::FocusRemote(alias) => {
            ctx.ui.tab = ViewTab::Local;
            let changed = ctx.ui.active_remote.as_deref() != Some(alias.as_str());
            ctx.ui.active_remote = Some(alias.clone());
            if changed {
                reset_host_view_state(&mut ctx.ui);
            }
            *ctx.focused_remote.lock().unwrap() = Some(alias.clone());
            ctx.ssh_mgr.probe_one_async(&alias);
        }
        HitAction::FocusJump(jump, node) => {
            let alias = ctx.ssh_mgr.ensure_jump_node(&jump, &node);
            ctx.ui.tab = ViewTab::Local;
            let changed = ctx.ui.active_remote.as_deref() != Some(alias.as_str());
            ctx.ui.active_remote = Some(alias.clone());
            if changed {
                reset_host_view_state(&mut ctx.ui);
            }
            *ctx.focused_remote.lock().unwrap() = Some(alias.clone());
            ctx.ssh_mgr.probe_one_async(&alias);
        }
        HitAction::Sort(s) => {
            ctx.ui.sort = s;
            ctx.ui.proc_scroll = 0;
        }
        HitAction::ProbeAll => {
            ctx.ssh_mgr.refresh_discovery();
            ctx.ssh_mgr.probe_all_async();
        }
        HitAction::ProbeOne(alias) => {
            ctx.ssh_mgr.probe_one_async(&alias);
        }
        HitAction::TogglePause => {
            ctx.ui.paused = !ctx.ui.paused;
            ctx.paused_flag.store(ctx.ui.paused, Ordering::Relaxed);
        }
        HitAction::OpenWeb => launch_web_companion(),
        HitAction::SelectGroup(name) => {
            if ctx.ui.group_filter.as_deref() == Some(name.as_str()) {
                ctx.ui.group_filter = None;
            } else {
                ctx.ui.group_filter = Some(name);
            }
            ctx.ui.proc_scroll = 0;
        }
        HitAction::ClearFilter => {
            ctx.ui.group_filter = None;
            ctx.ui.search_query.clear();
            ctx.ui.search_active = false;
            ctx.ui.proc_scroll = 0;
        }
        HitAction::ToggleHelp => {
            ctx.ui.show_help = !ctx.ui.show_help;
        }
        HitAction::StartSearch => {
            ctx.ui.show_help = false;
            ctx.ui.search_active = !ctx.ui.search_active;
        }
        HitAction::ToggleTreeNode(pid) => {
            if ctx.ui.expand_all {
                ctx.ui.expand_all = false;
                ctx.ui.expanded_pids.clear();
            } else if !ctx.ui.expanded_pids.remove(&pid) {
                ctx.ui.expanded_pids.insert(pid);
            }
        }
        HitAction::ToggleTreeMode => {
            ctx.ui.tree_mode = !ctx.ui.tree_mode;
            ctx.ui.proc_scroll = 0;
        }
        HitAction::ToggleExpandAll => {
            ctx.ui.expand_all = !ctx.ui.expand_all;
            if !ctx.ui.expand_all {
                ctx.ui.expanded_pids.clear();
            }
            ctx.ui.proc_scroll = 0;
        }
    }
}

fn launch_web_companion() {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    if let Ok(exe) = std::env::current_exe() {
        let _ = Command::new(exe)
            .arg("web")
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

fn make_mono_font(height: i32, weight: i32) -> Hfont {
    let face = to_wide("Consolas");
    unsafe {
        CreateFontW(
            -height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            FIXED_PITCH | FF_MODERN,
            face.as_ptr(),
        )
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn render_frame(c: &mut Canvas, w: i32, h: i32, snap: &DashboardSnapshot, ui: &mut UiState) {
    c.fill(0, 0, w, h, BG);

    // Top Header Bar (44px)
    c.fill(0, 0, w, 44, PANEL);
    c.hline(0, w, 44, BORDER);

    c.fill(14, 17, 10, 10, if ui.paused { WARN } else { OK });
    c.text(32, 27, "ncue", TEXT, c.font_bold);

    let active_remote_node: Option<&RemoteNodeSnapshot> = ui
        .active_remote
        .as_deref()
        .and_then(|alias| snap.nodes.iter().find(|n| n.alias == alias));

    let host_info = if let Some(rn) = active_remote_node {
        let slurm_tag = rn
            .slurm
            .as_ref()
            .map(|s| format!("  SLURM {}N {}R/{}PD", s.nodes.len(), s.running_jobs, s.pending_jobs))
            .unwrap_or_default();
        let via_tag = rn
            .jump_host
            .as_deref()
            .map(|j| format!(" via {j}"))
            .unwrap_or_default();
        format!(
            "[SSH: {}{}] {}  {}{}  rtt {}ms  up {}  load {:.2} {:.2} {:.2}",
            rn.alias,
            via_tag,
            if rn.hostname.is_empty() {
                &rn.target
            } else {
                &rn.hostname
            },
            rn.status,
            slurm_tag,
            rn.latency_ms,
            fmt_uptime(rn.uptime_sec),
            rn.load_1,
            rn.load_5,
            rn.load_15
        )
    } else {
        let l = &snap.local;
        format!("{} ({})  up {}", l.hostname, l.kernel, fmt_uptime(l.uptime_sec))
    };
    let rss_lbl = format!("ncue {:.2}M", snap.self_rss_kib as f64 / 1024.0);
    let rss_w = (rss_lbl.len() as i32) * 8 + 14;
    let mut rx = w - 12;

    rx -= 28;
    c.button(rx, 10, 28, 24, "?", ui.show_help, HitAction::ToggleHelp);
    rx -= 64;
    c.button(rx, 10, 58, 24, "WEB", false, HitAction::OpenWeb);
    rx -= 72;
    c.button(
        rx,
        10,
        66,
        24,
        if ui.paused { "RESUME" } else { "PAUSE" },
        ui.paused,
        HitAction::TogglePause,
    );
    rx -= 90;
    if let Some(rn) = active_remote_node {
        c.button(
            rx,
            10,
            84,
            24,
            "RE-PROBE",
            false,
            HitAction::ProbeOne(rn.alias.clone()),
        );
        if let Some(ref jump) = rn.jump_host {
            let back_lbl = format!("< {}", trunc_chars(jump, 10));
            let bw = (back_lbl.len() as i32) * 8 + 14;
            rx -= bw + 6;
            c.button(rx, 10, bw, 24, &back_lbl, false, HitAction::FocusRemote(jump.clone()));
        }
    } else {
        c.button(rx, 10, 84, 24, "PROBE SSH", false, HitAction::ProbeAll);
    }

    let online_cnt = snap.nodes.iter().filter(|n| n.status == "online").count();
    let ssh_lbl = format!("SSH {}/{}", online_cnt, snap.nodes.len());
    let ssh_w = (ssh_lbl.len() as i32) * 8 + 16;
    rx -= ssh_w + 10;
    c.button(
        rx,
        10,
        ssh_w,
        24,
        &ssh_lbl,
        ui.tab == ViewTab::Ssh,
        HitAction::Tab(ViewTab::Ssh),
    );
    rx -= 70;
    c.button(
        rx,
        10,
        64,
        24,
        "LOCAL",
        ui.tab == ViewTab::Local && active_remote_node.is_none(),
        HitAction::FocusLocal,
    );

    let pill_x = rx - rss_w - 10;
    let host_right_bound = if pill_x > 340 {
        c.fill(pill_x, 11, rss_w, 22, OK_BG);
        c.stroke(pill_x, 11, rss_w, 22, rgb(0x1e4d32));
        c.text(pill_x + 7, 26, &rss_lbl, rgb(0x86efac), c.font_reg);
        pill_x - 10
    } else {
        rx - 10
    };

    c.text_trunc(
        76,
        27,
        &host_info,
        (host_right_bound - 76).max(0),
        8,
        if active_remote_node.is_some() { ACCENT } else { MUTED },
        if active_remote_node.is_some() { c.font_bold } else { c.font_reg },
    );

    match ui.tab {
        ViewTab::Local => {
            if let Some(rn) = active_remote_node {
                let view = rn.as_local_view();
                render_host_dashboard(c, w, h, &view, &rn.gpus, &snap.nodes, Some(rn), ui);
            } else {
                render_host_dashboard(c, w, h, &snap.local, &snap.gpus, &snap.nodes, None, ui);
            }
        }
        ViewTab::Ssh => render_ssh_view(c, w, h, snap, ui),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_host_dashboard(
    c: &mut Canvas,
    w: i32,
    h: i32,
    l: &LocalSnapshot,
    gpus: &[GpuInfo],
    nodes: &[RemoteNodeSnapshot],
    remote_meta: Option<&RemoteNodeSnapshot>,
    ui: &mut UiState,
) {
    let pad = 12;
    let gap = 10;

    let kpi_y = 54;
    let kpi_h = 136;
    let inner_w = w - pad * 2 - gap * 2;
    let mem_w = (inner_w * 30) / 100;
    let cpu_w = (inner_w * 30) / 100;
    let gpu_w = inner_w - mem_w - cpu_w;

    // -- MEMORY Card --
    let remote_online = remote_meta.map(|r| r.status == "online").unwrap_or(true);
    let mx = pad;
    let mem_pct = if l.mem.total_kib > 0 {
        (l.mem.used_kib as f64 / l.mem.total_kib as f64) * 100.0
    } else {
        0.0
    };
    let avail_lbl = if remote_online {
        format!("avail {}", fmt_kib(l.mem.available_kib))
    } else {
        remote_meta.map(|r| r.status.clone()).unwrap_or_default()
    };
    c.panel(mx, kpi_y, mem_w, kpi_h, "MEMORY (RAM / COMMIT)", &avail_lbl);
    let (mem_big, mem_big_clr) = if remote_online {
        (format!("{mem_pct:4.1}%"), pct_color(mem_pct))
    } else {
        (
            "  --%".to_string(),
            remote_meta.map(|r| status_color(&r.status)).unwrap_or(WARN),
        )
    };
    c.text(mx + 12, kpi_y + 54, &mem_big, mem_big_clr, c.font_big);
    let abs_lbl = if remote_online {
        format!("{} / {}", fmt_kib(l.mem.used_kib), fmt_kib(l.mem.total_kib))
    } else {
        "-- / --".to_string()
    };
    c.text(
        mx + mem_w - (abs_lbl.len() as i32) * 8 - 12,
        kpi_y + 52,
        &abs_lbl,
        TEXT,
        c.font_bold,
    );

    let bar_w = mem_w - 24;
    c.fill(mx + 12, kpi_y + 66, bar_w, 12, TRACK);
    if remote_online {
        let used_px = ((mem_pct.clamp(0.0, 100.0) / 100.0) * bar_w as f64).round() as i32;
        let cache_pct = if l.mem.total_kib > 0 {
            ((l.mem.cached_kib + l.mem.buffers_kib) as f64 / l.mem.total_kib as f64) * 100.0
        } else {
            0.0
        };
        let cache_px = ((cache_pct.clamp(0.0, 100.0) / 100.0) * bar_w as f64)
            .round()
            .min((bar_w - used_px).max(0) as f64) as i32;
        c.fill(mx + 12, kpi_y + 66, used_px, 12, pct_color(mem_pct));
        if cache_px > 0 {
            c.fill(mx + 12 + used_px, kpi_y + 66, cache_px, 12, CACHED);
        }
    }

    let swap_lbl = format!(
        "Commit: {} / {}",
        fmt_kib(l.mem.swap_used_kib),
        fmt_kib(l.mem.swap_total_kib)
    );
    c.text(mx + 12, kpi_y + 98, &swap_lbl, MUTED, c.font_reg);
    if let Some(top) = l.command_groups.first() {
        let hog = format!(
            "Top cmd: {} ({}, x{})",
            top.name,
            fmt_kib(top.rss_kib),
            top.count
        );
        c.text_trunc(mx + 12, kpi_y + 118, &hog, mem_w - 24, 8, ACCENT, c.font_bold);
    }

    // -- CPU Card --
    let cx = mx + mem_w + gap;
    let core_cnt = remote_meta
        .map(|r| r.cpu_count as usize)
        .unwrap_or_else(|| l.cpu_cores_pct.len())
        .max(1);
    let cores_lbl = format!("{core_cnt} cores");
    c.panel(cx, kpi_y, cpu_w, kpi_h, "CPU (TOP)", &cores_lbl);
    let (cpu_big, cpu_big_clr) = if remote_online {
        (format!("{:4.1}%", l.cpu_total_pct), pct_color(l.cpu_total_pct))
    } else {
        (
            "  --%".to_string(),
            remote_meta.map(|r| status_color(&r.status)).unwrap_or(WARN),
        )
    };
    c.text(cx + 12, kpi_y + 54, &cpu_big, cpu_big_clr, c.font_big);
    let max_task_px = (cpu_w - 98).max(0);
    let task_lbl = if remote_online {
        let full = format!("{} tasks ({} run)", l.proc_total, l.proc_running);
        if (full.len() as i32) * 8 <= max_task_px {
            full
        } else {
            format!("{}t ({}r)", l.proc_total, l.proc_running)
        }
    } else {
        "waiting...".to_string()
    };
    let task_w = ((task_lbl.len() as i32) * 8).min(max_task_px);
    let task_x = (cx + cpu_w - task_w - 12).max(cx + 86);
    c.text_trunc(
        task_x,
        kpi_y + 52,
        &task_lbl,
        (cx + cpu_w - task_x - 12).max(0),
        8,
        MUTED,
        c.font_reg,
    );

    let chart_x = cx + 12;
    let chart_y = kpi_y + 66;
    let chart_w = cpu_w - 24;
    let chart_h = 54;
    c.fill(chart_x, chart_y, chart_w, chart_h, BG);
    c.stroke(chart_x, chart_y, chart_w, chart_h, rgb(0x1b2432));
    if !l.cpu_cores_pct.is_empty() {
        let n_cores = l.cpu_cores_pct.len().max(1);
        let slot = ((chart_w - 4) / n_cores as i32).max(3);
        let bw = (slot - 2).max(2);
        let mut drawn = 0usize;
        for (i, &pct) in l.cpu_cores_pct.iter().enumerate() {
            let bx = chart_x + 2 + (i as i32) * slot;
            if bx + bw > chart_x + chart_w - 2 {
                break;
            }
            let bh =
                (((pct.clamp(0.0, 100.0) / 100.0) * (chart_h - 6) as f64).round() as i32).max(2);
            c.fill(bx, chart_y + chart_h - 3 - bh, bw, bh, pct_color(pct));
            drawn += 1;
        }
        if drawn < l.cpu_cores_pct.len() {
            let rem = l.cpu_cores_pct.len() - drawn;
            let badge = format!("+{rem}");
            let badge_w = (badge.len() as i32) * 8 + 8;
            let bx = chart_x + chart_w - badge_w - 3;
            let by = chart_y + 3;
            c.fill(bx, by, badge_w, 16, rgb(0x0d1520));
            c.stroke(bx, by, badge_w, 16, BORDER);
            c.text(bx + 4, by + 13, &badge, ACCENT, c.font_bold);
        }
    } else if remote_online {
        c.bar(chart_x + 8, chart_y + 14, chart_w - 16, 12, l.cpu_total_pct, pct_color(l.cpu_total_pct));
        c.text_trunc(
            chart_x + 8,
            chart_y + 42,
            &format!("Remote host total ({core_cnt} vCPU)"),
            chart_w - 16,
            8,
            MUTED,
            c.font_reg,
        );
    } else {
        c.text_trunc(
            chart_x + 8,
            chart_y + 32,
            "No live telemetry (host offline/probing)",
            chart_w - 16,
            8,
            MUTED,
            c.font_reg,
        );
    }

    // -- GPU Card --
    let gx = cx + cpu_w + gap;
    let gpu_hdr = if gpus.is_empty() {
        "none".to_string()
    } else {
        let used: u64 = gpus.iter().map(|g| g.mem_used_mib).sum();
        let tot: u64 = gpus.iter().map(|g| g.mem_total_mib).sum();
        let extra = if gpus.len() > 8 {
            format!(" (+{})", gpus.len() - 8)
        } else {
            String::new()
        };
        format!("{} GPU{} | {}/{}", gpus.len(), extra, fmt_mib(used), fmt_mib(tot))
    };
    let gpu_title = if remote_meta.and_then(|rn| rn.slurm.as_ref()).is_some() && !gpus.is_empty() {
        "SLURM GPU (LIVE)"
    } else {
        "GPU (GPUSTAT)"
    };
    c.panel(gx, kpi_y, gpu_w, kpi_h, gpu_title, &gpu_hdr);
    if gpus.is_empty() {
        if let Some(rn) = remote_meta {
            if rn.status != "online" {
                c.text_trunc(
                    gx + 12,
                    kpi_y + 58,
                    &format!("Host is {}", rn.status),
                    gpu_w - 24,
                    8,
                    status_color(&rn.status),
                    c.font_reg,
                );
            } else {
                c.text(gx + 12, kpi_y + 58, "No GPU reported on remote host", MUTED, c.font_reg);
            }
        } else {
            c.text(gx + 12, kpi_y + 58, "No GPU detected", MUTED, c.font_reg);
        }
    } else if gpus.len() <= 2 {
        let compact_two = gpus.len() == 2;
        let mut gy = kpi_y + 37;
        for g in gpus {
            let vram_pct = if g.mem_total_mib > 0 {
                (g.mem_used_mib as f64 / g.mem_total_mib as f64) * 100.0
            } else {
                0.0
            };
            let right = if g.temp_c > 0 || g.power_limit_w > 0.0 {
                format!("{}% {}C {:.0}/{:.0}W", g.util_pct, g.temp_c, g.power_w, g.power_limit_w)
            } else {
                format!("VRAM {:.0}%", vram_pct)
            };
            let rw = (right.len() as i32) * 8;
            let title = format!("GPU{} {}", g.index, g.name);
            c.text_trunc(gx + 12, gy, &title, (gpu_w - rw - 28).max(32), 8, TEXT, c.font_bold);
            c.text(gx + gpu_w - rw - 12, gy, &right, GPU_TEXT, c.font_bold);

            c.bar(gx + 12, gy + 5, gpu_w - 24, if compact_two { 7 } else { 10 }, vram_pct, GPU_CLR);
            let vram_lbl = format!(
                "VRAM {}/{} MiB ({:.0}%){}",
                g.mem_used_mib,
                g.mem_total_mib,
                vram_pct,
                g.fan_pct.map(|f| format!("  FAN {f}%")).unwrap_or_default()
            );
            c.text_trunc(gx + 12, gy + if compact_two { 24 } else { 31 }, &vram_lbl, gpu_w - 24, 8, MUTED, c.font_reg);

            if !g.processes.is_empty() {
                let mut plist = String::new();
                for p in g.processes.iter().take(4) {
                    if !plist.is_empty() {
                        plist.push_str("  ");
                    }
                    plist.push_str(&format!("{}:{}({}M)", p.pid, p.comm, p.mem_mib));
                }
                c.text_trunc(gx + 12, gy + if compact_two { 38 } else { 48 }, &plist, gpu_w - 24, 8, GPU_TEXT, c.font_reg);
            }
            gy += if compact_two { 46 } else { 58 };
        }
    } else {
        let cols = 2;
        let cell_w = (gpu_w - 30) / cols;
        let cell_h = 24;
        for (i, g) in gpus.iter().take(8).enumerate() {
            let col = (i as i32) % cols;
            let row = (i as i32) / cols;
            let cx0 = gx + 10 + col * (cell_w + 8);
            let cy0 = kpi_y + 30 + row * (cell_h + 2);
            let vp = if g.mem_total_mib > 0 {
                (g.mem_used_mib as f64 / g.mem_total_mib as f64) * 100.0
            } else {
                0.0
            };
            let lbl = format!(
                "G{} {:>2}% {}/{} {}C",
                g.index,
                g.util_pct,
                fmt_mib(g.mem_used_mib),
                fmt_mib(g.mem_total_mib),
                g.temp_c
            );
            c.text_trunc(
                cx0,
                cy0 + 11,
                &lbl,
                cell_w,
                8,
                if vp >= 50.0 { GPU_TEXT } else { TEXT },
                c.font_reg,
            );
            c.bar(cx0, cy0 + 15, cell_w, 5, vp, if vp >= 85.0 { HOT } else { GPU_CLR });
        }
    }

    // 1.4) Optional Status / Error Banner for offline or probing remote nodes
    let footer_h = 46;
    let mut next_y = kpi_y + kpi_h + gap;
    if let Some(rn) = remote_meta {
        if rn.status != "online" {
            let bh = 28;
            let (bg_c, brd_c, txt_c, msg) = if rn.status == "probing" {
                (
                    ACCENT_BG,
                    ACCENT,
                    TEXT,
                    format!("Probing SSH host `{}`... (auto-refreshing)", rn.alias),
                )
            } else {
                (
                    rgb(0x2c1215),
                    HOT,
                    rgb(0xfecaca),
                    format!(
                        "SSH offline ({}) : {}  |  Check ssh key / BatchMode=yes or press RE-PROBE",
                        rn.alias,
                        rn.error.as_deref().unwrap_or("unreachable")
                    ),
                )
            };
            c.fill(pad, next_y, w - pad * 2, bh, bg_c);
            c.stroke(pad, next_y, w - pad * 2, bh, brd_c);
            c.text_trunc(pad + 12, next_y + 18, &msg, w - pad * 2 - 24, 8, txt_c, c.font_bold);
            next_y += bh + gap;
        }
    }

    // 1.5) Optional Slurm Cluster Section
    ui.slurm_node_rect = ScrollRect::default();
    ui.slurm_job_rect = ScrollRect::default();
    let split_y = if let Some((rn, slurm)) =
        remote_meta.and_then(|rn| rn.slurm.as_ref().map(|s| (rn, s)))
    {
        let avail_for_slurm = h - next_y - footer_h - pad - gap * 2 - 140;
        if avail_for_slurm >= 88 {
            let slurm_h = (h / 4).clamp(96, 194).min(avail_for_slurm);
            render_slurm_band(c, pad, next_y, w - pad * 2, slurm_h, gap, &rn.alias, slurm, ui);
            next_y + slurm_h + gap
        } else {
            next_y
        }
    } else {
        next_y
    };

    // 2) Main Split Area
    let split_h = (h - split_y - footer_h - pad - gap).max(110);
    let left_w = ((w - pad * 2 - gap) * 35) / 100;
    let right_w = w - pad * 2 - gap - left_w;

    // -- Left Panel: TOP MEMORY (HOST | GPU) --
    let lx = pad;
    ui.group_rect = ScrollRect { x: lx, y: split_y, w: left_w, h: split_h };
    let grp_hint = match &ui.group_filter {
        Some(f) => format!("filter: {f} [click]"),
        None => "C=Comp G=Gfx | click".to_string(),
    };
    c.panel(lx, split_y, left_w, split_h, "TOP MEMORY (HOST | GPU)", &grp_hint);

    let max_host_kib = l
        .command_groups
        .iter()
        .map(|g| g.rss_kib)
        .max()
        .unwrap_or(1)
        .max(1);
    let max_gpu_mib = l
        .command_groups
        .iter()
        .map(|g| g.gpu_mem_mib)
        .max()
        .unwrap_or(1)
        .max(1);
    let row_h = 38;
    let max_grp_rows = ((split_h - 36) / row_h).max(1) as usize;
    let max_grp_scroll = l.command_groups.len().saturating_sub(max_grp_rows);
    if ui.group_scroll > max_grp_scroll {
        ui.group_scroll = max_grp_scroll;
    }
    let mut ry = split_y + 30;
    for g in l.command_groups.iter().skip(ui.group_scroll).take(max_grp_rows) {
        let is_sel = ui.group_filter.as_deref() == Some(g.name.as_str());
        let g_hov_id = 0x1000_0000_u64 | (g.top_pid as u64);
        let is_hov = ui.hovered_id == Some(g_hov_id);
        c.fill(lx + 8, ry, left_w - 20, row_h - 4, if is_sel || is_hov { ACCENT_BG } else { BG });
        c.stroke(
            lx + 8,
            ry,
            left_w - 20,
            row_h - 4,
            if is_sel || is_hov { ACCENT } else { rgb(0x1b2432) },
        );

        let name_lbl = format!("{} (x{})", g.name, g.count);
        let gpu_part = if g.gpu_mem_mib > 0 {
            let kind = if g.gpu_kind.is_empty() {
                String::new()
            } else if g.gpu_devs.is_empty() {
                format!(" [{}]", g.gpu_kind)
            } else {
                format!(" [{} {}]", g.gpu_kind, g.gpu_devs)
            };
            format!("{} {}", fmt_mib(g.gpu_mem_mib), kind)
                .trim_end()
                .to_string()
        } else {
            "-".to_string()
        };
        let right_lbl = format!("H:{} | G:{gpu_part}", fmt_kib(g.rss_kib));
        let max_right_w = (left_w - 118).max(24);
        let rw = ((right_lbl.len() as i32) * 8).min(max_right_w);
        let name_max_w = (left_w - rw - 38).max(80);
        c.text_trunc(lx + 14, ry + 15, &name_lbl, name_max_w, 8, TEXT, c.font_bold);
        c.text_trunc(
            lx + left_w - rw - 16,
            ry + 15,
            &right_lbl,
            rw,
            8,
            if g.gpu_mem_mib > 0 { GPU_TEXT } else { ACCENT },
            c.font_reg,
        );

        let bx = lx + 14;
        let bw = left_w - 30;
        let half = (bw - 6) / 2;
        let by = ry + 23;
        let host_pct = (g.rss_kib as f64 / max_host_kib as f64) * 100.0;
        let gpu_pct = if g.gpu_mem_mib > 0 {
            (g.gpu_mem_mib as f64 / max_gpu_mib as f64) * 100.0
        } else {
            0.0
        };
        c.bar(bx, by, half, 5, host_pct, if is_sel { OK } else { ACCENT });
        c.fill(bx + half + 2, by - 1, 2, 7, BORDER);
        c.bar(bx + half + 6, by, half, 5, gpu_pct, GPU_CLR);

        c.hits.push(HitRect {
            x: lx + 8,
            y: ry,
            w: left_w - 20,
            h: row_h - 4,
            action: HitAction::SelectGroup(g.name.clone()),
        });
        c.hovers.push(HoverZone {
            id: 0x1000_0000_u64 | (g.top_pid as u64),
            x: lx + 8,
            y: ry,
            w: left_w - 20,
            h: row_h - 4,
            title: format!("{} (x{}, top PID {})", g.name, g.count, g.top_pid),
            stats: format!(
                "HOST {} ({:.1}%) | GPU {} | CPU {:.1}%",
                fmt_kib(g.rss_kib),
                g.mem_pct,
                gpu_part,
                g.cpu_pct
            ),
            cwd: g.sample_cwd.clone(),
            cmdline: g.sample_cmd.clone(),
        });
        ry += row_h;
    }
    c.scrollbar(lx + left_w - 8, split_y + 30, split_h - 36, ui.group_scroll, max_grp_rows, l.command_groups.len());

    // -- Right Panel: PROCESS TREE or FLAT --
    let rx = lx + left_w + gap;
    let right_title = if ui.search_active {
        format!("SEARCH: /{}|", ui.search_query)
    } else if !ui.search_query.is_empty() {
        format!("FILTER: /{}", ui.search_query)
    } else if ui.tree_mode {
        "PROCESS TREE ([+] expand)".to_string()
    } else {
        "PROCESSES (FLAT)".to_string()
    };
    c.panel(rx, split_y, right_w, split_h, "", "");

    let mut bx = rx + right_w - 10;
    for (s, lbl) in [
        (SortBy::Pid, "PID"),
        (SortBy::Gpu, "GPU"),
        (SortBy::Cpu, "CPU"),
        (SortBy::Mem, "MEM"),
    ] {
        bx -= 44;
        c.button(bx, split_y + 5, 40, 20, lbl, ui.sort == s, HitAction::Sort(s));
    }
    bx -= 54;
    c.button(
        bx,
        split_y + 5,
        48,
        20,
        if ui.tree_mode { "TREE" } else { "FLAT" },
        ui.tree_mode,
        HitAction::ToggleTreeMode,
    );
    if ui.tree_mode {
        bx -= 54;
        c.button(
            bx,
            split_y + 5,
            50,
            20,
            if ui.expand_all { "-ALL" } else { "+ALL" },
            ui.expand_all,
            HitAction::ToggleExpandAll,
        );
    }
    bx -= 34;
    c.button(bx, split_y + 5, 28, 20, "/", ui.search_active || !ui.search_query.is_empty(), HitAction::StartSearch);
    if ui.group_filter.is_some() || !ui.search_query.is_empty() {
        bx -= 58;
        c.button(bx, split_y + 5, 54, 20, "CLEAR", false, HitAction::ClearFilter);
    }
    c.text_trunc(
        rx + 12,
        split_y + 20,
        &right_title,
        (bx - (rx + 18)).max(0),
        8,
        if ui.search_active || !ui.search_query.is_empty() { ACCENT } else { MUTED },
        c.font_bold,
    );

    let hdr_y = split_y + 44;
    let p_row_h = 21;
    let visible_rows = ((split_h - 60) / p_row_h).max(1) as usize;

    if ui.tree_mode {
        let tsort = match ui.sort {
            SortBy::Mem => TreeSort::Mem,
            SortBy::Cpu => TreeSort::Cpu,
            SortBy::Gpu => TreeSort::Gpu,
            SortBy::Pid => TreeSort::Pid,
        };
        let tree_rows = build_process_tree_filtered(
            &l.processes,
            tsort,
            &ui.expanded_pids,
            ui.expand_all,
            ui.group_filter.as_deref(),
            &ui.search_query,
        );
        c.text_trunc(
            rx + 12,
            hdr_y,
            "    PID USER       HOST   GPU(TYPE)   CPU% TREE (hover: cwd & cmd | / search)",
            right_w - 24,
            8,
            MUTED,
            c.font_bold,
        );
        c.hline(rx + 8, rx + right_w - 8, hdr_y + 6, BORDER);

        let max_scroll = tree_rows.len().saturating_sub(visible_rows);
        if ui.proc_scroll > max_scroll {
            ui.proc_scroll = max_scroll;
        }
        c.scrollbar(rx + right_w - 8, hdr_y + 10, split_h - 60, ui.proc_scroll, visible_rows, tree_rows.len());

        let mut py = hdr_y + 22;
        for (idx, row) in tree_rows
            .iter()
            .skip(ui.proc_scroll)
            .take(visible_rows)
            .enumerate()
        {
            let p = row.proc;
            let hover_id = 0x2000_0000_u64 | (p.pid as u64);
            let is_hovered = ui.hovered_id == Some(hover_id);
            if is_hovered || idx % 2 == 1 {
                c.fill(
                    rx + 8,
                    py - 14,
                    right_w - 16,
                    p_row_h,
                    if is_hovered { ACCENT_BG } else { rgb(0x0f151d) },
                );
            }

            let gpu_s = if row.display_gpu_mib > 0 {
                let tag = if row.display_gpu_kind.is_empty() {
                    fmt_mib(row.display_gpu_mib)
                } else {
                    format!("{} {}", fmt_mib(row.display_gpu_mib), row.display_gpu_kind)
                };
                format!("{:>10}", tag)
            } else {
                "         -".to_string()
            };
            let prefix = format!(
                "{:>7} {:<8} {:>6} {} {:>5.1}% ",
                p.pid,
                trunc_chars(&p.user, 8),
                fmt_kib(row.display_rss_kib),
                gpu_s,
                row.display_cpu_pct,
            );
            let mem_pct_tree = if l.mem.total_kib > 0 {
                (row.display_rss_kib as f64 / l.mem.total_kib as f64) * 100.0
            } else {
                0.0
            };
            let row_clr = if mem_pct_tree >= 15.0 || row.display_cpu_pct >= 80.0 {
                rgb(0xfca5a5)
            } else if mem_pct_tree >= 5.0 || row.display_cpu_pct >= 25.0 {
                rgb(0xfcd34d)
            } else if row.display_gpu_mib > 0 {
                GPU_TEXT
            } else {
                TEXT
            };
            c.text(rx + 12, py, &prefix, row_clr, c.font_reg);

            let tree_x = rx + 12 + (prefix.len() as i32) * 8;
            let glyph = if row.has_children {
                if row.is_expanded { "[-] " } else { "[+] " }
            } else {
                " .  "
            };
            let count_tag = if row.has_children && !row.is_expanded {
                format!(" (+{})", row.descendants)
            } else {
                String::new()
            };
            let tree_label = format!("{}{}{}{}", row.prefix, glyph, p.comm, count_tag);
            let name_clr = if row.has_children {
                ACCENT
            } else if row.matches_filter {
                TEXT
            } else {
                MUTED
            };
            c.text_trunc(
                tree_x,
                py,
                &tree_label,
                rx + right_w - tree_x - 10,
                8,
                name_clr,
                if row.has_children { c.font_bold } else { c.font_reg },
            );

            if row.has_children {
                c.hits.push(HitRect {
                    x: rx + 8,
                    y: py - 14,
                    w: right_w - 16,
                    h: p_row_h,
                    action: HitAction::ToggleTreeNode(p.pid),
                });
            }
            let gpu_tip = if p.gpu_mem_mib > 0 {
                format!("{} [{} {}]", fmt_mib(p.gpu_mem_mib), p.gpu_kind, p.gpu_devs)
            } else if row.display_gpu_mib > 0 {
                format!("subtree {} [{}]", fmt_mib(row.display_gpu_mib), row.display_gpu_kind)
            } else {
                "-".to_string()
            };
            c.hovers.push(HoverZone {
                id: hover_id,
                x: rx + 8,
                y: py - 14,
                w: right_w - 16,
                h: p_row_h,
                title: format!(
                    "PID {} (PPID {}) | {} | user: {}{}",
                    p.pid,
                    p.ppid,
                    p.comm,
                    p.user,
                    if row.descendants > 0 {
                        format!(" | +{} children", row.descendants)
                    } else {
                        String::new()
                    }
                ),
                stats: format!(
                    "HOST {} (tree {}) | GPU {} | CPU {:.1}% | THR {}",
                    fmt_kib(p.rss_kib),
                    fmt_kib(row.display_rss_kib),
                    gpu_tip.trim(),
                    p.cpu_pct,
                    p.threads
                ),
                cwd: p.cwd.clone(),
                cmdline: p.cmdline.clone(),
            });
            py += p_row_h;
        }
    } else {
        let q_lower = ui.search_query.trim().to_ascii_lowercase();
        let mut procs: Vec<_> = l
            .processes
            .iter()
            .filter(|p| {
                ui.group_filter
                    .as_deref()
                    .map(|f| p.comm == f)
                    .unwrap_or(true)
                    && process_matches_query(p, &q_lower)
            })
            .collect();
        match ui.sort {
            SortBy::Mem => procs.sort_by(|a, b| {
                let ta = a.rss_kib.saturating_add(a.gpu_mem_mib.saturating_mul(1024));
                let tb = b.rss_kib.saturating_add(b.gpu_mem_mib.saturating_mul(1024));
                tb.cmp(&ta)
            }),
            SortBy::Cpu => procs.sort_by(|a, b| {
                b.cpu_pct
                    .total_cmp(&a.cpu_pct)
                    .then_with(|| b.rss_kib.cmp(&a.rss_kib))
            }),
            SortBy::Gpu => procs.sort_by(|a, b| {
                b.gpu_mem_mib
                    .cmp(&a.gpu_mem_mib)
                    .then_with(|| b.rss_kib.cmp(&a.rss_kib))
            }),
            SortBy::Pid => procs.sort_by_key(|p| p.pid),
        }

        c.text_trunc(
            rx + 12,
            hdr_y,
            "    PID USER       HOST   MEM%  SWAP   CPU%   GPU(TYPE) THR COMMAND",
            right_w - 24,
            8,
            MUTED,
            c.font_bold,
        );
        c.hline(rx + 8, rx + right_w - 8, hdr_y + 6, BORDER);

        let max_scroll = procs.len().saturating_sub(visible_rows);
        if ui.proc_scroll > max_scroll {
            ui.proc_scroll = max_scroll;
        }
        c.scrollbar(rx + right_w - 8, hdr_y + 10, split_h - 60, ui.proc_scroll, visible_rows, procs.len());

        let mut py = hdr_y + 22;
        for (idx, p) in procs.iter().skip(ui.proc_scroll).take(visible_rows).enumerate() {
            let hover_id = 0x2000_0000_u64 | (p.pid as u64);
            let is_hovered = ui.hovered_id == Some(hover_id);
            if is_hovered || idx % 2 == 1 {
                c.fill(
                    rx + 8,
                    py - 14,
                    right_w - 16,
                    p_row_h,
                    if is_hovered { ACCENT_BG } else { rgb(0x0f151d) },
                );
            }
            let gpu_s = if p.gpu_mem_mib > 0 {
                let tag = if p.gpu_kind.is_empty() {
                    fmt_mib(p.gpu_mem_mib)
                } else {
                    format!("{} {}", fmt_mib(p.gpu_mem_mib), p.gpu_kind)
                };
                format!("{:>10}", tag)
            } else {
                "         -".to_string()
            };
            let swap_s = if p.swap_kib > 0 {
                format!("{:>5}", fmt_kib(p.swap_kib))
            } else {
                "    -".to_string()
            };
            let prefix = format!(
                "{:>7} {:<8} {:>6} {:>5.1}% {} {:>5.1}% {} {:>3} ",
                p.pid,
                trunc_chars(&p.user, 8),
                fmt_kib(p.rss_kib),
                p.mem_pct,
                swap_s,
                p.cpu_pct,
                gpu_s,
                p.threads.min(999)
            );
            let row_clr = if p.mem_pct >= 15.0 || p.cpu_pct >= 80.0 {
                rgb(0xfca5a5)
            } else if p.mem_pct >= 5.0 || p.cpu_pct >= 25.0 {
                rgb(0xfcd34d)
            } else if p.gpu_mem_mib > 0 {
                GPU_TEXT
            } else {
                TEXT
            };
            c.text_trunc(rx + 12, py, &prefix, right_w - 24, 8, row_clr, c.font_reg);
            let cmd_x = rx + 12 + (prefix.len() as i32) * 8;
            c.text_trunc(cmd_x, py, &p.cmdline, rx + right_w - cmd_x - 10, 8, MUTED, c.font_reg);

            c.hovers.push(HoverZone {
                id: hover_id,
                x: rx + 8,
                y: py - 14,
                w: right_w - 16,
                h: p_row_h,
                title: format!("PID {} (PPID {}) | {} | user: {}", p.pid, p.ppid, p.comm, p.user),
                stats: format!(
                    "HOST {} ({:.1}%) | GPU {} | CPU {:.1}% | THR {}",
                    fmt_kib(p.rss_kib),
                    p.mem_pct,
                    if p.gpu_mem_mib > 0 {
                        format!("{} {}", fmt_mib(p.gpu_mem_mib), p.gpu_kind)
                    } else {
                        "-".into()
                    },
                    p.cpu_pct,
                    p.threads
                ),
                cwd: p.cwd.clone(),
                cmdline: p.cmdline.clone(),
            });
            py += p_row_h;
        }
    }

    // 3) Bottom Node Switcher Bar
    let fy = h - footer_h - pad;
    c.fill(pad, fy, w - pad * 2, footer_h, PANEL);
    c.stroke(pad, fy, w - pad * 2, footer_h, BORDER);
    c.text(pad + 12, fy + 28, "NODES:", MUTED, c.font_bold);

    let mut nx = pad + 72;
    let is_local_active = ui.active_remote.is_none();
    let local_pill_w = 68;
    let local_hov = c.is_hovered(nx, fy + 9, local_pill_w, 28);
    c.fill(
        nx,
        fy + 9,
        local_pill_w,
        28,
        if is_local_active {
            ACCENT_BG
        } else if local_hov {
            rgb(0x1f2b3c)
        } else {
            PANEL2
        },
    );
    c.stroke(
        nx,
        fy + 9,
        local_pill_w,
        28,
        if is_local_active || local_hov {
            ACCENT
        } else {
            BORDER
        },
    );
    c.fill(nx + 8, fy + 19, 8, 8, OK);
    c.text(nx + 20, fy + 27, "LOCAL", TEXT, c.font_bold);
    c.hits.push(HitRect {
        x: nx,
        y: fy + 9,
        w: local_pill_w,
        h: 28,
        action: HitAction::FocusLocal,
    });
    nx += local_pill_w + 8;

    if nodes.is_empty() {
        c.text_trunc(
            nx,
            fy + 28,
            "No SSH hosts - add ~/.ssh/config or run `ncue --nodes user@host`",
            w - pad - nx - 12,
            8,
            MUTED,
            c.font_reg,
        );
    } else {
        let mut shown = 0usize;
        for (idx, n) in nodes.iter().enumerate() {
            let dot_clr = status_color(&n.status);
            let is_sel = ui.active_remote.as_deref() == Some(n.alias.as_str());
            let txt = if n.status == "online" {
                let g = n.gpus.iter().map(|g| g.mem_used_mib).sum::<u64>();
                if let Some(ref sl) = n.slurm {
                    if g > 0 {
                        format!("{} SLURM({}N) G:{}", n.alias, sl.nodes.len(), fmt_mib(g))
                    } else {
                        format!("{} SLURM({}N {}R)", n.alias, sl.nodes.len(), sl.running_jobs)
                    }
                } else if g > 0 {
                    format!("{} C:{:.0}% G:{}", n.alias, n.cpu_pct, fmt_mib(g))
                } else {
                    format!("{} C:{:.0}% M:{}", n.alias, n.cpu_pct, fmt_kib(n.mem_used_kib))
                }
            } else if n.active_sessions > 0 {
                format!("{} [SSHx{}] {}", n.alias, n.active_sessions, n.status)
            } else {
                format!("{} ({})", n.alias, n.status)
            };
            let pw = (txt.len() as i32) * 8 + 26;
            let remaining_after = nodes.len().saturating_sub(idx + 1);
            let reserve = if remaining_after > 0 { 88 } else { 12 };
            if nx + pw > w - pad - reserve {
                break;
            }
            let is_hov = c.is_hovered(nx, fy + 9, pw, 28);
            c.fill(
                nx,
                fy + 9,
                pw,
                28,
                if is_sel {
                    ACCENT_BG
                } else if is_hov {
                    rgb(0x1f2b3c)
                } else {
                    PANEL2
                },
            );
            c.stroke(
                nx,
                fy + 9,
                pw,
                28,
                if is_sel || is_hov {
                    ACCENT
                } else if n.active_sessions > 0 {
                    OK
                } else {
                    BORDER
                },
            );
            c.fill(nx + 8, fy + 19, 8, 8, dot_clr);
            c.text(
                nx + 20,
                fy + 27,
                &txt,
                TEXT,
                if is_sel { c.font_bold } else { c.font_reg },
            );
            c.hits.push(HitRect {
                x: nx,
                y: fy + 9,
                w: pw,
                h: 28,
                action: HitAction::FocusRemote(n.alias.clone()),
            });
            nx += pw + 8;
            shown += 1;
        }
        if shown < nodes.len() {
            let more_lbl = format!("+{} SSH", nodes.len() - shown);
            let mw = (more_lbl.len() as i32) * 8 + 16;
            let mx_pos = (w - pad - mw - 10).max(nx);
            c.button(mx_pos, fy + 10, mw, 26, &more_lbl, false, HitAction::Tab(ViewTab::Ssh));
        }
    }
}

fn slurm_state_color(st: &str) -> ColorRef {
    let up = st.to_ascii_uppercase();
    if up.contains("DOWN") || up.contains("DRAIN") || up.contains("FAIL") || up.contains("NOT_RESP") {
        HOT
    } else if up.contains("MIX") || up.contains("RESV") || up.contains("MAINT") {
        WARN
    } else if up.contains("ALLOC") {
        GPU_TEXT
    } else {
        OK
    }
}

#[allow(clippy::too_many_arguments)]
fn render_slurm_band(
    c: &mut Canvas,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    gap: i32,
    head_alias: &str,
    slurm: &SlurmClusterInfo,
    ui: &mut UiState,
) {
    let left_w = ((w - gap) * 52) / 100;
    let right_w = w - gap - left_w;
    ui.slurm_node_rect = ScrollRect { x, y, w: left_w, h };
    ui.slurm_job_rect = ScrollRect { x: x + left_w + gap, y, w: right_w, h };

    let sum_lbl = format!(
        "CPU {}/{} | MEM {:.0}/{:.0}G | GPU {}/{}",
        slurm.alloc_cpus,
        slurm.total_cpus,
        slurm.alloc_mem_mib as f64 / 1024.0,
        slurm.total_mem_mib as f64 / 1024.0,
        slurm.used_gpus,
        slurm.total_gpus,
    );
    c.panel(x, y, left_w, h, "SLURM NODES (click -> ProxyJump)", &sum_lbl);
    let compact_slurm = left_w < 430;
    c.text_trunc(
        x + 12,
        y + 39,
        if compact_slurm {
            "NODE     PART    STATE   CPU    MEM       GPU"
        } else {
            "NODE      PART      STATE     CPU       MEM           GPU"
        },
        left_w - 24,
        8,
        MUTED,
        c.font_bold,
    );
    c.hline(x + 8, x + left_w - 8, y + 44, BORDER);

    let row_h = 22;
    let max_nodes = ((h - 54) / row_h).max(1) as usize;
    let max_n_scroll = slurm.nodes.len().saturating_sub(max_nodes);
    if ui.slurm_node_scroll > max_n_scroll {
        ui.slurm_node_scroll = max_n_scroll;
    }
    c.scrollbar(x + left_w - 8, y + 48, h - 54, ui.slurm_node_scroll, max_nodes, slurm.nodes.len());
    let mut ny = y + 48;
    for (idx, sn) in slurm.nodes.iter().skip(ui.slurm_node_scroll).take(max_nodes).enumerate() {
        let hover_id = 0x3000_0000_u64 | (idx as u64);
        let is_hov = ui.hovered_id == Some(hover_id);
        if is_hov || idx % 2 == 1 {
            c.fill(
                x + 8,
                ny,
                left_w - 16,
                row_h,
                if is_hov { ACCENT_BG } else { rgb(0x0f151d) },
            );
        }

        let st_clr = slurm_state_color(&sn.state);
        c.fill(x + 12, ny + 7, 7, 7, st_clr);

        let cpu_pct = if sn.cpu_total > 0 {
            (sn.cpu_alloc as f64 / sn.cpu_total as f64) * 100.0
        } else {
            0.0
        };
        let cpu_s = format!("{:>2}/{:<3}", sn.cpu_alloc, sn.cpu_total);
        let mem_pct = if sn.mem_total_mib > 0 {
            (sn.mem_alloc_mib as f64 / sn.mem_total_mib as f64) * 100.0
        } else {
            0.0
        };
        let mem_s = format!(
            "{:.0}/{:.0}G",
            sn.mem_alloc_mib as f64 / 1024.0,
            sn.mem_total_mib as f64 / 1024.0
        );
        let mem_x = if compact_slurm {
            c.text(x + 24, ny + 15, &trunc_chars(&sn.name, 7), TEXT, c.font_bold);
            c.text(x + 84, ny + 15, &trunc_chars(&sn.partitions, 7), MUTED, c.font_reg);
            c.text(x + 144, ny + 15, &trunc_chars(&sn.state, 7), st_clr, c.font_bold);
            c.text(x + 204, ny + 15, &cpu_s, pct_color(cpu_pct), c.font_reg);
            x + 256
        } else {
            c.text(x + 24, ny + 15, &trunc_chars(&sn.name, 8), TEXT, c.font_bold);
            c.text(x + 92, ny + 15, &trunc_chars(&sn.partitions, 8), MUTED, c.font_reg);
            c.text(x + 168, ny + 15, &trunc_chars(&sn.state, 8), st_clr, c.font_bold);
            c.text(x + 240, ny + 15, &cpu_s, pct_color(cpu_pct), c.font_reg);
            if left_w >= 540 {
                c.bar(x + 292, ny + 8, 34, 6, cpu_pct, pct_color(cpu_pct));
                x + 334
            } else {
                x + 300
            }
        };

        let gpu_x = (mem_x + 82).min(x + left_w - 48);
        let mem_max_px = (gpu_x - mem_x - 6).max(16);
        c.text_trunc(mem_x, ny + 15, &mem_s, mem_max_px, 8, pct_color(mem_pct), c.font_reg);

        let gpu_s = if sn.gpu_total > 0 {
            format!("{}/{}", sn.gpu_used, sn.gpu_total)
        } else {
            "-".to_string()
        };
        c.text_trunc(
            gpu_x,
            ny + 15,
            &gpu_s,
            (x + left_w - gpu_x - 12).max(16),
            8,
            if sn.gpu_used > 0 { GPU_TEXT } else { MUTED },
            c.font_bold,
        );
        let gpu_px = (gpu_s.len() as i32) * 8;
        if sn.ssh_ok && gpu_x + gpu_px + 44 < x + left_w - 12 {
            c.text(gpu_x + gpu_px + 6, ny + 15, "[SSH]", OK, c.font_bold);
        }

        c.hits.push(HitRect {
            x: x + 8,
            y: ny,
            w: left_w - 16,
            h: row_h,
            action: HitAction::FocusJump(head_alias.to_string(), sn.name.clone()),
        });
        c.hovers.push(HoverZone {
            id: hover_id,
            x: x + 8,
            y: ny,
            w: left_w - 16,
            h: row_h,
            title: format!("Slurm Node: {}  |  part: {}  |  state: {}", sn.name, sn.partitions, sn.state),
            stats: format!(
                "CPU {}/{} (load {:.2}) | MEM alloc {:.1}G / {:.1}G (free {:.1}G) | GRES {}",
                sn.cpu_alloc,
                sn.cpu_total,
                sn.cpu_load,
                sn.mem_alloc_mib as f64 / 1024.0,
                sn.mem_total_mib as f64 / 1024.0,
                sn.mem_free_mib as f64 / 1024.0,
                if sn.gres.is_empty() { "-" } else { &sn.gres }
            ),
            cwd: if sn.ssh_ok {
                format!("ssh -J {head_alias} {} (ready)", sn.name)
            } else {
                format!("ssh -J {head_alias} {} (click to test)", sn.name)
            },
            cmdline: "Click row to open full local-style dashboard for this compute node".to_string(),
        });
        ny += row_h;
    }

    let rx = x + left_w + gap;
    let job_title = format!("SLURM JOBS ({} RUN / {} PEND)", slurm.running_jobs, slurm.pending_jobs);
    let avail_lbl = format!(
        "avail CPU {} | MEM {:.0}G | GPU {}",
        slurm.avail_cpus,
        slurm.avail_mem_mib as f64 / 1024.0,
        slurm.avail_gpus
    );
    c.panel(rx, y, right_w, h, &job_title, &avail_lbl);
    c.text_trunc(
        rx + 12,
        y + 39,
        "JOBID   USER     PART   ST  TIME      CPU  MEM   G NODE     NAME",
        right_w - 24,
        8,
        MUTED,
        c.font_bold,
    );
    c.hline(rx + 8, rx + right_w - 8, y + 44, BORDER);

    if slurm.jobs.is_empty() {
        c.text(rx + 14, y + 68, "(no active or pending Slurm jobs)", MUTED, c.font_reg);
        return;
    }

    let j_row_h = 20;
    let max_jobs = ((h - 54) / j_row_h).max(1) as usize;
    let max_j_scroll = slurm.jobs.len().saturating_sub(max_jobs);
    if ui.slurm_job_scroll > max_j_scroll {
        ui.slurm_job_scroll = max_j_scroll;
    }
    c.scrollbar(rx + right_w - 8, y + 48, h - 54, ui.slurm_job_scroll, max_jobs, slurm.jobs.len());
    let mut jy = y + 48;
    for (idx, job) in slurm.jobs.iter().skip(ui.slurm_job_scroll).take(max_jobs).enumerate() {
        let hover_id = 0x4000_0000_u64 | (idx as u64);
        let is_hov = ui.hovered_id == Some(hover_id);
        if is_hov || idx % 2 == 1 {
            c.fill(
                rx + 8,
                jy,
                right_w - 16,
                j_row_h,
                if is_hov { ACCENT_BG } else { rgb(0x0f151d) },
            );
        }
        let where_s = if job.state == "PD" {
            format!("({})", job.reason)
        } else {
            job.nodelist.clone()
        };
        let gpu_s = if job.gpus > 0 {
            format!("{}", job.gpus)
        } else {
            "-".to_string()
        };
        let line = format!(
            "{:<7} {:<8} {:<6} {:<2} {:>8} {:>4} {:>5} {:>2} {:<8} {}",
            trunc_chars(&job.job_id, 7),
            trunc_chars(&job.user, 8),
            trunc_chars(&job.partition, 6),
            trunc_chars(&job.state, 2),
            trunc_chars(&job.elapsed, 8),
            job.cpus,
            trunc_chars(&job.mem, 5),
            gpu_s,
            trunc_chars(&where_s, 8),
            job.name
        );
        let jclr = if job.state == "PD" {
            WARN
        } else if job.gpus > 0 {
            GPU_TEXT
        } else {
            TEXT
        };
        c.text_trunc(rx + 12, jy + 14, &line, right_w - 24, 8, jclr, c.font_reg);

        if job.state != "PD" {
            if let Some(target_node) = first_slurm_node(&job.nodelist) {
                c.hits.push(HitRect {
                    x: rx + 8,
                    y: jy,
                    w: right_w - 16,
                    h: j_row_h,
                    action: HitAction::FocusJump(head_alias.to_string(), target_node),
                });
            }
        }
        c.hovers.push(HoverZone {
            id: hover_id,
            x: rx + 8,
            y: jy,
            w: right_w - 16,
            h: j_row_h,
            title: format!("Job {} : {} | user: {} | state: {}", job.job_id, job.name, job.user, job.state),
            stats: format!(
                "PART {} | CPU {} | MEM {} | GPU {} | TIME {} / {} | NODE {}",
                job.partition, job.cpus, job.mem, gpu_s, job.elapsed, job.time_limit, where_s
            ),
            cwd: job.work_dir.clone(),
            cmdline: if job.state == "PD" {
                format!("Pending reason: {}", job.reason)
            } else {
                format!("Click row to inspect node {} via ProxyJump", job.nodelist)
            },
        });
        jy += j_row_h;
    }
}

fn draw_help_overlay(c: &mut Canvas, w: i32, h: i32) {
    let bw = 540.min(w - 40);
    let bh = 310.min(h - 40);
    let bx = (w - bw) / 2;
    let by = (h - bh) / 2;
    c.fill(bx, by, bw, bh, rgb(0x0d1520));
    c.stroke(bx, by, bw, bh, ACCENT);
    c.text(bx + 16, by + 26, "ncue Keyboard & Mouse Shortcuts", ACCENT, c.font_bold);
    c.button(bx + bw - 68, by + 8, 56, 22, "CLOSE", false, HitAction::ToggleHelp);
    c.hline(bx + 12, bx + bw - 12, by + 36, BORDER);
    let lines = [
        "/           Inline search (PID / comm / cmdline / cwd)",
        "1 / 2       Switch between LOCAL dashboard and SSH overview",
        "m / c / g / p  Sort by MEM / CPU / GPU / PID",
        "t / e       Toggle TREE vs FLAT / Expand or Collapse all",
        "s           Discover & re-probe all SSH nodes",
        "Space       Pause / Resume live sampling",
        "w           Open embedded TypeScript Web dashboard",
        "Backspace   Clear filter/search or return from ProxyJump",
        "Up/Dn/Wheel Scroll hovered panel (Groups / Slurm / Tree)",
        "? / h       Toggle this shortcut guide",
        "Esc / q     Close help/search, or quit ncue window",
        "Click       Command group = filter | Slurm node = ProxyJump",
    ];
    let mut ly = by + 58;
    for line in lines {
        if ly > by + bh - 14 {
            break;
        }
        c.text_trunc(bx + 16, ly, line, bw - 32, 8, TEXT, c.font_reg);
        ly += 20;
    }
    c.hits.push(HitRect {
        x: 0,
        y: 0,
        w,
        h,
        action: HitAction::ToggleHelp,
    });
}

fn render_ssh_view(c: &mut Canvas, w: i32, h: i32, snap: &DashboardSnapshot, ui: &mut UiState) {
    let pad = 12;
    let y = 54;
    let vh = (h - y - pad).max(200);
    let vw = w - pad * 2;

    let cnt_lbl = format!("{} hosts | click any node to open full dashboard view", snap.nodes.len());
    c.panel(
        pad,
        y,
        vw,
        vh,
        "ALL NODES (LOCAL + SSH) - CLICK TO INSPECT AS FULL DASHBOARD",
        &cnt_lbl,
    );
    c.text_trunc(
        pad + 12,
        y + 42,
        "NODE              STATUS    RTT    CPU%   HOST MEM          GPU SUMMARY             TOP MEMORY COMMAND",
        vw - 24,
        8,
        MUTED,
        c.font_bold,
    );
    c.hline(pad + 8, pad + vw - 8, y + 48, BORDER);

    let row_h = 28;
    let visible = ((vh - 64) / row_h).max(1) as usize;
    let total_rows = 1 + snap.nodes.len();
    let max_scroll = total_rows.saturating_sub(visible);
    if ui.node_scroll > max_scroll {
        ui.node_scroll = max_scroll;
    }
    c.scrollbar(pad + vw - 8, y + 54, vh - 64, ui.node_scroll, visible, total_rows);

    let mut ny = y + 54;
    if ui.node_scroll == 0 {
        let is_sel = ui.active_remote.is_none();
        let is_hov = c.is_hovered(pad + 8, ny, vw - 20, row_h - 2);
        c.fill(
            pad + 8,
            ny,
            vw - 20,
            row_h - 2,
            if is_sel {
                ACCENT_BG
            } else if is_hov {
                rgb(0x1f2b3c)
            } else {
                PANEL2
            },
        );
        c.stroke(
            pad + 8,
            ny,
            vw - 20,
            row_h - 2,
            if is_sel || is_hov { ACCENT } else { BORDER },
        );
        c.fill(pad + 14, ny + 9, 8, 8, OK);
        let gpu_sum = if snap.gpus.is_empty() {
            "-".to_string()
        } else {
            let u: u64 = snap.gpus.iter().map(|g| g.mem_used_mib).sum();
            let t: u64 = snap.gpus.iter().map(|g| g.mem_total_mib).sum();
            format!("{}x {}/{}", snap.gpus.len(), fmt_mib(u), fmt_mib(t))
        };
        let top_cmd = snap
            .local
            .command_groups
            .first()
            .map(|g| {
                format!(
                    "{} H:{} G:{}",
                    g.name,
                    fmt_kib(g.rss_kib),
                    if g.gpu_mem_mib > 0 { fmt_mib(g.gpu_mem_mib) } else { "-".into() }
                )
            })
            .unwrap_or_else(|| "-".into());
        let mem = format!(
            "{}/{}",
            fmt_kib(snap.local.mem.used_kib),
            fmt_kib(snap.local.mem.total_kib)
        );
        let line = format!(
            "{:<16} {:<8} {:>5}  {:>5.1}%  {:<16}  {:<22}  {}",
            trunc_chars(&format!("{} [LOCAL]", snap.local.hostname), 16),
            "online",
            "0ms",
            snap.local.cpu_total_pct,
            trunc_chars(&mem, 16),
            trunc_chars(&gpu_sum, 22),
            top_cmd
        );
        c.text_trunc(pad + 28, ny + 18, &line, vw - 48, 8, TEXT, c.font_bold);
        c.hits.push(HitRect {
            x: pad + 8,
            y: ny,
            w: vw - 20,
            h: row_h - 2,
            action: HitAction::FocusLocal,
        });
        ny += row_h;
    }

    let skip_nodes = ui.node_scroll.saturating_sub(1);
    let take_nodes = if ui.node_scroll == 0 {
        visible.saturating_sub(1)
    } else {
        visible
    };

    for (idx, n) in snap.nodes.iter().skip(skip_nodes).take(take_nodes).enumerate() {
        let is_sel = ui.active_remote.as_deref() == Some(n.alias.as_str());
        let is_hov = c.is_hovered(pad + 8, ny, vw - 110, row_h - 2);
        c.fill(
            pad + 8,
            ny,
            vw - 20,
            row_h - 2,
            if is_sel {
                ACCENT_BG
            } else if is_hov {
                rgb(0x1f2b3c)
            } else if idx % 2 == 1 {
                rgb(0x0f151d)
            } else {
                PANEL
            },
        );
        if is_sel || is_hov {
            c.stroke(pad + 8, ny, vw - 20, row_h - 2, ACCENT);
        }
        c.fill(pad + 14, ny + 9, 8, 8, status_color(&n.status));

        let rtt = if n.latency_ms > 0 {
            format!("{}ms", n.latency_ms)
        } else {
            "-".to_string()
        };
        let mem = if n.mem_total_kib > 0 {
            format!("{}/{}", fmt_kib(n.mem_used_kib), fmt_kib(n.mem_total_kib))
        } else {
            "-".to_string()
        };
        let gpu_sum = if n.gpus.is_empty() {
            "-".to_string()
        } else {
            let u: u64 = n.gpus.iter().map(|g| g.mem_used_mib).sum();
            let t: u64 = n.gpus.iter().map(|g| g.mem_total_mib).sum();
            format!("{}x {}/{}", n.gpus.len(), fmt_mib(u), fmt_mib(t))
        };
        let top_cmd = n
            .command_groups
            .first()
            .map(|g| {
                format!(
                    "{} (x{}) H:{} | G:{}",
                    g.name,
                    g.count,
                    fmt_kib(g.rss_kib),
                    if g.gpu_mem_mib > 0 {
                        format!("{} {}", fmt_mib(g.gpu_mem_mib), g.gpu_kind)
                    } else {
                        "-".into()
                    }
                )
            })
            .or_else(|| n.error.clone())
            .unwrap_or_else(|| "-".into());

        let alias_lbl = if n.active_sessions > 0 {
            format!("{} [x{}]", n.alias, n.active_sessions)
        } else {
            n.alias.clone()
        };
        let line = format!(
            "{:<16} {:<8} {:>5}  {:>5.1}%  {:<16}  {:<22}  {}",
            trunc_chars(&alias_lbl, 16),
            trunc_chars(&n.status, 8),
            rtt,
            n.cpu_pct,
            trunc_chars(&mem, 16),
            trunc_chars(&gpu_sum, 22),
            top_cmd
        );
        c.text_trunc(pad + 28, ny + 18, &line, vw - 134, 8, TEXT, c.font_reg);
        c.button(
            pad + vw - 94,
            ny + 3,
            76,
            20,
            "RE-PROBE",
            false,
            HitAction::ProbeOne(n.alias.clone()),
        );
        c.hits.push(HitRect {
            x: pad + 8,
            y: ny,
            w: vw - 110,
            h: row_h - 2,
            action: HitAction::FocusRemote(n.alias.clone()),
        });
        ny += row_h;
    }
}

fn draw_tooltip(c: &Canvas, win_w: i32, win_h: i32, z: &HoverZone, mx: i32, my: i32) {
    let tip_w = 560.min(win_w - 28);
    let max_chars = ((tip_w - 24) / 8).max(24) as usize;
    let cwd_str = if z.cwd.is_empty() {
        "cwd: (permission denied or unavailable)".to_string()
    } else {
        format!("cwd: {}", z.cwd)
    };
    let cwd_lines = wrap_chars(&cwd_str, max_chars, 2);
    let cmd_lines = wrap_chars(&format!("cmd: {}", z.cmdline), max_chars, 4);

    let line_h = 16;
    let total_lines = 2 + cwd_lines.len() + cmd_lines.len();
    let tip_h = (total_lines as i32) * line_h + 20;

    let mut tx = mx + 16;
    if tx + tip_w > win_w - 12 {
        tx = (mx - tip_w - 16).max(12);
    }
    let mut ty = my + 18;
    if ty + tip_h > win_h - 12 {
        ty = (my - tip_h - 14).max(48);
    }

    c.fill(tx + 4, ty + 4, tip_w, tip_h, rgb(0x05080c));
    c.fill(tx, ty, tip_w, tip_h, rgb(0x0d1520));
    c.stroke(tx, ty, tip_w, tip_h, ACCENT);

    let mut y = ty + 20;
    c.text_trunc(tx + 10, y, &z.title, tip_w - 20, 8, TEXT, c.font_bold);
    y += line_h;
    c.text_trunc(tx + 10, y, &z.stats, tip_w - 20, 8, ACCENT, c.font_reg);
    y += line_h + 2;
    for l in &cwd_lines {
        c.text(tx + 10, y, l, rgb(0x86efac), c.font_reg);
        y += line_h;
    }
    for l in &cmd_lines {
        c.text(tx + 10, y, l, MUTED, c.font_reg);
        y += line_h;
    }
}

fn wrap_chars(s: &str, width: usize, max_lines: usize) -> Vec<String> {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= width {
        return vec![s.to_string()];
    }
    let mut out = Vec::with_capacity(max_lines);
    let mut pos = 0;
    for line_idx in 0..max_lines {
        let rem = chars.len().saturating_sub(pos);
        if rem <= width {
            out.push(chars[pos..].iter().collect());
            break;
        }
        if line_idx + 1 == max_lines {
            let cut = width.saturating_sub(2);
            let mut l: String = chars[pos..pos + cut].iter().collect();
            l.push_str("..");
            out.push(l);
            break;
        }
        out.push(chars[pos..pos + width].iter().collect());
        pos += width;
    }
    out
}

fn pct_color(pct: f64) -> ColorRef {
    if pct >= 85.0 {
        HOT
    } else if pct >= 60.0 {
        WARN
    } else if pct >= 30.0 {
        ACCENT
    } else {
        OK
    }
}

fn status_color(status: &str) -> ColorRef {
    match status {
        "online" => OK,
        "probing" => WARN,
        "offline" => HOT,
        _ => MUTED,
    }
}

fn trunc_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

fn fmt_mib(mib: u64) -> String {
    if mib >= 1024 {
        format!("{:.1}G", mib as f64 / 1024.0)
    } else {
        format!("{mib}M")
    }
}

fn fmt_kib(kib: u64) -> String {
    if kib >= 1024 * 1024 {
        format!("{:.1}G", kib as f64 / (1024.0 * 1024.0))
    } else if kib >= 1024 {
        format!("{:.0}M", kib as f64 / 1024.0)
    } else {
        format!("{kib}K")
    }
}

fn fmt_uptime(sec: u64) -> String {
    let d = sec / 86400;
    let h = (sec % 86400) / 3600;
    let m = (sec % 3600) / 60;
    if d > 0 {
        format!("{d}d {h:02}h{m:02}m")
    } else {
        format!("{h:02}h{m:02}m")
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
