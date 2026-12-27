//! Our own place in Windows' media controls, for what Smooth plays itself (Spotify). Windows then
//! lists it with the other players: the pill, the media keys and the volume flyout reach it.
use crate::Post;
use windows::core::*;
use windows::Foundation::{TimeSpan, TypedEventHandler, Uri};
use windows::Media::*;
use windows::Storage::Streams::RandomAccessStreamReference;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Play,
    Pause,
    Next,
    Prev,
    /// To this second.
    Seek(f64),
}

/// What plays.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub title: String,
    pub artist: String,
    /// The address of the cover.
    pub cover: String,
    pub playing: bool,
    pub position: f64,
    pub duration: f64,
}

pub struct Smtc {
    s: SystemMediaTransportControls,
    last: Option<Shown>,
}

const TICKS: f64 = 10_000_000.0;
fn span(secs: f64) -> TimeSpan {
    TimeSpan { Duration: (secs.max(0.0) * TICKS) as i64 }
}

impl Smtc {
    /// Belongs to a window of ours, which is never shown.
    pub fn new(hwnd: isize, post: Post<Button>) -> Result<Smtc> {
        unsafe {
            let interop = factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
            let s: SystemMediaTransportControls = interop.GetForWindow(HWND(hwnd as _))?;
            s.SetIsPlayEnabled(true)?;
            s.SetIsPauseEnabled(true)?;
            s.SetIsNextEnabled(true)?;
            s.SetIsPreviousEnabled(true)?;
            // Out of Windows' list until something plays.
            s.SetIsEnabled(false)?;
            let p = post.clone();
            s.ButtonPressed(&TypedEventHandler::new(move |_, a: Ref<SystemMediaTransportControlsButtonPressedEventArgs>| {
                if let Some(a) = a.as_ref() {
                    let b = match a.Button()? {
                        SystemMediaTransportControlsButton::Play => Some(Button::Play),
                        SystemMediaTransportControlsButton::Pause => Some(Button::Pause),
                        SystemMediaTransportControlsButton::Next => Some(Button::Next),
                        SystemMediaTransportControlsButton::Previous => Some(Button::Prev),
                        _ => None,
                    };
                    if let Some(b) = b {
                        p(b);
                    }
                }
                Ok(())
            }))?;
            s.PlaybackPositionChangeRequested(&TypedEventHandler::new(move |_, a: Ref<PlaybackPositionChangeRequestedEventArgs>| {
                if let Some(a) = a.as_ref() {
                    post(Button::Seek(a.RequestedPlaybackPosition()?.Duration as f64 / TICKS));
                }
                Ok(())
            }))?;
            Ok(Smtc { s, last: None })
        }
    }

    /// What plays now; `None` takes us out of the list.
    pub fn show(&mut self, now: Option<&Shown>) {
        if self.last.as_ref() == now {
            return;
        }
        let _ = self.update(now);
        self.last = now.cloned();
    }

    fn update(&self, now: Option<&Shown>) -> Result<()> {
        let s = &self.s;
        let Some(n) = now else {
            s.SetPlaybackStatus(MediaPlaybackStatus::Closed)?;
            s.DisplayUpdater()?.ClearAll()?;
            return s.SetIsEnabled(false);
        };
        s.SetIsEnabled(true)?;
        let song = self.last.as_ref().is_none_or(|l| (&l.title, &l.artist, &l.cover) != (&n.title, &n.artist, &n.cover));
        if song {
            let d = s.DisplayUpdater()?;
            d.SetType(MediaPlaybackType::Music)?;
            let m = d.MusicProperties()?;
            m.SetTitle(&HSTRING::from(&n.title))?;
            m.SetArtist(&HSTRING::from(&n.artist))?;
            if n.cover.starts_with("https://") {
                d.SetThumbnail(&RandomAccessStreamReference::CreateFromUri(&Uri::CreateUri(&HSTRING::from(&n.cover))?)?)?;
            }
            d.Update()?;
        }
        s.SetPlaybackStatus(if n.playing { MediaPlaybackStatus::Playing } else { MediaPlaybackStatus::Paused })?;
        let t = SystemMediaTransportControlsTimelineProperties::new()?;
        t.SetStartTime(span(0.0))?;
        t.SetEndTime(span(n.duration))?;
        t.SetMinSeekTime(span(0.0))?;
        t.SetMaxSeekTime(span(n.duration))?;
        t.SetPosition(span(n.position))?;
        s.UpdateTimelineProperties(&t)
    }
}
