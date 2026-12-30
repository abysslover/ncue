use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void, CString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::gpu::GpuCollector;
use crate::gui::common::{
    launch_web_companion, now_ms, render_frame, scroll_target_at, ActionEffect, Canvas,
    DrawSurface, HitRect, HoverZone, NavKey, ScrollTarget, ScrollZone, UiState, ViewTab, BG,
};
use crate::gui::has_x11_display;
use crate::procfs::{self_rss_kib, ProcCollector};
use crate::ssh::SshManager;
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
const XK_KP_ENTER: KeySym = 0xff8d;

#[repr(C)]
#[derive(Clone, Copy)]
struct XCharStruct {
    lbearing: i16,
    rbearing: i16,
    width: i16,
    ascent: i16,
    descent: i16,
    attributes: u16,
}

#[repr(C)]
struct XFontStruct {
    ext_data: *mut c_void,
    fid: Font,
    direction: c_uint,
    min_char_or_byte2: c_uint,
    max_char_or_byte2: c_uint,
    min_byte1: c_uint,
    max_byte1: c_uint,
    all_chars_exist: c_int,
    default_char: c_uint,
    n_properties: c_int,
    properties: *mut c_void,
    min_bounds: XCharStruct,
    max_bounds: XCharStruct,
    per_char: *mut XCharStruct,
    ascent: c_int,
    descent: c_int,
}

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
type FnXLoadQueryFont = unsafe extern "C" fn(*mut Display, *const c_char) -> *mut XFontStruct;
type FnXTextWidth = unsafe extern "C" fn(*mut XFontStruct, *const c_char, c_int) -> c_int;
type FnXFreeFont = unsafe extern "C" fn(*mut Display, *mut XFontStruct) -> c_int;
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
    load_query_font: Option<FnXLoadQueryFont>,
    text_width: Option<FnXTextWidth>,
    free_font: Option<FnXFreeFont>,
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
                load_query_font: sym(handle, b"XLoadQueryFont\0"),
                text_width: sym(handle, b"XTextWidth\0"),
                free_font: sym(handle, b"XFreeFont\0"),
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

struct LoadedFont {
    fid: Font,
    info: *mut XFontStruct,
    char_w: i32,
}

fn measure_font_char_w(x11: &X11Lib, info: *mut XFontStruct, fallback: i32) -> i32 {
    if info.is_null() {
        return fallback;
    }
    if let Some(text_width) = x11.text_width {
        let sample = b"M";
        let w = unsafe { text_width(info, sample.as_ptr() as *const c_char, 1) };
        if w > 0 {
            return w;
        }
    }
    let max_w = unsafe { (*info).max_bounds.width as i32 };
    if max_w > 0 {
        return max_w;
    }
    fallback
}

fn load_first_font(
    x11: &X11Lib,
    dpy: *mut Display,
    names: &[&str],
    default_char_w: i32,
) -> LoadedFont {
    if let Some(load_query) = x11.load_query_font {
        for &n in names {
            if let Ok(c) = CString::new(n) {
                let info = unsafe { load_query(dpy, c.as_ptr()) };
                if !info.is_null() {
                    let fid = unsafe { (*info).fid };
                    let char_w = measure_font_char_w(x11, info, default_char_w);
                    return LoadedFont { fid, info, char_w };
                }
            }
        }
    }
    for &n in names {
        if let Ok(c) = CString::new(n) {
            let fid = unsafe { (x11.load_font)(dpy, c.as_ptr()) };
            if fid != 0 {
                return LoadedFont {
                    fid,
                    info: std::ptr::null_mut(),
                    char_w: default_char_w,
                };
            }
        }
    }
    LoadedFont {
        fid: 0,
        info: std::ptr::null_mut(),
        char_w: default_char_w,
    }
}

unsafe fn free_loaded_font(x11: &X11Lib, dpy: *mut Display, font: &LoadedFont) {
    if !font.info.is_null() {
        if let Some(free_font) = x11.free_font {
            // XFreeFont unloads the server font and frees the XFontStruct.
            let _ = free_font(dpy, font.info);
            return;
        }
    }
    if font.fid != 0 {
        let _ = (x11.unload_font)(dpy, font.fid);
    }
}

struct X11Surface<'a> {
    x11: &'a X11Lib,
    dpy: *mut Display,
    buf: Drawable,
    gc: GC,
    font_reg: Font,
    font_bold: Font,
    font_big: Font,
    char_w: i32,
    big_char_w: i32,
}

