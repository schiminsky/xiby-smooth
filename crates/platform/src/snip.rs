//! PrtScn: the screen stands still the moment the key is pressed (what shows only under the pointer, as an
//! item's details in a game, is in it too), darker, with a small bar of what to take. Dragging cuts out a part;
//! the bar takes the whole game window or the whole screen, or starts a video. A part cut out can be drawn on
//! (pen, arrow, box, blur) before it is kept.
//! Plain GDI in a window of its own, for as long as it is open, and nothing kept after.
use std::cell::RefCell;
use std::time::Instant;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::image::Pixels;

/// Without anything done for this long, it closes by itself: a window over the whole screen must never stay.
const GIVE_UP_SECS: u64 = 90;
/// The colour of what is drawn: a red that shows on anything.
const INK: u32 = 0x00303BFF;
const BLOCK: i32 = 12;
const BUTTON: i32 = 40;

/// What the bar's buttons are called, in the user's language.
pub struct Words {
    pub area: String,
    pub window: String,
    pub screen: String,
    pub record: String,
    pub close: String,
    pub pen: String,
    pub arrow: String,
    pub frame: String,
    pub blur: String,
    pub undo: String,
    pub keep: String,
}

/// What came of it.
pub enum Choice {
    Picture(Pixels),
    /// The user wants a video instead.
    Record,
}

#[derive(Clone, Copy, PartialEq)]
enum Button {
    Area,
    Window,
    Screen,
    Record,
    Close,
}
const BUTTONS: [(Button, char); 5] = [(Button::Area, '\u{E8C6}'), (Button::Window, '\u{E8A7}'), (Button::Screen, '\u{E7F4}'), (Button::Record, '\u{E7C8}'), (Button::Close, '\u{E711}')];

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Pen,
    Arrow,
    Frame,
    Blur,
    Undo,
    Keep,
}
const TOOLS: [(Tool, char); 6] = [(Tool::Pen, '\u{E70F}'), (Tool::Arrow, '\u{E72A}'), (Tool::Frame, '\u{E739}'), (Tool::Blur, '\u{E8A9}'), (Tool::Undo, '\u{E7A7}'), (Tool::Keep, '\u{E73E}')];

#[derive(Clone)]
enum Mark {
    Pen(Vec<POINT>),
    Arrow(POINT, POINT),
    Frame(RECT),
    Blur(RECT),
}

enum Done {
    Cancel,
    Cut(RECT),
    Record,
}

struct Snip {
    w: i32,
    h: i32,
    pixels: Pixels,
    lit: (HDC, HBITMAP, HGDIOBJ),
    dim: (HDC, HBITMAP, HGDIOBJ),
    back: (HDC, HBITMAP, HGDIOBJ),
    font: HFONT,
    glyphs: HFONT,
    words: Words,
    /// Where the bar is, and the window and screen it would take, in this window's coordinates.
    bar: RECT,
    window: Option<RECT>,
    screen: RECT,
    hover: Option<Button>,
    from: Option<POINT>,
    at: POINT,
    /// Last thing the user did.
    opened: Instant,
    done: Option<Done>,
    /// The part cut out, being drawn on.
    cut: Option<RECT>,
    tool: Option<Tool>,
    tool_hover: Option<Tool>,
    marks: Vec<Mark>,
    drawing: Option<Mark>,
    /// Where the box being drawn started.
    mark_from: POINT,
}

