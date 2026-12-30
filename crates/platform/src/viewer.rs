//! A picture viewer, in place of Photos: opens at once, one picture in memory at a time, and is gone when
//! closed. Fit to the window, wheel to zoom where the pointer is, drag to move, arrows for the other pictures in
//! the folder, Del to the Recycle Bin, Ctrl+C to copy, the right button for the rest.
use std::cell::RefCell;
use std::path::{Path, PathBuf};

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::image::Pixels;

/// What can be opened: what Windows' own decoders read (WebP, HEIC and AVIF with their extensions).
pub const KINDS: [&str; 15] = ["png", "jpg", "jpeg", "jfif", "bmp", "gif", "tif", "tiff", "webp", "heic", "heif", "avif", "ico", "jxr", "dib"];
const BACK: u32 = 0x001C1C1C;

/// The menu's words, in the user's language.
pub struct Words {
    pub copy: String,
    pub folder: String,
    pub paint: String,
    pub delete: String,
    pub fit: String,
    pub actual: String,
}

struct Shown {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    w: i32,
    h: i32,
    pixels: Pixels,
}

struct View {
    files: Vec<PathBuf>,
    at: usize,
    shown: Option<Shown>,
    /// None: fit to the window.
    zoom: Option<f32>,
    /// The picture's point at the middle of the window.
    centre: (f32, f32),
    drag: Option<(POINT, (f32, f32))>,
    back: Option<(HDC, HBITMAP, HGDIOBJ, i32, i32)>,
    full: Option<(WINDOW_STYLE, RECT)>,
    words: Words,
    font: HFONT,
    failed: bool,
}

thread_local! {
    static NOW: RefCell<Option<View>> = const { RefCell::new(None) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn kind_of(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| KINDS.contains(&e.to_lowercase().as_str()))
}

/// Names as people count: "2" before "10".
fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, _) => return std::cmp::Ordering::Less,
            (_, None) => return std::cmp::Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let n = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        s.push(c);
                        it.next();
                    }
                    s.trim_start_matches('0').to_string()
                };
                let (p, q) = (n(&mut x), n(&mut y));
                let o = p.len().cmp(&q.len()).then(p.cmp(&q));
                if o.is_ne() {
                    return o;
                }
            }
            (Some(c), Some(d)) => {
                let o = c.to_lowercase().cmp(d.to_lowercase());
                if o.is_ne() {
                    return o;
                }
                x.next();
                y.next();
            }
        }
    }
}

fn siblings(path: &Path) -> (Vec<PathBuf>, usize) {
    let mut files: Vec<PathBuf> = path.parent().and_then(|d| std::fs::read_dir(d).ok()).map(|r| r.flatten().map(|e| e.path()).filter(|p| p.is_file() && kind_of(p)).collect()).unwrap_or_default();
    files.sort_by(|a, b| natural(&a.file_name().unwrap_or_default().to_string_lossy(), &b.file_name().unwrap_or_default().to_string_lossy()));
    let at = files.iter().position(|p| p == path).unwrap_or_else(|| {
        files.insert(0, path.to_path_buf());
        0
    });
    (files, at)
}

/// How the camera was held (EXIF), so photos from a phone stand upright.
fn orientation(path: &Path) -> u16 {
    unsafe {
        let Ok(f) = crate::image::wic() else { return 1 };
        let Ok(d) = f.CreateDecoderFromFilename(&HSTRING::from(path.as_os_str()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand) else { return 1 };
        let Ok(fr) = d.GetFrame(0) else { return 1 };
        let Ok(q) = fr.GetMetadataQueryReader() else { return 1 };
        for name in [w!("/app1/ifd/{ushort=274}"), w!("/ifd/{ushort=274}")] {
            use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToUInt16, PROPVARIANT};
            let mut v = PROPVARIANT::default();
            if q.GetMetadataByName(name, &mut v).is_ok() {
                let o = PropVariantToUInt16(&v);
                let _ = PropVariantClear(&mut v);
                if let Ok(o) = o {
                    return o;
                }
            }
        }
        1
    }
}

