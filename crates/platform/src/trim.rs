//! Cutting a recorded clip: the picture where the handles are, two handles on the time line, and the part
//! between them copied to a new file as it is, without coding it again (so at once, and as good as before).
//! The start goes back to the key frame before it, as cutting without coding again must.
use std::cell::RefCell;
use std::path::{Path, PathBuf};

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::{PropVariantToUInt64, PROPVARIANT};
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const ANY: u32 = MF_SOURCE_READER_ANY_STREAM.0 as u32;
const SOURCE: u32 = MF_SOURCE_READER_MEDIASOURCE.0 as u32;
const LINE: i32 = 76;
const HANDLE: i32 = 10;

/// The window's words, in the user's language.
pub struct Words {
    pub save: String,
    /// Put in the new file's name, as "(cut)".
    pub name: String,
    pub saved: String,
    pub failed: String,
}

struct Frame {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    w: i32,
    h: i32,
}

struct Trim {
    path: PathBuf,
    reader: Option<IMFSourceReader>,
    size: (i32, i32),
    /// In 100 ns.
    length: i64,
    from: i64,
    to: i64,
    /// Which handle is held: 0 the start, 1 the end.
    held: Option<usize>,
    /// The last handle moved, for the arrows.
    last: usize,
    frame: Option<Frame>,
    shown_at: i64,
    back: Option<(HDC, HBITMAP, HGDIOBJ, i32, i32)>,
    font: HFONT,
    words: Words,
    note: String,
}

thread_local! {
    static NOW: RefCell<Option<Trim>> = const { RefCell::new(None) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn clock(t: i64) -> String {
    let s = t / 10_000_000;
    format!("{}:{:02}.{}", s / 60, s % 60, (t / 1_000_000) % 10)
}

unsafe fn preview_reader(path: &Path) -> Result<(IMFSourceReader, (i32, i32), i64)> {
    unsafe {
        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 2)?;
        let attrs = attrs.ok_or(Error::from(E_FAIL))?;
        attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
        let r = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), &attrs)?;
        let _ = r.SetStreamSelection(ANY, false);
        r.SetStreamSelection(VIDEO, true)?;
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        r.SetCurrentMediaType(VIDEO, None, &t)?;
        let now = r.GetCurrentMediaType(VIDEO)?;
        let fs = now.GetUINT64(&MF_MT_FRAME_SIZE)?;
        let size = ((fs >> 32) as i32, (fs & 0xFFFF_FFFF) as i32);
        let d = r.GetPresentationAttribute(SOURCE, &MF_PD_DURATION)?;
        let length = PropVariantToUInt64(&d).unwrap_or(0) as i64;
        Ok((r, size, length))
    }
}

/// The picture at `at`: from the key frame before it, read on until there.
unsafe fn frame_at(r: &IMFSourceReader, size: (i32, i32), at: i64) -> Option<Frame> {
    unsafe {
        let pos = PROPVARIANT::from(at);
        r.SetCurrentPosition(&GUID::zeroed(), &pos).ok()?;
        let mut last: Option<IMFSample> = None;
        for _ in 0..600 {
            let (mut idx, mut flags, mut ts) = (0u32, 0u32, 0i64);
            let mut s = None;
            r.ReadSample(VIDEO, 0, Some(&mut idx), Some(&mut flags), Some(&mut ts), Some(&mut s)).ok()?;
            if s.is_some() {
                last = s;
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 || ts >= at {
                break;
            }
        }
        // The size may have changed with the first picture, and rows can be longer than the picture is wide.
        let size = r.GetCurrentMediaType(VIDEO).ok().and_then(|t| t.GetUINT64(&MF_MT_FRAME_SIZE).ok()).map_or(size, |fs| ((fs >> 32) as i32, (fs & 0xFFFF_FFFF) as i32));
        let (w, h) = size;
        let buffer = last?.GetBufferByIndex(0).ok()?;
        let mut rows: Vec<u8> = Vec::with_capacity((w * h * 4) as usize);
        if let Ok(b2) = buffer.cast::<IMF2DBuffer>() {
            let (mut scan, mut pitch) = (std::ptr::null_mut(), 0i32);
            b2.Lock2D(&mut scan, &mut pitch).ok()?;
            for y in 0..h {
                let row = if pitch < 0 { scan.offset(((h - 1 - y) * -pitch) as isize) } else { scan.offset((y * pitch) as isize) };
                rows.extend_from_slice(std::slice::from_raw_parts(row, (w * 4) as usize));
            }
            let _ = b2.Unlock2D();
        } else {
            let (mut p, mut n) = (std::ptr::null_mut(), 0u32);
            buffer.Lock(&mut p, None, Some(&mut n)).ok()?;
            rows.extend_from_slice(std::slice::from_raw_parts(p, (n as usize).min((w * h * 4) as usize)));
            let _ = buffer.Unlock();
        }
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() },
            ..Default::default()
        };
        let screen = GetDC(None);
        let mut bits = std::ptr::null_mut();
        let bmp = CreateDIBSection(Some(screen), &bi, DIB_RGB_COLORS, &mut bits, None, 0).ok();
        let dc = CreateCompatibleDC(Some(screen));
        ReleaseDC(None, screen);
        let need = (w * h * 4) as usize;
        if let Some(bm) = bmp.filter(|_| !bits.is_null() && rows.len() >= need) {
            std::ptr::copy_nonoverlapping(rows.as_ptr(), bits as *mut u8, need);
            let old = SelectObject(dc, bm.into());
            Some(Frame { dc, bmp: bm, old, w, h })
        } else {
            let _ = DeleteDC(dc);
            None
        }
    }
}

