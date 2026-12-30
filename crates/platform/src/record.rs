//! Video of a game's window, with the sound of the computer: Windows.Graphics.Capture for the picture,
//! the graphics card's own encoder for H.264 (Media Foundation chooses NVENC on NVIDIA), and the loopback of
//! the speakers for the sound. Written to the file as it goes, nothing kept in memory but the last moment.
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows_capture::capture::{CaptureControl, Context, GraphicsCaptureApiHandler};
use windows_capture::encoder::{AudioSettingsBuilder, ContainerSettingsBuilder, VideoEncoder, VideoSettingsBuilder, VideoSettingsSubType};
use windows_capture::frame::Frame;
use windows_capture::graphics_capture_api::InternalCaptureControl;
use windows_capture::settings::*;
use windows_capture::window::Window;

use crate::image::Pixels;

const FPS: u32 = 60;

struct Shared {
    path: PathBuf,
    rate: u32,
    enc: Mutex<Option<VideoEncoder>>,
    /// When the encoder began: the sound's clock starts there.
    began: Mutex<Option<Instant>>,
    first: Mutex<Option<Pixels>>,
    failed: Mutex<Option<String>>,
    stop: AtomicBool,
}

struct Rec {
    s: Arc<Shared>,
}
impl GraphicsCaptureApiHandler for Rec {
    type Flags = Arc<Shared>;
    type Error = String;
    fn new(ctx: Context<Self::Flags>) -> Result<Self, String> {
        Ok(Rec { s: ctx.flags })
    }
    fn on_frame_arrived(&mut self, frame: &mut Frame, control: InternalCaptureControl) -> Result<(), String> {
        let s = &self.s;
        if s.stop.load(Relaxed) {
            control.stop();
            return Ok(());
        }
        let mut enc = s.enc.lock().map_err(|e| e.to_string())?;
        if enc.is_none() {
            // Even sizes, as H.264 wants them.
            let (w, h) = (frame.width() & !1, frame.height() & !1);
            let bitrate = (w as u64 * h as u64 * FPS as u64 / 10).clamp(4_000_000, 40_000_000) as u32;
            let video = VideoSettingsBuilder::new(w, h).sub_type(VideoSettingsSubType::H264).bitrate(bitrate).frame_rate(FPS);
            let audio = AudioSettingsBuilder::new().sample_rate(s.rate).channel_count(2).bit_per_sample(16);
            match VideoEncoder::new(video, audio, ContainerSettingsBuilder::new(), &s.path) {
                Ok(e) => {
                    *enc = Some(e);
                    *s.began.lock().map_err(|e| e.to_string())? = Some(Instant::now());
                }
                Err(e) => {
                    *s.failed.lock().map_err(|e| e.to_string())? = Some(e.to_string());
                    s.stop.store(true, Relaxed);
                    control.stop();
                    return Ok(());
                }
            }
            if let Ok(b) = frame.buffer() {
                let (bw, bh) = (b.width(), b.height());
                let mut raw = Vec::new();
                let mut bgra = b.as_nopadding_buffer(&mut raw).to_vec();
                for q in bgra.as_chunks_mut::<4>().0 {
                    q[3] = 255;
                }
                *s.first.lock().map_err(|e| e.to_string())? = Some(Pixels { w: bw, h: bh, bgra });
            }
        }
        if let Some(e) = enc.as_mut() {
            if let Err(err) = e.send_frame(frame) {
                *s.failed.lock().map_err(|e| e.to_string())? = Some(err.to_string());
                s.stop.store(true, Relaxed);
                control.stop();
            }
        }
        Ok(())
    }
    fn on_closed(&mut self) -> Result<(), String> {
        self.s.stop.store(true, Relaxed);
        Ok(())
    }
}

/// A video being recorded.
pub struct Recording {
    control: Option<CaptureControl<Rec, String>>,
    s: Arc<Shared>,
    audio: Option<JoinHandle<()>>,
}

impl Recording {
    /// Starts recording the window into `path` (an .mp4).
    pub fn start(hwnd: isize, path: PathBuf) -> Result<Recording, String> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let (tx, rx) = channel();
        let pending: Arc<Mutex<Option<Arc<Shared>>>> = Arc::new(Mutex::new(None));
        let waiting = pending.clone();
        let audio = std::thread::Builder::new().name("record sound".into()).spawn(move || sound(tx, waiting)).map_err(|e| e.to_string())?;
        // The sound's format decides the encoder's; without a device, silence at 48 kHz.
        let rate = rx.recv_timeout(Duration::from_secs(3)).unwrap_or(48_000);
        let s = Arc::new(Shared { path, rate, enc: Mutex::new(None), began: Mutex::new(None), first: Mutex::new(None), failed: Mutex::new(None), stop: AtomicBool::new(false) });
        if let Ok(mut p) = pending.lock() {
            *p = Some(s.clone());
        }
        let settings = Settings::new(
            Window::from_raw_hwnd(hwnd as _),
            CursorCaptureSettings::WithoutCursor,
            DrawBorderSettings::WithoutBorder,
            SecondaryWindowSettings::Default,
            MinimumUpdateIntervalSettings::Default,
            DirtyRegionSettings::Default,
            ColorFormat::Bgra8,
            s.clone(),
        );
        match Rec::start_free_threaded(settings) {
            Ok(c) => Ok(Recording { control: Some(c), s, audio: Some(audio) }),
            Err(e) => {
                s.stop.store(true, Relaxed);
                let _ = audio.join();
                Err(e.to_string())
            }
        }
    }

    /// Still going? It ends by itself when the window closes or the encoder fails.
    pub fn running(&self) -> bool {
        !self.s.stop.load(Relaxed) && self.control.as_ref().is_some_and(|c| !c.is_finished())
    }

    /// Ends the file. Takes a moment, so not on a thread that draws. Gives the file and its first picture.
    pub fn stop(mut self) -> Result<(PathBuf, Option<Pixels>), String> {
        self.s.stop.store(true, Relaxed);
        if let Some(c) = self.control.take() {
            let _ = c.stop();
        }
        if let Some(a) = self.audio.take() {
            let _ = a.join();
        }
        let enc = self.s.enc.lock().ok().and_then(|mut e| e.take());
        let failed = self.s.failed.lock().ok().and_then(|mut f| f.take());
        match enc {
            Some(e) => e.finish().map_err(|e| e.to_string())?,
            None => return Err(failed.unwrap_or_else(|| "the window gave no picture".into())),
        }
        let first = self.s.first.lock().ok().and_then(|mut f| f.take());
        Ok((self.s.path.clone(), first))
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        self.s.stop.store(true, Relaxed);
    }
}

