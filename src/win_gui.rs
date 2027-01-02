use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::compute_view::ComputeView;
use crate::gpu::GpuCollector;
use crate::gui::common::{
    launch_web_companion, now_ms, render_frame, ActionEffect, Canvas, DrawSurface, HitRect,
    HoverZone, NavKey, ScrollZone, UiState, BG,
};
use crate::gui::{caller_xy_from_env, select_target_monitor, MonitorRect};
use crate::procfs::{self_rss_kib, ProcCollector};
use crate::ssh::SshManager;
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
const CW_USEDEFAULT: i32 = -2_147_483_648;
const SW_MAXIMIZE: i32 = 3;
const SW_SHOW: i32 = 5;
const SW_RESTORE: i32 = 9;
const IDC_ARROW: usize = 32512;
const IDC_HAND: usize = 32649;
const HTCLIENT: u16 = 1;
const ERROR_ALREADY_EXISTS: Dword = 183;
const CTRL_C_EVENT: Dword = 0;
const CTRL_BREAK_EVENT: Dword = 1;
const CTRL_CLOSE_EVENT: Dword = 2;

const BASE_DPI: i32 = 96;
const MIN_DPI: i32 = 72;
const MAX_DPI: i32 = 384;
const INIT_LOGICAL_W: i32 = 1600;
const INIT_LOGICAL_H: i32 = 960;
const MIN_LOGICAL_W: i32 = 760;
const MIN_LOGICAL_H: i32 = 480;
const LOGPIXELSX: i32 = 88;
const DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2: *mut c_void = -4isize as *mut c_void;
const SWP_NOMOVE: Uint = 0x0002;
const SWP_NOZORDER: Uint = 0x0004;
const SWP_NOACTIVATE: Uint = 0x0010;

const WM_DESTROY: Uint = 0x0002;
const WM_SIZE: Uint = 0x0005;
const WM_PAINT: Uint = 0x000F;
const WM_CLOSE: Uint = 0x0010;
const WM_ERASEBKGND: Uint = 0x0014;
const WM_SETCURSOR: Uint = 0x0020;
const WM_GETMINMAXINFO: Uint = 0x0024;
const WM_KEYDOWN: Uint = 0x0100;
const WM_CHAR: Uint = 0x0102;
const WM_TIMER: Uint = 0x0113;
const WM_MOUSEMOVE: Uint = 0x0200;
const WM_LBUTTONDOWN: Uint = 0x0201;
const WM_MOUSEWHEEL: Uint = 0x020A;
const WM_MOUSELEAVE: Uint = 0x02A3;
const WM_DPICHANGED: Uint = 0x02E0;

const VK_BACK: usize = 0x08;
const VK_RETURN: usize = 0x0D;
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
#[allow(dead_code)]
struct MinMaxInfo {
    pt_reserved: Point,
    pt_max_size: Point,
    pt_max_position: Point,
    pt_min_track_size: Point,
    pt_max_track_size: Point,
}