fn turn(p: Pixels, o: u16) -> Pixels {
    let (w, h) = (p.w as usize, p.h as usize);
    let at = |x: usize, y: usize| &p.bgra[(y * w + x) * 4..(y * w + x) * 4 + 4];
    let (nw, nh) = if matches!(o, 5..=8) { (h, w) } else { (w, h) };
    let mut out = Vec::with_capacity(p.bgra.len());
    for y in 0..nh {
        for x in 0..nw {
            let (sx, sy) = match o {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                8 => (w - 1 - y, x),
                _ => (x, y),
            };
            out.extend_from_slice(at(sx, sy));
        }
    }
    Pixels { w: nw as u32, h: nh as u32, bgra: out }
}

unsafe fn show(p: &Pixels) -> Option<Shown> {
    unsafe {
        // Laid on the background once, so drawing is a plain stretch.
        let mut flat = p.clone();
        let (br, bg, bb) = (BACK & 0xFF, (BACK >> 8) & 0xFF, (BACK >> 16) & 0xFF);
        for q in flat.bgra.as_chunks_mut::<4>().0 {
            let a = 255 - q[3] as u32;
            q[0] = (q[0] as u32 + bb * a / 255) as u8;
            q[1] = (q[1] as u32 + bg * a / 255) as u8;
            q[2] = (q[2] as u32 + br * a / 255) as u8;
            q[3] = 255;
        }
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: p.w as i32, biHeight: -(p.h as i32), biPlanes: 1, biBitCount: 32, ..Default::default() },
            ..Default::default()
        };
        let screen = GetDC(None);
        let mut bits = std::ptr::null_mut();
        let bmp = CreateDIBSection(Some(screen), &bi, DIB_RGB_COLORS, &mut bits, None, 0).ok();
        let dc = CreateCompatibleDC(Some(screen));
        ReleaseDC(None, screen);
        let Some(bmp) = bmp.filter(|_| !bits.is_null()) else {
            let _ = DeleteDC(dc);
            return None;
        };
        std::ptr::copy_nonoverlapping(flat.bgra.as_ptr(), bits as *mut u8, flat.bgra.len());
        let old = SelectObject(dc, bmp.into());
        Some(Shown { dc, bmp, old, w: p.w as i32, h: p.h as i32, pixels: p.clone() })
    }
}

unsafe fn drop_shown(s: Shown) {
    unsafe {
        SelectObject(s.dc, s.old);
        let _ = DeleteDC(s.dc);
        let _ = DeleteObject(s.bmp.into());
    }
}

impl View {
    fn path(&self) -> Option<&PathBuf> {
        self.files.get(self.at)
    }
    unsafe fn load(&mut self) {
        unsafe {
            if let Some(s) = self.shown.take() {
                drop_shown(s);
            }
            self.zoom = None;
            self.failed = false;
            let Some(path) = self.path().cloned() else { return };
            match crate::image::load(&path.to_string_lossy(), 0) {
                Ok(p) => {
                    let o = orientation(&path);
                    let p = if o > 1 { turn(p, o) } else { p };
                    self.centre = (p.w as f32 / 2.0, p.h as f32 / 2.0);
                    self.shown = show(&p);
                    self.failed = self.shown.is_none();
                }
                Err(_) => self.failed = true,
            }
        }
    }
    fn scale(&self, cw: i32, ch: i32) -> f32 {
        match (&self.shown, self.zoom) {
            (_, Some(z)) => z,
            (Some(s), None) => (cw as f32 / s.w as f32).min(ch as f32 / s.h as f32).min(1.0),
            _ => 1.0,
        }
    }
    fn title(&self, cw: i32, ch: i32) -> String {
        let name = self.path().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match &self.shown {
            Some(s) => format!("{name} — {}/{} — {}×{} — {:.0}%", self.at + 1, self.files.len(), s.w, s.h, self.scale(cw, ch) * 100.0),
            None => name,
        }
    }
}