impl Snip {
    fn button(&self, b: usize) -> RECT {
        let l = self.bar.left + 6 + b as i32 * (BUTTON + 2) + if b >= 3 { 8 } else { 0 } + if b >= 4 { 8 } else { 0 };
        RECT { left: l, top: self.bar.top + 4, right: l + BUTTON, bottom: self.bar.top + 4 + BUTTON }
    }
    fn button_at(&self, p: POINT) -> Option<Button> {
        (0..BUTTONS.len()).find(|&i| inside(&self.button(i), p)).map(|i| BUTTONS[i].0)
    }
    /// The bar of what to draw, under the part cut out (or above it, or inside, where there is room).
    fn tools(&self) -> Option<RECT> {
        let c = self.cut?;
        let w = 6 + TOOLS.len() as i32 * (BUTTON + 2) - 2 + 8 + 6;
        let h = BUTTON + 8;
        let left = (c.left + c.right) / 2 - w / 2;
        let left = left.clamp(self.screen.left + 8, (self.screen.right - w - 8).max(self.screen.left + 8));
        let top = if c.bottom + 8 + h < self.screen.bottom {
            c.bottom + 8
        } else if c.top - 8 - h > self.bar.bottom + 40 {
            c.top - 8 - h
        } else {
            c.bottom - h - 8
        };
        Some(RECT { left, top, right: left + w, bottom: top + h })
    }
    fn tool(&self, i: usize) -> Option<RECT> {
        let t = self.tools()?;
        let l = t.left + 6 + i as i32 * (BUTTON + 2) + if i >= 5 { 8 } else { 0 };
        Some(RECT { left: l, top: t.top + 4, right: l + BUTTON, bottom: t.top + 4 + BUTTON })
    }
    fn tool_at(&self, p: POINT) -> Option<Tool> {
        (0..TOOLS.len()).find(|&i| self.tool(i).is_some_and(|r| inside(&r, p))).map(|i| TOOLS[i].0)
    }
    fn tool_word(&self, t: Tool) -> &str {
        match t {
            Tool::Pen => &self.words.pen,
            Tool::Arrow => &self.words.arrow,
            Tool::Frame => &self.words.frame,
            Tool::Blur => &self.words.blur,
            Tool::Undo => &self.words.undo,
            Tool::Keep => &self.words.keep,
        }
    }
    fn word(&self, b: Button) -> &str {
        match b {
            Button::Area => &self.words.area,
            Button::Window => &self.words.window,
            Button::Screen => &self.words.screen,
            Button::Record => &self.words.record,
            Button::Close => &self.words.close,
        }
    }
}

thread_local! {
    static NOW: RefCell<Option<Snip>> = const { RefCell::new(None) };
}

fn inside(r: &RECT, p: POINT) -> bool {
    p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom
}

fn pos(lp: LPARAM) -> POINT {
    POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32 }
}

