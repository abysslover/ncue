//! Lico Embedded Tab Protocol v1 (`ncue --embed`).
//!
//! The host writes NDJSON operations to `stdin`; ncue answers on `stdout` with
//! `LCEM` packets (XRGB32 frames and JSON events). No window or server is opened.

use std::io::{BufRead, BufWriter, Write};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread;

use crate::embed_font as font;
use crate::gui::common::*;
use crate::compute_view::ComputeView;
use crate::gui_sampler::Sampler;
use crate::ssh::SshManager;

const MAGIC: &[u8; 4] = b"LCEM";
const VERSION: u8 = 1;
const KIND_RAW: u8 = 1;
const KIND_RLE: u8 = 2;
const KIND_EVENT: u8 = 3;
/// Smallest logical canvas the dashboard lays out in; smaller tabs are scaled down.
const MIN_LOGICAL_W: f64 = 760.0;
const MIN_LOGICAL_H: f64 = 480.0;
const MAX_SIDE_PX: u32 = 8192;
const MAX_LINE_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct EmbedOptions {
    pub width: u32,
    pub height: u32,
    pub scale: f64,
    pub light: bool,
}

impl Default for EmbedOptions {
    fn default() -> Self {
        Self {
            width: 1200,
            height: 800,
            scale: 1.0,
            light: false,
        }
    }
}

// ---------------------------------------------------------------------------
// Theme
// ---------------------------------------------------------------------------

/// `(dark palette color, light replacement)` for every color the GUI draws with.
const LIGHT: &[(u32, u32)] = &[
    (BG, 0xf6f8fa),
    (STRIP_BG, 0xeef1f5),
    (PANEL, 0xffffff),
    (PANEL2, 0xf3f5f8),
    (HOVER_BG, 0xeef4fb),
    (BTN_HOVER_BG, 0xe2e8f0),
    (ROW_DIV, 0xe5e9f0),
    (ROW_ALT, 0xf8fafc),
    (MODAL_BG, 0xffffff),
    (SHADOW, 0xb8c2d0),
    (BORDER, 0xd0d7de),
    (CTRL_BORDER, 0x8c9bb0),
    (SUBCARD_BORDER, 0xd8dee6),
    (BORDER_SUBTLE, 0xe1e6ec),
    (TEXT, 0x1f2328),
    (TEXT_DARK, 0xffffff),
    (MUTED, 0x57606a),
    (ACCENT, 0x0969da),
    (ACCENT_BG, 0xddf4ff),
    (HOST_VAL, 0x0550ae),
    (GREEN, 0x1a7f37),
    (OK_BG, 0xdafbe1),
    (OK_BORDER, 0x8ddba0),
    (OK_TEXT, 0x116329),
    (TAG_OK_BG, 0xd2f4dd),
    (AMBER, 0xbf8700),
    (WARN_BG, 0xfff8c5),
    (WARN_BORDER, 0xd4a72c),
    (WARN_TEXT, 0x9a6700),
    (WARN_DARK, 0xffffff),
    (RED, 0xcf222e),
    (HOT_BG, 0xffebe9),
    (HOT_BORDER, 0xff8182),
    (HOT_TEXT, 0xa40e26),
    (HOT_ROW, 0xb3202c),
    (PURPLE, 0x8250df),
    (GPU_TEXT, 0x6639ba),
    (GPU_CHIP_BG, 0xfbefff),
    (GPU_CHIP_TEXT, 0x512a97),
    (KIND_BG, 0xf0e6ff),
    (KIND_BORDER, 0xc297ff),
    (FS_PILL_BG, 0xddf4ff),
    (FS_PILL_BORDER, 0x80ccff),
    (FS_PILL_TEXT, 0x0550ae),
    (CACHED, 0x54aeff),
    (TRACK, 0xe1e6ed),
];

#[derive(Clone, Copy, Debug, Default)]
pub struct Theme {
    pub light: bool,
    pub bg: Option<u32>,
    pub fg: Option<u32>,
    pub accent: Option<u32>,
}