fn client(win: HWND) -> (i32, i32) {
    let mut r = RECT::default();
    let _ = unsafe { GetClientRect(win, &mut r) };
    (r.right.max(1), r.bottom.max(1))
}

unsafe fn retitle(win: HWND, v: &View) {
    let (cw, ch) = client(win);
    let t = wide(&v.title(cw, ch));
    let _ = unsafe { SetWindowTextW(win, PCWSTR(t.as_ptr())) };
    let _ = unsafe { InvalidateRect(Some(win), None, false) };
}

/// Opens the viewer on this picture and returns when it is closed.
pub fn run(path: &Path, words: Words) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let path = std::fs::canonicalize(path).map(|p| PathBuf::from(p.to_string_lossy().trim_start_matches(r"\\?\"))).unwrap_or(path.to_path_buf());
        let (files, at) = siblings(&path);
        let font = CreateFontW(-15, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI Variable Text"));
        let mut v = View { files, at, shown: None, zoom: None, centre: (0.0, 0.0), drag: None, back: None, full: None, words, font, failed: false };
        v.load();

        // Big enough for the picture, at most most of the screen, in the middle.
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY), &mut m);
        let wa = m.rcWork;
        let (aw, ah) = ((wa.right - wa.left) as f32 * 0.8, (wa.bottom - wa.top) as f32 * 0.8);
        let (iw, ih) = v.shown.as_ref().map_or((900.0, 600.0), |s| (s.w as f32, s.h as f32));
        let k = (aw / iw).min(ah / ih).min(1.0);
        // The window around the picture, its title bar and edges included.
        let mut r = RECT { left: 0, top: 0, right: ((iw * k).ceil() as i32).max(480), bottom: ((ih * k).ceil() as i32).max(280) };
        let _ = AdjustWindowRectEx(&mut r, WS_OVERLAPPEDWINDOW, false, WINDOW_EX_STYLE(0));
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let (x, y) = (wa.left + (wa.right - wa.left - w) / 2, wa.top + (wa.bottom - wa.top - h) / 2);

        NOW.with_borrow_mut(|n| *n = Some(v));
        let module = GetModuleHandleW(None).unwrap_or_default();
        let class = w!("SmoothViewer");
        let icon = LoadIconW(Some(module.into()), PCWSTR(1 as _)).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: module.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: icon,
            style: CS_DBLCLKS,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let Ok(win) = CreateWindowExW(WINDOW_EX_STYLE(0), class, w!("Smooth"), WS_OVERLAPPEDWINDOW | WS_VISIBLE, x, y, w, h, None, None, Some(module.into()), None) else { return };
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(win, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as _, 4);
        NOW.with_borrow(|n| {
            if let Some(v) = n {
                retitle(win, v);
            }
        });
        let _ = SetForegroundWindow(win);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if let Some(mut v) = NOW.with_borrow_mut(|n| n.take()) {
            if let Some(s) = v.shown.take() {
                drop_shown(s);
            }
            if let Some((dc, b, o, _, _)) = v.back.take() {
                SelectObject(dc, o);
                let _ = DeleteDC(dc);
                let _ = DeleteObject(b.into());
            }
            let _ = DeleteObject(v.font.into());
        }
    }
}

