use std::collections::HashSet;
use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void, CString};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::gpu::{GpuCollector, GpuInfo};
use crate::gui::has_x11_display;
use crate::procfs::{self_rss_kib, LocalSnapshot, ProcCollector};
use crate::ssh::{first_slurm_node, RemoteNodeSnapshot, SlurmClusterInfo, SshManager};
use crate::tree::{build_process_tree_filtered, process_matches_query, TreeSort};
use crate::DashboardSnapshot;

const RTLD_LAZY: c_int = 1;

extern "C" {
    fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> c_int;
}

type Display = c_void;
type Window = c_ulong;
type Drawable = c_ulong;
type Pixmap = c_ulong;
type GC = *mut c_void;
type Atom = c_ulong;
type Font = c_ulong;
type Cursor = c_ulong;
type KeySym = c_ulong;

const XC_HAND2: c_uint = 60;

// X11 Event masks & types
const KEY_PRESS_MASK: c_long = 1 << 0;
const BUTTON_PRESS_MASK: c_long = 1 << 2;
const LEAVE_WINDOW_MASK: c_long = 1 << 5;
const POINTER_MOTION_MASK: c_long = 1 << 6;
const EXPOSURE_MASK: c_long = 1 << 15;
const STRUCTURE_NOTIFY_MASK: c_long = 1 << 17;

const KEY_PRESS: c_int = 2;
const BUTTON_PRESS: c_int = 4;
const MOTION_NOTIFY: c_int = 6;
const LEAVE_NOTIFY: c_int = 8;
const EXPOSE: c_int = 12;
const CONFIGURE_NOTIFY: c_int = 22;
const CLIENT_MESSAGE: c_int = 33;

// KeySyms
const XK_BACKSPACE: KeySym = 0xff08;
const XK_RETURN: KeySym = 0xff0d;
const XK_ESCAPE: KeySym = 0xff1b;
const XK_UP: KeySym = 0xff52;
const XK_DOWN: KeySym = 0xff54;
const XK_PAGE_UP: KeySym = 0xff55;
const XK_PAGE_DOWN: KeySym = 0xff56;