fn span(a: POINT, b: POINT) -> RECT {
    RECT { left: a.x.min(b.x), top: a.y.min(b.y), right: a.x.max(b.x) + 1, bottom: a.y.max(b.y) + 1 }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// A bitmap of these pixels, in a DC of its own.
unsafe fn dc_of(screen: HDC, p: &Pixels) -> Option<(HDC, HBITMAP, HGDIOBJ)> {
    unsafe {
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: p.w as i32, biHeight: -(p.h as i32), biPlanes: 1, biBitCount: 32, ..Default::default() },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let b = CreateDIBSection(Some(screen), &bi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        if bits.is_null() {
            let _ = DeleteObject(b.into());
            return None;
        }
        std::ptr::copy_nonoverlapping(p.bgra.as_ptr(), bits as *mut u8, p.bgra.len());
        let dc = CreateCompatibleDC(Some(screen));
        let old = SelectObject(dc, b.into());
        Some((dc, b, old))
    }
}

unsafe fn free((dc, b, old): (HDC, HBITMAP, HGDIOBJ)) {
    unsafe {
        SelectObject(dc, old);
        let _ = DeleteDC(dc);
        let _ = DeleteObject(b.into());
    }
}

/// The screen as it is now, still, to take from; `window` is the game's (or the one in front), for its button.
/// Nothing if the user changed their mind (Esc, the right button, the ✕, a click without dragging, or a minute
/// of nothing).
pub fn freeze(window: isize, words: Words) -> Option<Choice> {
    unsafe {
        let (x, y) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
        let (w, h) = (GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN));
        if w <= 0 || h <= 0 {
            return None;
        }
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bmp.into());
        let ok = BitBlt(mem, 0, 0, w, h, Some(screen), x, y, SRCCOPY | CAPTUREBLT).is_ok();
        SelectObject(mem, old);
        let _ = DeleteDC(mem);
        let pixels = ok.then(|| crate::image::from_hbitmap(bmp)).flatten();
        let _ = DeleteObject(bmp.into());
        let Some(mut pixels) = pixels else {
            ReleaseDC(None, screen);
            return None;
        };
        for q in pixels.bgra.as_chunks_mut::<4>().0 {
            q[3] = 255;
        }
        let mut darker = pixels.clone();
        for q in darker.bgra.as_chunks_mut::<4>().0 {
            for c in &mut q[..3] {
                *c = (*c as u32 * 45 / 100) as u8;
            }
        }
        let made = (dc_of(screen, &pixels), dc_of(screen, &darker));
        drop(darker);
        let back_dc = CreateCompatibleDC(Some(screen));
        let back_bmp = CreateCompatibleBitmap(screen, w, h);
        ReleaseDC(None, screen);
        let (Some(lit), Some(dim)) = made else {
            for m in [made.0, made.1].into_iter().flatten() {
                free(m);
            }
            let _ = DeleteDC(back_dc);
            let _ = DeleteObject(back_bmp.into());
            return None;
        };
        let back = (back_dc, back_bmp, SelectObject(back_dc, back_bmp.into()));
        let font = CreateFontW(-15, 0, 0, 0, 600, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI Variable Text"));
        let glyphs = CreateFontW(-18, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe Fluent Icons"));

        // The bar, near the top of the screen the pointer is on; that screen, and the window, for their buttons.
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromPoint(at, MONITOR_DEFAULTTOPRIMARY), &mut m);
        let local = |r: RECT| RECT { left: r.left - x, top: r.top - y, right: r.right - x, bottom: r.bottom - y };
        let mon = local(m.rcMonitor);
        let bar_w = 6 + BUTTONS.len() as i32 * (BUTTON + 2) - 2 + 16 + 6;
        let cx = (mon.left + mon.right) / 2;
        let bar = RECT { left: cx - bar_w / 2, top: mon.top + 24, right: cx + bar_w / 2, bottom: mon.top + 24 + BUTTON + 8 };
        let mut wr = RECT::default();
        let window = (window != 0
            && DwmGetWindowAttribute(HWND(window as _), DWMWA_EXTENDED_FRAME_BOUNDS, &mut wr as *mut _ as _, size_of::<RECT>() as u32).is_ok()
            && wr.right > wr.left
            && wr.bottom > wr.top)
            .then(|| local(wr));

        NOW.with_borrow_mut(|n| {
            *n = Some(Snip {
                w,
                h,
                pixels,
                lit,
                dim,
                back,
                font,
                glyphs,
                words,
                bar,
                window,
                screen: mon,
                hover: None,
                from: None,
                at: POINT::default(),
                opened: Instant::now(),
                done: None,
                cut: None,
                tool: None,
                tool_hover: None,
                marks: Vec::new(),
                drawing: None,
                mark_from: POINT::default(),
            })
        });

        let module = GetModuleHandleW(None).unwrap_or_default();
        let class = w!("SmoothSnip");
        let wc =
            WNDCLASSW { lpfnWndProc: Some(proc), hInstance: module.into(), lpszClassName: class, hCursor: LoadCursorW(None, IDC_CROSS).unwrap_or_default(), style: CS_DBLCLKS, ..Default::default() };
        RegisterClassW(&wc);
        let win = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW, class, w!("Smooth"), WS_POPUP | WS_VISIBLE, x, y, w, h, None, None, Some(module.into()), None);
        if let Ok(win) = win {
            let _ = SetForegroundWindow(win);
            let _ = SetFocus(Some(win));
            SetTimer(Some(win), 1, 100, None);
            let mut msg = MSG::default();
            while NOW.with_borrow(|n| n.as_ref().is_some_and(|s| s.done.is_none())) && GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = KillTimer(Some(win), 1);
            let _ = DestroyWindow(win);
        }
        let s = NOW.with_borrow_mut(|n| n.take())?;
        let choice = match s.done {
            Some(Done::Record) => Some(Choice::Record),
            Some(Done::Cut(r)) => {
                let r = RECT { left: r.left.clamp(0, s.w), top: r.top.clamp(0, s.h), right: r.right.clamp(0, s.w), bottom: r.bottom.clamp(0, s.h) };
                let (rw, rh) = ((r.right - r.left) as usize, (r.bottom - r.top) as usize);
                (rw > 0 && rh > 0).then(|| {
                    let drawn = if s.marks.is_empty() { None } else { drawn(&s, r) };
                    Choice::Picture(drawn.unwrap_or_else(|| {
                        let mut bgra = Vec::with_capacity(rw * rh * 4);
                        for row in r.top as usize..r.bottom as usize {
                            let start = (row * s.w as usize + r.left as usize) * 4;
                            bgra.extend_from_slice(&s.pixels.bgra[start..start + rw * 4]);
                        }
                        Pixels { w: rw as u32, h: rh as u32, bgra }
                    }))
                })
            }
            _ => None,
        };
        free(s.lit);
        free(s.dim);
        free(s.back);
        let _ = DeleteObject(s.font.into());
        let _ = DeleteObject(s.glyphs.into());
        choice
    }
}