unsafe fn paint(win: HWND, v: &mut View, dc: HDC) {
    unsafe {
        let (cw, ch) = client(win);
        if v.back.as_ref().is_none_or(|b| b.3 != cw || b.4 != ch) {
            if let Some((bdc, b, o, _, _)) = v.back.take() {
                SelectObject(bdc, o);
                let _ = DeleteDC(bdc);
                let _ = DeleteObject(b.into());
            }
            let bdc = CreateCompatibleDC(Some(dc));
            let b = CreateCompatibleBitmap(dc, cw, ch);
            let o = SelectObject(bdc, b.into());
            v.back = Some((bdc, b, o, cw, ch));
        }
        let Some((b, ..)) = v.back else { return };
        let bg = CreateSolidBrush(COLORREF(BACK));
        FillRect(b, &RECT { left: 0, top: 0, right: cw, bottom: ch }, bg);
        let _ = DeleteObject(bg.into());
        let k = v.scale(cw, ch);
        if let Some(s) = &v.shown {
            let (dw, dh) = (s.w as f32 * k, s.h as f32 * k);
            let (dx, dy) = if v.zoom.is_none() { ((cw as f32 - dw) / 2.0, (ch as f32 - dh) / 2.0) } else { (cw as f32 / 2.0 - v.centre.0 * k, ch as f32 / 2.0 - v.centre.1 * k) };
            SetStretchBltMode(b, if k < 1.0 { HALFTONE } else { COLORONCOLOR });
            let _ = SetBrushOrgEx(b, 0, 0, None);
            let _ = StretchBlt(b, dx.round() as i32, dy.round() as i32, dw.round() as i32, dh.round() as i32, Some(s.dc), 0, 0, s.w, s.h, SRCCOPY);
        } else {
            let old = SelectObject(b, v.font.into());
            SetBkMode(b, TRANSPARENT);
            SetTextColor(b, COLORREF(0x00A0A0A0));
            let mut t: Vec<u16> = (if v.failed { "×" } else { "" }).encode_utf16().collect();
            let mut r = RECT { left: 0, top: 0, right: cw, bottom: ch };
            DrawTextW(b, &mut t, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            SelectObject(b, old);
        }
        let _ = BitBlt(dc, 0, 0, cw, ch, Some(b), 0, 0, SRCCOPY);
    }
}

/// Zoom by `by`, keeping the picture's point under (`x`, `y`) where it is.
fn zoom_at(win: HWND, v: &mut View, by: f32, x: i32, y: i32) {
    let Some(s) = &v.shown else { return };
    let (cw, ch) = client(win);
    let k = v.scale(cw, ch);
    if v.zoom.is_none() {
        v.centre = (s.w as f32 / 2.0, s.h as f32 / 2.0);
    }
    let under = (v.centre.0 + (x as f32 - cw as f32 / 2.0) / k, v.centre.1 + (y as f32 - ch as f32 / 2.0) / k);
    let nk = (k * by).clamp(0.02, 32.0);
    v.zoom = Some(nk);
    v.centre = (under.0 - (x as f32 - cw as f32 / 2.0) / nk, under.1 - (y as f32 - ch as f32 / 2.0) / nk);
}

fn copy(v: &View) {
    if let Some(s) = &v.shown {
        crate::clipboard::write(0, &crate::clipboard::Clip::Image(s.pixels.clone()));
    }
}

/// To the Recycle Bin, where it can be brought back.
fn recycle(path: &Path) -> bool {
    let from: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().chain([0, 0]).collect();
    let mut op = SHFILEOPSTRUCTW { wFunc: FO_DELETE, pFrom: PCWSTR(from.as_ptr()), fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 as u16, ..Default::default() };
    unsafe { SHFileOperationW(&mut op) == 0 && !op.fAnyOperationsAborted.as_bool() }
}

unsafe fn step(win: HWND, v: &mut View, by: isize) {
    unsafe {
        if v.files.is_empty() {
            return;
        }
        let n = v.files.len() as isize;
        v.at = ((v.at as isize + by).rem_euclid(n)) as usize;
        v.load();
        retitle(win, v);
    }
}

unsafe fn remove(win: HWND, v: &mut View) {
    unsafe {
        let Some(p) = v.path().cloned() else { return };
        if !recycle(&p) {
            return;
        }
        v.files.remove(v.at);
        if v.files.is_empty() {
            let _ = DestroyWindow(win);
            return;
        }
        v.at = v.at.min(v.files.len() - 1);
        v.load();
        retitle(win, v);
    }
}

unsafe fn fullscreen(win: HWND, v: &mut View) {
    unsafe {
        match v.full.take() {
            Some((style, r)) => {
                SetWindowLongPtrW(win, GWL_STYLE, style.0 as isize);
                let _ = SetWindowPos(win, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_FRAMECHANGED);
            }
            None => {
                let style = WINDOW_STYLE(GetWindowLongPtrW(win, GWL_STYLE) as u32);
                let mut r = RECT::default();
                let _ = GetWindowRect(win, &mut r);
                v.full = Some((style, r));
                let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                let _ = GetMonitorInfoW(MonitorFromWindow(win, MONITOR_DEFAULTTONEAREST), &mut m);
                SetWindowLongPtrW(win, GWL_STYLE, (style.0 & !WS_OVERLAPPEDWINDOW.0 | WS_POPUP.0) as isize);
                let r = m.rcMonitor;
                let _ = SetWindowPos(win, Some(HWND_TOP), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_FRAMECHANGED);
            }
        }
    }
}

const COPY: usize = 1;
const FOLDER: usize = 2;
const PAINT: usize = 3;
const DELETE: usize = 4;
const FIT: usize = 5;
const ACTUAL: usize = 6;

unsafe fn menu(win: HWND, v: &mut View, at: POINT) {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        for (id, word) in [(COPY, &v.words.copy), (FOLDER, &v.words.folder), (PAINT, &v.words.paint), (FIT, &v.words.fit), (ACTUAL, &v.words.actual), (DELETE, &v.words.delete)] {
            if id == FIT || id == DELETE {
                let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
            }
            let t = wide(word);
            let _ = AppendMenuW(m, MF_STRING, id, PCWSTR(t.as_ptr()));
        }
        let picked = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, at.x, at.y, None, win, None).0 as usize;
        let _ = DestroyMenu(m);
        let path = v.path().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        match picked {
            COPY => copy(v),
            FOLDER => crate::util::reveal(&path),
            PAINT => {
                crate::util::run("mspaint.exe", &format!("\"{path}\""), false);
            }
            DELETE => remove(win, v),
            FIT => {
                v.zoom = None;
                retitle(win, v);
            }
            ACTUAL => {
                let (cw, ch) = client(win);
                zoom_at(win, v, 1.0 / v.scale(cw, ch), cw / 2, ch / 2);
                retitle(win, v);
            }
            _ => {}
        }
    }
}

