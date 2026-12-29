//! What is playing, from whichever app plays it.
use crate::image::{self, Pixels};
use crate::Post;
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::time::Instant;
use windows::core::*;
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::*;
use windows::Storage::Streams::*;

type Session = GlobalSystemMediaTransportControlsSession;
type Manager = GlobalSystemMediaTransportControlsSessionManager;

#[derive(Clone, Debug)]
pub struct Track {
    pub app: String,
    pub title: String,
    pub artist: String,
    pub cover: Option<Arc<Pixels>>,
    pub playing: bool,
    /// Seconds at the moment `at`.
    pub position: f64,
    pub duration: f64,
    pub at: Instant,
    pub can_next: bool,
    pub can_prev: bool,
    pub can_seek: bool,
    /// How many apps offer something to play.
    pub sources: usize,
    /// Another player that plays at the same time, as music under a video.
    pub beside: Option<Beside>,
}

/// A second player, playing too: shown small, next to the first.
#[derive(Clone, Debug)]
pub struct Beside {
    /// To press its keys with `Cmd::Preview`.
    pub key: u64,
    pub app: String,
    pub title: String,
    pub artist: String,
    pub cover: Option<Arc<Pixels>>,
    pub playing: bool,
    /// Seconds at the moment `at`.
    pub position: f64,
    pub duration: f64,
    pub at: Instant,
    pub can_next: bool,
    pub can_prev: bool,
}
impl Beside {
    pub fn now(&self) -> f64 {
        let p = self.position + if self.playing { self.at.elapsed().as_secs_f64() } else { 0.0 };
        if self.duration > 0.0 {
            p.min(self.duration)
        } else {
            p
        }
    }
}
impl PartialEq for Beside {
    fn eq(&self, o: &Self) -> bool {
        let same_cover = match (&self.cover, &o.cover) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        same_cover
            && (self.key, &self.app, &self.title, &self.artist, self.playing, self.duration, self.can_next, self.can_prev)
                == (o.key, &o.app, &o.title, &o.artist, o.playing, o.duration, o.can_next, o.can_prev)
            && (self.now() - o.now()).abs() < 1.5
    }
}
impl Track {
    pub fn now(&self) -> f64 {
        let p = self.position + if self.playing { self.at.elapsed().as_secs_f64() } else { 0.0 };
        if self.duration > 0.0 {
            p.min(self.duration)
        } else {
            p
        }
    }
}
impl PartialEq for Track {
    fn eq(&self, o: &Self) -> bool {
        let same_cover = match (&self.cover, &o.cover) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        same_cover
            && (&self.app, &self.title, &self.artist, self.playing, self.duration, self.can_next, self.can_prev, self.can_seek, self.sources)
                == (&o.app, &o.title, &o.artist, o.playing, o.duration, o.can_next, o.can_prev, o.can_seek, o.sources)
            && (self.now() - o.now()).abs() < 1.5
            && self.beside == o.beside
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cmd {
    /// Sessions came or went; look again.
    Sessions,
    /// Something about the current one changed.
    Changed,
    /// Title or cover changed.
    Song,
    Toggle,
    Next,
    Prev,
    Seek(f64),
    /// Follow the next app that has something to play.
    Other,
    Players,
    Preview(u64, Button),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Previous,
    Play,
    Pause,
    Next,
}

/// Window previews need only the transport state, even for players that are not current.
#[derive(Clone, Debug, PartialEq)]
pub struct Player {
    pub key: u64,
    pub app: String,
    pub playing: bool,
    pub can_play_pause: bool,
    pub can_prev: bool,
    pub can_next: bool,
}

struct Transport {
    key: u64,
    app: String,
    session: Session,
    token: i64,
}
impl Transport {
    fn new(key: u64, session: Session, tx: &Sender<Cmd>) -> Result<Self> {
        let app = session.SourceAppUserModelId()?.to_string();
        let tx = tx.clone();
        let token = session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
            let _ = tx.send(Cmd::Players);
            Ok(())
        }))?;
        Ok(Self { key, app, session, token })
    }

    fn state(&self) -> Result<Player> {
        let info = self.session.GetPlaybackInfo()?;
        let c = info.Controls()?;
        let playing = info.PlaybackStatus()? == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
        Ok(Player {
            key: self.key,
            app: self.app.clone(),
            playing,
            can_play_pause: c.IsPlayPauseToggleEnabled()? || if playing { c.IsPauseEnabled()? } else { c.IsPlayEnabled()? },
            can_prev: c.IsPreviousEnabled()?,
            can_next: c.IsNextEnabled()?,
        })
    }

    fn press(&self, button: Button) -> Result<()> {
        let s = &self.session;
        let info = s.GetPlaybackInfo()?;
        let c = info.Controls()?;
        let playing = info.PlaybackStatus()? == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
        match button {
            Button::Previous if c.IsPreviousEnabled()? => {
                s.TrySkipPreviousAsync()?;
            }
            Button::Next if c.IsNextEnabled()? => {
                s.TrySkipNextAsync()?;
            }
            Button::Pause if playing && c.IsPauseEnabled()? => {
                s.TryPauseAsync()?;
            }
            Button::Play if !playing && c.IsPlayEnabled()? => {
                s.TryPlayAsync()?;
            }
            Button::Play | Button::Pause if playing == (button == Button::Pause) && c.IsPlayPauseToggleEnabled()? => {
                s.TryTogglePlayPauseAsync()?;
            }
            _ => {}
        }
        Ok(())
    }
}
impl Drop for Transport {
    fn drop(&mut self) {
        let _ = self.session.RemovePlaybackInfoChanged(self.token);
    }
}