/// The average colour of a square of the still screen, for blurring.
fn average(s: &Snip, x0: i32, y0: i32, x1: i32, y1: i32) -> COLORREF {
    let (mut sum, mut n) = ([0u32; 3], 0u32);
    for y in y0.max(0)..y1.min(s.h) {
        for x in x0.max(0)..x1.min(s.w) {
            let i = ((y * s.w + x) * 4) as usize;
            for (c, v) in sum.iter_mut().zip(&s.pixels.bgra[i..i + 3]) {
                *c += *v as u32;
            }
            n += 1;
        }
    }
    let n = n.max(1);
    COLORREF((sum[2] / n) | (sum[1] / n) << 8 | (sum[0] / n) << 16)
}

/// The marks, drawn on `dc`, which starts at (`dx`, `dy`) of the screen.
unsafe fn marks(s: &Snip, dc: HDC, list: &[&Mark], dx: i32, dy: i32) {
    unsafe {
        let lb = LOGBRUSH { lbStyle: BS_SOLID, lbColor: COLORREF(INK), lbHatch: 0 };
        let pen = ExtCreatePen(PEN_STYLE(PS_GEOMETRIC.0 | PS_ENDCAP_ROUND.0 | PS_JOIN_ROUND.0), 4, &lb, None);
        let old_pen = SelectObject(dc, pen.into());
        let old_brush = SelectObject(dc, GetStockObject(NULL_BRUSH));
        let at = |p: POINT| POINT { x: p.x - dx, y: p.y - dy };
        for m in list {
            match m {
                Mark::Pen(points) => {
                    let pts: Vec<POINT> = points.iter().map(|p| at(*p)).collect();
                    if pts.len() == 1 {
                        let _ = Polyline(dc, &[pts[0], POINT { x: pts[0].x + 1, y: pts[0].y }]);
                    } else {
                        let _ = Polyline(dc, &pts);
                    }
                }
                Mark::Arrow(a, b) => {
                    let (a, b) = (at(*a), at(*b));
                    let _ = Polyline(dc, &[a, b]);
                    let (vx, vy) = ((b.x - a.x) as f32, (b.y - a.y) as f32);
                    let len = (vx * vx + vy * vy).sqrt().max(1.0);
                    let (ux, uy) = (vx / len, vy / len);
                    let head = 18.0f32.min(len * 0.6);
                    for side in [-1.0f32, 1.0] {
                        let (rx, ry) = (-uy * side, ux * side);
                        let p = POINT { x: (b.x as f32 - ux * head + rx * head * 0.55) as i32, y: (b.y as f32 - uy * head + ry * head * 0.55) as i32 };
                        let _ = Polyline(dc, &[b, p]);
                    }
                }
                Mark::Frame(r) => {
                    let _ = Rectangle(dc, r.left - dx, r.top - dy, r.right - dx, r.bottom - dy);
                }
                Mark::Blur(r) => {
                    let mut y = r.top;
                    while y < r.bottom {
                        let mut x = r.left;
                        while x < r.right {
                            let (x1, y1) = ((x + BLOCK).min(r.right), (y + BLOCK).min(r.bottom));
                            let b = CreateSolidBrush(average(s, x, y, x1, y1));
                            FillRect(dc, &RECT { left: x - dx, top: y - dy, right: x1 - dx, bottom: y1 - dy }, b);
                            let _ = DeleteObject(b.into());
                            x += BLOCK;
                        }
                        y += BLOCK;
                    }
                }
            }
        }
        SelectObject(dc, old_brush);
        SelectObject(dc, old_pen);
        let _ = DeleteObject(pen.into());
    }
}