impl Theme {
    /// Maps a dark-palette color to the active theme; host hints win.
    pub fn color(&self, rgb: u32) -> u32 {
        let hint = match rgb {
            BG => self.bg,
            TEXT => self.fg,
            ACCENT => self.accent,
            _ => None,
        };
        let mapped = hint.unwrap_or_else(|| {
            if self.light {
                LIGHT
                    .iter()
                    .find(|(dark, _)| *dark == rgb)
                    .map_or(rgb, |(_, light)| *light)
            } else {
                rgb
            }
        });
        0xff00_0000 | (mapped & 0x00ff_ffff)
    }
}

// ---------------------------------------------------------------------------
// Software surface
// ---------------------------------------------------------------------------

/// Draws logical GUI coordinates into a physical XRGB32 buffer at `scale`.
pub struct EmbedSurface {
    pub pixels: Vec<u32>,
    pub width: u32,
    pub height: u32,
    pub scale: f64,
    pub theme: Theme,
}

impl EmbedSurface {
    fn compute_scale(width: u32, height: u32, requested_scale: f64) -> f64 {
        let requested = if requested_scale.is_finite() {
            requested_scale
        } else {
            1.0
        };
        requested
            .min(f64::from(width) / MIN_LOGICAL_W)
            .min(f64::from(height) / MIN_LOGICAL_H)
            .clamp(0.25, 8.0)
    }

    pub fn new(width: u32, height: u32, requested_scale: f64, theme: Theme) -> Self {
        let width = width.clamp(1, MAX_SIDE_PX);
        let height = height.clamp(1, MAX_SIDE_PX);
        let scale = Self::compute_scale(width, height, requested_scale);
        Self {
            pixels: vec![theme.color(BG); width as usize * height as usize],
            width,
            height,
            scale,
            theme,
        }
    }

    /// Reuses the existing pixel buffer across repaints to avoid multi-MiB per-frame allocations.
    pub fn reset(&mut self, width: u32, height: u32, requested_scale: f64, theme: Theme) {
        let width = width.clamp(1, MAX_SIDE_PX);
        let height = height.clamp(1, MAX_SIDE_PX);
        let scale = Self::compute_scale(width, height, requested_scale);
        let bg = theme.color(BG);
        let len = width as usize * height as usize;
        self.pixels.resize(len, bg);
        self.pixels.fill(bg);
        self.width = width;
        self.height = height;
        self.scale = scale;
        self.theme = theme;
    }

    pub fn logical_size(&self) -> (i32, i32) {
        (
            (f64::from(self.width) / self.scale) as i32,
            (f64::from(self.height) / self.scale) as i32,
        )
    }

    pub fn to_logical(&self, x: i32, y: i32) -> (i32, i32) {
        (
            (f64::from(x) / self.scale).floor() as i32,
            (f64::from(y) / self.scale).floor() as i32,
        )
    }

    /// Physical half-open span of the logical span `[start, start + len)`.
    fn span(&self, start: i32, len: i32, limit: u32) -> (usize, usize) {
        let a = (f64::from(start) * self.scale).round();
        let b = (f64::from(start.saturating_add(len)) * self.scale)
            .round()
            .max(a + 1.0);
        let clip = |v: f64| v.clamp(0.0, f64::from(limit)) as usize;
        (clip(a), clip(b))
    }

    fn fill_mapped(&mut self, x: i32, y: i32, w: i32, h: i32, pixel: u32) {
        if w <= 0 || h <= 0 {
            return;
        }
        let (x0, x1) = self.span(x, w, self.width);
        let (y0, y1) = self.span(y, h, self.height);
        let stride = self.width as usize;
        for row in y0..y1 {
            self.pixels[row * stride + x0..row * stride + x1].fill(pixel);
        }
    }