#[repr(C)]
#[derive(Clone, Copy)]
struct XKeyEvent {
    r#type: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    window: Window,
    root: Window,
    subwindow: Window,
    time: c_ulong,
    x: c_int,
    y: c_int,
    x_root: c_int,
    y_root: c_int,
    state: c_uint,
    keycode: c_uint,
    same_screen: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct XButtonEvent {
    r#type: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    window: Window,
    root: Window,
    subwindow: Window,
    time: c_ulong,
    x: c_int,
    y: c_int,
    x_root: c_int,
    y_root: c_int,
    state: c_uint,
    button: c_uint,
    same_screen: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct XConfigureEvent {
    r#type: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    event: Window,
    window: Window,
    x: c_int,
    y: c_int,
    width: c_int,
    height: c_int,
    border_width: c_int,
    above: Window,
    override_redirect: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct XClientMessageEvent {
    r#type: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    window: Window,
    message_type: Atom,
    format: c_int,
    data: [c_long; 5],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct XMotionEvent {
    r#type: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    window: Window,
    root: Window,
    subwindow: Window,
    time: c_ulong,
    x: c_int,
    y: c_int,
    x_root: c_int,
    y_root: c_int,
    state: c_uint,
    is_hint: c_char,
    same_screen: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
union XEvent {
    r#type: c_int,
    xkey: XKeyEvent,
    xbutton: XButtonEvent,
    xmotion: XMotionEvent,
    xconfigure: XConfigureEvent,
    xclient: XClientMessageEvent,
    pad: [c_long; 24],
}

type FnXOpenDisplay = unsafe extern "C" fn(*const c_char) -> *mut Display;
type FnXCloseDisplay = unsafe extern "C" fn(*mut Display) -> c_int;
type FnXDefaultScreen = unsafe extern "C" fn(*mut Display) -> c_int;
type FnXRootWindow = unsafe extern "C" fn(*mut Display, c_int) -> Window;
type FnXDefaultDepth = unsafe extern "C" fn(*mut Display, c_int) -> c_int;
type FnXCreateSimpleWindow = unsafe extern "C" fn(
    *mut Display,
    Window,
    c_int,
    c_int,
    c_uint,
    c_uint,
    c_uint,
    c_ulong,
    c_ulong,
) -> Window;
type FnXDestroyWindow = unsafe extern "C" fn(*mut Display, Window) -> c_int;
type FnXStoreName = unsafe extern "C" fn(*mut Display, Window, *const c_char) -> c_int;
type FnXSelectInput = unsafe extern "C" fn(*mut Display, Window, c_long) -> c_int;
type FnXMapWindow = unsafe extern "C" fn(*mut Display, Window) -> c_int;
type FnXFlush = unsafe extern "C" fn(*mut Display) -> c_int;
type FnXPending = unsafe extern "C" fn(*mut Display) -> c_int;
type FnXNextEvent = unsafe extern "C" fn(*mut Display, *mut XEvent) -> c_int;
type FnXInternAtom = unsafe extern "C" fn(*mut Display, *const c_char, c_int) -> Atom;
type FnXSetWMProtocols = unsafe extern "C" fn(*mut Display, Window, *mut Atom, c_int) -> c_int;
type FnXChangeProperty = unsafe extern "C" fn(
    *mut Display,
    Window,
    Atom,
    Atom,
    c_int,
    c_int,
    *const u8,
    c_int,
) -> c_int;
type FnXCreateGC = unsafe extern "C" fn(*mut Display, Drawable, c_ulong, *mut c_void) -> GC;
type FnXFreeGC = unsafe extern "C" fn(*mut Display, GC) -> c_int;
type FnXCreatePixmap =
    unsafe extern "C" fn(*mut Display, Drawable, c_uint, c_uint, c_uint) -> Pixmap;
type FnXFreePixmap = unsafe extern "C" fn(*mut Display, Pixmap) -> c_int;
type FnXCopyArea = unsafe extern "C" fn(
    *mut Display,
    Drawable,
    Drawable,
    GC,
    c_int,
    c_int,
    c_uint,
    c_uint,
    c_int,
    c_int,
) -> c_int;
type FnXSetForeground = unsafe extern "C" fn(*mut Display, GC, c_ulong) -> c_int;
type FnXFillRectangle =
    unsafe extern "C" fn(*mut Display, Drawable, GC, c_int, c_int, c_uint, c_uint) -> c_int;
type FnXDrawRectangle =
    unsafe extern "C" fn(*mut Display, Drawable, GC, c_int, c_int, c_uint, c_uint) -> c_int;
type FnXDrawLine =
    unsafe extern "C" fn(*mut Display, Drawable, GC, c_int, c_int, c_int, c_int) -> c_int;
type FnXDrawString =
    unsafe extern "C" fn(*mut Display, Drawable, GC, c_int, c_int, *const c_char, c_int) -> c_int;
type FnXLoadFont = unsafe extern "C" fn(*mut Display, *const c_char) -> Font;
type FnXUnloadFont = unsafe extern "C" fn(*mut Display, Font) -> c_int;
type FnXSetFont = unsafe extern "C" fn(*mut Display, GC, Font) -> c_int;
type FnXLookupKeysym = unsafe extern "C" fn(*mut XKeyEvent, c_int) -> KeySym;
type FnXCreateFontCursor = unsafe extern "C" fn(*mut Display, c_uint) -> Cursor;
type FnXDefineCursor = unsafe extern "C" fn(*mut Display, Window, Cursor) -> c_int;
type FnXUndefineCursor = unsafe extern "C" fn(*mut Display, Window) -> c_int;
type FnXFreeCursor = unsafe extern "C" fn(*mut Display, Cursor) -> c_int;

struct X11Lib {
    handle: *mut c_void,
    open_display: FnXOpenDisplay,
    close_display: FnXCloseDisplay,
    default_screen: FnXDefaultScreen,
    root_window: FnXRootWindow,
    default_depth: FnXDefaultDepth,
    create_simple_window: FnXCreateSimpleWindow,
    destroy_window: FnXDestroyWindow,
    store_name: FnXStoreName,
    select_input: FnXSelectInput,
    map_window: FnXMapWindow,
    flush: FnXFlush,
    pending: FnXPending,
    next_event: FnXNextEvent,
    intern_atom: FnXInternAtom,
    set_wm_protocols: FnXSetWMProtocols,
    change_property: Option<FnXChangeProperty>,
    create_gc: FnXCreateGC,
    free_gc: FnXFreeGC,
    create_pixmap: FnXCreatePixmap,
    free_pixmap: FnXFreePixmap,
    copy_area: FnXCopyArea,
    set_foreground: FnXSetForeground,
    fill_rectangle: FnXFillRectangle,
    draw_rectangle: FnXDrawRectangle,
    draw_line: FnXDrawLine,
    draw_string: FnXDrawString,
    load_font: FnXLoadFont,
    unload_font: FnXUnloadFont,
    set_font: FnXSetFont,
    lookup_keysym: FnXLookupKeysym,
    create_font_cursor: Option<FnXCreateFontCursor>,
    define_cursor: Option<FnXDefineCursor>,
    undefine_cursor: Option<FnXUndefineCursor>,
    free_cursor: Option<FnXFreeCursor>,
}

impl Drop for X11Lib {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                let _ = dlclose(self.handle);
            }
        }
    }
}

unsafe fn sym<T>(handle: *mut c_void, name: &[u8]) -> Option<T> {
    let p = dlsym(handle, name.as_ptr() as *const c_char);
    if p.is_null() {
        None
    } else {
        Some(std::mem::transmute_copy(&p))
    }
}

impl X11Lib {
    fn open() -> Option<Self> {
        let mut handle = std::ptr::null_mut();
        for name in [b"libX11.so.6\0".as_slice(), b"libX11.so\0".as_slice()] {
            handle = unsafe { dlopen(name.as_ptr() as *const c_char, RTLD_LAZY) };
            if !handle.is_null() {
                break;
            }
        }
        if handle.is_null() {
            return None;
        }
        unsafe {
            Some(Self {
                handle,
                open_display: sym(handle, b"XOpenDisplay\0")?,
                close_display: sym(handle, b"XCloseDisplay\0")?,
                default_screen: sym(handle, b"XDefaultScreen\0")?,
                root_window: sym(handle, b"XRootWindow\0")?,
                default_depth: sym(handle, b"XDefaultDepth\0")?,
                create_simple_window: sym(handle, b"XCreateSimpleWindow\0")?,
                destroy_window: sym(handle, b"XDestroyWindow\0")?,
                store_name: sym(handle, b"XStoreName\0")?,
                select_input: sym(handle, b"XSelectInput\0")?,
                map_window: sym(handle, b"XMapWindow\0")?,
                flush: sym(handle, b"XFlush\0")?,
                pending: sym(handle, b"XPending\0")?,
                next_event: sym(handle, b"XNextEvent\0")?,
                intern_atom: sym(handle, b"XInternAtom\0")?,
                set_wm_protocols: sym(handle, b"XSetWMProtocols\0")?,
                change_property: sym(handle, b"XChangeProperty\0"),
                create_gc: sym(handle, b"XCreateGC\0")?,
                free_gc: sym(handle, b"XFreeGC\0")?,
                create_pixmap: sym(handle, b"XCreatePixmap\0")?,
                free_pixmap: sym(handle, b"XFreePixmap\0")?,
                copy_area: sym(handle, b"XCopyArea\0")?,
                set_foreground: sym(handle, b"XSetForeground\0")?,
                fill_rectangle: sym(handle, b"XFillRectangle\0")?,
                draw_rectangle: sym(handle, b"XDrawRectangle\0")?,
                draw_line: sym(handle, b"XDrawLine\0")?,
                draw_string: sym(handle, b"XDrawString\0")?,
                load_font: sym(handle, b"XLoadFont\0")?,
                unload_font: sym(handle, b"XUnloadFont\0")?,
                set_font: sym(handle, b"XSetFont\0")?,
                lookup_keysym: sym(handle, b"XLookupKeysym\0")?,
                create_font_cursor: sym(handle, b"XCreateFontCursor\0"),
                define_cursor: sym(handle, b"XDefineCursor\0"),
                undefine_cursor: sym(handle, b"XUndefineCursor\0"),
                free_cursor: sym(handle, b"XFreeCursor\0"),
            })
        }
    }
}

// Theme palette (24-bit TrueColor 0xRRGGBB)
const BG: c_ulong = 0x0b0f14;
const PANEL: c_ulong = 0x121821;
const PANEL2: c_ulong = 0x171f2b;
const BORDER: c_ulong = 0x253244;
const TEXT: c_ulong = 0xe6edf5;
const MUTED: c_ulong = 0x8b9bb0;
const ACCENT: c_ulong = 0x38bdf8;
const ACCENT_BG: c_ulong = 0x10293d;
const OK: c_ulong = 0x22c55e;
const OK_BG: c_ulong = 0x0f291c;
const WARN: c_ulong = 0xf59e0b;
const HOT: c_ulong = 0xef4444;
const GPU: c_ulong = 0xa855f7;
const GPU_TEXT: c_ulong = 0xd8b4fe;
const CACHED: c_ulong = 0x2563eb;
const TRACK: c_ulong = 0x1a2330;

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

struct Canvas<'a> {
    x11: &'a X11Lib,
    dpy: *mut Display,
    buf: Drawable,
    gc: GC,
    font_reg: Font,
    font_bold: Font,
    font_big: Font,
    mouse_x: i32,
    mouse_y: i32,
    hits: Vec<HitRect>,
    hovers: Vec<HoverZone>,
}

impl<'a> Canvas<'a> {
    fn fill(&self, x: i32, y: i32, w: i32, h: i32, color: c_ulong) {
        if w <= 0 || h <= 0 {
            return;
        }
        unsafe {
            (self.x11.set_foreground)(self.dpy, self.gc, color);
            (self.x11.fill_rectangle)(self.dpy, self.buf, self.gc, x, y, w as c_uint, h as c_uint);
        }
    }