/// The speakers' sound, as 16-bit stereo, to the encoder; silence where nothing plays, so the sound keeps time
/// with the picture (and the encoder never waits for sound that is not coming).
fn sound(rate_to: Sender<u32>, pending: Arc<Mutex<Option<Arc<Shared>>>>) {
    let device = unsafe { Loopback::open() };
    let rate = device.as_ref().map_or(48_000, |d| d.rate);
    let _ = rate_to.send(rate);
    let shared = loop {
        if let Some(s) = pending.lock().ok().and_then(|p| p.clone()) {
            break s;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let mut sent: u64 = 0;
    let mut buf: Vec<i16> = Vec::new();
    while !shared.stop.load(Relaxed) {
        std::thread::sleep(Duration::from_millis(10));
        buf.clear();
        if let Some(d) = &device {
            unsafe { d.read(&mut buf) };
        }
        let Some(began) = shared.began.lock().ok().and_then(|b| *b) else { continue };
        let expected = (began.elapsed().as_secs_f64() * rate as f64) as u64;
        let mut frames = (buf.len() / 2) as u64;
        // Behind by more than a tenth of a second: what was not heard was silence.
        if sent + frames + rate as u64 / 10 < expected {
            let gap = expected - sent - frames;
            buf.resize(buf.len() + gap as usize * 2, 0);
            frames += gap;
        }
        if frames == 0 {
            continue;
        }
        let bytes: Vec<u8> = buf.iter().flat_map(|v| v.to_le_bytes()).collect();
        if let Ok(mut e) = shared.enc.lock() {
            if let Some(e) = e.as_mut() {
                if e.send_audio_buffer(&bytes, 0).is_ok() {
                    sent += frames;
                }
            }
        }
    }
    if let Some(d) = device {
        unsafe { d.close() };
    }
}

struct Loopback {
    client: windows::Win32::Media::Audio::IAudioClient,
    capture: windows::Win32::Media::Audio::IAudioCaptureClient,
    rate: u32,
    channels: usize,
    float: bool,
}

impl Loopback {
    unsafe fn open() -> Option<Loopback> {
        use windows::Win32::Media::Audio::*;
        use windows::Win32::System::Com::*;
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let dev = en.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
            let client: IAudioClient = dev.Activate(CLSCTX_ALL, None).ok()?;
            let fmt = client.GetMixFormat().ok()?;
            let f = *fmt;
            let (rate, channels, bits) = (f.nSamplesPerSec, f.nChannels as usize, f.wBitsPerSample);
            let ok = client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, 10_000_000, 0, fmt, None).is_ok();
            CoTaskMemFree(Some(fmt as _));
            if !ok || channels == 0 || !(bits == 32 || bits == 16) {
                return None;
            }
            let capture: IAudioCaptureClient = client.GetService().ok()?;
            client.Start().ok()?;
            Some(Loopback { client, capture, rate, channels, float: bits == 32 })
        }
    }

    /// Everything waiting, appended as 16-bit stereo.
    unsafe fn read(&self, out: &mut Vec<i16>) {
        unsafe {
            while self.capture.GetNextPacketSize().is_ok_and(|n| n > 0) {
                let (mut data, mut n, mut flags) = (std::ptr::null_mut(), 0u32, 0u32);
                if self.capture.GetBuffer(&mut data, &mut n, &mut flags, None, None).is_err() {
                    return;
                }
                let silent = flags & 2 != 0 || data.is_null();
                let ch = self.channels;
                for i in 0..n as usize {
                    for c in 0..2 {
                        let c = c.min(ch - 1);
                        let v = if silent {
                            0
                        } else if self.float {
                            let x = *(data as *const f32).add(i * ch + c);
                            (x.clamp(-1.0, 1.0) * 32767.0) as i16
                        } else {
                            *(data as *const i16).add(i * ch + c)
                        };
                        out.push(v);
                    }
                }
                let _ = self.capture.ReleaseBuffer(n);
            }
        }
    }

    unsafe fn close(self) {
        let _ = unsafe { self.client.Stop() };
    }
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "records the window in front for a few seconds"]
    fn records() {
        let h = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        let path = std::env::temp_dir().join("smooth-record-test.mp4");
        let r = super::Recording::start(h.0 as isize, path.clone()).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(4));
        assert!(r.running());
        let (p, first) = r.stop().unwrap();
        let size = std::fs::metadata(&p).unwrap().len();
        println!("{} bytes, first {:?}", size, first);
        assert!(size > 10_000);
    }
}