    /// Area-coverage resampling keeps bitmap glyphs even at fractional scales.
    fn glyph(&mut self, x: i32, top: i32, rows: &[u16], cell_w: i32, pixel: u32) {
        let s = self.scale;
        if s.fract() == 0.0 && s >= 1.0 {
            let si = s as i32;
            let stride = self.width as usize;
            let w_lim = self.width as i32;
            let h_lim = self.height as i32;
            for (dy, &bits) in rows.iter().enumerate() {
                if bits == 0 {
                    continue;
                }
                let py0 = (top + dy as i32) * si;
                let py1 = py0 + si;
                if py1 <= 0 || py0 >= h_lim {
                    continue;
                }
                let ry0 = py0.max(0) as usize;
                let ry1 = py1.min(h_lim) as usize;
                for dx in 0..cell_w {
                    if bits & (0x8000 >> dx) != 0 {
                        let px0 = (x + dx) * si;
                        let px1 = px0 + si;
                        if px1 <= 0 || px0 >= w_lim {
                            continue;
                        }
                        let rx0 = px0.max(0) as usize;
                        let rx1 = px1.min(w_lim) as usize;
                        if si == 1 {
                            self.pixels[ry0 * stride + rx0] = pixel;
                        } else {
                            for row in ry0..ry1 {
                                self.pixels[row * stride + rx0..row * stride + rx1].fill(pixel);
                            }
                        }
                    }
                }
            }
            return;
        }
        let (left, right) = (f64::from(x) * s, f64::from(x + cell_w) * s);
        let (upper, lower) = (
            f64::from(top) * s,
            f64::from(top + rows.len() as i32) * s,
        );
        let (px0, px1) = (left.floor().max(0.0), right.ceil().min(f64::from(self.width)));
        let (py0, py1) = (
            upper.floor().max(0.0),
            lower.ceil().min(f64::from(self.height)),
        );
        let overlap = |a0: f64, a1: f64, b0: f64, b1: f64| (a1.min(b1) - a0.max(b0)).max(0.0);
        let mut py = py0 as i64;
        while (py as f64) < py1 {
            let (sy0, sy1) = (py as f64 / s - f64::from(top), (py + 1) as f64 / s - f64::from(top));
            let mut px = px0 as i64;
            while (px as f64) < px1 {
                let (sx0, sx1) = (px as f64 / s - f64::from(x), (px + 1) as f64 / s - f64::from(x));
                let mut area = 0.0;
                let mut gy = sy0.floor().max(0.0) as usize;
                while (gy as f64) < sy1 && gy < rows.len() {
                    let mut gx = sx0.floor().max(0.0) as i32;
                    while f64::from(gx) < sx1 && gx < cell_w {
                        if rows[gy] & (0x8000 >> gx) != 0 {
                            area += overlap(sx0, sx1, f64::from(gx), f64::from(gx + 1))
                                * overlap(sy0, sy1, gy as f64, gy as f64 + 1.0);
                        }
                        gx += 1;
                    }
                    gy += 1;
                }
                // Steepen the coverage ramp so thin strokes stay legible.
                let alpha = ((area * s * s - 0.5) * 1.6 + 0.5).clamp(0.0, 1.0);
                if alpha > 0.0 {
                    let at = py as usize * self.width as usize + px as usize;
                    self.pixels[at] = blend(self.pixels[at], pixel, alpha);
                }
                px += 1;
            }
            py += 1;
        }
    }

    fn draw_str<const H: usize>(
        &mut self,
        x: i32,
        baseline: i32,
        s: &str,
        rgb: u32,
        glyphs: &[[u16; H]; 95],
        (cell_w, ascent): (i32, i32),
    ) {
        let pixel = self.theme.color(rgb);
        let (logical_w, _) = self.logical_size();
        let mut gx = x;
        for c in s.chars() {
            if gx >= logical_w {
                break;
            }
            let c = if (' '..='~').contains(&c) { c } else { '?' };
            self.glyph(gx, baseline - ascent, &glyphs[c as usize - 0x20], cell_w, pixel);
            gx += cell_w;
        }
    }
}

fn blend(under: u32, over: u32, alpha: f64) -> u32 {
    let mix = |shift: u32| {
        let a = f64::from((under >> shift) & 0xff);
        let b = f64::from((over >> shift) & 0xff);
        ((a + (b - a) * alpha).round() as u32) << shift
    };
    0xff00_0000 | mix(16) | mix(8) | mix(0)
}