const TICKS: f64 = 1e7;

/// The key of a player found by its window, not through Windows' media controls.
const LOCAL: u64 = u64::MAX;
/// Video players that often do not tell Windows what they play.
const LOCAL_PLAYERS: [&str; 9] = ["mpc-hc64", "mpc-hc", "mpc-be64", "mpc-be", "vlc", "potplayermini64", "potplayermini", "mpv", "kmplayer64x"];

/// A video player found by its window: what it plays is its title.
#[derive(Clone)]
struct Local {
    hwnd: isize,
    pid: u32,
    exe: String,
    title: String,
}

/// What a player's window title says it plays: without the file's ending, nor the player's name.
fn clean_title(t: &str) -> String {
    let mut t = t.trim().to_string();
    for tail in [" - VLC media player", " - MPC-BE", " - MPC-HC", " - PotPlayer", " - mpv", " - KMPlayer"] {
        if let Some(x) = t.strip_suffix(tail) {
            t = x.to_string();
        }
    }
    if let Some((stem, ext)) = t.rsplit_once('.') {
        let ext = ext.to_lowercase();
        if ["mp4", "mkv", "avi", "mov", "wmv", "webm", "m4v", "ts", "flv", "mpg", "mpeg", "mp3", "flac", "m4a", "ogg", "wav"].contains(&ext.as_str()) {
            t = stem.to_string();
        }
    }
    t.trim().to_string()
}

/// The windows of the known video players.
fn local_windows() -> Vec<Local> {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, GetWindow, GW_OWNER};
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> windows::core::BOOL {
        let out = &mut *(l.0 as *mut Vec<(isize, u32)>);
        if IsWindowVisible(h).as_bool() && GetWindow(h, GW_OWNER).is_err() {
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            out.push((h.0 as isize, pid));
        }
        true.into()
    }
    let mut all: Vec<(isize, u32)> = vec![];
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut all as *mut _ as isize));
    }
    let mut seen = std::collections::HashMap::new();
    all.into_iter()
        .filter_map(|(h, pid)| {
            let exe = seen.entry(pid).or_insert_with(|| crate::util::process_path(pid).unwrap_or_default()).clone();
            let stem = std::path::Path::new(&exe).file_stem()?.to_string_lossy().to_lowercase();
            if !LOCAL_PLAYERS.contains(&stem.as_str()) {
                return None;
            }
            let mut b = [0u16; 512];
            let n = unsafe { GetWindowTextW(HWND(h as _), &mut b) };
            let title = clean_title(&String::from_utf16_lossy(&b[..n.max(0) as usize]));
            // A player with nothing open shows only its own name.
            let empty = title.is_empty() || ["media player classic home cinema", "mpc-hc", "mpc-be", "vlc media player", "potplayer", "mpv", "kmplayer"].contains(&title.to_lowercase().as_str());
            (!empty).then_some(Local { hwnd: h, pid, exe, title })
        })
        .collect()
}

