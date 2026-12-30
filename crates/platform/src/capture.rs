//! Pictures of a game's window, through Windows.Graphics.Capture: what the game draws, even when
//! the screen's own copy would be black. Video comes later, on the same capture.
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::time::Duration;
use windows_capture::capture::{Context, GraphicsCaptureApiHandler};
use windows_capture::encoder::ImageFormat;
use windows_capture::frame::Frame;
use windows_capture::graphics_capture_api::InternalCaptureControl;
use windows_capture::settings::*;
use windows_capture::window::Window;

/// One picture, then the capture ends.
struct Shot {
    to: PathBuf,
    done: Option<Sender<Result<(), String>>>,
}
impl GraphicsCaptureApiHandler for Shot {
    type Flags = (PathBuf, Sender<Result<(), String>>);
    type Error = String;
    fn new(ctx: Context<Self::Flags>) -> Result<Self, String> {
        Ok(Shot { to: ctx.flags.0, done: Some(ctx.flags.1) })
    }
    fn on_frame_arrived(&mut self, frame: &mut Frame, control: InternalCaptureControl) -> Result<(), String> {
        if let Some(done) = self.done.take() {
            let _ = done.send(frame.save_as_image(&self.to, ImageFormat::Png).map_err(|e| e.to_string()));
        }
        control.stop();
        Ok(())
    }
}

/// A PNG of the window, without the pointer and without the yellow border.
pub fn window_picture(hwnd: isize, to: &Path) -> Result<(), String> {
    if let Some(d) = to.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let (tx, rx) = channel();
    let settings = Settings::new(
        Window::from_raw_hwnd(hwnd as _),
        CursorCaptureSettings::WithoutCursor,
        DrawBorderSettings::WithoutBorder,
        SecondaryWindowSettings::Default,
        MinimumUpdateIntervalSettings::Default,
        DirtyRegionSettings::Default,
        ColorFormat::Bgra8,
        (to.to_path_buf(), tx),
    );
    let control = Shot::start_free_threaded(settings).map_err(|e| e.to_string())?;
    let got = rx.recv_timeout(Duration::from_secs(4)).map_err(|_| "the window gave no picture".to_string());
    let _ = control.stop();
    got?
}

/// Where Windows keeps captures (Videos\Captures, as the Game Bar does), wherever Videos was moved to.
pub fn folder() -> PathBuf {
    use windows::Win32::UI::Shell::{FOLDERID_Videos, SHGetKnownFolderPath, KNOWN_FOLDER_FLAG};
    let videos = unsafe { SHGetKnownFolderPath(&FOLDERID_Videos, KNOWN_FOLDER_FLAG(0), None) }.ok().map(crate::util::take).map(PathBuf::from);
    videos.unwrap_or_else(|| PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default()).join("Videos")).join("Captures")
}

static COPIED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Puts a picture we took on the clipboard, ready for Ctrl+V, and remembers that it was us.
pub fn copy(p: &crate::image::Pixels) -> bool {
    COPIED.store(unsafe { windows::Win32::System::SystemInformation::GetTickCount64() }, std::sync::atomic::Ordering::Relaxed);
    crate::clipboard::write(0, &crate::clipboard::Clip::Image(p.clone()))
}

/// Puts a video we recorded on the clipboard as a file, so Ctrl+V pastes it into a chat or a folder.
pub fn copy_file(path: &std::path::Path) -> bool {
    COPIED.store(unsafe { windows::Win32::System::SystemInformation::GetTickCount64() }, std::sync::atomic::Ordering::Relaxed);
    crate::clipboard::write(0, &crate::clipboard::Clip::Files(vec![path.to_string_lossy().into_owned()]))
}

/// Was what just came to the clipboard ours? Then the pill already shows it.
pub fn just_copied() -> bool {
    let t = COPIED.load(std::sync::atomic::Ordering::Relaxed);
    t != 0 && unsafe { windows::Win32::System::SystemInformation::GetTickCount64() }.saturating_sub(t) < 3000
}

/// A small square from the middle of a picture, for the round pill.
pub fn thumb(p: &crate::image::Pixels, side: u32) -> crate::image::Pixels {
    let s = p.w.min(p.h).max(1);
    let (x0, y0) = ((p.w - s) / 2, (p.h - s) / 2);
    let mut bgra = Vec::with_capacity((s * s * 4) as usize);
    for y in y0..y0 + s {
        let i = ((y * p.w + x0) * 4) as usize;
        bgra.extend_from_slice(&p.bgra[i..i + (s * 4) as usize]);
    }
    crate::image::Pixels { w: s, h: s, bgra }.shrink(side, side)
}

#[cfg(test)]
mod tests {
    /// Needs a desktop: `cargo test -p smooth-platform window_picture -- --ignored`.
    #[test]
    #[ignore]
    fn window_picture() {
        let h = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        let to = std::env::temp_dir().join("smooth-shot-test.png");
        super::window_picture(h.0 as isize, &to).unwrap();
        assert!(std::fs::metadata(&to).unwrap().len() > 1000);
        let _ = std::fs::remove_file(to);
    }
}