impl DrawSurface for EmbedSurface {
    fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: u32) {
        let pixel = self.theme.color(rgb);
        self.fill_mapped(x, y, w, h, pixel);
    }

    fn stroke(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: u32) {
        if w <= 1 || h <= 1 {
            return;
        }
        self.fill(x, y, w, 1, rgb);
        self.fill(x, y + h - 1, w, 1, rgb);
        self.fill(x, y, 1, h, rgb);
        self.fill(x + w - 1, y, 1, h, rgb);
    }

    fn hline(&mut self, x: i32, y: i32, w: i32, rgb: u32) {
        self.fill(x, y, w, 1, rgb);
    }

    fn text(&mut self, x: i32, y: i32, s: &str, rgb: u32) {
        let cell = (font::FONT_REG_W, font::FONT_REG_ASCENT);
        self.draw_str(x, y, s, rgb, &font::FONT_REG, cell);
    }

    fn text_bold(&mut self, x: i32, y: i32, s: &str, rgb: u32) {
        let cell = (font::FONT_BOLD_W, font::FONT_BOLD_ASCENT);
        self.draw_str(x, y, s, rgb, &font::FONT_BOLD, cell);
    }

    fn text_big(&mut self, x: i32, y: i32, s: &str, rgb: u32) {
        let cell = (font::FONT_BIG_W, font::FONT_BIG_ASCENT);
        self.draw_str(x, y, s, rgb, &font::FONT_BIG, cell);
    }

    fn char_w(&self) -> i32 {
        font::FONT_REG_W
    }

    fn big_char_w(&self) -> i32 {
        font::FONT_BIG_W
    }

    fn is_embedded(&self) -> bool {
        true
    }
}

// ---------------------------------------------------------------------------
// Wire format
// ---------------------------------------------------------------------------

pub fn encode_packet(kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + payload.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&[VERSION, kind, 0, 0]);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    out
}

/// Encodes a frame as run-length pairs, or raw pixels when that is not smaller,
/// writing directly into `out` (reusing its allocation across frames).
pub fn encode_frame_into(width: u32, height: u32, pixels: &[u32], out: &mut Vec<u8>) {
    let raw_payload_len = 8 + pixels.len() * 4;
    out.clear();
    let header_len = 12usize;
    let initial_cap = header_len + (raw_payload_len / 8).max(64);
    if out.capacity() < initial_cap {
        out.reserve(initial_cap - out.capacity());
    }
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&[VERSION, KIND_RLE, 0, 0]);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());

    let mut kind = KIND_RLE;
    if let Some((&first, tail)) = pixels.split_first() {
        let mut cur = first;
        let mut run: u32 = 1;
        let mut exceeded = false;
        for &p in tail {
            if p == cur && run < u32::MAX {
                run += 1;
            } else {
                out.extend_from_slice(&run.to_le_bytes());
                out.extend_from_slice(&cur.to_le_bytes());
                if out.len() - header_len >= raw_payload_len {
                    exceeded = true;
                    break;
                }
                cur = p;
                run = 1;
            }
        }
        if !exceeded {
            out.extend_from_slice(&run.to_le_bytes());
            out.extend_from_slice(&cur.to_le_bytes());
            if out.len() - header_len >= raw_payload_len {
                exceeded = true;
            }
        }
        if exceeded {
            kind = KIND_RAW;
            out.truncate(header_len + 8);
            out.reserve(pixels.len() * 4);
            for &p in pixels {
                out.extend_from_slice(&p.to_le_bytes());
            }
        }
    }
    let payload_len = (out.len() - header_len) as u32;
    out[5] = kind;
    out[8..12].copy_from_slice(&payload_len.to_le_bytes());
}

/// Encodes a frame as run-length pairs, or raw pixels when that is not smaller.
pub fn encode_frame(width: u32, height: u32, pixels: &[u32]) -> Vec<u8> {
    let mut out = Vec::new();
    encode_frame_into(width, height, pixels, &mut out);
    out
}

#[derive(Clone, Debug, PartialEq)]
pub enum JsonValue {
    Str(String),
    Num(f64),
    Bool(bool),
    Null,
}