/// Presses a key of a player found by its window, as the media keys of a keyboard would.
fn press_local(hwnd: isize, b: Button) {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APPCOMMAND};
    let c: isize = match b {
        Button::Play | Button::Pause => 14,
        Button::Next => 11,
        Button::Previous => 12,
    };
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as _)), WM_APPCOMMAND, WPARAM(hwnd as usize), LPARAM(c << 16));
    }
}

fn cover(r: &IRandomAccessStreamReference) -> Option<Pixels> {
    let s = r.OpenReadAsync().ok()?.join().ok()?;
    let n = s.Size().ok()?;
    if n == 0 || n > 20_000_000 {
        return None;
    }
    let rd = DataReader::CreateDataReader(&s.GetInputStreamAt(0).ok()?).ok()?;
    rd.LoadAsync(n as u32).ok()?.join().ok()?;
    let mut b = vec![0u8; n as usize];
    rd.ReadBytes(&mut b).ok()?;
    image::decode(&b, 400).ok()
}

struct Watch {
    session: Session,
    tokens: [i64; 3],
}
impl Watch {
    fn new(session: Session, tx: &Sender<Cmd>) -> Result<Watch> {
        let send = |c: Cmd| {
            let tx = tx.clone();
            move || {
                let _ = tx.send(c);
                Ok(())
            }
        };
        let (a, b, c) = (send(Cmd::Song), send(Cmd::Changed), send(Cmd::Changed));
        let tokens = [
            session.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| a()))?,
            session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| b()))?,
            session.TimelinePropertiesChanged(&TypedEventHandler::new(move |_, _| c()))?,
        ];
        Ok(Watch { session, tokens })
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.session.RemoveMediaPropertiesChanged(self.tokens[0]);
        let _ = self.session.RemovePlaybackInfoChanged(self.tokens[1]);
        let _ = self.session.RemoveTimelinePropertiesChanged(self.tokens[2]);
    }
}

fn read(s: &Session, song: &(String, String, Option<Arc<Pixels>>), sources: usize) -> Result<Track> {
    let i = s.GetPlaybackInfo()?;
    let c = i.Controls()?;
    let t = s.GetTimelineProperties()?;
    let playing = i.PlaybackStatus()? == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
    let end = t.EndTime()?.Duration as f64 / TICKS - t.StartTime()?.Duration as f64 / TICKS;
    // The position is as old as its timestamp says.
    let stamp = t.LastUpdatedTime()?.UniversalTime as f64 / TICKS - 11_644_473_600.0;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
    let age = if playing && stamp > 1e9 { (now - stamp).clamp(0.0, 6.0 * 3600.0) } else { 0.0 };
    Ok(Track {
        app: s.SourceAppUserModelId()?.to_string(),
        title: song.0.clone(),
        artist: song.1.clone(),
        cover: song.2.clone(),
        playing,
        position: (t.Position()?.Duration as f64 / TICKS + age).max(0.0),
        duration: end.max(0.0),
        at: Instant::now(),
        can_next: c.IsNextEnabled()?,
        can_prev: c.IsPreviousEnabled()?,
        can_seek: c.IsPlaybackPositionEnabled()? && end > 0.0,
        sources,
        beside: None,
    })
}