    fn stroke(&self, x: i32, y: i32, w: i32, h: i32, color: c_ulong) {
        if w <= 1 || h <= 1 {
            return;
        }
        unsafe {
            (self.x11.set_foreground)(self.dpy, self.gc, color);
            (self.x11.draw_rectangle)(
                self.dpy,
                self.buf,
                self.gc,
                x,
                y,
                (w - 1) as c_uint,
                (h - 1) as c_uint,
            );
        }
    }

    fn hline(&self, x1: i32, x2: i32, y: i32, color: c_ulong) {
        unsafe {
            (self.x11.set_foreground)(self.dpy, self.gc, color);
            (self.x11.draw_line)(self.dpy, self.buf, self.gc, x1, y, x2, y);
        }
    }

    fn text(&self, x: i32, y: i32, s: &str, color: c_ulong, font: Font) {
        if s.is_empty() {
            return;
        }
        // XDrawString renders single-byte ASCII cleanly; map each non-ASCII char to 1 '?'
        let ascii: Vec<u8> = s
            .chars()
            .map(|ch| {
                if ch.is_ascii() && !ch.is_control() {
                    ch as u8
                } else {
                    b'?'
                }
            })
            .collect();
        unsafe {
            (self.x11.set_font)(self.dpy, self.gc, font);
            (self.x11.set_foreground)(self.dpy, self.gc, color);
            (self.x11.draw_string)(
                self.dpy,
                self.buf,
                self.gc,
                x,
                y,
                ascii.as_ptr() as *const c_char,
                ascii.len() as c_int,
            );
        }
    }

    fn is_hovered(&self, x: i32, y: i32, w: i32, h: i32) -> bool {
        self.mouse_x >= x
            && self.mouse_x <= x + w
            && self.mouse_y >= y
            && self.mouse_y <= y + h
    }