impl X11Surface<'_> {
    fn draw_text(&mut self, x: i32, y: i32, s: &str, rgb: u32, font: Font) {
        if s.is_empty() {
            return;
        }
        // XDrawString renders single-byte ASCII cleanly; map each non-ASCII/control char to 1 '?'.
        // Use a stack buffer for typical UI strings to avoid per-draw heap allocations.
        let mut stack_buf = [0u8; 256];
        let heap_buf: Vec<u8>;
        let ascii: &[u8] = if s.len() <= stack_buf.len() {
            let mut n = 0usize;
            for ch in s.chars() {
                stack_buf[n] = if ch.is_ascii() && !ch.is_control() {
                    ch as u8
                } else {
                    b'?'
                };
                n += 1;
            }
            &stack_buf[..n]
        } else {
            heap_buf = s
                .chars()
                .map(|ch| {
                    if ch.is_ascii() && !ch.is_control() {
                        ch as u8
                    } else {
                        b'?'
                    }
                })
                .collect();
            &heap_buf
        };
        unsafe {
            if font != 0 {
                (self.x11.set_font)(self.dpy, self.gc, font);
            }
            (self.x11.set_foreground)(self.dpy, self.gc, rgb as c_ulong);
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
}

impl DrawSurface for X11Surface<'_> {
    fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: u32) {
        if w <= 0 || h <= 0 {
            return;
        }
        unsafe {
            (self.x11.set_foreground)(self.dpy, self.gc, rgb as c_ulong);
            (self.x11.fill_rectangle)(self.dpy, self.buf, self.gc, x, y, w as c_uint, h as c_uint);
        }
    }

    fn stroke(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: u32) {
        if w <= 1 || h <= 1 {
            return;
        }
        unsafe {
            (self.x11.set_foreground)(self.dpy, self.gc, rgb as c_ulong);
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

    fn hline(&mut self, x: i32, y: i32, w: i32, rgb: u32) {
        if w <= 0 {
            return;
        }
        unsafe {
            (self.x11.set_foreground)(self.dpy, self.gc, rgb as c_ulong);
            (self.x11.draw_line)(self.dpy, self.buf, self.gc, x, y, x + w - 1, y);
        }
    }

    fn text(&mut self, x: i32, y: i32, s: &str, rgb: u32) {
        self.draw_text(x, y, s, rgb, self.font_reg);
    }

    fn text_bold(&mut self, x: i32, y: i32, s: &str, rgb: u32) {
        let font = if self.font_bold != 0 {
            self.font_bold
        } else {
            self.font_reg
        };
        self.draw_text(x, y, s, rgb, font);
    }

    fn text_big(&mut self, x: i32, y: i32, s: &str, rgb: u32) {
        let font = if self.font_big != 0 {
            self.font_big
        } else {
            self.font_reg
        };
        self.draw_text(x, y, s, rgb, font);
    }

    fn char_w(&self) -> i32 {
        self.char_w
    }

    fn big_char_w(&self) -> i32 {
        self.big_char_w
    }

    fn is_windows(&self) -> bool {
        false
    }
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
            BG as c_ulong,
            BG as c_ulong,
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
    let font_reg = load_first_font(&x11, dpy, &["8x13", "7x14", "fixed"], 8);
    let font_bold = load_first_font(&x11, dpy, &["8x13bold", "7x14bold", "8x13", "fixed"], 8);
    let font_big = load_first_font(&x11, dpy, &["10x20", "9x15bold", "8x13bold", "fixed"], 10);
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
    let wake_pair = Arc::new((Mutex::new(false), Condvar::new()));

    // Background telemetry sampler (never blocks X11 UI thread)
    let sampler_snap = Arc::clone(&shared_snap);
    let sampler_dirty = Arc::clone(&dirty);
    let sampler_paused = Arc::clone(&paused_flag);
    let sampler_stop = Arc::clone(&stop_flag);
    let sampler_ssh = Arc::clone(&ssh_mgr);
    let sampler_remote = Arc::clone(&focused_remote);
    let sampler_wake = Arc::clone(&wake_pair);
    let sampler_handle = thread::Builder::new()
        .name("ncue-gui-poll".into())
        .stack_size(512 * 1024)
        .spawn(move || {
            let mut last_disc = Instant::now();
            let mut last_active_probe = Instant::now();
            let mut last_focused_probe = Instant::now() - Duration::from_secs(10);
            while !sampler_stop.load(Ordering::Relaxed) {
                let forced = {
                    let (lock, cvar) = &*sampler_wake;
                    let mut wake = lock.lock().unwrap();
                    if !*wake {
                        let (guard, _) = cvar
                            .wait_timeout(wake, Duration::from_millis(interval_ms))
                            .unwrap();
                        wake = guard;
                    }
                    std::mem::replace(&mut *wake, false)
                };
                if sampler_stop.load(Ordering::Relaxed) {
                    break;
                }
                if sampler_paused.load(Ordering::Relaxed) {
                    if forced {
                        sampler_snap.lock().unwrap().nodes = sampler_ssh.snapshot_list();
                        sampler_dirty.store(true, Ordering::Release);
                    }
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

    let mut ui = UiState::new(probe_ssh);
    let mut hits: Vec<HitRect> = Vec::new();
    let mut hovers: Vec<HoverZone> = Vec::new();
    let mut scroll_zones: Vec<ScrollZone> = Vec::new();
    let mut running = true;
    let mut ev = XEvent { pad: [0; 24] };

    let apply_effect = |eff: ActionEffect,
                        ui: &UiState,
                        running: &mut bool| {
        if eff.quit {
            *running = false;
        }
        if eff.launch_web {
            launch_web_companion();
        }
        if let Some(paused) = eff.paused_changed {
            paused_flag.store(paused, Ordering::Relaxed);
        }
        if eff.focused_remote_changed {
            *focused_remote.lock().unwrap() = ui.active_remote_owned();
        }
        if eff.force_refresh {
            let (lock, cvar) = &*wake_pair;
            let mut wake = lock.lock().unwrap();
            *wake = true;
            cvar.notify_one();
        }
        if eff.redraw {
            dirty.store(true, Ordering::Release);
        }
    };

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
                    let changed = ui.update_hover(me.x, me.y, &hits, &hovers);
                    update_hand_cursor(
                        &x11,
                        dpy,
                        win,
                        hand_cursor,
                        &mut hand_cursor_active,
                        ui.hovered_hit.is_some(),
                    );
                    if changed {
                        dirty.store(true, Ordering::Release);
                    }
                }
                LEAVE_NOTIFY => {
                    let changed = ui.clear_hover();
                    update_hand_cursor(&x11, dpy, win, hand_cursor, &mut hand_cursor_active, false);
                    if changed {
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
                    let mut ks =
                        unsafe { (x11.lookup_keysym)(&mut ke, if shifted { 1 } else { 0 }) };
                    if ks == 0 && shifted {
                        ks = unsafe { (x11.lookup_keysym)(&mut ke, 0) };
                    }
                    let eff = match ks {
                        XK_ESCAPE => ui.apply_nav_key(NavKey::Escape, &ssh_mgr),
                        XK_RETURN | XK_KP_ENTER => ui.apply_nav_key(NavKey::Return, &ssh_mgr),
                        XK_BACKSPACE => ui.apply_nav_key(NavKey::Backspace, &ssh_mgr),
                        XK_UP => ui.apply_nav_key(NavKey::Up, &ssh_mgr),
                        XK_DOWN => ui.apply_nav_key(NavKey::Down, &ssh_mgr),
                        XK_PAGE_UP => ui.apply_nav_key(NavKey::PageUp, &ssh_mgr),
                        XK_PAGE_DOWN => ui.apply_nav_key(NavKey::PageDown, &ssh_mgr),
                        0x20..=0x7e => ui.apply_char((ks as u8) as char, &ssh_mgr),
                        _ => ActionEffect::default(),
                    };
                    apply_effect(eff, &ui, &mut running);
                }
                BUTTON_PRESS => {
                    let be = unsafe { ev.xbutton };
                    match be.button {
                        1 => {
                            let eff = ui.apply_click(be.x, be.y, &hits, &ssh_mgr);
                            apply_effect(eff, &ui, &mut running);
                        }
                        4 | 5 => {
                            let step = match scroll_target_at(&scroll_zones, be.x, be.y) {
                                Some(
                                    ScrollTarget::Groups
                                    | ScrollTarget::SlurmNodes
                                    | ScrollTarget::SlurmJobs
                                    | ScrollTarget::SshNodes,
                                ) => 2,
                                _ if ui.tab == ViewTab::Ssh => 2,
                                _ => 3,
                            };
                            let delta = if be.button == 4 { -step } else { step };
                            if ui.apply_wheel(be.x, be.y, delta, &scroll_zones) {
                                dirty.store(true, Ordering::Release);
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }

        if dirty.swap(false, Ordering::Acquire) {
            let snap = shared_snap.lock().unwrap();
            let mut surf = X11Surface {
                x11: &x11,
                dpy,
                buf: backbuf,
                gc,
                font_reg: font_reg.fid,
                font_bold: font_bold.fid,
                font_big: font_big.fid,
                char_w: font_reg.char_w,
                big_char_w: font_big.char_w,
            };
            let mut canvas = Canvas::new(&mut surf, win_w, win_h, ui.mouse_x, ui.mouse_y);
            render_frame(&mut canvas, &snap, &mut ui);
            hits = canvas.hits;
            hovers = canvas.hovers;
            scroll_zones = canvas.scroll_zones;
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
    {
        let (lock, cvar) = &*wake_pair;
        let mut wake = lock.lock().unwrap();
        *wake = true;
        cvar.notify_one();
    }
    unsafe {
        if hand_cursor != 0 {
            if let Some(undefine) = x11.undefine_cursor {
                undefine(dpy, win);
            }
            if let Some(free_cur) = x11.free_cursor {
                free_cur(dpy, hand_cursor);
            }
        }
        free_loaded_font(&x11, dpy, &font_reg);
        if font_bold.info != font_reg.info || (font_bold.info.is_null() && font_bold.fid != font_reg.fid) {
            free_loaded_font(&x11, dpy, &font_bold);
        }
        if (font_big.info != font_reg.info && font_big.info != font_bold.info)
            || (font_big.info.is_null()
                && font_big.fid != font_reg.fid
                && font_big.fid != font_bold.fid)
        {
            free_loaded_font(&x11, dpy, &font_big);
        }
        (x11.free_pixmap)(dpy, backbuf);
        (x11.free_gc)(dpy, gc);
        (x11.destroy_window)(dpy, win);
        (x11.close_display)(dpy);
    }
    let _ = sampler_handle.join();
    Ok(())
}