/// The part cut out with what was drawn on it.
fn drawn(s: &Snip, r: RECT) -> Option<Pixels> {
    unsafe {
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let b = CreateDIBSection(Some(s.lit.0), &bi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let dc = CreateCompatibleDC(Some(s.lit.0));
        let old = SelectObject(dc, b.into());
        let _ = BitBlt(dc, 0, 0, w, h, Some(s.lit.0), r.left, r.top, SRCCOPY);
        let list: Vec<&Mark> = s.marks.iter().collect();
        marks(s, dc, &list, r.left, r.top);
        let _ = GdiFlush();
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        if !bits.is_null() {
            std::ptr::copy_nonoverlapping(bits as *const u8, bgra.as_mut_ptr(), bgra.len());
        }
        SelectObject(dc, old);
        let _ = DeleteDC(dc);
        let _ = DeleteObject(b.into());
        for q in bgra.as_chunks_mut::<4>().0 {
            q[3] = 255;
        }
        (!bits.is_null()).then_some(Pixels { w: w as u32, h: h as u32, bgra })
    }
}

unsafe fn pill(dc: HDC, r: RECT, brush: HBRUSH, radius: i32) {
    unsafe {
        let rgn = CreateRoundRectRgn(r.left, r.top, r.right, r.bottom, radius, radius);
        let _ = FillRgn(dc, rgn, brush);
        let _ = DeleteObject(rgn.into());
    }
}

unsafe fn paint(s: &Snip, dc: HDC, rc: RECT) {
    unsafe {
        let b = s.back.0;
        let _ = BitBlt(b, 0, 0, s.w, s.h, Some(s.dim.0), 0, 0, SRCCOPY);
        SetBkMode(b, TRANSPARENT);
        SetTextColor(b, COLORREF(0x00FFFFFF));
        let old_font = SelectObject(b, s.font.into());
        let white = CreateSolidBrush(COLORREF(0x00FFFFFF));
        // What would be taken: what is dragged over, or the window or screen whose button the pointer is on.
        let lit = match (s.from, s.hover) {
            (_, _) if s.cut.is_some() => s.cut,
            (Some(f), _) => Some(span(f, s.at)),
            (None, Some(Button::Window)) => s.window,
            (None, Some(Button::Screen)) => Some(s.screen),
            _ => None,
        };
        if let Some(r) = lit {
            let _ = BitBlt(b, r.left, r.top, r.right - r.left, r.bottom - r.top, Some(s.lit.0), r.left, r.top, SRCCOPY);
            FrameRect(b, &r, white);
            if s.cut.is_some() {
                let mut list: Vec<&Mark> = s.marks.iter().collect();
                list.extend(s.drawing.as_ref());
                let clip = CreateRectRgn(r.left, r.top, r.right, r.bottom);
                SelectClipRgn(b, Some(clip));
                marks(s, b, &list, 0, 0);
                SelectClipRgn(b, None);
                let _ = DeleteObject(clip.into());
            }
            if s.from.is_some() || s.cut.is_some() {
                let size = wide(&format!("{} × {}", r.right - r.left, r.bottom - r.top));
                let ty = if r.top >= 24 { r.top - 22 } else { r.bottom + 4 };
                let _ = TextOutW(b, r.left, ty, &size);
            }
        }
        // The bar.
        let bg = CreateSolidBrush(COLORREF(0x00202020));
        let hi = CreateSolidBrush(COLORREF(0x00404040));
        let rgn = CreateRoundRectRgn(s.bar.left, s.bar.top, s.bar.right, s.bar.bottom, 22, 22);
        let _ = FillRgn(b, rgn, bg);
        let _ = DeleteObject(rgn.into());
        let line = CreateSolidBrush(COLORREF(0x00505050));
        for gap in [3usize, 4] {
            let x = s.button(gap).left - 6;
            let r = RECT { left: x, top: s.bar.top + 14, right: x + 1, bottom: s.bar.bottom - 14 };
            FillRect(b, &r, line);
        }
        let _ = DeleteObject(line.into());
        SelectObject(b, s.glyphs.into());
        for (i, (btn, glyph)) in BUTTONS.iter().enumerate() {
            let mut r = s.button(i);
            let on = s.hover == Some(*btn) || *btn == Button::Area && s.hover.is_none();
            if on {
                let rr = CreateRoundRectRgn(r.left, r.top, r.right, r.bottom, 12, 12);
                let _ = FillRgn(b, rr, hi);
                let _ = DeleteObject(rr.into());
            }
            SetTextColor(b, COLORREF(if *btn == Button::Record { 0x004D48E5 } else { 0x00FFFFFF }));
            let mut g = wide(&glyph.to_string());
            DrawTextW(b, &mut g, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }
        // What to draw with.
        if let Some(t) = s.tools() {
            pill(b, t, bg, 22);
            let line = CreateSolidBrush(COLORREF(0x00505050));
            if let Some(k) = s.tool(5) {
                FillRect(b, &RECT { left: k.left - 6, top: t.top + 14, right: k.left - 5, bottom: t.bottom - 14 }, line);
            }
            let _ = DeleteObject(line.into());
            for (i, (tool, glyph)) in TOOLS.iter().enumerate() {
                let Some(mut r) = s.tool(i) else { continue };
                if s.tool == Some(*tool) || s.tool_hover == Some(*tool) {
                    pill(b, r, hi, 12);
                }
                SetTextColor(
                    b,
                    COLORREF(match tool {
                        Tool::Keep => 0x0060D060,
                        _ if s.tool == Some(*tool) => INK,
                        _ => 0x00FFFFFF,
                    }),
                );
                let mut g = wide(&glyph.to_string());
                DrawTextW(b, &mut g, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
        }
        // The name of what is under the pointer, below the bar.
        SelectObject(b, s.font.into());
        SetTextColor(b, COLORREF(0x00FFFFFF));
        let word = wide(match (s.tool_hover, s.hover) {
            (Some(t), _) => s.tool_word(t),
            (None, Some(h)) => s.word(h),
            (None, None) if s.cut.is_some() => s.tool_word(s.tool.unwrap_or(Tool::Keep)),
            _ => s.word(Button::Area),
        });
        let mut sz = SIZE::default();
        let _ = GetTextExtentPoint32W(b, &word, &mut sz);
        let cx = (s.bar.left + s.bar.right) / 2;
        let tag = RECT { left: cx - sz.cx / 2 - 12, top: s.bar.bottom + 8, right: cx + sz.cx / 2 + 12, bottom: s.bar.bottom + 8 + sz.cy + 10 };
        let rgn = CreateRoundRectRgn(tag.left, tag.top, tag.right, tag.bottom, sz.cy + 10, sz.cy + 10);
        let _ = FillRgn(b, rgn, bg);
        let _ = DeleteObject(rgn.into());
        let _ = TextOutW(b, cx - sz.cx / 2, tag.top + 5, &word);
        let _ = DeleteObject(bg.into());
        let _ = DeleteObject(hi.into());
        let _ = DeleteObject(white.into());
        SelectObject(b, old_font);
        let _ = BitBlt(dc, rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, Some(b), rc.left, rc.top, SRCCOPY);
    }
}

unsafe extern "system" fn proc(win: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_ERASEBKGND {
            return LRESULT(1);
        }
        // Some calls below send messages back here at once (ReleaseCapture, BeginPaint): those go on by themselves.
        let handled = NOW.with(|n| {
            let mut n = n.try_borrow_mut().ok()?;
            let s = n.as_mut()?;
            let redraw = || {
                let _ = InvalidateRect(Some(win), None, false);
            };
            match msg {
                WM_LBUTTONDOWN => {
                    let p = pos(lp);
                    s.opened = Instant::now();
                    if let Some(t) = s.tool_at(p) {
                        match t {
                            Tool::Undo => {
                                s.marks.pop();
                            }
                            Tool::Keep => s.done = s.cut.map(Done::Cut),
                            t => s.tool = if s.tool == Some(t) { None } else { Some(t) },
                        }
                        redraw();
                        return Some(LRESULT(0));
                    }
                    match s.button_at(p) {
                        Some(Button::Area) => {
                            (s.cut, s.marks) = (None, Vec::new());
                            redraw();
                        }
                        Some(Button::Window) => s.done = Some(s.window.map_or(Done::Cancel, Done::Cut)),
                        Some(Button::Screen) => s.done = Some(Done::Cut(s.screen)),
                        Some(Button::Record) => s.done = Some(Done::Record),
                        Some(Button::Close) => s.done = Some(Done::Cancel),
                        None => match (s.cut, s.tool) {
                            (Some(c), Some(t)) if inside(&c, p) => {
                                s.mark_from = p;
                                s.drawing = Some(match t {
                                    Tool::Pen => Mark::Pen(vec![p]),
                                    Tool::Arrow => Mark::Arrow(p, p),
                                    Tool::Frame => Mark::Frame(span(p, p)),
                                    _ => Mark::Blur(span(p, p)),
                                });
                                SetCapture(win);
                                redraw();
                            }
                            (Some(c), None) if inside(&c, p) => {}
                            _ => {
                                (s.cut, s.marks, s.tool) = (None, Vec::new(), None);
                                (s.from, s.at) = (Some(p), p);
                                SetCapture(win);
                                redraw();
                            }
                        },
                    }
                    Some(LRESULT(0))
                }
                WM_LBUTTONDBLCLK => {
                    if s.cut.is_some_and(|c| inside(&c, pos(lp))) && s.tool.is_none() {
                        s.done = s.cut.map(Done::Cut);
                    }
                    Some(LRESULT(0))
                }
                WM_MOUSEMOVE => {
                    s.at = pos(lp);
                    let p = s.at;
                    if let Some(d) = s.drawing.as_mut() {
                        let c = s.cut.unwrap_or_default();
                        let q = POINT { x: p.x.clamp(c.left, c.right - 1), y: p.y.clamp(c.top, c.bottom - 1) };
                        match d {
                            Mark::Pen(pts) => pts.push(q),
                            Mark::Arrow(_, b) => *b = q,
                            Mark::Frame(r) | Mark::Blur(r) => *r = span(s.mark_from, q),
                        }
                        redraw();
                        return Some(LRESULT(0));
                    }
                    let hover = if s.from.is_none() { s.button_at(p) } else { None };
                    let tool_hover = if s.from.is_none() { s.tool_at(p) } else { None };
                    if s.from.is_some() || hover != s.hover || tool_hover != s.tool_hover {
                        (s.hover, s.tool_hover) = (hover, tool_hover);
                        redraw();
                    }
                    Some(LRESULT(0))
                }
                WM_LBUTTONUP => {
                    if let Some(d) = s.drawing.take() {
                        let _ = ReleaseCapture();
                        s.marks.push(d);
                        redraw();
                    } else if let Some(f) = s.from.take() {
                        let _ = ReleaseCapture();
                        let r = span(f, pos(lp));
                        if r.right - r.left >= 4 && r.bottom - r.top >= 4 {
                            s.cut = Some(r);
                        } else {
                            s.done = Some(Done::Cancel);
                        }
                        redraw();
                    }
                    Some(LRESULT(0))
                }
                WM_RBUTTONDOWN => {
                    s.done = Some(Done::Cancel);
                    Some(LRESULT(0))
                }
                WM_KEYDOWN => {
                    s.opened = Instant::now();
                    let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                    match VIRTUAL_KEY(wp.0 as u16) {
                        VK_ESCAPE => s.done = Some(Done::Cancel),
                        VK_RETURN | VK_SPACE => s.done = s.cut.map(Done::Cut),
                        VK_C if ctrl => s.done = s.cut.map(Done::Cut),
                        VK_Z if ctrl => {
                            s.marks.pop();
                            redraw();
                        }
                        // The tools by their letters: pen, arrow, box (rectangle), blur.
                        k @ (VK_P | VK_A | VK_R | VK_B) if s.cut.is_some() && !ctrl => {
                            let t = match k {
                                VK_P => Tool::Pen,
                                VK_A => Tool::Arrow,
                                VK_R => Tool::Frame,
                                _ => Tool::Blur,
                            };
                            s.tool = if s.tool == Some(t) { None } else { Some(t) };
                            redraw();
                        }
                        _ => return None,
                    }
                    Some(LRESULT(0))
                }
                WM_TIMER => {
                    // Esc even when Windows did not let this window have the keyboard.
                    if GetAsyncKeyState(VK_ESCAPE.0 as i32) < 0 || s.from.is_none() && s.drawing.is_none() && s.opened.elapsed().as_secs() >= GIVE_UP_SECS {
                        s.done = Some(Done::Cancel);
                    } else if s.cut.is_some() && GetAsyncKeyState(VK_RETURN.0 as i32) < 0 && GetForegroundWindow() != win {
                        // Enter, even when Windows did not let this window have the keyboard.
                        s.done = s.cut.map(Done::Cut);
                    }
                    Some(LRESULT(0))
                }
                WM_CANCELMODE | WM_CLOSE => {
                    s.done = Some(Done::Cancel);
                    Some(LRESULT(0))
                }
                WM_PAINT => {
                    let mut ps = PAINTSTRUCT::default();
                    let dc = BeginPaint(win, &mut ps);
                    paint(s, dc, ps.rcPaint);
                    let _ = EndPaint(win, &ps);
                    Some(LRESULT(0))
                }
                _ => None,
            }
        });
        handled.unwrap_or_else(|| DefWindowProcW(win, msg, wp, lp))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "covers the screen for a moment"]
    fn draws_on_a_cut() {
        let words = Words {
            area: "area".into(),
            window: "window".into(),
            screen: "screen".into(),
            record: "record".into(),
            close: "close".into(),
            pen: "pen".into(),
            arrow: "arrow".into(),
            frame: "box".into(),
            blur: "blur".into(),
            undo: "undo".into(),
            keep: "keep".into(),
        };
        let driver = std::thread::spawn(|| unsafe {
            let mut win = None;
            for _ in 0..200 {
                std::thread::sleep(std::time::Duration::from_millis(20));
                if let Ok(h) = FindWindowW(w!("SmoothSnip"), None) {
                    win = Some(h);
                    break;
                }
            }
            let win = win.expect("no window");
            std::thread::sleep(std::time::Duration::from_millis(300));
            let at = |x: i32, y: i32| LPARAM(((y as u32) << 16 | (x as u32 & 0xFFFF)) as isize);
            let mouse = |m: u32, x: i32, y: i32| {
                SendMessageW(win, m, Some(WPARAM(0)), Some(at(x, y)));
            };
            let key = |k: VIRTUAL_KEY| {
                SendMessageW(win, WM_KEYDOWN, Some(WPARAM(k.0 as usize)), Some(LPARAM(0)));
            };
            let drag = |a: (i32, i32), b: (i32, i32)| {
                mouse(WM_LBUTTONDOWN, a.0, a.1);
                mouse(WM_MOUSEMOVE, (a.0 + b.0) / 2, (a.1 + b.1) / 2);
                mouse(WM_MOUSEMOVE, b.0, b.1);
                mouse(WM_LBUTTONUP, b.0, b.1);
            };
            drag((200, 300), (600, 600));
            key(VK_R);
            drag((250, 350), (400, 450));
            key(VK_A);
            drag((450, 550), (550, 400));
            key(VK_B);
            drag((420, 320), (590, 380));
            std::thread::sleep(std::time::Duration::from_millis(400));
            key(VK_RETURN);
        });
        let got = freeze(0, words);
        driver.join().unwrap();
        let Some(Choice::Picture(p)) = got else { panic!("nothing kept") };
        assert_eq!((p.w, p.h), (401, 301));
        let red = p.bgra.as_chunks::<4>().0.iter().filter(|q| q[2] > 200 && q[1] < 90 && q[0] < 90).count();
        println!("{}x{}, {red} red pixels", p.w, p.h);
        assert!(red > 500);
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED) };
        crate::image::save_png(&std::env::temp_dir().join("smooth-snip-test.png"), &p).unwrap();
    }
}