#[repr(C)]
#[derive(Default)]
#[allow(dead_code)]
struct TextMetricW {
    tm_height: i32,
    tm_ascent: i32,
    tm_descent: i32,
    tm_internal_leading: i32,
    tm_external_leading: i32,
    tm_ave_char_width: i32,
    tm_max_char_width: i32,
    tm_weight: i32,
    tm_overhang: i32,
    tm_digitized_aspect_x: i32,
    tm_digitized_aspect_y: i32,
    tm_first_char: u16,
    tm_last_char: u16,
    tm_default_char: u16,
    tm_break_char: u16,
    tm_italic: u8,
    tm_underlined: u8,
    tm_struck_out: u8,
    tm_pitch_and_family: u8,
    tm_char_set: u8,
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
struct MonitorInfo {
    cb_size: Dword,
    rc_monitor: Rect,
    rc_work: Rect,
    dw_flags: Dword,
}

type MonitorEnumProc = unsafe extern "system" fn(*mut c_void, Hdc, *mut Rect, Lparam) -> Bool;

#[repr(C)]
struct TrackMouseEventStruct {
    cb_size: Dword,
    dw_flags: Dword,
    hwnd_track: Hwnd,
    dw_hover_time: Dword,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleA(name: *const u8) -> Hinstance;
    fn GetModuleHandleW(name: *const u16) -> Hinstance;
    fn GetProcAddress(module: Hinstance, name: *const u8) -> *mut c_void;
    fn CreateMutexW(attrs: *mut c_void, initial_owner: Bool, name: *const u16) -> *mut c_void;
    fn CloseHandle(handle: *mut c_void) -> Bool;
    fn GetLastError() -> Dword;
    fn SetConsoleCtrlHandler(
        handler: Option<unsafe extern "system" fn(Dword) -> Bool>,
        add: Bool,
    ) -> Bool;
}

#[link(name = "user32")]
extern "system" {
    fn SetProcessDPIAware() -> Bool;
    fn RegisterClassExW(wc: *const WndClassExW) -> u16;
    fn FindWindowW(class_name: *const u16, window_name: *const u16) -> Hwnd;
    fn SetForegroundWindow(hwnd: Hwnd) -> Bool;
    fn IsIconic(hwnd: Hwnd) -> Bool;
    fn PostMessageW(hwnd: Hwnd, msg: Uint, wp: Wparam, lp: Lparam) -> Bool;
    fn EnumDisplayMonitors(
        hdc: Hdc,
        clip: *const Rect,
        enum_fn: MonitorEnumProc,
        data: Lparam,
    ) -> Bool;
    fn GetMonitorInfoW(hmonitor: *mut c_void, info: *mut MonitorInfo) -> Bool;
    fn GetCursorPos(pt: *mut Point) -> Bool;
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
    fn GetDC(hwnd: Hwnd) -> Hdc;
    fn ReleaseDC(hwnd: Hwnd, hdc: Hdc) -> i32;
    fn ScreenToClient(hwnd: Hwnd, pt: *mut Point) -> Bool;
    fn SetWindowPos(
        hwnd: Hwnd,
        hwnd_insert_after: Hwnd,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        flags: Uint,
    ) -> Bool;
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
    fn GetDeviceCaps(hdc: Hdc, index: i32) -> i32;
    fn GetTextMetricsW(hdc: Hdc, tm: *mut TextMetricW) -> Bool;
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

type SetProcessDpiAwarenessContextFn = unsafe extern "system" fn(*mut c_void) -> Bool;
type GetDpiForWindowFn = unsafe extern "system" fn(Hwnd) -> Uint;

#[inline]
const fn to_colorref(rgb: u32) -> ColorRef {
    let r = (rgb >> 16) & 0xff;
    let g = (rgb >> 8) & 0xff;
    let b = rgb & 0xff;
    r | (g << 8) | (b << 16)
}

#[inline]
fn scale_px(v: i32, dpi: i32) -> i32 {
    let half = if v >= 0 { 48 } else { -48 };
    (((v as i64) * (dpi as i64) + half) / (BASE_DPI as i64)) as i32
}

#[inline]
fn scale_dim(v: i32, dpi: i32) -> i32 {
    if v <= 0 {
        0
    } else {
        scale_px(v, dpi).max(1)
    }
}

#[inline]
fn unscale_px(v: i32, dpi: i32) -> i32 {
    (((v as i64) * (BASE_DPI as i64)) / (dpi.max(1) as i64)) as i32
}

struct GdiCache {
    brushes: Vec<(u32, Hbrush)>,
    pens: Vec<(u32, Hpen)>,
}

impl GdiCache {
    fn new() -> Self {
        Self {
            brushes: Vec::with_capacity(32),
            pens: Vec::with_capacity(24),
        }
    }

    fn brush(&mut self, rgb: u32) -> Hbrush {
        if let Some(&(_, h)) = self.brushes.iter().find(|&&(k, _)| k == rgb) {
            return h;
        }
        let h = unsafe { CreateSolidBrush(to_colorref(rgb)) };
        if !h.is_null() {
            self.brushes.push((rgb, h));
        }
        h
    }

    fn pen(&mut self, rgb: u32) -> Hpen {
        if let Some(&(_, h)) = self.pens.iter().find(|&&(k, _)| k == rgb) {
            return h;
        }
        let h = unsafe { CreatePen(PS_SOLID, 1, to_colorref(rgb)) };
        if !h.is_null() {
            self.pens.push((rgb, h));
        }
        h
    }

    fn clear(&mut self) {
        unsafe {
            for (_, h) in self.brushes.drain(..) {
                if !h.is_null() {
                    DeleteObject(h);
                }
            }
            for (_, h) in self.pens.drain(..) {
                if !h.is_null() {
                    DeleteObject(h);
                }
            }
        }
    }
}

impl Drop for GdiCache {
    fn drop(&mut self) {
        self.clear();
    }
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
    scroll_zones: Vec<ScrollZone>,
    tracking_mouse: bool,
    dpi: i32,
    char_w: i32,
    big_char_w: i32,
    font_reg: Hfont,
    font_bold: Hfont,
    font_big: Hfont,
    gdi: GdiCache,
    wide_buf: Vec<u16>,
    cursor_arrow: Hcursor,
    cursor_hand: Hcursor,
}

impl AppContext {
    fn destroy_fonts(&mut self) {
        unsafe {
            if !self.font_reg.is_null() {
                DeleteObject(self.font_reg);
                self.font_reg = std::ptr::null_mut();
            }
            if !self.font_bold.is_null() {
                DeleteObject(self.font_bold);
                self.font_bold = std::ptr::null_mut();
            }
            if !self.font_big.is_null() {
                DeleteObject(self.font_big);
                self.font_big = std::ptr::null_mut();
            }
        }
    }

    fn update_dpi(&mut self, hwnd: Hwnd, new_dpi: i32) {
        let clamped = new_dpi.clamp(MIN_DPI, MAX_DPI);
        let next_reg = make_mono_font(scale_dim(15, clamped), FW_NORMAL);
        let next_bold = make_mono_font(scale_dim(15, clamped), FW_BOLD);
        let next_big = make_mono_font(scale_dim(24, clamped), FW_BOLD);
        unsafe {
            if !next_reg.is_null() {
                if !self.font_reg.is_null() {
                    DeleteObject(self.font_reg);
                }
                self.font_reg = next_reg;
            }
            if !next_bold.is_null() {
                if !self.font_bold.is_null() {
                    DeleteObject(self.font_bold);
                }
                self.font_bold = next_bold;
            }
            if !next_big.is_null() {
                if !self.font_big.is_null() {
                    DeleteObject(self.font_big);
                }
                self.font_big = next_big;
            }
        }
        self.dpi = clamped;
        self.char_w = measure_logical_char_w(hwnd, self.font_reg, clamped, 8);
        self.big_char_w = measure_logical_char_w(hwnd, self.font_big, clamped, 12);
    }
}

impl Drop for AppContext {
    fn drop(&mut self) {
        self.destroy_fonts();
        self.gdi.clear();
    }
}

struct WinSurface<'a> {
    hdc: Hdc,
    dpi: i32,
    char_w: i32,
    big_char_w: i32,
    font_reg: Hfont,
    font_bold: Hfont,
    font_big: Hfont,
    gdi: &'a mut GdiCache,
    wide_buf: &'a mut Vec<u16>,
}

impl WinSurface<'_> {
    fn draw_text(&mut self, x: i32, y_baseline: i32, s: &str, rgb: u32, font: Hfont, y_off: i32) {
        if s.is_empty() || font.is_null() {
            return;
        }
        self.wide_buf.clear();
        self.wide_buf.extend(s.encode_utf16());
        let px = scale_px(x, self.dpi);
        let py = scale_px(y_baseline - y_off, self.dpi);
        unsafe {
            let old = SelectObject(self.hdc, font);
            SetTextColor(self.hdc, to_colorref(rgb));
            TextOutW(
                self.hdc,
                px,
                py,
                self.wide_buf.as_ptr(),
                self.wide_buf.len() as i32,
            );
            SelectObject(self.hdc, old);
        }
    }
}