    #[allow(clippy::too_many_arguments)]
    fn text_trunc(&self, x: i32, y: i32, s: &str, max_px: i32, char_w: i32, color: c_ulong, font: Font) {
        if max_px <= char_w {
            return;
        }
        let max_chars = (max_px / char_w) as usize;
        let clean: String = s
            .chars()
            .map(|c| if c.is_ascii() && !c.is_control() { c } else { '?' })
            .collect();
        if clean.len() <= max_chars {
            self.text(x, y, &clean, color, font);
        } else if max_chars > 2 {
            let cut = format!("{}..", &clean[..max_chars - 2]);
            self.text(x, y, &cut, color, font);
        } else {
            self.text(x, y, &clean[..max_chars], color, font);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn button(&mut self, x: i32, y: i32, w: i32, h: i32, label: &str, active: bool, action: HitAction) {
        let hovered = self.is_hovered(x, y, w, h);
        let bg = if active {
            ACCENT
        } else if hovered {
            0x1f2b3c
        } else {
            PANEL2
        };
        let fg = if active { 0x04131c } else { TEXT };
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
        self.text(tx, y + h - 7, label, fg, self.font_bold);
        self.hits.push(HitRect { x, y, w, h, action });
    }

    fn bar(&self, x: i32, y: i32, w: i32, h: i32, pct: f64, fill_color: c_ulong) {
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
}

fn hit_index_at(hits: &[HitRect], mx: i32, my: i32) -> Option<usize> {
    if mx < 0 || my < 0 {
        return None;
    }
    hits.iter()
        .position(|h| mx >= h.x && mx <= h.x + h.w && my >= h.y && my <= h.y + h.h)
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

fn update_hand_cursor(
    x11: &X11Lib,
    dpy: *mut Display,
    win: Window,
    hand_cursor: Cursor,
    active: &mut bool,
    want_hand: bool,
) {
    if hand_cursor == 0 || *active == want_hand {
        return;
    }
    if want_hand {
        if let Some(define) = x11.define_cursor {
            unsafe {
                define(dpy, win, hand_cursor);
                (x11.flush)(dpy);
            }
            *active = true;
        }
    } else if let Some(undefine) = x11.undefine_cursor {
        unsafe {
            undefine(dpy, win);
            (x11.flush)(dpy);
        }
        *active = false;
    }
}

pub fn run_native_x11_gui(interval_ms: u64, ssh_mgr: Arc<SshManager>, probe_ssh: bool) -> Result<(), String> {
    if !has_x11_display() {
        return Err("no X11 DISPLAY available".to_string());
    }
    let x11 = X11Lib::open().ok_or("failed to load libX11.so.6")?;
    let dpy = unsafe { (x11.open_display)(std::ptr::null()) };
    if dpy.is_null() {
        return Err("XOpenDisplay failed".to_string());
    }

    let screen = unsafe { (x11.default_screen)(dpy) };
    let root = unsafe { (x11.root_window)(dpy, screen) };
    let depth = unsafe { (x11.default_depth)(dpy, screen) };

    let mut win_w: i32 = 1320;
    let mut win_h: i32 = 820;

    let win = unsafe {
        (x11.create_simple_window)(
            dpy,
            root,
            60,
            40,
            win_w as c_uint,
            win_h as c_uint,
            0,
            BG,
            BG,
        )
    };
    // Use pure ASCII for legacy XStoreName (Latin-1 only) and UTF8_STRING for _NET_WM_NAME
    let ascii_title = CString::new("ncue - Node + CUE").unwrap();
    unsafe {
        (x11.store_name)(dpy, win, ascii_title.as_ptr());
        if let Some(change_prop) = x11.change_property {
            let prop_mode_replace: c_int = 0;
            let net_wm_name = (x11.intern_atom)(dpy, c"_NET_WM_NAME".as_ptr(), 0);
            let utf8_string = (x11.intern_atom)(dpy, c"UTF8_STRING".as_ptr(), 0);
            let title_bytes = b"ncue - Node + CUE";
            if net_wm_name != 0 && utf8_string != 0 {
                change_prop(
                    dpy,
                    win,
                    net_wm_name,
                    utf8_string,
                    8,
                    prop_mode_replace,
                    title_bytes.as_ptr(),
                    title_bytes.len() as c_int,
                );
            }
            let wm_class = (x11.intern_atom)(dpy, c"WM_CLASS".as_ptr(), 0);
            let xa_string: Atom = 31;
            let class_bytes = b"ncue\0ncue\0";
            if wm_class != 0 {
                change_prop(
                    dpy,
                    win,
                    wm_class,
                    xa_string,
                    8,
                    prop_mode_replace,
                    class_bytes.as_ptr(),
                    class_bytes.len() as c_int,
                );
            }
        }
        (x11.select_input)(
            dpy,
            win,
            EXPOSURE_MASK
                | KEY_PRESS_MASK
                | BUTTON_PRESS_MASK
                | POINTER_MOTION_MASK
                | LEAVE_WINDOW_MASK
                | STRUCTURE_NOTIFY_MASK,
        );
    }

    let wm_delete_name = CString::new("WM_DELETE_WINDOW").unwrap();
    let mut wm_delete = unsafe { (x11.intern_atom)(dpy, wm_delete_name.as_ptr(), 0) };
    unsafe {
        (x11.set_wm_protocols)(dpy, win, &mut wm_delete, 1);
        (x11.map_window)(dpy, win);
        (x11.flush)(dpy);
    }

    let gc = unsafe { (x11.create_gc)(dpy, win, 0, std::ptr::null_mut()) };
    let font_reg = load_first_font(&x11, dpy, &["8x13", "7x14", "fixed"]);
    let font_bold = load_first_font(&x11, dpy, &["8x13bold", "7x14bold", "8x13", "fixed"]);
    let font_big = load_first_font(&x11, dpy, &["10x20", "9x15bold", "8x13bold", "fixed"]);
    let hand_cursor: Cursor = match x11.create_font_cursor {
        Some(create_cur) => unsafe { create_cur(dpy, XC_HAND2) },
        None => 0,
    };
    let mut hand_cursor_active = false;

    let mut backbuf = unsafe {
        (x11.create_pixmap)(dpy, win, win_w as c_uint, win_h as c_uint, depth as c_uint)
    };

    // Prime collectors & optionally probe SSH nodes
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

    // Background telemetry sampler (never blocks X11 UI thread)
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

    let mut ui = UiState {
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
    };
    let mut hits: Vec<HitRect> = Vec::new();
    let mut hovers: Vec<HoverZone> = Vec::new();
    let mut running = true;
    let mut ev = XEvent { pad: [0; 24] };

    while running {
        while unsafe { (x11.pending)(dpy) } > 0 {
            unsafe {
                (x11.next_event)(dpy, &mut ev);
            }
            let ev_type = unsafe { ev.r#type };
            match ev_type {
                EXPOSE => {
                    dirty.store(true, Ordering::Release);
                }
                MOTION_NOTIFY => {
                    let me = unsafe { ev.xmotion };
                    ui.mouse_x = me.x;
                    ui.mouse_y = me.y;
                    let next_hover = hovers
                        .iter()
                        .find(|z| {
                            me.x >= z.x && me.x <= z.x + z.w && me.y >= z.y && me.y <= z.y + z.h
                        })
                        .map(|z| z.id);
                    let next_hit = hit_index_at(&hits, me.x, me.y);
                    update_hand_cursor(
                        &x11,
                        dpy,
                        win,
                        hand_cursor,
                        &mut hand_cursor_active,
                        next_hit.is_some(),
                    );
                    if next_hover != ui.hovered_id || next_hit != ui.hovered_hit {
                        ui.hovered_id = next_hover;
                        ui.hovered_hit = next_hit;
                        dirty.store(true, Ordering::Release);
                    }
                }
                LEAVE_NOTIFY => {
                    ui.mouse_x = -1;
                    ui.mouse_y = -1;
                    update_hand_cursor(&x11, dpy, win, hand_cursor, &mut hand_cursor_active, false);
                    if ui.hovered_id.is_some() || ui.hovered_hit.is_some() {
                        ui.hovered_id = None;
                        ui.hovered_hit = None;
                        dirty.store(true, Ordering::Release);
                    }
                }
                CONFIGURE_NOTIFY => {
                    let cfg = unsafe { ev.xconfigure };
                    let nw = cfg.width.max(760);
                    let nh = cfg.height.max(480);
                    if nw != win_w || nh != win_h {
                        win_w = nw;
                        win_h = nh;
                        unsafe {
                            (x11.free_pixmap)(dpy, backbuf);
                            backbuf = (x11.create_pixmap)(
                                dpy,
                                win,
                                win_w as c_uint,
                                win_h as c_uint,
                                depth as c_uint,
                            );
                        }
                        dirty.store(true, Ordering::Release);
                    }
                }
                CLIENT_MESSAGE => {
                    let cm = unsafe { ev.xclient };
                    if cm.data[0] as Atom == wm_delete {
                        running = false;
                    }
                }
                KEY_PRESS => {
                    let mut ke = unsafe { ev.xkey };
                    let shifted = (ke.state & 1) != 0;
                    let ks = unsafe { (x11.lookup_keysym)(&mut ke, if shifted { 1 } else { 0 }) };
                    if ui.search_active {
                        match ks {
                            XK_ESCAPE => {
                                ui.search_active = false;
                                ui.search_query.clear();
                                ui.proc_scroll = 0;
                            }
                            XK_RETURN => {
                                ui.search_active = false;
                            }
                            XK_BACKSPACE => {
                                ui.search_query.pop();
                                ui.proc_scroll = 0;
                            }
                            0x20..=0x7e if ui.search_query.len() < 48 => {
                                ui.search_query.push((ks as u8) as char);
                                ui.proc_scroll = 0;
                            }
                            _ => {}
                        }
                        dirty.store(true, Ordering::Release);
                        continue;
                    }
                    match ks {
                        0x71 | 0x51 => running = false, // q / Q
                        0x3f | 0x68 | 0x48 => ui.show_help = !ui.show_help, // ? / h / H
                        0x2f => {
                            // / starts inline search
                            ui.show_help = false;
                            ui.search_active = true;
                            ui.tab = ViewTab::Local;
                        }
                        XK_BACKSPACE => {
                            if ui.group_filter.take().is_some() || !ui.search_query.is_empty() {
                                ui.search_query.clear();
                                ui.proc_scroll = 0;
                            } else if let Some(cur) = ui.active_remote.clone() {
                                if let Some((head, _)) = cur.split_once('/') {
                                    ui.active_remote = Some(head.to_string());
                                    *focused_remote.lock().unwrap() = Some(head.to_string());
                                    ssh_mgr.probe_one_async(head);
                                } else {
                                    ui.active_remote = None;
                                    *focused_remote.lock().unwrap() = None;
                                }
                                reset_host_view_state(&mut ui);
                            }
                        }
                        0x31 => {
                            ui.tab = ViewTab::Local;
                            ui.active_remote = None;
                            reset_host_view_state(&mut ui);
                            *focused_remote.lock().unwrap() = None;
                        }
                        0x32 => ui.tab = ViewTab::Ssh,
                        0x6d | 0x4d => {
                            ui.sort = SortBy::Mem;
                            ui.proc_scroll = 0;
                        }
                        0x63 | 0x43 => {
                            ui.sort = SortBy::Cpu;
                            ui.proc_scroll = 0;
                        }
                        0x67 | 0x47 => {
                            ui.sort = SortBy::Gpu;
                            ui.proc_scroll = 0;
                        }
                        0x70 | 0x50 => {
                            ui.sort = SortBy::Pid;
                            ui.proc_scroll = 0;
                        }
                        0x73 | 0x53 => {
                            ssh_mgr.refresh_discovery();
                            ssh_mgr.probe_all_async();
                        }
                        0x20 => {
                            ui.paused = !ui.paused;
                            paused_flag.store(ui.paused, Ordering::Relaxed);
                        }
                        0x77 | 0x57 => launch_web_companion(),
                        0x74 | 0x54 => {
                            ui.tree_mode = !ui.tree_mode;
                            ui.proc_scroll = 0;
                        }
                        0x65 | 0x45 => {
                            ui.expand_all = !ui.expand_all;
                            if !ui.expand_all {
                                ui.expanded_pids.clear();
                            }
                            ui.proc_scroll = 0;
                        }
                        XK_ESCAPE => {
                            if ui.show_help {
                                ui.show_help = false;
                            } else {
                                running = false;
                            }
                        }
                        XK_UP => match ui.tab {
                            ViewTab::Local => ui.proc_scroll = ui.proc_scroll.saturating_sub(1),
                            ViewTab::Ssh => ui.node_scroll = ui.node_scroll.saturating_sub(1),
                        },
                        XK_DOWN => match ui.tab {
                            ViewTab::Local => ui.proc_scroll = ui.proc_scroll.saturating_add(1),
                            ViewTab::Ssh => ui.node_scroll = ui.node_scroll.saturating_add(1),
                        },
                        XK_PAGE_UP => match ui.tab {
                            ViewTab::Local => ui.proc_scroll = ui.proc_scroll.saturating_sub(10),
                            ViewTab::Ssh => ui.node_scroll = ui.node_scroll.saturating_sub(10),
                        },
                        XK_PAGE_DOWN => match ui.tab {
                            ViewTab::Local => ui.proc_scroll = ui.proc_scroll.saturating_add(10),
                            ViewTab::Ssh => ui.node_scroll = ui.node_scroll.saturating_add(10),
                        },
                        _ => {}
                    }
                    dirty.store(true, Ordering::Release);
                }
                BUTTON_PRESS => {
                    let be = unsafe { ev.xbutton };
                    match be.button {
                        1 => {
                            if ui.show_help {
                                ui.show_help = false;
                                ui.hovered_id = None;
                                ui.hovered_hit = None;
                                dirty.store(true, Ordering::Release);
                            } else {
                                for h in &hits {
                                    if be.x >= h.x
                                        && be.x <= h.x + h.w
                                        && be.y >= h.y
                                        && be.y <= h.y + h.h
                                    {
                                        match &h.action {
                                            HitAction::Tab(t) => ui.tab = *t,
                                            HitAction::FocusLocal => {
                                                ui.tab = ViewTab::Local;
                                                ui.active_remote = None;
                                                reset_host_view_state(&mut ui);
                                                *focused_remote.lock().unwrap() = None;
                                            }
                                            HitAction::FocusRemote(alias) => {
                                                ui.tab = ViewTab::Local;
                                                let changed = ui.active_remote.as_deref() != Some(alias.as_str());
                                                ui.active_remote = Some(alias.clone());
                                                if changed {
                                                    reset_host_view_state(&mut ui);
                                                }
                                                *focused_remote.lock().unwrap() = Some(alias.clone());
                                                ssh_mgr.probe_one_async(alias);
                                            }
                                            HitAction::FocusJump(jump, node) => {
                                                let alias = ssh_mgr.ensure_jump_node(jump, node);
                                                ui.tab = ViewTab::Local;
                                                let changed = ui.active_remote.as_deref() != Some(alias.as_str());
                                                ui.active_remote = Some(alias.clone());
                                                if changed {
                                                    reset_host_view_state(&mut ui);
                                                }
                                                *focused_remote.lock().unwrap() = Some(alias.clone());
                                                ssh_mgr.probe_one_async(&alias);
                                            }
                                            HitAction::Sort(s) => {
                                                ui.sort = *s;
                                                ui.proc_scroll = 0;
                                            }
                                            HitAction::ProbeAll => {
                                                ssh_mgr.refresh_discovery();
                                                ssh_mgr.probe_all_async();
                                            }
                                            HitAction::ProbeOne(alias) => {
                                                ssh_mgr.probe_one_async(alias);
                                            }
                                            HitAction::TogglePause => {
                                                ui.paused = !ui.paused;
                                                paused_flag.store(ui.paused, Ordering::Relaxed);
                                            }
                                            HitAction::OpenWeb => launch_web_companion(),
                                            HitAction::SelectGroup(name) => {
                                                if ui.group_filter.as_deref() == Some(name.as_str()) {
                                                    ui.group_filter = None;
                                                } else {
                                                    ui.group_filter = Some(name.clone());
                                                }
                                                ui.proc_scroll = 0;
                                            }
                                            HitAction::ClearFilter => {
                                                ui.group_filter = None;
                                                ui.search_query.clear();
                                                ui.search_active = false;
                                                ui.proc_scroll = 0;
                                            }
                                            HitAction::ToggleHelp => {
                                                ui.show_help = !ui.show_help;
                                            }
                                            HitAction::StartSearch => {
                                                ui.show_help = false;
                                                ui.search_active = !ui.search_active;
                                            }
                                            HitAction::ToggleTreeNode(pid) => {
                                                if ui.expand_all {
                                                    ui.expand_all = false;
                                                    ui.expanded_pids.clear();
                                                } else if !ui.expanded_pids.remove(pid) {
                                                    ui.expanded_pids.insert(*pid);
                                                }
                                            }
                                            HitAction::ToggleTreeMode => {
                                                ui.tree_mode = !ui.tree_mode;
                                                ui.proc_scroll = 0;
                                            }
                                            HitAction::ToggleExpandAll => {
                                                ui.expand_all = !ui.expand_all;
                                                if !ui.expand_all {
                                                    ui.expanded_pids.clear();
                                                }
                                                ui.proc_scroll = 0;
                                            }
                                        }
                                        dirty.store(true, Ordering::Release);
                                        break;
                                    }
                                }
                            }
                        }
                        4 if !ui.show_help => {
                            // Mouse wheel up (routed by hovered panel)
                            if ui.tab == ViewTab::Local {
                                if ui.group_rect.contains(be.x, be.y) {
                                    ui.group_scroll = ui.group_scroll.saturating_sub(2);
                                } else if ui.slurm_node_rect.contains(be.x, be.y) {
                                    ui.slurm_node_scroll = ui.slurm_node_scroll.saturating_sub(2);
                                } else if ui.slurm_job_rect.contains(be.x, be.y) {
                                    ui.slurm_job_scroll = ui.slurm_job_scroll.saturating_sub(2);
                                } else {
                                    ui.proc_scroll = ui.proc_scroll.saturating_sub(3);
                                }
                            } else {
                                ui.node_scroll = ui.node_scroll.saturating_sub(2);
                            }
                            dirty.store(true, Ordering::Release);
                        }
                        5 if !ui.show_help => {
                            // Mouse wheel down (routed by hovered panel)
                            if ui.tab == ViewTab::Local {
                                if ui.group_rect.contains(be.x, be.y) {
                                    ui.group_scroll = ui.group_scroll.saturating_add(2);
                                } else if ui.slurm_node_rect.contains(be.x, be.y) {
                                    ui.slurm_node_scroll = ui.slurm_node_scroll.saturating_add(2);
                                } else if ui.slurm_job_rect.contains(be.x, be.y) {
                                    ui.slurm_job_scroll = ui.slurm_job_scroll.saturating_add(2);
                                } else {
                                    ui.proc_scroll = ui.proc_scroll.saturating_add(3);
                                }
                            } else {
                                ui.node_scroll = ui.node_scroll.saturating_add(2);
                            }
                            dirty.store(true, Ordering::Release);
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }

        if dirty.swap(false, Ordering::Acquire) {
            let snap = shared_snap.lock().unwrap();
            let (render_mx, render_my) = if ui.show_help {
                (-1, -1)
            } else {
                (ui.mouse_x, ui.mouse_y)
            };
            let mut canvas = Canvas {
                x11: &x11,
                dpy,
                buf: backbuf,
                gc,
                font_reg,
                font_bold,
                font_big,
                mouse_x: render_mx,
                mouse_y: render_my,
                hits: Vec::with_capacity(96),
                hovers: Vec::with_capacity(96),
            };
            render_frame(&mut canvas, win_w, win_h, &snap, &mut ui);
            if ui.show_help {
                canvas.hits.clear();
                canvas.hovers.clear();
                canvas.mouse_x = ui.mouse_x;
                canvas.mouse_y = ui.mouse_y;
                draw_help_overlay(&mut canvas, win_w, win_h);
            } else if let Some(hid) = ui.hovered_id {
                if let Some(zone) = canvas.hovers.iter().find(|z| z.id == hid).cloned() {
                    draw_tooltip(&canvas, win_w, win_h, &zone, ui.mouse_x, ui.mouse_y);
                }
            }
            hits = canvas.hits;
            hovers = canvas.hovers;
            ui.hovered_hit = hit_index_at(&hits, ui.mouse_x, ui.mouse_y);
            update_hand_cursor(
                &x11,
                dpy,
                win,
                hand_cursor,
                &mut hand_cursor_active,
                ui.hovered_hit.is_some(),
            );
            drop(snap);

            unsafe {
                (x11.copy_area)(
                    dpy,
                    backbuf,
                    win,
                    gc,
                    0,
                    0,
                    win_w as c_uint,
                    win_h as c_uint,
                    0,
                    0,
                );
                (x11.flush)(dpy);
            }
        }

        thread::sleep(Duration::from_millis(20));
    }

    stop_flag.store(true, Ordering::Relaxed);
    unsafe {
        if hand_cursor != 0 {
            if let Some(undefine) = x11.undefine_cursor {
                undefine(dpy, win);
            }
            if let Some(free_cur) = x11.free_cursor {
                free_cur(dpy, hand_cursor);
            }
        }
        if font_reg != 0 {
            let _ = (x11.unload_font)(dpy, font_reg);
        }
        if font_bold != 0 && font_bold != font_reg {
            let _ = (x11.unload_font)(dpy, font_bold);
        }
        if font_big != 0 && font_big != font_bold && font_big != font_reg {
            let _ = (x11.unload_font)(dpy, font_big);
        }
        (x11.free_pixmap)(dpy, backbuf);
        (x11.free_gc)(dpy, gc);
        (x11.destroy_window)(dpy, win);
        (x11.close_display)(dpy);
    }
    let _ = sampler_handle.join();
    Ok(())
}

fn load_first_font(x11: &X11Lib, dpy: *mut Display, names: &[&str]) -> Font {
    for &n in names {
        if let Ok(c) = CString::new(n) {
            let f = unsafe { (x11.load_font)(dpy, c.as_ptr()) };
            if f != 0 {
                return f;
            }
        }
    }
    0
}

fn launch_web_companion() {
    if let Ok(exe) = std::env::current_exe() {
        // Spawn non-blocking and reap on a tiny background thread so X11 never freezes or leaves zombies
        if let Ok(mut child) = Command::new(exe)
            .arg("web")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            let _ = thread::Builder::new()
                .name("ncue-web-reap".into())
                .stack_size(128 * 1024)
                .spawn(move || {
                    let _ = child.wait();
                });
        }
    }
}

fn render_frame(c: &mut Canvas<'_>, w: i32, h: i32, snap: &DashboardSnapshot, ui: &mut UiState) {
    c.fill(0, 0, w, h, BG);

    // Top Header Bar (44px)
    c.fill(0, 0, w, 44, PANEL);
    c.hline(0, w, 44, BORDER);

    // Live dot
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
            if rn.hostname.is_empty() { &rn.target } else { &rn.hostname },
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
        format!(
            "{}  up {}  load {:.2} {:.2} {:.2}",
            l.hostname,
            fmt_uptime(l.uptime_sec),
            l.load_1,
            l.load_5,
            l.load_15
        )
    };
    // Self RSS badge & right-aligned controls FIRST so host_info never overlaps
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
        c.button(rx, 10, 84, 24, "RE-PROBE", false, HitAction::ProbeOne(rn.alias.clone()));
        if let Some(ref jump) = rn.jump_host {
            let back_lbl = format!("< {}", trunc_ascii(jump, 10));
            let bw = (back_lbl.len() as i32) * 8 + 14;
            rx -= bw + 6;
            c.button(rx, 10, bw, 24, &back_lbl, false, HitAction::FocusRemote(jump.clone()));
        }
    } else {
        c.button(rx, 10, 84, 24, "PROBE SSH", false, HitAction::ProbeAll);
    }

    // View Tabs
    let online_cnt = snap.nodes.iter().filter(|n| n.status == "online").count();
    let ssh_lbl = format!("SSH {}/{}", online_cnt, snap.nodes.len());
    let ssh_w = (ssh_lbl.len() as i32) * 8 + 16;
    rx -= ssh_w + 10;
    c.button(rx, 10, ssh_w, 24, &ssh_lbl, ui.tab == ViewTab::Ssh, HitAction::Tab(ViewTab::Ssh));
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

    // Draw self RSS pill only when it fits comfortably without squeezing host_info
    let pill_x = rx - rss_w - 10;
    let host_right_bound = if pill_x > 340 {
        c.fill(pill_x, 11, rss_w, 22, OK_BG);
        c.stroke(pill_x, 11, rss_w, 22, 0x1e4d32);
        c.text(pill_x + 7, 26, &rss_lbl, 0x86efac, c.font_reg);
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
                let host = HostView {
                    local: &view,
                    gpus: &rn.gpus,
                    nodes: &snap.nodes,
                    remote_meta: Some(rn),
                };
                render_host_dashboard(c, w, h, &host, ui);
            } else {
                let host = HostView {
                    local: &snap.local,
                    gpus: &snap.gpus,
                    nodes: &snap.nodes,
                    remote_meta: None,
                };
                render_host_dashboard(c, w, h, &host, ui);
            }
        }
        ViewTab::Ssh => render_ssh_view(c, w, h, snap, ui),
    }
}

struct HostView<'a> {
    local: &'a LocalSnapshot,
    gpus: &'a [GpuInfo],
    nodes: &'a [RemoteNodeSnapshot],
    remote_meta: Option<&'a RemoteNodeSnapshot>,
}

fn render_host_dashboard(c: &mut Canvas<'_>, w: i32, h: i32, host: &HostView<'_>, ui: &mut UiState) {
    let l = host.local;
    let gpus = host.gpus;
    let nodes = host.nodes;
    let remote_meta = host.remote_meta;
    let pad = 12;
    let gap = 10;

    // 1) KPI Row (y = 54, height = 136)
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
    c.panel(mx, kpi_y, mem_w, kpi_h, "MEMORY (RAM / SWAP)", &avail_lbl);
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
    c.text(mx + mem_w - (abs_lbl.len() as i32) * 8 - 12, kpi_y + 52, &abs_lbl, TEXT, c.font_bold);

    // Segmented RAM bar (used + cached)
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
        "Swap: {} / {}",
        fmt_kib(l.mem.swap_used_kib),
        fmt_kib(l.mem.swap_total_kib)
    );
    c.text(mx + 12, kpi_y + 98, &swap_lbl, MUTED, c.font_reg);
    if let Some(top) = l.command_groups.first() {
        let hog = format!("Top cmd: {} ({}, x{})", top.name, fmt_kib(top.rss_kib), top.count);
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

    // Per-core live vertical bar graph (or honest single total bar for remote hosts)
    let chart_x = cx + 12;
    let chart_y = kpi_y + 66;
    let chart_w = cpu_w - 24;
    let chart_h = 54;
    c.fill(chart_x, chart_y, chart_w, chart_h, BG);
    c.stroke(chart_x, chart_y, chart_w, chart_h, 0x1b2432);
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
            let bh = (((pct.clamp(0.0, 100.0) / 100.0) * (chart_h - 6) as f64).round() as i32).max(2);
            c.fill(bx, chart_y + chart_h - 3 - bh, bw, bh, pct_color(pct));
            drawn += 1;
        }
        if drawn < l.cpu_cores_pct.len() {
            let rem = l.cpu_cores_pct.len() - drawn;
            let badge = format!("+{rem}");
            let badge_w = (badge.len() as i32) * 8 + 8;
            let bx = chart_x + chart_w - badge_w - 3;
            let by = chart_y + 3;
            c.fill(bx, by, badge_w, 16, 0x0d1520);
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

    // -- GPU Card (supports 1-2 GPUs detailed or 3-8 GPUs compact 2-col grid) --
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
                c.text_trunc(gx + 12, kpi_y + 58, &format!("Host is {}", rn.status), gpu_w - 24, 8, status_color(&rn.status), c.font_reg);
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
            let right = format!("{}% {}C {:.0}/{:.0}W", g.util_pct, g.temp_c, g.power_w, g.power_limit_w);
            let rw = (right.len() as i32) * 8;
            let title = format!("GPU{} {}", g.index, g.name);
            c.text_trunc(gx + 12, gy, &title, (gpu_w - rw - 28).max(32), 8, TEXT, c.font_bold);
            c.text(gx + gpu_w - rw - 12, gy, &right, GPU_TEXT, c.font_bold);

            c.bar(gx + 12, gy + 5, gpu_w - 24, if compact_two { 7 } else { 10 }, vram_pct, GPU);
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
        // Compact 2-column grid for multi-GPU servers (up to 8 GPUs)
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
            c.text_trunc(cx0, cy0 + 11, &lbl, cell_w, 8, if vp >= 50.0 { GPU_TEXT } else { TEXT }, c.font_reg);
            c.bar(cx0, cy0 + 15, cell_w, 5, vp, if vp >= 85.0 { HOT } else { GPU });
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
                    0x2c1215,
                    HOT,
                    0xfecaca,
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

    // 1.5) Optional Slurm Cluster Section (auto-shown when remote host has Slurm)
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

    // 2) Main Split Area (y = split_y .. h - footer - pad)
    let split_h = (h - split_y - footer_h - pad - gap).max(110);
    let left_w = ((w - pad * 2 - gap) * 35) / 100;
    let right_w = w - pad * 2 - gap - left_w;

    // -- Left Panel: TOP MEMORY COMMANDS (HOST | GPU split) --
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
        c.stroke(lx + 8, ry, left_w - 20, row_h - 4, if is_sel || is_hov { ACCENT } else { 0x1b2432 });

        let name_lbl = format!("{} (x{})", g.name, g.count);
        let gpu_part = if g.gpu_mem_mib > 0 {
            let kind = if g.gpu_kind.is_empty() {
                String::new()
            } else if g.gpu_devs.is_empty() {
                format!(" [{}]", g.gpu_kind)
            } else {
                format!(" [{} {}]", g.gpu_kind, g.gpu_devs)
            };
            format!("{} {}", fmt_mib(g.gpu_mem_mib), kind).trim_end().to_string()
        } else {
            "-".to_string()
        };
        let host_part = format!("H:{}", fmt_kib(g.rss_kib));
        let right_lbl = format!("{host_part} | G:{gpu_part}");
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

        // Vertically-aligned split bar: Left half = Host RAM (cyan), Right half = GPU VRAM (purple)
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
        c.bar(bx + half + 6, by, half, 5, gpu_pct, GPU);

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

    // -- Right Panel: PROCESS TREE (collapsed by default) or FLAT TOP --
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

    // Header buttons in process panel (laid out right-to-left before truncating title)
    let mut bx = rx + right_w - 10;
    for (s, lbl) in [(SortBy::Pid, "PID"), (SortBy::Gpu, "GPU"), (SortBy::Cpu, "CPU"), (SortBy::Mem, "MEM")] {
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
            let row_bg = if is_hovered {
                ACCENT_BG
            } else if idx % 2 == 1 {
                0x0f151d
            } else {
                PANEL
            };
            if is_hovered || idx % 2 == 1 {
                c.fill(rx + 8, py - 14, right_w - 16, p_row_h, row_bg);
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
                trunc_ascii(&p.user, 8),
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
                0xfca5a5
            } else if mem_pct_tree >= 5.0 || row.display_cpu_pct >= 25.0 {
                0xfcd34d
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
        // Flat top mode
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
            SortBy::Cpu => procs.sort_by(|a, b| b.cpu_pct.total_cmp(&a.cpu_pct).then_with(|| b.rss_kib.cmp(&a.rss_kib))),
            SortBy::Gpu => procs.sort_by(|a, b| b.gpu_mem_mib.cmp(&a.gpu_mem_mib).then_with(|| b.rss_kib.cmp(&a.rss_kib))),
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
                c.fill(rx + 8, py - 14, right_w - 16, p_row_h, if is_hovered { ACCENT_BG } else { 0x0f151d });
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
                trunc_ascii(&p.user, 8),
                fmt_kib(p.rss_kib),
                p.mem_pct,
                swap_s,
                p.cpu_pct,
                gpu_s,
                p.threads.min(999)
            );
            let row_clr = if p.mem_pct >= 15.0 || p.cpu_pct >= 80.0 {
                0xfca5a5
            } else if p.mem_pct >= 5.0 || p.cpu_pct >= 25.0 {
                0xfcd34d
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
                    if p.gpu_mem_mib > 0 { format!("{} {}", fmt_mib(p.gpu_mem_mib), p.gpu_kind) } else { "-".into() },
                    p.cpu_pct,
                    p.threads
                ),
                cwd: p.cwd.clone(),
                cmdline: p.cmdline.clone(),
            });
            py += p_row_h;
        }
    }