unsafe fn drop_frame(f: Frame) {
    unsafe {
        SelectObject(f.dc, f.old);
        let _ = DeleteDC(f.dc);
        let _ = DeleteObject(f.bmp.into());
    }
}

/// Copies what lies between `from` and `to` (100 ns) to `out`, without coding it again.
pub fn cut(path: &Path, out: &Path, from: i64, to: i64) -> Result<()> {
    unsafe {
        let r = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None)?;
        let w = MFCreateSinkWriterFromURL(&HSTRING::from(out.as_os_str()), None, None)?;
        let mut map = Vec::new();
        for i in 0..8u32 {
            let Ok(t) = r.GetNativeMediaType(i, 0) else { break };
            r.SetStreamSelection(i, true)?;
            r.SetCurrentMediaType(i, None, &t)?;
            let video = t.GetGUID(&MF_MT_MAJOR_TYPE).is_ok_and(|g| g == MFMediaType_Video);
            map.push((w.AddStream(&t)?, video));
        }
        if map.is_empty() {
            return Err(E_FAIL.into());
        }
        w.BeginWriting()?;
        r.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(from))?;
        let mut base: Option<i64> = None;
        let mut done = vec![false; map.len()];
        while done.iter().any(|d| !d) {
            let (mut idx, mut flags, mut ts) = (0u32, 0u32, 0i64);
            let mut s = None;
            r.ReadSample(ANY, 0, Some(&mut idx), Some(&mut flags), Some(&mut ts), Some(&mut s))?;
            let i = idx as usize;
            if i >= map.len() {
                continue;
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                done[i] = true;
                continue;
            }
            let Some(s) = s else { continue };
            let (stream, video) = map[i];
            if ts > to {
                done[i] = true;
                continue;
            }
            // The clip starts at the first picture (a key frame); sound from before it is left out.
            let b = match base {
                Some(b) => b,
                None if video => {
                    base = Some(ts);
                    ts
                }
                None => continue,
            };
            if ts < b {
                continue;
            }
            s.SetSampleTime(ts - b)?;
            w.WriteSample(stream, &s)?;
        }
        w.Finalize()
    }
}

/// Where the cut goes: beside the clip, its name with "(cut)" in the user's language.
pub fn cut_name(path: &Path, word: &str) -> PathBuf {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut out = path.with_file_name(format!("{stem} ({word}).mp4"));
    let mut n = 2;
    while out.exists() {
        out = path.with_file_name(format!("{stem} ({word} {n}).mp4"));
        n += 1;
    }
    out
}

fn client(win: HWND) -> (i32, i32) {
    let mut r = RECT::default();
    let _ = unsafe { GetClientRect(win, &mut r) };
    (r.right.max(1), r.bottom.max(1))
}