impl DrawSurface for WinSurface<'_> {
    fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: u32) {
        if w <= 0 || h <= 0 {
            return;
        }
        let px = scale_px(x, self.dpi);
        let py = scale_px(y, self.dpi);
        let pw = scale_dim(w, self.dpi);
        let ph = scale_dim(h, self.dpi);
        let rc = Rect {
            left: px,
            top: py,
            right: px + pw,
            bottom: py + ph,
        };
        let br = self.gdi.brush(rgb);
        if !br.is_null() {
            unsafe {
                FillRect(self.hdc, &rc, br);
            }
        }
    }

    fn stroke(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: u32) {
        let px = scale_px(x, self.dpi);
        let py = scale_px(y, self.dpi);
        let pw = scale_dim(w, self.dpi);
        let ph = scale_dim(h, self.dpi);
        if pw <= 1 || ph <= 1 {
            return;
        }
        let pen = self.gdi.pen(rgb);
        if pen.is_null() {
            return;
        }
        unsafe {
            let old = SelectObject(self.hdc, pen);
            let mut pt = Point::default();
            MoveToEx(self.hdc, px, py, &mut pt);
            LineTo(self.hdc, px + pw - 1, py);
            LineTo(self.hdc, px + pw - 1, py + ph - 1);
            LineTo(self.hdc, px, py + ph - 1);
            LineTo(self.hdc, px, py);
            SelectObject(self.hdc, old);
        }
    }

    fn hline(&mut self, x: i32, y: i32, w: i32, rgb: u32) {
        if w <= 0 {
            return;
        }
        let px = scale_px(x, self.dpi);
        let py = scale_px(y, self.dpi);
        let pw = scale_dim(w, self.dpi);
        let pen = self.gdi.pen(rgb);
        if pen.is_null() {
            return;
        }
        unsafe {
            let old = SelectObject(self.hdc, pen);
            let mut pt = Point::default();
            MoveToEx(self.hdc, px, py, &mut pt);
            LineTo(self.hdc, px + pw, py);
            SelectObject(self.hdc, old);
        }
    }

    fn text(&mut self, x: i32, y: i32, s: &str, rgb: u32) {
        self.draw_text(x, y, s, rgb, self.font_reg, 13);
    }

    fn text_bold(&mut self, x: i32, y: i32, s: &str, rgb: u32) {
        self.draw_text(x, y, s, rgb, self.font_bold, 13);
    }

    fn text_big(&mut self, x: i32, y: i32, s: &str, rgb: u32) {
        self.draw_text(x, y, s, rgb, self.font_big, 20);
    }

    fn char_w(&self) -> i32 {
        self.char_w
    }

    fn big_char_w(&self) -> i32 {
        self.big_char_w
    }

    fn is_windows(&self) -> bool {
        true
    }
}

