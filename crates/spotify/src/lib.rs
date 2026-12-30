//! Spotify inside Smooth: a Spotify Connect device ("Smooth") made with librespot, and the
//! library to play from. Ported from Xiby Shield (MIT), by the same author.
//!
//! - Login: OAuth with PKCE in the usual browser, answered at http://127.0.0.1:8898/login.
//!   Only the refresh token is kept, in `spotify.json`.
//! - Sound: librespot (rodio, WASAPI) on a thread with a tokio of its own, following the
//!   Windows output device when it changes.
//! - What plays, the playlists, saved albums and the search come from the device itself (player
//!   events and Spotify's own lists), not the Web API, whose limits are tight for librespot's id.
use serde::{Deserialize, Serialize};

#[cfg(windows)]
mod engine;
#[cfg(windows)]
mod listens;
#[cfg(windows)]
pub use engine::{start, web_link, Spotify};

/// The name the device has in Spotify, when the computer's own cannot be read.
pub const DEVICE: &str = "Smooth";

/// The device is called like the computer, as the Spotify app calls itself, with the case it was
/// given ("Schiminsky", not the "SCHIMINSKY" of `COMPUTERNAME`).
#[cfg(windows)]
pub fn device_name() -> String {
    use windows::Win32::System::SystemInformation::{ComputerNameDnsHostname, GetComputerNameExW};
    let mut buf = [0u16; 256];
    let mut len = buf.len() as u32;
    let ok = unsafe { GetComputerNameExW(ComputerNameDnsHostname, Some(windows::core::PWSTR(buf.as_mut_ptr())), &mut len) }.is_ok();
    let name = String::from_utf16_lossy(&buf[..len.min(buf.len() as u32) as usize]);
    if ok && !name.trim().is_empty() {
        name.trim().to_string()
    } else {
        DEVICE.to_string()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    LogIn,
    LogOut,
    PlayPause,
    Play,
    Pause,
    Prev,
    Next,
    /// 0–100.
    Volume(u8),
    Shuffle(bool),
    Repeat(bool),
    /// To this point of the song, in milliseconds.
    Seek(u32),
    /// Play here what plays on another device.
    Bring,
    /// Show a list of the library.
    List(Tab),
    /// Play an item of a list.
    Pick(Tab, usize),
    Search(String),
    /// Show a playlist, an album or an artist as a page (empty: the liked songs).
    Open(String),
    /// Play a song in its playlist or album, from it on; or the whole of it (`track` empty).
    PlayIn {
        context: String,
        track: String,
        shuffle: bool,
    },
    /// Put a song at the end of the queue.
    Queue(String),
    /// Play songs like this one (a song or an artist).
    Radio(String),
    /// Add a playlist to the account's list, or take it off (stop following it).
    Follow {
        uri: String,
        follow: bool,
    },
    /// The Client ID of the person's own app, for the Web API (empty: the shared one).
    /// `login`: ask for its permission in the browser now, when it is missing.
    WebId {
        id: String,
        login: bool,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Tab {
    /// The songs of what plays.
    Queue,
    Playlists,
    Albums,
    Search,
    /// What was played last, and shortcuts to where it was played.
    #[default]
    Home,
}
impl Tab {
    pub const ALL: [Tab; 5] = [Tab::Playlists, Tab::Albums, Tab::Queue, Tab::Search, Tab::Home];
    #[cfg_attr(not(windows), allow(dead_code))]
    fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Playing {
    pub title: String,
    pub artist: String,
    /// The address of the cover, its largest picture.
    pub cover: String,
    pub playing: bool,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub volume: u8,
    pub shuffle: bool,
    pub repeat: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub name: String,
    pub sub: String,
    /// The address of a small cover.
    pub cover: String,
    /// What plays now.
    pub current: bool,
    /// Its address: spotify:track:…, spotify:album:…; empty for the liked songs.
    pub uri: String,
    /// A song's first artist and its album, to go to them.
    pub artist: String,
    pub album: String,
    /// A song's length.
    pub ms: u32,
    /// When a song was played (seconds since 1970), for what was played last.
    pub at: i64,
    /// Where a song was played (a playlist, an album), to play it there again.
    pub context: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Playlist,
    Album,
    Artist,
}

/// A playlist, an album or an artist, opened.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub kind: Kind,
    pub uri: String,
    pub name: String,
    /// An album's artist, to go to.
    pub by: String,
    pub by_uri: String,
    pub year: i32,
    /// A larger picture: the cover, or the artist's photo.
    pub cover: String,
    /// The songs; an artist's most played.
    pub songs: Vec<Item>,
    /// An artist's albums, or more of an album's artist.
    pub albums: Vec<Item>,
    pub singles: Vec<Item>,
    pub note: Note,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// Not logged in.
    Out,
    /// Waiting for the browser.
    LoggingIn,
    Connecting,
    Ready,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    State(State),
    /// Something went wrong; in English, for the shell to translate if it knows it.
    Problem(String),
    Playing(Option<Playing>),
    /// A list of the library, and a note when it is empty or still coming.
    List {
        tab: Tab,
        items: Vec<Item>,
        note: Note,
    },
    /// The covers of the items of a list, by address, as they arrive.
    Covers(Vec<(String, Vec<u8>)>),
    /// A page, at first empty and loading, then full.
    Page(Page),
    /// What a search found besides songs.
    Found(Found),
    /// Shortcuts to the playlists and albums played last, for the first tab.
    Shortcuts(Vec<Item>),
}

/// Artists, albums and playlists a search found; the songs come as the search tab's list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub artists: Vec<Item>,
    pub albums: Vec<Item>,
    pub playlists: Vec<Item>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Note {
    #[default]
    None,
    Loading,
    Empty,
    /// The queue before something was chosen.
    PickFirst,
    /// The search before it was typed.
    Type,
    Failed,
}

/// What is kept between runs.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Saved {
    pub refresh_token: String,
    /// The person's own app, and its login.
    pub web_id: String,
    pub web_refresh: String,
    /// What the own app was allowed, to ask again when more is needed.
    pub web_scope: String,
    pub device_id: String,
    pub volume: u8,
}

impl Saved {
    /// Xiby Shield's login, so that nobody logs in twice. A device of its own: both may run.
    pub fn from_xiby(json: &str) -> Option<Saved> {
        let s: Saved = serde_json::from_str(json).ok()?;
        (!s.refresh_token.is_empty()).then(|| Saved { device_id: String::new(), ..s })
    }
}

/// Spotify's collection protobuf, written by hand: librespot does not build that .proto.
///   PageRequest  { 1 username, 2 set, 3 pagination_token, 4 limit }
///   PageResponse { 1 repeated CollectionItem { 1 uri, 2 added_at, 3 is_removed, 4 context_uri }, 2 next_page_token }
pub mod pb {
    fn varint(v: &mut Vec<u8>, mut n: u64) {
        loop {
            let b = (n & 0x7f) as u8;
            n >>= 7;
            if n == 0 {
                v.push(b);
                break;
            }
            v.push(b | 0x80);
        }
    }
    fn text(v: &mut Vec<u8>, field: u64, s: &str) {
        if s.is_empty() {
            return;
        }
        varint(v, field << 3 | 2);
        varint(v, s.len() as u64);
        v.extend_from_slice(s.as_bytes());
    }
    pub fn collection_request(user: &str, set: &str, token: &str, limit: u32) -> Vec<u8> {
        let mut v = Vec::new();
        text(&mut v, 1, user);
        text(&mut v, 2, set);
        text(&mut v, 3, token);
        varint(&mut v, 4 << 3);
        varint(&mut v, limit as u64);
        v
    }
    fn read_varint(b: &[u8], i: &mut usize) -> Option<u64> {
        let mut n = 0u64;
        for k in 0..10 {
            let x = *b.get(*i)?;
            *i += 1;
            n |= ((x & 0x7f) as u64) << (7 * k);
            if x & 0x80 == 0 {
                return Some(n);
            }
        }
        None
    }
    /// The fields: (number, varint value, bytes of a delimited field).
    fn fields(b: &[u8]) -> Vec<(u64, u64, &[u8])> {
        let mut v = Vec::new();
        let mut i = 0;
        while i < b.len() {
            let Some(key) = read_varint(b, &mut i) else { break };
            match key & 7 {
                0 => {
                    let Some(n) = read_varint(b, &mut i) else { break };
                    v.push((key >> 3, n, &b[0..0]));
                }
                2 => {
                    let Some(n) = read_varint(b, &mut i) else { break };
                    let end = (i + n as usize).min(b.len());
                    v.push((key >> 3, 0, &b[i..end]));
                    i = end;
                }
                1 => i += 8,
                5 => i += 4,
                _ => break,
            }
        }
        v
    }
    /// (addresses not removed, next token)
    pub fn collection_response(b: &[u8]) -> (Vec<String>, String) {
        let mut uris = Vec::new();
        let mut next = String::new();
        for (field, _, data) in fields(b) {
            match field {
                1 => {
                    let mut uri = String::new();
                    let mut removed = false;
                    for (c, n, d) in fields(data) {
                        match c {
                            1 => uri = String::from_utf8_lossy(d).into_owned(),
                            3 => removed = n != 0,
                            _ => {}
                        }
                    }
                    if !removed && !uri.is_empty() {
                        uris.push(uri);
                    }
                }
                2 => next = String::from_utf8_lossy(data).into_owned(),
                _ => {}
            }
        }
        (uris, next)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn there_and_back() {
            let req = collection_request("me", "collection", "", 500);
            assert_eq!(&req[..4], &[0x0A, 2, b'm', b'e']);
            // A response: two items, one removed, and the next page.
            let item = |uri: &str, removed: bool| {
                let mut i = Vec::new();
                text(&mut i, 1, uri);
                varint(&mut i, 3 << 3);
                varint(&mut i, removed as u64);
                let mut v = Vec::new();
                varint(&mut v, 1 << 3 | 2);
                varint(&mut v, i.len() as u64);
                v.extend(i);
                v
            };
            let mut b = item("spotify:album:a", false);
            b.extend(item("spotify:album:b", true));
            text(&mut b, 2, "next");
            assert_eq!(collection_response(&b), (vec!["spotify:album:a".to_string()], "next".to_string()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn xiby_login() {
        let s = Saved::from_xiby(r#"{"refresh_token":"r","device_id":"d","volume":40,"web_client_id":"x"}"#).unwrap();
        assert_eq!(s, Saved { refresh_token: "r".into(), device_id: String::new(), volume: 40, ..Default::default() });
        assert_eq!(Saved::from_xiby(r#"{"refresh_token":""}"#), None);
        assert_eq!(Tab::ALL.map(|t| t.index()), [1, 2, 0, 3, 4]);
    }
}