pub fn start(post: Post<Option<Track>>, post_players: Post<Vec<Player>>) -> Sender<Cmd> {
    let (tx, rx) = channel();
    let own = tx.clone();
    crate::util::thread("media", move || {
        let Ok(m) = Manager::RequestAsync().and_then(|a| a.join()) else { return };
        let send = own.clone();
        let _ = m.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
            let _ = send.send(Cmd::Sessions);
            Ok(())
        }));
        let send = own.clone();
        let _ = m.SessionsChanged(&TypedEventHandler::new(move |_, _| {
            let _ = send.send(Cmd::Sessions);
            Ok(())
        }));
        let mut watch: Option<Watch> = None;
        let mut picked: Option<String> = None;
        let mut song = (String::new(), String::new(), None);
        let mut last: Option<Track> = None;
        let mut cmd = Cmd::Sessions;
        let mut transports = Vec::new();
        let mut players = Vec::new();
        let mut sequence = 0;
        let mut all: Vec<Session> = vec![];
        let mut beside: Option<Beside> = None;
        let mut local: Option<Local> = None;
        let mut beside_local_at: Option<(String, Instant)> = None;
        loop {
            if cmd == Cmd::Sessions {
                all = m.GetSessions().map(|v| v.into_iter().collect()).unwrap_or_default();
                // A stale preview click must never control a replacement session.
                transports = all
                    .iter()
                    .filter_map(|s| {
                        sequence += 1;
                        Transport::new(sequence, s.clone(), &own).ok()
                    })
                    .collect();
            }
            if let (Cmd::Preview(LOCAL, button), Some(l)) = (&cmd, &local) {
                press_local(l.hwnd, *button);
            }
            if let Cmd::Preview(key, button) = cmd {
                if let Some(p) = transports.iter().find(|p| p.key == key) {
                    let _ = p.press(button);
                }
            }
            if matches!(cmd, Cmd::Sessions | Cmd::Players) {
                let next: Vec<_> = transports.iter().filter_map(|p| p.state().ok()).collect();
                if players != next {
                    players = next;
                    post_players(players.clone());
                }
            }
            let name = |s: &Session| s.SourceAppUserModelId().map(|h| h.to_string()).unwrap_or_default();
            if cmd == Cmd::Other && all.len() > 1 {
                let at = watch.as_ref().and_then(|w| all.iter().position(|s| name(s) == name(&w.session))).unwrap_or(0);
                picked = Some(name(&all[(at + 1) % all.len()]));
            }
            if matches!(cmd, Cmd::Sessions | Cmd::Other) || watch.is_none() {
                let chosen = picked.as_ref().and_then(|p| all.iter().find(|s| name(s) == *p).cloned()).or_else(|| m.GetCurrentSession().ok());
                let same = matches!((&watch, &chosen), (Some(w), Some(c)) if w.session == *c);
                if !same {
                    watch = chosen.and_then(|c| Watch::new(c, &own).ok());
                    cmd = Cmd::Song;
                }
            }
            if let (None, Some(l)) = (&watch, &local) {
                match cmd {
                    Cmd::Toggle => press_local(l.hwnd, Button::Play),
                    Cmd::Next => press_local(l.hwnd, Button::Next),
                    Cmd::Prev => press_local(l.hwnd, Button::Previous),
                    _ => {}
                }
            }
            if let Some(w) = &watch {
                let s = &w.session;
                let _ = match cmd {
                    Cmd::Toggle => s.TryTogglePlayPauseAsync().map(|_| ()),
                    Cmd::Next => s.TrySkipNextAsync().map(|_| ()),
                    Cmd::Prev => s.TrySkipPreviousAsync().map(|_| ()),
                    Cmd::Seek(t) => s.TryChangePlaybackPositionAsync((t * TICKS) as i64).map(|_| ()),
                    _ => Ok(()),
                };
                if cmd == Cmd::Song {
                    if let Ok(p) = s.TryGetMediaPropertiesAsync().and_then(|a| a.join()) {
                        let title = p.Title().map(|t| t.to_string()).unwrap_or_default();
                        let artist = p.Artist().map(|t| t.to_string()).unwrap_or_default();
                        let new = p.Thumbnail().ok().and_then(|t| cover(&t));
                        // Keep the same picture object when nothing changed, so nothing is redrawn.
                        let keep = song.0 == title && song.1 == artist && song.2.as_deref() == new.as_ref();
                        if !keep {
                            song = (title, artist, new.map(Arc::new));
                        }
                    }
                }
            } else {
                song = Default::default();
            }
            // Another one playing too: what it plays is read again when players change, and now and then.
            if matches!(cmd, Cmd::Sessions | Cmd::Players | Cmd::Song) {
                // Only another app: two tabs of one browser, or one session seen twice, are not two players.
                let main = watch.as_ref().and_then(|w| w.session.SourceAppUserModelId().ok()).map(|a| a.to_string());
                let other = |p: &&Transport| main.as_deref().is_some_and(|m| !p.app.eq_ignore_ascii_case(m));
                // The one already beside stays while it is paused, so it can be played again; else another that plays.
                let kept = beside.as_ref().and_then(|b| transports.iter().filter(other).find(|p| p.app == b.app));
                let pick = kept.or_else(|| transports.iter().filter(other).find(|p| p.state().is_ok_and(|s| s.playing)));
                beside = pick.and_then(|p| {
                    let m = p.session.TryGetMediaPropertiesAsync().and_then(|a| a.join()).ok()?;
                    let title = m.Title().map(|t| t.to_string()).unwrap_or_default();
                    if title.is_empty() {
                        return None;
                    }
                    let artist = m.Artist().map(|t| t.to_string()).unwrap_or_default();
                    // The same song keeps its picture, so nothing is decoded or drawn again. A picture that was
                    // not there yet is asked for again: players often send the title before the cover.
                    let cover = match &beside {
                        Some(b) if b.app == p.app && b.title == title && b.cover.is_some() => b.cover.clone(),
                        _ => m.Thumbnail().ok().and_then(|t| cover(&t)).map(Arc::new),
                    };
                    let t = read(&p.session, &(title, artist, cover), 0).ok()?;
                    local = None;
                    Some(Beside {
                        key: p.key,
                        app: p.app.clone(),
                        title: t.title,
                        artist: t.artist,
                        cover: t.cover,
                        playing: t.playing,
                        position: t.position,
                        duration: t.duration,
                        at: t.at,
                        can_next: t.can_next,
                        can_prev: t.can_prev,
                    })
                });
                // A video player that does not tell Windows: found by its window and its sound.
                if beside.is_none() {
                    let wins = local_windows();
                    let kept = local.as_ref().and_then(|l| wins.iter().find(|w| w.hwnd == l.hwnd)).cloned();
                    let sounding = crate::audio::playing_pids();
                    // The same video keeps its moment, so nothing is sent again only because time went by.
                    let before = beside_local_at.take();
                    let found = kept.or_else(|| wins.into_iter().find(|w| sounding.contains(&w.pid)));
                    beside = found.as_ref().map(|l| {
                        let playing = sounding.contains(&l.pid);
                        Beside {
                            key: LOCAL,
                            app: l.exe.clone(),
                            title: l.title.clone(),
                            artist: String::new(),
                            cover: None,
                            playing,
                            position: 0.0,
                            duration: 0.0,
                            at: before.filter(|(t, _)| *t == l.title).map_or_else(Instant::now, |(_, at)| at),
                            can_next: true,
                            can_prev: true,
                        }
                    });
                    beside_local_at = beside.as_ref().map(|b| (b.title.clone(), b.at));
                    local = found;
                }
            }
            let main = watch.as_ref().and_then(|w| read(&w.session, &song, all.len()).ok()).filter(|t| !t.title.is_empty());
            // Nothing else plays: the video player found by its window is the one shown.
            let now = match main {
                Some(t) => Some(Track { beside: beside.clone(), ..t }),
                None => beside.as_ref().filter(|b| b.key == LOCAL).map(|b| Track {
                    app: b.app.clone(),
                    title: b.title.clone(),
                    artist: String::new(),
                    cover: None,
                    playing: b.playing,
                    position: b.position,
                    duration: 0.0,
                    at: b.at,
                    can_next: true,
                    can_prev: true,
                    can_seek: false,
                    sources: 1,
                    beside: None,
                }),
            };
            if now != last {
                last = now.clone();
                post(now);
            }
            // A player that closed does not always say so, and Windows may keep its session for a
            // while: while something is shown, the list is looked at again now and then.
            // Video players found by their window say nothing when they start: they are looked for now and then too.
            cmd = match rx.recv_timeout(std::time::Duration::from_secs(4)) {
                Ok(c) => c,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Cmd::Sessions,
                Err(_) => break,
            };
            // Players announce every change several times over.
            while cmd == Cmd::Changed {
                match rx.try_recv() {
                    Ok(c) => cmd = c,
                    Err(_) => break,
                }
            }
        }
    });
    tx
}