static ACTIVE_HWND: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn console_ctrl_handler(ctrl_type: Dword) -> Bool {
    if matches!(ctrl_type, CTRL_C_EVENT | CTRL_BREAK_EVENT | CTRL_CLOSE_EVENT) {
        let raw = ACTIVE_HWND.load(Ordering::Acquire);
        if raw != 0 {
            let _ = PostMessageW(raw as Hwnd, WM_CLOSE, 0, 0);
            return 1;
        }
    }
    0
}

struct WinInstanceLock {
    handle: *mut c_void,
}

impl Drop for WinInstanceLock {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

fn focus_existing_win_window() -> bool {
    let class_name = to_wide("NcueNativeWindowClass");
    let existing = unsafe { FindWindowW(class_name.as_ptr(), std::ptr::null()) };
    if existing.is_null() {
        return false;
    }
    unsafe {
        if IsIconic(existing) != 0 {
            let _ = ShowWindow(existing, SW_RESTORE);
        } else {
            let _ = ShowWindow(existing, SW_SHOW);
        }
        let _ = SetForegroundWindow(existing);
    }
    true
}

fn try_acquire_win_instance_lock() -> Option<WinInstanceLock> {
    let mutex_name = to_wide("Local\\NcueNativeGuiSingleton");
    let handle = unsafe { CreateMutexW(std::ptr::null_mut(), 0, mutex_name.as_ptr()) };
    if handle.is_null() {
        return Some(WinInstanceLock {
            handle: std::ptr::null_mut(),
        });
    }
    let already = unsafe { GetLastError() == ERROR_ALREADY_EXISTS };
    if already {
        unsafe {
            let _ = CloseHandle(handle);
        }
        return None;
    }
    Some(WinInstanceLock { handle })
}

pub fn focus_existing_gui_if_running() -> bool {
    match try_acquire_win_instance_lock() {
        Some(lock) => {
            drop(lock);
            false
        }
        None => {
            let _ = focus_existing_win_window();
            true
        }
    }
}

unsafe extern "system" fn enum_monitors_cb(
    hmon: *mut c_void,
    _hdc: Hdc,
    _rc: *mut Rect,
    data: Lparam,
) -> Bool {
    if data == 0 {
        return 0;
    }
    let out = &mut *(data as *mut Vec<MonitorRect>);
    let mut info = MonitorInfo {
        cb_size: std::mem::size_of::<MonitorInfo>() as Dword,
        rc_monitor: Rect::default(),
        rc_work: Rect::default(),
        dw_flags: 0,
    };
    if GetMonitorInfoW(hmon, &mut info) != 0 {
        let w = info.rc_work.right - info.rc_work.left;
        let h = info.rc_work.bottom - info.rc_work.top;
        if w > 0 && h > 0 {
            out.push(MonitorRect {
                x: info.rc_work.left,
                y: info.rc_work.top,
                w,
                h,
                primary: (info.dw_flags & 1) != 0,
            });
        }
    }
    1
}

fn query_win_monitors() -> Vec<MonitorRect> {
    let mut out = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            enum_monitors_cb,
            (&mut out as *mut Vec<MonitorRect>) as Lparam,
        );
    }
    out
}