/// Parses one flat JSON object; nested values are not part of the protocol.
pub fn parse_flat_object(line: &str) -> Option<Vec<(String, JsonValue)>> {
    let mut it = line.trim().chars().peekable();
    let skip = |it: &mut std::iter::Peekable<std::str::Chars<'_>>| {
        while it.peek().is_some_and(|c| c.is_ascii_whitespace()) {
            it.next();
        }
    };
    let string = |it: &mut std::iter::Peekable<std::str::Chars<'_>>| -> Option<String> {
        if it.next()? != '"' {
            return None;
        }
        let mut out = String::new();
        loop {
            match it.next()? {
                '"' => return Some(out),
                '\\' => match it.next()? {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    'b' | 'f' => {}
                    'u' => {
                        let hex: String = (0..4).filter_map(|_| it.next()).collect();
                        let code = u32::from_str_radix(&hex, 16).ok()?;
                        out.push(char::from_u32(code).unwrap_or('?'));
                    }
                    c => out.push(c),
                },
                c => out.push(c),
            }
        }
    };
    let mut fields = Vec::new();
    if it.next()? != '{' {
        return None;
    }
    loop {
        skip(&mut it);
        if it.peek() == Some(&'}') {
            return Some(fields);
        }
        let key = string(&mut it)?;
        skip(&mut it);
        if it.next()? != ':' {
            return None;
        }
        skip(&mut it);
        let value = if it.peek() == Some(&'"') {
            JsonValue::Str(string(&mut it)?)
        } else {
            let mut word = String::new();
            while it.peek().is_some_and(|c| !matches!(c, ',' | '}')) {
                word.push(it.next()?);
            }
            match word.trim() {
                "true" => JsonValue::Bool(true),
                "false" => JsonValue::Bool(false),
                "null" => JsonValue::Null,
                n => JsonValue::Num(n.parse().ok()?),
            }
        };
        fields.push((key, value));
        skip(&mut it);
        match it.next()? {
            ',' => {}
            '}' => return Some(fields),
            _ => return None,
        }
    }
}

struct Fields(Vec<(String, JsonValue)>);

impl Fields {
    fn get(&self, key: &str) -> Option<&JsonValue> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    fn str(&self, key: &str) -> Option<&str> {
        match self.get(key) {
            Some(JsonValue::Str(s)) => Some(s),
            _ => None,
        }
    }
    fn num(&self, key: &str) -> Option<f64> {
        match self.get(key) {
            Some(JsonValue::Num(n)) if n.is_finite() => Some(*n),
            _ => None,
        }
    }
    fn int(&self, key: &str) -> i32 {
        self.num(key).map_or(0, |n| n.round() as i32)
    }
    fn flag(&self, key: &str) -> bool {
        matches!(self.get(key), Some(JsonValue::Bool(true)))
    }
}

// ---------------------------------------------------------------------------
// Session
// ---------------------------------------------------------------------------

enum Msg {
    Line(String),
    Eof,
    Sampled,
}

struct Session {
    options: EmbedOptions,
    theme: Theme,
    ssh: Arc<SshManager>,
    sampler: Sampler,
    ui: UiState,
    hits: Vec<HitRect>,
    hovers: Vec<HoverZone>,
    scroll_zones: Vec<ScrollZone>,
    frame: Option<EmbedSurface>,
    sent: (u32, u32, Vec<u32>),
    encode_buf: Vec<u8>,
    focused: bool,
    dirty: bool,
}

impl Session {
    /// Draws the current state, which also refreshes the click targets.
    fn render(&mut self) {
        let mut surf = match self.frame.take() {
            Some(mut existing) => {
                existing.reset(
                    self.options.width,
                    self.options.height,
                    self.options.scale,
                    self.theme,
                );
                existing
            }
            None => EmbedSurface::new(
                self.options.width,
                self.options.height,
                self.options.scale,
                self.theme,
            ),
        };
        let (w, h) = surf.logical_size();
        let snap = self.sampler.snapshot();
        let mut canvas = Canvas::new(&mut surf, w, h, self.ui.mouse_x, self.ui.mouse_y);
        render_frame(&mut canvas, &snap, &mut self.ui);
        self.hits = canvas.hits;
        self.hovers = canvas.hovers;
        self.scroll_zones = canvas.scroll_zones;
        self.frame = Some(surf);
    }

    /// Sends the frame unless the host already has these exact pixels.
    fn flush(&mut self, out: &mut impl Write) -> std::io::Result<()> {
        if !self.focused || !self.dirty {
            return Ok(());
        }
        self.render();
        self.dirty = false;
        let Some(surf) = self.frame.as_ref() else {
            return Ok(());
        };
        if self.sent.0 == surf.width && self.sent.1 == surf.height && self.sent.2 == surf.pixels {
            return Ok(());
        }
        encode_frame_into(surf.width, surf.height, &surf.pixels, &mut self.encode_buf);
        out.write_all(&self.encode_buf)?;
        out.flush()?;
        self.sent.0 = surf.width;
        self.sent.1 = surf.height;
        self.sent.2.clear();
        self.sent.2.extend_from_slice(&surf.pixels);
        Ok(())
    }