unsafe extern "system" fn proc(win: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_ERASEBKGND => return LRESULT(1),
            WM_DESTROY => {
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
        let pos = |lp: LPARAM| POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32 };
        let handled = NOW.with(|n| {
            let mut n = n.try_borrow_mut().ok()?;
            let v = n.as_mut()?;
            match msg {
                WM_PAINT => {
                    let mut ps = PAINTSTRUCT::default();
                    let dc = BeginPaint(win, &mut ps);
                    paint(win, v, dc);
                    let _ = EndPaint(win, &ps);
                }
                WM_SIZE => retitle(win, v),
                WM_MOUSEWHEEL => {
                    let d = ((wp.0 >> 16) & 0xFFFF) as i16 as f32 / 120.0;
                    let mut p = pos(lp);
                    let _ = ScreenToClient(win, &mut p);
                    zoom_at(win, v, 1.2f32.powf(d), p.x, p.y);
                    retitle(win, v);
                }
                WM_LBUTTONDOWN => {
                    if v.zoom.is_some() {
                        v.drag = Some((pos(lp), v.centre));
                        SetCapture(win);
                    }
                }
                WM_MOUSEMOVE => {
                    if let Some((from, c)) = v.drag {
                        let p = pos(lp);
                        let (cw, ch) = client(win);
                        let k = v.scale(cw, ch);
                        v.centre = (c.0 - (p.x - from.x) as f32 / k, c.1 - (p.y - from.y) as f32 / k);
                        let _ = InvalidateRect(Some(win), None, false);
                    }
                }
                WM_LBUTTONUP => {
                    if v.drag.take().is_some() {
                        let _ = ReleaseCapture();
                    }
                }
                WM_LBUTTONDBLCLK => {
                    let p = pos(lp);
                    if v.zoom.is_some() {
                        v.zoom = None;
                    } else {
                        let (cw, ch) = client(win);
                        zoom_at(win, v, 1.0 / v.scale(cw, ch), p.x, p.y);
                    }
                    retitle(win, v);
                }
                WM_CONTEXTMENU => {
                    let mut p = pos(lp);
                    if p.x == -1 && p.y == -1 {
                        p = POINT::default();
                        let _ = ClientToScreen(win, &mut p);
                    }
                    menu(win, v, p);
                }
                WM_KEYDOWN => {
                    let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                    let (cw, ch) = client(win);
                    match VIRTUAL_KEY(wp.0 as u16) {
                        VK_RIGHT | VK_NEXT | VK_SPACE => step(win, v, 1),
                        VK_LEFT | VK_PRIOR | VK_BACK => step(win, v, -1),
                        VK_HOME => step(win, v, -(v.at as isize)),
                        VK_END => step(win, v, v.files.len() as isize - 1 - v.at as isize),
                        VK_DELETE => remove(win, v),
                        VK_F11 => fullscreen(win, v),
                        VK_ESCAPE => {
                            if v.full.is_some() {
                                fullscreen(win, v);
                            } else {
                                let _ = DestroyWindow(win);
                            }
                        }
                        VK_C if ctrl => copy(v),
                        VK_ADD | VK_OEM_PLUS => {
                            zoom_at(win, v, 1.25, cw / 2, ch / 2);
                            retitle(win, v);
                        }
                        VK_SUBTRACT | VK_OEM_MINUS => {
                            zoom_at(win, v, 0.8, cw / 2, ch / 2);
                            retitle(win, v);
                        }
                        VK_0 | VK_NUMPAD0 => {
                            v.zoom = None;
                            retitle(win, v);
                        }
                        VK_1 | VK_NUMPAD1 => {
                            zoom_at(win, v, 1.0 / v.scale(cw, ch), cw / 2, ch / 2);
                            retitle(win, v);
                        }
                        _ => return None,
                    }
                }
                _ => return None,
            }
            Some(LRESULT(0))
        });
        handled.unwrap_or_else(|| DefWindowProcW(win, msg, wp, lp))
    }
}