pub fn run_native_win_gui(
    interval_ms: u64,
    ssh_mgr: Arc<SshManager>,
    probe_ssh: bool,
) -> Result<(), String> {
    let Some(_instance_lock) = try_acquire_win_instance_lock() else {
        let _ = focus_existing_win_window();
        eprintln!("ncue: native Win32 GUI already running; focused existing window.");
        return Ok(());
    };
    enable_dpi_awareness();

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
                        sampler_ssh.probe_viewed_async(alias);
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

    let init_dpi = query_dpi_for_window(std::ptr::null_mut());
    let font_reg = make_mono_font(scale_dim(15, init_dpi), FW_NORMAL);
    let font_bold = make_mono_font(scale_dim(15, init_dpi), FW_BOLD);
    let font_big = make_mono_font(scale_dim(24, init_dpi), FW_BOLD);
    let char_w = measure_logical_char_w(std::ptr::null_mut(), font_reg, init_dpi, 8);
    let big_char_w = measure_logical_char_w(std::ptr::null_mut(), font_big, init_dpi, 12);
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
        ui: {
            let mut ui = UiState::new(probe_ssh);
            ui.compute = ComputeView::system();
            ui
        },
        hits: Vec::new(),
        hovers: Vec::new(),
        scroll_zones: Vec::new(),
        tracking_mouse: false,
        dpi: init_dpi,
        char_w,
        big_char_w,
        font_reg,
        font_bold,
        font_big,
        gdi: GdiCache::new(),
        wide_buf: Vec::with_capacity(256),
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
        ctx.destroy_fonts();
        ctx.gdi.clear();
        let _ = sampler_handle.join();
        return Err("RegisterClassExW failed".to_string());
    }

    let monitors = query_win_monitors();
    let caller_xy = caller_xy_from_env().or_else(|| {
        let mut pt = Point::default();
        if unsafe { GetCursorPos(&mut pt) } != 0 {
            Some((pt.x, pt.y))
        } else {
            None
        }
    });
    let target_mon = select_target_monitor(&monitors, caller_xy);
    let (init_x, init_y, init_w, init_h) = match target_mon {
        Some(mon) => {
            let w = scale_dim(INIT_LOGICAL_W, init_dpi).min(mon.w.max(480));
            let h = scale_dim(INIT_LOGICAL_H, init_dpi).min(mon.h.max(360));
            let x = mon.x.saturating_add(((mon.w - w) / 2).max(0));
            let y = mon.y.saturating_add(((mon.h - h) / 2).max(0));
            (x, y, w, h)
        }
        None => (
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            scale_dim(INIT_LOGICAL_W, init_dpi),
            scale_dim(INIT_LOGICAL_H, init_dpi),
        ),
    };
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW,
            init_x,
            init_y,
            init_w,
            init_h,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null_mut(),
        )
    };

    if hwnd.is_null() {
        stop_flag.store(true, Ordering::Relaxed);
        ctx.destroy_fonts();
        ctx.gdi.clear();
        let _ = sampler_handle.join();
        return Err("CreateWindowExW failed".to_string());
    }

    let actual_dpi = query_dpi_for_window(hwnd);
    if actual_dpi != ctx.dpi {
        ctx.update_dpi(hwnd, actual_dpi);
        unsafe {
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                scale_dim(INIT_LOGICAL_W, actual_dpi),
                scale_dim(INIT_LOGICAL_H, actual_dpi),
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    let ctx_ptr = Box::into_raw(ctx);
    ACTIVE_HWND.store(hwnd as usize, Ordering::Release);
    unsafe {
        let _ = SetConsoleCtrlHandler(Some(console_ctrl_handler), 1);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ctx_ptr as isize);
        SetTimer(hwnd, 1, 100, std::ptr::null_mut());
        ShowWindow(hwnd, SW_MAXIMIZE);
        UpdateWindow(hwnd);
    }

    let mut msg = Msg::default();
    while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    ACTIVE_HWND.store(0, Ordering::Release);
    stop_flag.store(true, Ordering::Relaxed);
    unsafe {
        let _ = SetConsoleCtrlHandler(Some(console_ctrl_handler), 0);
        let _ = KillTimer(hwnd, 1);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let mut ctx = Box::from_raw(ctx_ptr);
        ctx.destroy_fonts();
        ctx.gdi.clear();
    }
    let _ = sampler_handle.join();
    Ok(())
}