impl Trim {
    fn line(&self, cw: i32, ch: i32) -> RECT {
        RECT { left: 24, top: ch - LINE + 22, right: cw - 24 - 150, bottom: ch - LINE + 50 }
    }
    fn x_of(&self, t: i64, l: &RECT) -> i32 {
        l.left + ((t as f64 / self.length.max(1) as f64) * (l.right - l.left) as f64) as i32
    }
    fn t_of(&self, x: i32, l: &RECT) -> i64 {
        (((x - l.left) as f64 / (l.right - l.left).max(1) as f64).clamp(0.0, 1.0) * self.length as f64) as i64
    }
    fn button(&self, cw: i32, ch: i32) -> RECT {
        RECT { left: cw - 24 - 130, top: ch - LINE + 18, right: cw - 24, bottom: ch - LINE + 54 }
    }
    unsafe fn show(&mut self, at: i64) {
        unsafe {
            let Some(r) = &self.reader else { return };
            if let Some(f) = frame_at(r, self.size, at) {
                if let Some(old) = self.frame.replace(f) {
                    drop_frame(old);
                }
                self.shown_at = at;
            }
        }
    }
}

unsafe fn paint(win: HWND, t: &mut Trim, dc: HDC) {
    unsafe {
        let (cw, ch) = client(win);
        if t.back.as_ref().is_none_or(|b| b.3 != cw || b.4 != ch) {
            if let Some((bdc, b, o, _, _)) = t.back.take() {
                SelectObject(bdc, o);
                let _ = DeleteDC(bdc);
                let _ = DeleteObject(b.into());
            }
            let bdc = CreateCompatibleDC(Some(dc));
            let b = CreateCompatibleBitmap(dc, cw, ch);
            let o = SelectObject(bdc, b.into());
            t.back = Some((bdc, b, o, cw, ch));
        }
        let Some((b, ..)) = t.back else { return };
        let brush = |c: u32| CreateSolidBrush(COLORREF(c));
        let fill = |r: RECT, c: u32| {
            let br = brush(c);
            FillRect(b, &r, br);
            let _ = DeleteObject(br.into());
        };
        fill(RECT { left: 0, top: 0, right: cw, bottom: ch }, 0x001C1C1C);
        // The picture, fit above the line.
        if let Some(f) = &t.frame {
            let (aw, ah) = (cw as f32, (ch - LINE) as f32);
            let k = (aw / f.w as f32).min(ah / f.h as f32);
            let (dw, dh) = ((f.w as f32 * k) as i32, (f.h as f32 * k) as i32);
            SetStretchBltMode(b, HALFTONE);
            let _ = SetBrushOrgEx(b, 0, 0, None);
            let _ = StretchBlt(b, (cw - dw) / 2, ((ch - LINE) - dh) / 2, dw, dh, Some(f.dc), 0, 0, f.w, f.h, SRCCOPY);
        }
        // The line: all of it, what is kept, the handles.
        let l = t.line(cw, ch);
        fill(RECT { left: l.left, top: l.top + 10, right: l.right, bottom: l.bottom - 10 }, 0x00404040);
        let (a, z) = (t.x_of(t.from, &l), t.x_of(t.to, &l));
        fill(RECT { left: a, top: l.top + 6, right: z, bottom: l.bottom - 6 }, 0x00D08A2F);
        for x in [a, z] {
            fill(RECT { left: x - HANDLE / 2, top: l.top, right: x + HANDLE / 2, bottom: l.bottom }, 0x00FFFFFF);
        }
        let old = SelectObject(b, t.font.into());
        SetBkMode(b, TRANSPARENT);
        SetTextColor(b, COLORREF(0x00D0D0D0));
        let label = if t.note.is_empty() { format!("{}  –  {}   ({})", clock(t.from), clock(t.to), clock(t.to - t.from)) } else { t.note.clone() };
        let w: Vec<u16> = label.encode_utf16().collect();
        let _ = TextOutW(b, l.left, l.bottom + 4, &w);
        // The button.
        let k = t.button(cw, ch);
        let br = brush(0x00D08A2F);
        let rgn = CreateRoundRectRgn(k.left, k.top, k.right, k.bottom, 10, 10);
        let _ = FillRgn(b, rgn, br);
        let _ = DeleteObject(rgn.into());
        let _ = DeleteObject(br.into());
        SetTextColor(b, COLORREF(0x00FFFFFF));
        let mut s: Vec<u16> = t.words.save.encode_utf16().collect();
        let mut kr = k;
        DrawTextW(b, &mut s, &mut kr, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        SelectObject(b, old);
        let _ = BitBlt(dc, 0, 0, cw, ch, Some(b), 0, 0, SRCCOPY);
    }
}

unsafe fn save(win: HWND, t: &mut Trim) {
    unsafe {
        let out = cut_name(&t.path, &t.words.name);
        t.note = match cut(&t.path, &out, t.from, t.to) {
            Ok(()) => {
                crate::capture::copy_file(&out);
                format!("{} — {}", t.words.saved, out.file_name().unwrap_or_default().to_string_lossy())
            }
            Err(e) => {
                let _ = std::fs::remove_file(&out);
                format!("{}: {}", t.words.failed, e.message())
            }
        };
        let _ = InvalidateRect(Some(win), None, false);
    }
}

/// Opens the clip to cut, and returns when the window is closed.
pub fn run(path: &Path, words: Words) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let _ = MFStartup(MF_VERSION, MFSTARTUP_FULL);
        let (reader, size, length) = match preview_reader(path) {
            Ok((r, s, l)) => (Some(r), s, l),
            Err(_) => (None, (1280, 720), 0),
        };
        let font = CreateFontW(-15, 0, 0, 0, 500, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI Variable Text"));
        let mut t = Trim { path: path.to_path_buf(), reader, size, length, from: 0, to: length, held: None, last: 0, frame: None, shown_at: -1, back: None, font, words, note: String::new() };
        t.show(0);

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY), &mut m);
        let wa = m.rcWork;
        let k = (((wa.right - wa.left) as f32 * 0.7) / size.0 as f32).min(((wa.bottom - wa.top) as f32 * 0.7) / size.1 as f32).min(1.0);
        let mut r = RECT { left: 0, top: 0, right: ((size.0 as f32 * k) as i32).max(720), bottom: (size.1 as f32 * k) as i32 + LINE };
        let _ = AdjustWindowRectEx(&mut r, WS_OVERLAPPEDWINDOW, false, WINDOW_EX_STYLE(0));
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let (x, y) = (wa.left + (wa.right - wa.left - w) / 2, wa.top + (wa.bottom - wa.top - h) / 2);

        let title = wide(&path.file_name().unwrap_or_default().to_string_lossy());
        NOW.with_borrow_mut(|n| *n = Some(t));
        let module = GetModuleHandleW(None).unwrap_or_default();
        let class = w!("SmoothTrim");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: module.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: LoadIconW(Some(module.into()), PCWSTR(1 as _)).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let Ok(win) = CreateWindowExW(WINDOW_EX_STYLE(0), class, PCWSTR(title.as_ptr()), WS_OVERLAPPEDWINDOW | WS_VISIBLE, x, y, w, h, None, None, Some(module.into()), None) else { return };
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(win, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as _, 4);
        let _ = SetForegroundWindow(win);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if let Some(mut t) = NOW.with_borrow_mut(|n| n.take()) {
            if let Some(f) = t.frame.take() {
                drop_frame(f);
            }
            if let Some((dc, b, o, _, _)) = t.back.take() {
                SelectObject(dc, o);
                let _ = DeleteDC(dc);
                let _ = DeleteObject(b.into());
            }
            let _ = DeleteObject(t.font.into());
            drop(t.reader.take());
        }
        let _ = MFShutdown();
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
            let t = n.as_mut()?;
            let (cw, ch) = client(win);
            let l = t.line(cw, ch);
            let redraw = || {
                let _ = InvalidateRect(Some(win), None, false);
            };
            match msg {
                WM_PAINT => {
                    let mut ps = PAINTSTRUCT::default();
                    let dc = BeginPaint(win, &mut ps);
                    paint(win, t, dc);
                    let _ = EndPaint(win, &ps);
                }
                WM_SIZE => redraw(),
                WM_LBUTTONDOWN => {
                    let p = pos(lp);
                    let k = t.button(cw, ch);
                    if p.x >= k.left && p.x < k.right && p.y >= k.top && p.y < k.bottom {
                        save(win, t);
                    } else if p.y >= l.top - 12 && p.y <= l.bottom + 12 {
                        let (a, z) = (t.x_of(t.from, &l), t.x_of(t.to, &l));
                        let h = if (p.x - a).abs() <= (p.x - z).abs() { 0 } else { 1 };
                        t.held = Some(h);
                        t.last = h;
                        t.note.clear();
                        SetCapture(win);
                        let _ = SendMessageW(win, WM_MOUSEMOVE, Some(wp), Some(lp));
                    }
                }
                WM_MOUSEMOVE => {
                    if let Some(h) = t.held {
                        let v = t.t_of(pos(lp).x, &l);
                        if h == 0 {
                            t.from = v.min(t.to - 5_000_000).max(0);
                        } else {
                            t.to = v.max(t.from + 5_000_000).min(t.length);
                        }
                        // The picture follows a moment after the handle stops.
                        SetTimer(Some(win), 1, 90, None);
                        redraw();
                    }
                }
                WM_LBUTTONUP => {
                    if t.held.take().is_some() {
                        let _ = ReleaseCapture();
                    }
                }
                WM_TIMER => {
                    let _ = KillTimer(Some(win), 1);
                    let at = if t.last == 0 { t.from } else { t.to };
                    if at != t.shown_at {
                        t.show(at);
                        redraw();
                    }
                }
                WM_KEYDOWN => {
                    let step = if GetKeyState(VK_SHIFT.0 as i32) < 0 { 50_000_000 } else { 10_000_000 / 6 };
                    match VIRTUAL_KEY(wp.0 as u16) {
                        VK_ESCAPE => {
                            let _ = DestroyWindow(win);
                        }
                        VK_RETURN => save(win, t),
                        k @ (VK_LEFT | VK_RIGHT) => {
                            let d = if k == VK_LEFT { -step } else { step };
                            if t.last == 0 {
                                t.from = (t.from + d).clamp(0, t.to - 5_000_000);
                            } else {
                                t.to = (t.to + d).clamp(t.from + 5_000_000, t.length);
                            }
                            t.note.clear();
                            SetTimer(Some(win), 1, 90, None);
                            redraw();
                        }
                        VK_TAB => {
                            t.last = 1 - t.last;
                            SetTimer(Some(win), 1, 10, None);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "needs the clip the recording test leaves behind"]
    fn cuts_without_coding_again() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_FULL).unwrap();
            let clip = std::env::temp_dir().join("smooth-record-test.mp4");
            let out = std::env::temp_dir().join("smooth-cut-test.mp4");
            let _ = std::fs::remove_file(&out);
            let (r, size, length) = preview_reader(&clip).unwrap();
            let mt = r.GetCurrentMediaType(VIDEO).unwrap();
            println!("size {size:?} stride {:?} aperture {:?}", mt.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|v| v as i32), mt.GetBlobSize(&MF_MT_MINIMUM_DISPLAY_APERTURE));
            let f = frame_at(&r, size, length / 2).unwrap();
            let mut px = vec![0u8; (f.w * f.h * 4) as usize];
            let bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: f.w, biHeight: -f.h, biPlanes: 1, biBitCount: 32, ..Default::default() },
                ..Default::default()
            };
            let mut bi = bi;
            SelectObject(f.dc, f.old);
            GetDIBits(f.dc, f.bmp, 0, f.h as u32, Some(px.as_mut_ptr() as _), &mut bi, DIB_RGB_COLORS);
            for q in px.as_chunks_mut::<4>().0 {
                q[3] = 255;
            }
            crate::image::save_png(&std::env::temp_dir().join("smooth-frame-test.png"), &crate::image::Pixels { w: f.w as u32, h: f.h as u32, bgra: px }).unwrap();
            drop(r);
            let t = std::time::Instant::now();
            cut(&clip, &out, 10_000_000, 30_000_000).unwrap();
            let took = t.elapsed();
            let (_, _, cut_length) = preview_reader(&out).unwrap();
            println!(
                "clip {:.2}s, cut {:.2}s in {took:?}, {} -> {} bytes",
                length as f64 / 1e7,
                cut_length as f64 / 1e7,
                std::fs::metadata(&clip).unwrap().len(),
                std::fs::metadata(&out).unwrap().len()
            );
            assert!((15_000_000..=31_000_000).contains(&cut_length));
        }
    }
}