/// Puts the viewer in "Open with" for pictures, and among the apps Windows offers as the default; choosing it
/// as the default is the user's, in Settings. Written only when something is missing or changed.
pub fn register(exe: &str) {
    use crate::util::{reg_set_text, reg_text};
    use windows::Win32::System::Registry::HKEY_CURRENT_USER;
    let set = |path: &str, name: &str, value: &str| {
        if reg_text(HKEY_CURRENT_USER, path, name).as_deref() != Some(value) {
            let _ = reg_set_text(HKEY_CURRENT_USER, path, name, value);
        }
    };
    let prog = r"Software\Classes\Smooth.Picture";
    set(prog, "", "Smooth");
    set(&format!(r"{prog}\DefaultIcon"), "", &format!("\"{exe}\",0"));
    set(&format!(r"{prog}\shell\open\command"), "", &format!("\"{exe}\" --view \"%1\""));
    let caps = r"Software\Smooth\Capabilities";
    set(caps, "ApplicationName", "Smooth");
    set(caps, "ApplicationDescription", "Smooth");
    for k in KINDS {
        set(&format!(r"Software\Classes\.{k}\OpenWithProgids"), "Smooth.Picture", "");
        set(&format!(r"{caps}\FileAssociations"), &format!(".{k}"), "Smooth.Picture");
    }
    set(r"Software\RegisteredApplications", "Smooth", caps);
}