    fn pointer(&mut self, f: &Fields) -> (i32, i32) {
        // Hit targets must match the current layout before resolving a position.
        if self.dirty || self.frame.is_none() {
            self.render();
        }
        let (x, y) = (f.int("x"), f.int("y"));
        self.frame
            .as_ref()
            .map_or((x, y), |s| s.to_logical(x, y))
    }

    fn apply(&mut self, eff: ActionEffect, out: &mut impl Write) -> std::io::Result<()> {
        if let Some(paused) = eff.paused_changed {
            self.sampler.set_paused(paused);
        }
        if eff.focused_remote_changed {
            self.sampler.set_focused_remote(self.ui.active_remote_owned());
        }
        if eff.force_refresh {
            self.sampler.refresh_now();
        }
        self.dirty |= eff.redraw;
        // `launch_web` is ignored on purpose: an embedded tab never opens a server.
        if eff.quit {
            out.write_all(&encode_packet(KIND_EVENT, br#"{"ev":"close"}"#))?;
            out.flush()?;
        }
        Ok(())
    }

    /// Returns `false` when the host asked ncue to exit.
    fn handle(&mut self, line: &str, out: &mut impl Write) -> std::io::Result<bool> {
        let Some(f) = parse_flat_object(line).map(Fields) else {
            eprintln!("ncue embed: ignoring malformed message");
            return Ok(true);
        };
        match f.str("op").unwrap_or_default() {
            "close" => return Ok(false),
            "resize" => {
                let side = |v: Option<f64>, old: u32| {
                    v.map_or(old, |n| n.clamp(1.0, f64::from(MAX_SIDE_PX)) as u32)
                };
                self.options.width = side(f.num("w"), self.options.width);
                self.options.height = side(f.num("h"), self.options.height);
                self.options.scale = f.num("scale").unwrap_or(self.options.scale);
                self.dirty = true;
            }
            "theme" => {
                let hint = |key: &str| f.num(key).map(|n| n as u32 & 0x00ff_ffff);
                self.theme = Theme {
                    light: f.str("mode") == Some("light"),
                    bg: hint("bg"),
                    fg: hint("fg"),
                    accent: hint("accent"),
                };
                self.dirty = true;
            }
            "mouse_move" => {
                let (x, y) = self.pointer(&f);
                self.dirty |= self.ui.update_hover(x, y, &self.hits, &self.hovers);
            }
            "mouse_down" if f.str("button").unwrap_or("left") == "left" => {
                let (x, y) = self.pointer(&f);
                let eff = self.ui.apply_click(x, y, &self.hits, &self.ssh);
                self.apply(eff, out)?;
            }
            "wheel" => {
                let (x, y) = self.pointer(&f);
                let dy = f.num("dy").unwrap_or(0.0);
                if dy != 0.0 {
                    // Protocol: positive `dy` scrolls up; rows follow its magnitude.
                    let rows = (dy.abs().round() as isize).clamp(1, 50);
                    let delta = if dy > 0.0 { -rows } else { rows };
                    self.dirty |= self.ui.apply_wheel(x, y, delta as _, &self.scroll_zones);
                }
            }
            "key" => {
                let nav = match f.str("key").unwrap_or_default() {
                    "Escape" => Some(NavKey::Escape),
                    "Enter" => Some(NavKey::Return),
                    "Backspace" => Some(NavKey::Backspace),
                    "ArrowUp" => Some(NavKey::Up),
                    "ArrowDown" => Some(NavKey::Down),
                    "PageUp" => Some(NavKey::PageUp),
                    "PageDown" => Some(NavKey::PageDown),
                    _ => None,
                };
                if let Some(nav) = nav {
                    let eff = self.ui.apply_nav_key(nav, &self.ssh);
                    self.apply(eff, out)?;
                } else if f.str("key") == Some("Char") && !f.flag("ctrl") && !f.flag("alt") {
                    for c in f.str("text").unwrap_or_default().chars().take(64) {
                        if (' '..='~').contains(&c) {
                            let eff = self.ui.apply_char(c, &self.ssh);
                            self.apply(eff, out)?;
                        }
                    }
                }
            }
            "focus" => {
                let focused = f.flag("focused");
                if focused != self.focused {
                    self.focused = focused;
                    self.sampler.set_parked(!focused);
                    if focused {
                        self.dirty = true;
                        // The host may have dropped the parked surface.
                        self.sent = (0, 0, Vec::new());
                    } else {
                        self.ui.clear_hover();
                        self.frame = None;
                        self.sent = (0, 0, Vec::new());
                        self.encode_buf = Vec::new();
                    }
                }
            }
            _ => {}
        }
        Ok(true)
    }

    fn run(&mut self, rx: &Receiver<Msg>, out: &mut impl Write) -> std::io::Result<()> {
        self.flush(out)?;
        while let Ok(first) = rx.recv() {
            // Coalesce everything already queued into a single frame.
            let mut next = Some(first);
            let mut budget = 256;
            while let Some(msg) = next {
                match msg {
                    Msg::Eof => return Ok(()),
                    Msg::Sampled => self.dirty = true,
                    Msg::Line(line) => {
                        if !self.handle(&line, out)? {
                            return Ok(());
                        }
                    }
                }
                budget -= 1;
                next = if budget > 0 { rx.try_recv().ok() } else { None };
            }
            self.flush(out)?;
        }
        Ok(())
    }
}

/// Runs the protocol until `stdin` closes, `{"op":"close"}` arrives, or the host
/// stops reading.
pub fn run_embed(
    interval_ms: u64,
    ssh: Arc<SshManager>,
    probe_ssh: bool,
    options: EmbedOptions,
) -> Result<(), String> {
    let stdout = std::io::stdout();
    let mut out = BufWriter::with_capacity(256 * 1024, stdout.lock());
    let ready = format!(
        r#"{{"ev":"ready","name":"ncue","version":"{}"}}"#,
        env!("CARGO_PKG_VERSION")
    );
    let write = out
        .write_all(&encode_packet(KIND_EVENT, ready.as_bytes()))
        .and_then(|()| out.flush());
    if write.is_err() {
        return Ok(());
    }

    let (tx, rx) = mpsc::channel();
    let input_tx = tx.clone();
    thread::Builder::new()
        .name("ncue-embed-stdin".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            let mut input = std::io::stdin().lock();
            let mut buf = Vec::new();
            loop {
                buf.clear();
                match input.read_until(b'\n', &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) if n > MAX_LINE_BYTES => continue,
                    Ok(_) => {}
                }
                let line = String::from_utf8_lossy(&buf).trim().to_string();
                if !line.is_empty() && input_tx.send(Msg::Line(line)).is_err() {
                    return;
                }
            }
            let _ = input_tx.send(Msg::Eof);
        })
        .map_err(|e| format!("failed to spawn stdin reader: {e}"))?;

    let sampler = Sampler::start(interval_ms, Arc::clone(&ssh), probe_ssh, move || {
        let _ = tx.send(Msg::Sampled);
    })?;
    let theme = Theme {
        light: options.light,
        ..Theme::default()
    };
    let mut ui = UiState::new(probe_ssh);
    ui.compute = ComputeView::system();
    let mut session = Session {
        options,
        theme,
        ssh: Arc::clone(&ssh),
        sampler,
        ui,
        hits: Vec::new(),
        hovers: Vec::new(),
        scroll_zones: Vec::new(),
        frame: None,
        sent: (0, 0, Vec::new()),
        encode_buf: Vec::new(),
        focused: true,
        dirty: true,
    };
    // Emit the initial fast frame before initializing the local broker socket so
    // host cold-start latency stays below the loading-hint threshold.
    if let Err(e) = session.flush(&mut out) {
        eprintln!("ncue embed: host stopped reading ({e})");
        return Ok(());
    }
    #[cfg(any(unix, windows))]
    let _broker = crate::cache_sock::serve_from_dashboard(ssh);
    if let Err(e) = session.run(&rx, &mut out) {
        eprintln!("ncue embed: host stopped reading ({e})");
    }
    Ok(())
}