    // 3) Bottom Node Switcher Bar (LOCAL + SSH NODES)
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
            0x1f2b3c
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
                    0x1f2b3c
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
            c.text(nx + 20, fy + 27, &txt, TEXT, if is_sel { c.font_bold } else { c.font_reg });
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

fn slurm_state_color(st: &str) -> c_ulong {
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
    c: &mut Canvas<'_>,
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

    // Left: SLURM NODES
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
            c.fill(x + 8, ny, left_w - 16, row_h, if is_hov { ACCENT_BG } else { 0x0f151d });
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
            c.text(x + 24, ny + 15, &trunc_ascii(&sn.name, 7), TEXT, c.font_bold);
            c.text(x + 84, ny + 15, &trunc_ascii(&sn.partitions, 7), MUTED, c.font_reg);
            c.text(x + 144, ny + 15, &trunc_ascii(&sn.state, 7), st_clr, c.font_bold);
            c.text(x + 204, ny + 15, &cpu_s, pct_color(cpu_pct), c.font_reg);
            x + 256
        } else {
            c.text(x + 24, ny + 15, &trunc_ascii(&sn.name, 8), TEXT, c.font_bold);
            c.text(x + 92, ny + 15, &trunc_ascii(&sn.partitions, 8), MUTED, c.font_reg);
            c.text(x + 168, ny + 15, &trunc_ascii(&sn.state, 8), st_clr, c.font_bold);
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

    // Right: SLURM JOBS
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
            c.fill(rx + 8, jy, right_w - 16, j_row_h, if is_hov { ACCENT_BG } else { 0x0f151d });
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
            trunc_ascii(&job.job_id, 7),
            trunc_ascii(&job.user, 8),
            trunc_ascii(&job.partition, 6),
            trunc_ascii(&job.state, 2),
            trunc_ascii(&job.elapsed, 8),
            job.cpus,
            trunc_ascii(&job.mem, 5),
            gpu_s,
            trunc_ascii(&where_s, 8),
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

fn draw_help_overlay(c: &mut Canvas<'_>, w: i32, h: i32) {
    let bw = 540.min(w - 40);
    let bh = 310.min(h - 40);
    let bx = (w - bw) / 2;
    let by = (h - bh) / 2;
    c.fill(bx, by, bw, bh, 0x0d1520);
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

fn render_ssh_view(c: &mut Canvas<'_>, w: i32, h: i32, snap: &DashboardSnapshot, ui: &mut UiState) {
    let pad = 12;
    let y = 54;
    let vh = (h - y - pad).max(200);
    let vw = w - pad * 2;

    let cnt_lbl = format!("{} hosts | click any node to open full dashboard view", snap.nodes.len());
    c.panel(pad, y, vw, vh, "ALL NODES (LOCAL + SSH) - CLICK TO INSPECT AS FULL DASHBOARD", &cnt_lbl);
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
    // Row 0: Local host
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
                0x1f2b3c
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
            .map(|g| format!("{} H:{} G:{}", g.name, fmt_kib(g.rss_kib), if g.gpu_mem_mib > 0 { fmt_mib(g.gpu_mem_mib) } else { "-".into() }))
            .unwrap_or_else(|| "-".into());
        let mem = format!("{}/{}", fmt_kib(snap.local.mem.used_kib), fmt_kib(snap.local.mem.total_kib));
        let line = format!(
            "{:<16} {:<8} {:>5}  {:>5.1}%  {:<16}  {:<22}  {}",
            trunc_ascii(&format!("{} [LOCAL]", snap.local.hostname), 16),
            "online",
            "0ms",
            snap.local.cpu_total_pct,
            trunc_ascii(&mem, 16),
            trunc_ascii(&gpu_sum, 22),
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
                0x1f2b3c
            } else if idx % 2 == 1 {
                0x0f151d
            } else {
                PANEL
            },
        );
        if is_sel || is_hov {
            c.stroke(pad + 8, ny, vw - 20, row_h - 2, ACCENT);
        }
        c.fill(pad + 14, ny + 9, 8, 8, status_color(&n.status));

        let rtt = if n.latency_ms > 0 { format!("{}ms", n.latency_ms) } else { "-".to_string() };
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
            trunc_ascii(&alias_lbl, 16),
            trunc_ascii(&n.status, 8),
            rtt,
            n.cpu_pct,
            trunc_ascii(&mem, 16),
            trunc_ascii(&gpu_sum, 22),
            top_cmd
        );
        c.text_trunc(pad + 28, ny + 18, &line, vw - 134, 8, TEXT, c.font_reg);

        // Quick probe button on right edge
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

fn draw_tooltip(c: &Canvas<'_>, win_w: i32, win_h: i32, z: &HoverZone, mx: i32, my: i32) {
    let tip_w = 560.min(win_w - 28);
    let max_chars = ((tip_w - 24) / 8).max(24) as usize;
    let cwd_str = if z.cwd.is_empty() {
        "cwd: (permission denied or unavailable)".to_string()
    } else {
        format!("cwd: {}", z.cwd)
    };
    let cwd_lines = wrap_ascii(&cwd_str, max_chars, 2);
    let cmd_lines = wrap_ascii(&format!("cmd: {}", z.cmdline), max_chars, 4);

    let line_h = 16;
    let total_lines = 2 + cwd_lines.len() + cmd_lines.len();
    let tip_h = (total_lines as i32) * line_h + 20;

    // Position neatly below/above cursor without overflowing window bounds
    let mut tx = mx + 16;
    if tx + tip_w > win_w - 12 {
        tx = (mx - tip_w - 16).max(12);
    }
    let mut ty = my + 18;
    if ty + tip_h > win_h - 12 {
        ty = (my - tip_h - 14).max(48);
    }

    // Drop shadow + dark card
    c.fill(tx + 4, ty + 4, tip_w, tip_h, 0x05080c);
    c.fill(tx, ty, tip_w, tip_h, 0x0d1520);
    c.stroke(tx, ty, tip_w, tip_h, ACCENT);

    let mut y = ty + 20;
    c.text_trunc(tx + 10, y, &z.title, tip_w - 20, 8, TEXT, c.font_bold);
    y += line_h;
    c.text_trunc(tx + 10, y, &z.stats, tip_w - 20, 8, ACCENT, c.font_reg);
    y += line_h + 2;
    for l in &cwd_lines {
        c.text(tx + 10, y, l, 0x86efac, c.font_reg);
        y += line_h;
    }
    for l in &cmd_lines {
        c.text(tx + 10, y, l, MUTED, c.font_reg);
        y += line_h;
    }
}

fn wrap_ascii(s: &str, width: usize, max_lines: usize) -> Vec<String> {
    let clean: String = s
        .chars()
        .map(|c| if c.is_ascii() && !c.is_control() { c } else { '?' })
        .collect();
    if clean.len() <= width {
        return vec![clean];
    }
    let mut out = Vec::with_capacity(max_lines);
    let mut rest = clean.as_str();
    for line_idx in 0..max_lines {
        if rest.len() <= width {
            out.push(rest.to_string());
            break;
        }
        if line_idx + 1 == max_lines {
            let cut = width.saturating_sub(2);
            out.push(format!("{}..", &rest[..cut]));
            break;
        }
        out.push(rest[..width].to_string());
        rest = &rest[width..];
    }
    out
}

fn pct_color(pct: f64) -> c_ulong {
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

fn status_color(status: &str) -> c_ulong {
    match status {
        "online" => OK,
        "probing" => WARN,
        "offline" => HOT,
        _ => MUTED,
    }
}

fn trunc_ascii(s: &str, max: usize) -> String {
    s.chars()
        .take(max)
        .map(|c| if c.is_ascii() && !c.is_control() { c } else { '?' })
        .collect()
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