unsafe fn handle_effect(hwnd: Hwnd, ctx: &mut AppContext, eff: ActionEffect) {
    if let Some(paused) = eff.paused_changed {
        ctx.paused_flag.store(paused, Ordering::Relaxed);
    }
    if eff.focused_remote_changed {
        *ctx.focused_remote.lock().unwrap() = ctx.ui.active_remote_owned();
    }
    if eff.launch_web {
        launch_web_companion();
    }
    if eff.force_refresh {
        ctx.dirty.store(true, Ordering::Release);
    }
    if eff.quit {
        DestroyWindow(hwnd);
        return;
    }
    if eff.redraw {
        InvalidateRect(hwnd, std::ptr::null(), 0);
    }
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
        WM_GETMINMAXINFO => {
            if lp != 0 {
                let mmi = &mut *(lp as *mut MinMaxInfo);
                mmi.pt_min_track_size.x = scale_dim(MIN_LOGICAL_W, ctx.dpi);
                mmi.pt_min_track_size.y = scale_dim(MIN_LOGICAL_H, ctx.dpi);
                return 0;
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_DPICHANGED => {
            let new_dpi = ((wp & 0xffff) as i32).clamp(MIN_DPI, MAX_DPI);
            ctx.update_dpi(hwnd, new_dpi);
            if lp != 0 {
                let suggested = &*(lp as *const Rect);
                SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    suggested.left,
                    suggested.top,
                    suggested.right - suggested.left,
                    suggested.bottom - suggested.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_SETCURSOR => {
            let hit_test = ((lp as u32) & 0xffff) as u16;
            if hit_test == HTCLIENT {
                SetCursor(if ctx.ui.hovered_hit.is_some() {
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
            let phys_x = ((lp as i32) & 0xffff) as i16 as i32;
            let phys_y = (((lp as i32) >> 16) & 0xffff) as i16 as i32;
            let mx = unscale_px(phys_x, ctx.dpi);
            let my = unscale_px(phys_y, ctx.dpi);
            if !ctx.tracking_mouse {
                let mut tme = TrackMouseEventStruct {
                    cb_size: std::mem::size_of::<TrackMouseEventStruct>() as Dword,
                    dw_flags: TME_LEAVE,
                    hwnd_track: hwnd,
                    dw_hover_time: 0,
                };
                TrackMouseEvent(&mut tme);
                ctx.tracking_mouse = true;
            }
            let prev_over_hit = ctx.ui.hovered_hit.is_some();
            let changed = ctx.ui.update_hover(mx, my, &ctx.hits, &ctx.hovers);
            let now_over_hit = ctx.ui.hovered_hit.is_some();
            if now_over_hit != prev_over_hit {
                SetCursor(if now_over_hit {
                    ctx.cursor_hand
                } else {
                    ctx.cursor_arrow
                });
            }
            if changed {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_MOUSELEAVE => {
            ctx.tracking_mouse = false;
            let prev_over_hit = ctx.ui.hovered_hit.is_some();
            if ctx.ui.clear_hover() {
                if prev_over_hit {
                    SetCursor(ctx.cursor_arrow);
                }
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_LBUTTONDOWN => {
            let phys_x = ((lp as i32) & 0xffff) as i16 as i32;
            let phys_y = (((lp as i32) >> 16) & 0xffff) as i16 as i32;
            let mx = unscale_px(phys_x, ctx.dpi);
            let my = unscale_px(phys_y, ctx.dpi);
            let eff = ctx.ui.apply_click(mx, my, &ctx.hits, &ctx.ssh_mgr);
            handle_effect(hwnd, ctx, eff);
            0
        }
        WM_MOUSEWHEEL => {
            let mut pt = Point {
                x: ((lp as i32) & 0xffff) as i16 as i32,
                y: (((lp as i32) >> 16) & 0xffff) as i16 as i32,
            };
            let (mx, my) = if ScreenToClient(hwnd, &mut pt) != 0 {
                (unscale_px(pt.x, ctx.dpi), unscale_px(pt.y, ctx.dpi))
            } else {
                (ctx.ui.mouse_x, ctx.ui.mouse_y)
            };
            let wheel_delta = ((wp >> 16) as u16) as i16;
            let steps = (wheel_delta as i32 / 120).abs().max(1);
            let delta_rows = if wheel_delta > 0 {
                -(steps * 3)
            } else if wheel_delta < 0 {
                steps * 3
            } else {
                0
            };
            if ctx.ui.apply_wheel(mx, my, delta_rows, &ctx.scroll_zones) {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_KEYDOWN => {
            let nav = match wp {
                VK_ESCAPE => Some(NavKey::Escape),
                VK_BACK => Some(NavKey::Backspace),
                VK_RETURN => Some(NavKey::Return),
                VK_UP => Some(NavKey::Up),
                VK_DOWN => Some(NavKey::Down),
                VK_PRIOR => Some(NavKey::PageUp),
                VK_NEXT => Some(NavKey::PageDown),
                _ => None,
            };
            if let Some(key) = nav {
                let eff = ctx.ui.apply_nav_key(key, &ctx.ssh_mgr);
                handle_effect(hwnd, ctx, eff);
            }
            0
        }
        WM_CHAR => {
            let Some(ch) = u32::try_from(wp).ok().and_then(char::from_u32) else {
                return 0;
            };
            if !ctx.ui.search_active && (wp > 0x7f || !ch.is_ascii()) {
                return 0;
            }
            let eff = ctx.ui.apply_char(ch, &ctx.ssh_mgr);
            handle_effect(hwnd, ctx, eff);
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
            let phys_w = rc.right - rc.left;
            let phys_h = rc.bottom - rc.top;
            if phys_w <= 0 || phys_h <= 0 {
                EndPaint(hwnd, &ps);
                return 0;
            }

            let mem_dc = CreateCompatibleDC(hdc);
            if mem_dc.is_null() {
                EndPaint(hwnd, &ps);
                return 0;
            }
            let bmp = CreateCompatibleBitmap(hdc, phys_w, phys_h);
            if bmp.is_null() {
                DeleteDC(mem_dc);
                EndPaint(hwnd, &ps);
                return 0;
            }
            let old_bmp = SelectObject(mem_dc, bmp);
            SetBkMode(mem_dc, TRANSPARENT);

            let bg_brush = ctx.gdi.brush(BG);
            if !bg_brush.is_null() {
                let full_rc = Rect {
                    left: 0,
                    top: 0,
                    right: phys_w,
                    bottom: phys_h,
                };
                FillRect(mem_dc, &full_rc, bg_brush);
            }

            let log_w = unscale_px(phys_w, ctx.dpi).max(1);
            let log_h = unscale_px(phys_h, ctx.dpi).max(1);
            {
                let snap = ctx.snap.lock().unwrap();
                let mut surf = WinSurface {
                    hdc: mem_dc,
                    dpi: ctx.dpi,
                    char_w: ctx.char_w,
                    big_char_w: ctx.big_char_w,
                    font_reg: ctx.font_reg,
                    font_bold: ctx.font_bold,
                    font_big: ctx.font_big,
                    gdi: &mut ctx.gdi,
                    wide_buf: &mut ctx.wide_buf,
                };
                let mut canvas =
                    Canvas::new(&mut surf, log_w, log_h, ctx.ui.mouse_x, ctx.ui.mouse_y);
                render_frame(&mut canvas, &snap, &mut ctx.ui);
                ctx.hits = canvas.hits;
                ctx.hovers = canvas.hovers;
                ctx.scroll_zones = canvas.scroll_zones;
            }

            BitBlt(hdc, 0, 0, phys_w, phys_h, mem_dc, 0, 0, SRCCOPY);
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

fn enable_dpi_awareness() {
    unsafe {
        let user32 = GetModuleHandleA(c"user32.dll".as_ptr().cast::<u8>());
        if !user32.is_null() {
            let proc = GetProcAddress(
                user32,
                c"SetProcessDpiAwarenessContext".as_ptr().cast::<u8>(),
            );
            if !proc.is_null() {
                let func =
                    std::mem::transmute::<*mut c_void, SetProcessDpiAwarenessContextFn>(proc);
                if func(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) != 0 {
                    return;
                }
            }
        }
        let _ = SetProcessDPIAware();
    }
}

fn query_dpi_for_window(hwnd: Hwnd) -> i32 {
    unsafe {
        if !hwnd.is_null() {
            let user32 = GetModuleHandleA(c"user32.dll".as_ptr().cast::<u8>());
            if !user32.is_null() {
                let proc = GetProcAddress(user32, c"GetDpiForWindow".as_ptr().cast::<u8>());
                if !proc.is_null() {
                    let func = std::mem::transmute::<*mut c_void, GetDpiForWindowFn>(proc);
                    let d = func(hwnd) as i32;
                    if d > 0 {
                        return d.clamp(MIN_DPI, MAX_DPI);
                    }
                }
            }
        }
        let hdc = GetDC(hwnd);
        if !hdc.is_null() {
            let d = GetDeviceCaps(hdc, LOGPIXELSX);
            ReleaseDC(hwnd, hdc);
            if d > 0 {
                return d.clamp(MIN_DPI, MAX_DPI);
            }
        }
        BASE_DPI
    }
}

fn measure_logical_char_w(hwnd: Hwnd, font: Hfont, dpi: i32, fallback: i32) -> i32 {
    if font.is_null() {
        return fallback;
    }
    unsafe {
        let hdc = GetDC(hwnd);
        if hdc.is_null() {
            return fallback;
        }
        let old = SelectObject(hdc, font);
        let mut tm = TextMetricW::default();
        let ok = GetTextMetricsW(hdc, &mut tm);
        SelectObject(hdc, old);
        ReleaseDC(hwnd, hdc);
        if ok != 0 && tm.tm_ave_char_width > 0 {
            let d = dpi.max(1);
            ((tm.tm_ave_char_width * BASE_DPI + d / 2) / d).clamp(6, 16)
        } else {
            fallback
        }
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
