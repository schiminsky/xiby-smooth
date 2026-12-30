//! The device and the thread that runs it.
use crate::listens::{End, Heard, Pending, Reporter};
use crate::{pb, Cmd, Event, Item, Kind, Note, Page, Playing, Saved, State, Tab};
use librespot::connect::{ConnectConfig, LoadRequest, LoadRequestOptions, Spirc};
use librespot::core::{authentication::Credentials, cache::Cache, config::DeviceType, config::SessionConfig, session::Session};
use librespot::playback::audio_backend::{self, Sink, SinkResult};
use librespot::playback::config::{AudioFormat, Bitrate, PlayerConfig};
use librespot::playback::convert::Converter;
use librespot::playback::decoder::AudioPacket;
use librespot::playback::mixer::{self, MixerConfig};
use librespot::playback::player::Player;
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

const REDIRECT: &str = "http://127.0.0.1:8898/login";
const SCOPES: &str = "streaming user-read-playback-state user-modify-playback-state user-read-currently-playing \
                      playlist-read-private playlist-read-collaborative user-library-read user-read-private user-read-recently-played";
const NO_WINDOW: u32 = 0x0800_0000;

/// Commands from the shell and news from the device, on one queue: nothing waits.
enum Msg {
    Cmd(Cmd),
    In(Inner),
}

/// The way in.
#[derive(Clone)]
pub struct Spotify(mpsc::Sender<Msg>);
impl Spotify {
    pub fn send(&self, c: Cmd) {
        let _ = self.0.send(Msg::Cmd(c));
    }
}

struct Paths {
    dir: PathBuf,
}
/// A song played here, kept between runs: Spotify's own history may stay empty for some apps.
#[derive(serde::Serialize, serde::Deserialize, Clone, Default)]
#[serde(default)]
struct Played {
    name: String,
    by: String,
    cover: String,
    uri: String,
    context: String,
    ms: u32,
    at: i64,
}

impl Paths {
    fn played(&self) -> Vec<Played> {
        std::fs::read_to_string(self.dir.join("spotify-recent.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }
    fn keep_played(&self, v: &[Played]) {
        if let Ok(t) = serde_json::to_string(v) {
            let _ = std::fs::write(self.dir.join("spotify-recent.json"), t);
        }
    }
    fn saved(&self) -> PathBuf {
        self.dir.join("spotify.json")
    }
    fn cache(&self) -> PathBuf {
        self.dir.join("spotify")
    }
    fn load(&self) -> Saved {
        std::fs::read_to_string(self.saved()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }
    fn save(&self, s: &Saved) {
        if let Ok(t) = serde_json::to_string_pretty(s) {
            let _ = std::fs::write(self.saved(), t);
        }
    }
    /// Kept to about 512 KB; the one before becomes `.old`.
    fn log(&self, msg: &str) {
        let file = self.dir.join("spotify.log");
        if std::fs::metadata(&file).map(|m| m.len() > 512 * 1024).unwrap_or(false) {
            let _ = std::fs::rename(&file, file.with_extension("log.old"));
        }
        let at = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(file) {
            let _ = writeln!(f, "{at} {msg}");
        }
    }
}
static LOG_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);
fn log(msg: &str) {
    if let Some(d) = LOG_DIR.lock().ok().and_then(|d| d.clone()) {
        Paths { dir: d }.log(msg);
    }
}

/// From Xiby Shield, once: its login and what it had kept of the session.
fn take_xiby(p: &Paths) {
    if p.saved().exists() {
        return;
    }
    let Some(xiby) = std::env::var_os("APPDATA").map(|a| Path::new(&a).join("Xiby Shield")) else { return };
    let Some(s) = std::fs::read_to_string(xiby.join("spotify.json")).ok().and_then(|t| Saved::from_xiby(&t)) else { return };
    let _ = std::fs::create_dir_all(p.cache());
    let _ = std::fs::copy(xiby.join("spotify").join("credentials.json"), p.cache().join("credentials.json"));
    p.save(&s);
}

fn cover_url(id: &[u8]) -> String {
    if id.is_empty() {
        return String::new();
    }
    let hex: String = id.iter().map(|b| format!("{b:02x}")).collect();
    format!("https://i.scdn.co/image/{hex}")
}

// ------------------------------------------------------------------ token

struct Token {
    access: String,
    // Wall clock: Windows' Instant may stand still while the computer sleeps.
    expires: SystemTime,
}

fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

fn ask_token(http: &reqwest::blocking::Client, form: &[(&str, &str)]) -> Result<(Token, Option<String>), String> {
    let r = http.post("https://accounts.spotify.com/api/token").form(form).send().map_err(|e| e.to_string())?;
    let ok = r.status().is_success();
    let v: Value = serde_json::from_str(&r.text().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    if !ok {
        return Err(v.get("error_description").or(v.get("error")).and_then(|e| e.as_str()).unwrap_or("login error").to_string());
    }
    let access = v["access_token"].as_str().ok_or("no access_token")?.to_string();
    let secs = v["expires_in"].as_u64().unwrap_or(3600);
    Ok((Token { access, expires: SystemTime::now() + Duration::from_secs(secs) }, v["refresh_token"].as_str().map(String::from)))
}

/// Opens Spotify's login page in the browser and waits for the answer at 127.0.0.1:8898.
fn login(http: &reqwest::blocking::Client, client_id: &str) -> Result<(Token, String), String> {
    let (challenge, verifier) = oauth2::PkceCodeChallenge::new_random_sha256();
    let url = format!(
        "https://accounts.spotify.com/authorize?response_type=code&client_id={client_id}&redirect_uri={}&code_challenge_method=S256&code_challenge={}&scope={}",
        enc(REDIRECT),
        challenge.as_str(),
        enc(SCOPES)
    );
    let listener = std::net::TcpListener::bind("127.0.0.1:8898").map_err(|e| format!("port 8898 is in use: {e}"))?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    // A short address of ours, which sends on to the long one: some browsers cut that one.
    let _ = std::process::Command::new("explorer.exe").arg("http://127.0.0.1:8898/").creation_flags(NO_WINDOW).spawn();
    let until = Instant::now() + Duration::from_secs(300);
    let code = loop {
        if Instant::now() > until {
            return Err("the login took too long".into());
        }
        match listener.accept() {
            Ok((mut s, _)) => {
                let _ = s.set_nonblocking(false);
                let mut line = String::new();
                let _ = BufReader::new(&s).read_line(&mut line);
                let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
                let q = path.split_once('?').map(|x| x.1).unwrap_or("");
                let (mut code, mut error) = (None, None);
                for (k, v) in url::form_urlencoded::parse(q.as_bytes()) {
                    match k.as_ref() {
                        "code" => code = Some(v.to_string()),
                        "error" => error = Some(v.to_string()),
                        _ => {}
                    }
                }
                if code.is_none() && error.is_none() {
                    if path == "/" {
                        let _ = write!(s, "HTTP/1.1 302 Found\r\nLocation: {url}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    } else {
                        let _ = s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
                    }
                    continue;
                }
                let body = if code.is_some() {
                    "<h2 style='font-family:sans-serif'>Smooth is in Spotify. This tab can be closed.</h2>"
                } else {
                    "<h2 style='font-family:sans-serif'>The login was cancelled.</h2>"
                };
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                match (code, error) {
                    (Some(c), _) => break c,
                    (_, e) => return Err(format!("login refused: {}", e.unwrap_or_default())),
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(200)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let (t, refresh) = ask_token(http, &[("grant_type", "authorization_code"), ("code", &code), ("redirect_uri", REDIRECT), ("client_id", client_id), ("code_verifier", verifier.secret())])?;
    Ok((t, refresh.ok_or("Spotify sent no refresh token")?))
}

struct Api {
    http: reqwest::blocking::Client,
    client_id: String,
    token: Option<Token>,
}
impl Api {
    fn access(&mut self, saved: &mut Saved, p: &Paths) -> Result<String, String> {
        if let Some(t) = &self.token {
            if t.expires > SystemTime::now() + Duration::from_secs(60) {
                return Ok(t.access.clone());
            }
        }
        if saved.refresh_token.is_empty() {
            return Err("not logged in".into());
        }
        let (t, new) = ask_token(&self.http, &[("grant_type", "refresh_token"), ("refresh_token", &saved.refresh_token), ("client_id", &self.client_id)])?;
        if let Some(r) = new {
            saved.refresh_token = r;
            p.save(saved);
        }
        let a = t.access.clone();
        self.token = Some(t);
        Ok(a)
    }
}

// ------------------------------------------------------------------ sound output

/// Throws the sound away, when no output is there.
struct Silent;
impl Sink for Silent {
    fn write(&mut self, _: AudioPacket, _: &mut Converter) -> SinkResult<()> {
        Ok(())
    }
}

/// Where Windows plays now.
fn output() -> Option<String> {
    use cpal::traits::{DeviceTrait, HostTrait};
    cpal::default_host().default_output_device().and_then(|d| d.name().ok())
}

/// Follows Windows: rodio stays on the device it was opened on, so this one looks every second
/// at where Windows plays and, when it moved (headset to speakers), opens again there.
struct Output {
    inner: Box<dyn Sink>,
    format: AudioFormat,
    on: Option<String>,
    looked: Instant,
    playing: bool,
}
impl Output {
    fn open(format: AudioFormat) -> Self {
        let mut s = Output { inner: Box::new(Silent), format, on: None, looked: Instant::now(), playing: false };
        s.reopen(output());
        s
    }
    fn reopen(&mut self, to: Option<String>) {
        let _ = self.inner.stop();
        // rodio brings the program down for a device that is gone: only what was just seen.
        self.inner = match &to {
            Some(name) => audio_backend::find(None).map(|b| b(Some(name.clone()), self.format)).unwrap_or_else(|| Box::new(Silent)),
            None => Box::new(Silent),
        };
        self.on = to;
        if self.playing {
            let _ = self.inner.start();
        }
    }
}
impl Sink for Output {
    fn start(&mut self) -> SinkResult<()> {
        self.playing = true;
        let to = output();
        if to != self.on {
            self.reopen(to);
            return Ok(());
        }
        self.inner.start()
    }
    fn stop(&mut self) -> SinkResult<()> {
        self.playing = false;
        self.inner.stop()
    }
    fn write(&mut self, packet: AudioPacket, conv: &mut Converter) -> SinkResult<()> {
        if self.looked.elapsed() > Duration::from_secs(1) {
            self.looked = Instant::now();
            let to = output();
            if to != self.on {
                self.reopen(to);
            }
        }
        self.inner.write(packet, conv)
    }
}

// ------------------------------------------------------------------ the device

type Control = Arc<Mutex<Option<Arc<Spirc>>>>;
/// The device's tokio and session, for asking it things.
type Live = Arc<Mutex<Option<(tokio::runtime::Handle, Session)>>>;

#[derive(Clone, Default)]
struct Entry {
    item: Item,
    uri: String,
}

enum Inner {
    Track {
        title: String,
        artist: String,
        duration_ms: u32,
        cover: String,
        uri: String,
    },
    Playing(u32),
    Paused(u32),
    Stopped,
    Volume(u16),
    Shuffle(bool),
    Repeat(bool),
    Playlists(Vec<Entry>),
    List {
        tab: Tab,
        items: Vec<Entry>,
    },
    ListFailed {
        tab: Tab,
    },
    Page(Page),
    PageFailed(String),
    Covers(Vec<(String, Vec<u8>)>),
    Found(crate::Found),
    /// What was played last: each song, where it was played.
    Recent(Vec<Item>),
    /// The first history kept here, made from what was told to Spotify before.
    Seed(Vec<Played>),
    Problem(String),
    User(String),
}

/// The account's playlists, as in the app's side bar.
async fn playlists(session: &Session) -> Result<Vec<Entry>, String> {
    use librespot::protocol::playlist4_external::SelectedListContent;
    use protobuf::Message;
    let b = session.spclient().get_rootlist(0, Some(500)).await.map_err(|e| e.to_string())?;
    let l = SelectedListContent::parse_from_bytes(&b).map_err(|e| e.to_string())?;
    let c = l.contents.get_or_default();
    let mut v = Vec::new();
    for (i, it) in c.items.iter().enumerate() {
        let uri = it.uri().to_string();
        // Folders and separators.
        if !uri.starts_with("spotify:playlist:") {
            continue;
        }
        let attr = c.meta_items.get(i).map(|m| m.attributes.get_or_default().clone()).unwrap_or_default();
        let cover = if !attr.picture().is_empty() {
            cover_url(attr.picture())
        } else {
            // No picture of its own: Spotify makes a mosaic.
            attr.picture_size.iter().find(|p| p.target_name() == "small" || p.target_name() == "default").or(attr.picture_size.first()).map(|p| p.url().to_string()).unwrap_or_default()
        };
        let songs = c.meta_items.get(i).map(|m| m.length()).unwrap_or(0);
        v.push(Entry { item: Item { name: attr.name().to_string(), sub: format!("{songs}"), cover, uri: uri.clone(), ..Default::default() }, uri });
    }
    Ok(v)
}

/// The picture nearest 300 px: sharp in the grid of covers, light enough for a long list.
fn small_cover(covers: &[librespot::metadata::image::Image]) -> String {
    covers.iter().min_by_key(|i| (i.width - 300).abs()).and_then(|i| i.id.to_base16().ok()).map(|h| format!("https://i.scdn.co/image/{h}")).unwrap_or_default()
}

/// A song as a row: its artists, its album's cover, where to go from it.
fn song(t: librespot::metadata::Track) -> Item {
    let sub = t.artists.iter().map(|a| a.name.clone()).collect::<Vec<_>>().join(", ");
    Item {
        name: t.name,
        sub,
        cover: small_cover(&t.album.covers.0),
        uri: t.id.to_uri().unwrap_or_default(),
        artist: t.artists.first().and_then(|a| a.id.to_uri().ok()).unwrap_or_default(),
        album: t.album.id.to_uri().unwrap_or_default(),
        ms: t.duration.max(0) as u32,
        ..Default::default()
    }
}

/// Some albums, newest first: an artist's, or more of an album's artist.
async fn albums_of(session: &Session, uris: Vec<librespot::core::SpotifyUri>) -> Vec<Item> {
    use librespot::metadata::{Album, Metadata};
    let asks = uris.into_iter().map(|id| async move {
        let a = Album::get(session, &id).await.ok()?;
        Some((a.date.0.unix_timestamp(), Item { name: a.name, sub: a.date.0.year().to_string(), cover: small_cover(&a.covers.0), uri: id.to_uri().ok()?, ..Default::default() }))
    });
    let mut v: Vec<_> = futures_util::future::join_all(asks).await.into_iter().flatten().collect();
    v.sort_by_key(|x| -x.0);
    v.into_iter().map(|x| x.1).collect()
}

/// Songs told to Spotify as heard (the log keeps them), as a first history.
async fn seed(session: &Session, heard: Vec<(String, i64)>) -> Vec<Played> {
    use librespot::core::SpotifyUri;
    use librespot::metadata::{Metadata, Track};
    let asks = heard.into_iter().map(|(uri, at)| async move {
        let id = SpotifyUri::from_uri(&uri).ok()?;
        let s = Track::get(session, &id).await.ok().map(song)?;
        Some(Played { name: s.name, by: s.sub, cover: s.cover, uri, context: String::new(), ms: s.ms, at })
    });
    futures_util::future::join_all(asks).await.into_iter().flatten().collect()
}

/// A playlist, an album or an artist as a page. `known`: what the list of playlists says of it.
async fn page(session: &Session, uri: String, known: Item) -> Result<Page, String> {
    use librespot::core::SpotifyUri;
    use librespot::metadata::{Album, Artist, Metadata, Track};
    let id = || SpotifyUri::from_uri(&uri).map_err(|e| e.to_string());
    if uri.starts_with("spotify:album:") {
        let a = Album::get(session, &id()?).await.map_err(|e| e.to_string())?;
        let asks = a.tracks().cloned().map(|t| async move { Track::get(session, &t).await.ok().map(song) });
        let songs = futures_util::future::join_all(asks).await.into_iter().flatten().collect();
        let first = a.artists.0.first();
        let mut more = vec![];
        if let Some(x) = first {
            if let Ok(ar) = Artist::get(session, &x.id).await {
                let others = ar.albums_current().filter(|u| **u != a.id).take(8).cloned().collect();
                more = albums_of(session, others).await;
            }
        }
        return Ok(Page {
            kind: Kind::Album,
            uri,
            name: a.name.clone(),
            by: first.map(|x| x.name.clone()).unwrap_or_default(),
            by_uri: first.and_then(|x| x.id.to_uri().ok()).unwrap_or_default(),
            year: a.date.0.year(),
            cover: small_cover(&a.covers.0),
            songs,
            albums: more,
            ..Default::default()
        });
    }
    if uri.starts_with("spotify:artist:") {
        let ar = Artist::get(session, &id()?).await.map_err(|e| e.to_string())?;
        let top = ar.top_tracks.for_country(&session.country()).0.into_iter().take(5);
        let asks = top.map(|t| async move { Track::get(session, &t).await.ok().map(song) });
        let songs = futures_util::future::join_all(asks).await.into_iter().flatten().collect();
        let albums = albums_of(session, ar.albums_current().take(12).cloned().collect()).await;
        let singles = albums_of(session, ar.singles_current().take(12).cloned().collect()).await;
        let photo = if ar.portraits.0.is_empty() { &ar.portrait_group.0 } else { &ar.portraits.0 };
        return Ok(Page { kind: Kind::Artist, uri, name: ar.name, cover: small_cover(photo), songs, albums, singles, ..Default::default() });
    }
    let songs = tracks(session, &uri, 300).await?.into_iter().map(|e| e.item).collect();
    Ok(Page { kind: Kind::Playlist, uri, name: known.name, cover: known.cover, songs, ..Default::default() })
}

/// The playlist that Spotify makes from a song or an artist, as the app's "Go to radio".
async fn radio(session: &Session, seed: &str) -> Result<String, String> {
    let id = librespot::core::SpotifyUri::from_uri(seed).map_err(|e| e.to_string())?;
    let b = session.spclient().get_radio_for_track(&id).await.map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_slice(&b).map_err(|e| e.to_string())?;
    v["mediaItems"][0]["uri"].as_str().map(str::to_string).ok_or_else(|| "no radio for this".into())
}

/// The address of an item on the web: open.spotify.com/track/….
pub fn web_link(uri: &str) -> String {
    let parts: Vec<&str> = uri.split(':').collect();
    match parts.as_slice() {
        ["spotify", "user", _, "collection"] | [] | [""] => "https://open.spotify.com/collection/tracks".into(),
        ["spotify", kind, id] => format!("https://open.spotify.com/{kind}/{id}"),
        _ => "https://open.spotify.com".into(),
    }
}

/// The songs of a playlist, an album or the liked songs, up to `max`.
async fn tracks(session: &Session, context: &str, max: usize) -> Result<Vec<Entry>, String> {
    use librespot::core::SpotifyUri;
    use librespot::metadata::{Metadata, Track};
    use librespot::protocol::context_page::ContextPage;
    let c = session.spclient().get_context(context).await.map_err(|e| e.to_string())?;
    let mut uris: Vec<String> = Vec::new();
    for p in &c.pages {
        let mut page: Vec<String> = p.tracks.iter().map(|t| t.uri().to_string()).collect();
        // A page not sent yet: fetched from its address.
        if page.is_empty() && !p.page_url().is_empty() {
            if let Ok(b) = session.spclient().get_next_page(p.page_url()).await {
                if let Ok(pg) = protobuf_json_mapping::parse_from_str::<ContextPage>(&String::from_utf8_lossy(&b)) {
                    page = pg.tracks.iter().map(|t| t.uri().to_string()).collect();
                }
            }
        }
        uris.extend(page.into_iter().filter(|u| u.starts_with("spotify:track:")));
        if uris.len() >= max {
            break;
        }
    }
    uris.truncate(max);
    let asks = uris.iter().map(|u| async move {
        let id = SpotifyUri::from_uri(u).ok()?;
        let t = Track::get(session, &id).await.ok()?;
        Some(Entry { item: song(t), uri: u.clone() })
    });
    Ok(futures_util::future::join_all(asks).await.into_iter().flatten().collect())
}

/// The albums saved in the library, from Spotify's own collection.
async fn albums(session: &Session) -> Result<Vec<Entry>, String> {
    use librespot::core::SpotifyUri;
    use librespot::metadata::{Album, Metadata};
    let mut uris: Vec<String> = Vec::new();
    // The "collection" set has liked songs and saved albums together.
    let mut token = String::new();
    for _ in 0..10 {
        let body = pb::collection_request(&session.username(), "collection", &token, 500);
        let mut h = http::HeaderMap::new();
        let kind = http::HeaderValue::from_static("application/vnd.collection-v2.spotify.proto");
        h.insert(http::header::CONTENT_TYPE, kind.clone());
        h.insert(http::header::ACCEPT, kind);
        let b = session.spclient().request(&http::Method::POST, "/collection/v2/paging", Some(h), Some(&body)).await.map_err(|e| e.to_string())?;
        let (items, next) = pb::collection_response(&b);
        uris.extend(items.into_iter().filter(|u| u.starts_with("spotify:album:")));
        if next.is_empty() || uris.len() >= 200 {
            break;
        }
        token = next;
    }
    uris.truncate(200);
    let asks = uris.iter().map(|u| async move {
        let id = SpotifyUri::from_uri(u).ok()?;
        let a = Album::get(session, &id).await.ok()?;
        let sub = a.artists.iter().map(|x| x.name.clone()).collect::<Vec<_>>().join(", ");
        Some(Entry { item: Item { name: a.name, sub, cover: small_cover(&a.covers.0), uri: u.clone(), ..Default::default() }, uri: u.clone() })
    });
    Ok(futures_util::future::join_all(asks).await.into_iter().flatten().collect())
}

/// The cover nearest 300 px of a Web API object.
fn web_cover(v: &Value) -> String {
    v["images"].as_array().and_then(|i| i.iter().min_by_key(|i| (i["width"].as_i64().unwrap_or(300) - 300).abs())).and_then(|i| i["url"].as_str()).unwrap_or_default().to_string()
}

/// Seconds since 1970 of a time as the Web API writes it (2026-12-27T23:59:01.123Z).
fn unix(s: &str) -> i64 {
    let n = |a: usize, b: usize| s.get(a..b).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0);
    let (y, m, d) = (n(0, 4), n(5, 7), n(8, 10));
    if y == 0 {
        return 0;
    }
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * m + 2) / 5 + d - 1;
    let days = era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468;
    days * 86400 + n(11, 13) * 3600 + n(14, 16) * 60 + n(17, 19)
}

/// The songs played last, on any device, from the Web API: newest first, each once.
fn recent(http: &reqwest::blocking::Client, token: &str) -> Result<Vec<Item>, String> {
    let r = http.get("https://api.spotify.com/v1/me/player/recently-played?limit=50").bearer_auth(token).send().map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("recent: HTTP {}", r.status().as_u16()));
    }
    let text = r.text().map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let mut seen = std::collections::HashSet::new();
    Ok(v["items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|x| {
            let t = &x["track"];
            let uri = t["uri"].as_str()?.to_string();
            if !seen.insert(uri.clone()) {
                return None;
            }
            let artist = t["artists"].as_array().and_then(|a| a.first());
            let album = &t["album"];
            Some(Item {
                name: t["name"].as_str().unwrap_or_default().to_string(),
                sub: artist.and_then(|a| a["name"].as_str()).unwrap_or_default().to_string(),
                cover: web_cover(album),
                uri,
                artist: artist.and_then(|a| a["uri"].as_str()).unwrap_or_default().to_string(),
                album: album["uri"].as_str().unwrap_or_default().to_string(),
                ms: t["duration_ms"].as_u64().unwrap_or(0) as u32,
                at: unix(x["played_at"].as_str().unwrap_or_default()),
                context: x["context"]["uri"].as_str().unwrap_or_default().to_string(),
                // The album's name, for a shortcut to it.
                current: false,
            })
            .map(|mut i| {
                i.album = format!("{}\u{1f}{}", i.album, album["name"].as_str().unwrap_or_default());
                i
            })
        })
        .collect())
}

/// Artists, albums and playlists for words typed, from the Web API (songs come the other way).
fn find(http: &reqwest::blocking::Client, token: &str, q: &str) -> Result<crate::Found, String> {
    let url = format!("https://api.spotify.com/v1/search?q={}&type=artist,album,playlist&limit=8", enc(q));
    let r = http.get(url).bearer_auth(token).send().map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        let after = r.headers().get("retry-after").and_then(|v| v.to_str().ok()).unwrap_or("-").to_string();
        return Err(format!("search: HTTP {} retry-after {after} {}", r.status().as_u16(), r.text().unwrap_or_default().chars().take(200).collect::<String>()));
    }
    let v: Value = serde_json::from_str(&r.text().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    // A list may hold nulls where something was taken down.
    let each = |k: &str| v[k]["items"].as_array().cloned().unwrap_or_default().into_iter().filter(|x| x.is_object() && x["uri"].is_string());
    let item = |x: &Value, sub: String| Item {
        name: x["name"].as_str().unwrap_or_default().to_string(),
        sub,
        cover: web_cover(x),
        uri: x["uri"].as_str().unwrap_or_default().to_string(),
        ..Default::default()
    };
    let artists = each("artists").map(|x| item(&x, String::new())).collect();
    let albums = each("albums")
        .map(|x| {
            let by = x["artists"].as_array().and_then(|a| a.first()).and_then(|a| a["name"].as_str()).unwrap_or_default().to_string();
            item(&x, by)
        })
        .collect();
    let playlists = each("playlists")
        .map(|x| {
            let by = x["owner"]["display_name"].as_str().unwrap_or_default().to_string();
            item(&x, by)
        })
        .collect();
    Ok(crate::Found { artists, albums, playlists })
}

/// Adds a playlist to the account's list (the app's side bar), or takes it off: what Follow and
/// Remove from Your Library do in the app.
async fn follow(session: &Session, uri: &str, on: bool) -> Result<(), String> {
    use librespot::protocol::playlist4_external::{op, Add, Delta, Item as PItem, ItemAttributes, ListChanges, Op, Rem, SelectedListContent};
    use protobuf::Message;
    let b = session.spclient().get_rootlist(0, Some(1)).await.map_err(|e| e.to_string())?;
    let root = SelectedListContent::parse_from_bytes(&b).map_err(|e| e.to_string())?;
    let mut it = PItem::new();
    it.set_uri(uri.to_string());
    let mut o = Op::new();
    if on {
        let mut attr = ItemAttributes::new();
        attr.set_timestamp(SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64));
        it.attributes = protobuf::MessageField::some(attr);
        let mut add = Add::new();
        add.items.push(it);
        add.set_add_first(true);
        o.set_kind(op::Kind::ADD);
        o.add = protobuf::MessageField::some(add);
    } else {
        let mut rem = Rem::new();
        rem.items.push(it);
        rem.set_items_as_key(true);
        o.set_kind(op::Kind::REM);
        o.rem = protobuf::MessageField::some(rem);
    }
    let mut d = Delta::new();
    d.ops.push(o);
    let mut c = ListChanges::new();
    c.set_base_revision(root.revision().to_vec());
    c.deltas.push(d);
    let body = c.write_to_bytes().map_err(|e| e.to_string())?;
    let mut h = http::HeaderMap::new();
    h.insert(http::header::CONTENT_TYPE, http::HeaderValue::from_static("application/x-protobuf"));
    let user = session.username();
    session.spclient().request(&http::Method::POST, &format!("/playlist/v2/user/{user}/rootlist/changes"), Some(h), Some(&body)).await.map_err(|e| e.to_string())?;
    Ok(())
}

/// Songs, the way playlists are found (spotify:search:…), without the Web API.
async fn search(session: &Session, q: &str) -> Result<Vec<Entry>, String> {
    let words: Vec<String> = q.split_whitespace().map(enc).collect();
    tracks(session, &format!("spotify:search:{}", words.join("+")), 20).await
}

/// What the device thread shares with the control thread.
struct Shared {
    access: Arc<Mutex<String>>,
    control: Control,
    live: Live,
    again: Arc<AtomicBool>,
    tx: mpsc::Sender<Msg>,
}

/// The Spotify Connect device, on a thread of its own, connected again when the session drops.
#[allow(clippy::field_reassign_with_default)]
fn device(device_id: String, volume: u8, cache: PathBuf, sh: Shared) {
    let Shared { access, control, live, again, tx } = sh;
    let send = move |i: Inner| tx.send(Msg::In(i)).is_ok();
    let _ = std::thread::Builder::new().name("spotify-sound".into()).spawn(move || {
        let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(r) => r,
            Err(e) => {
                send(Inner::Problem(format!("tokio: {e}")));
                return;
            }
        };
        let mut attempt = 0u32;
        loop {
            log(&format!("device: connecting (attempt {attempt})"));
            let send2 = send.clone();
            let r: Result<(), String> = rt.block_on(async {
                let mut cfg = SessionConfig::default();
                cfg.device_id = device_id.clone();
                let c = Cache::new(Some(&cache), Some(&cache), None, None).ok();
                // From the second time on, the session uses what it kept itself.
                let cred = match c.as_ref().and_then(|c| c.credentials()) {
                    Some(c) if attempt == 0 => c,
                    _ => Credentials::with_access_token(access.lock().map(|a| a.clone()).unwrap_or_default()),
                };
                let session = Session::new(cfg, c);
                let mixer = mixer::find(None).ok_or("no mixer")?(MixerConfig::default()).map_err(|e| e.to_string())?;
                let player = Player::new(PlayerConfig { bitrate: Bitrate::Bitrate320, normalisation: true, ..Default::default() }, session.clone(), mixer.get_soft_volume(), || {
                    Box::new(Output::open(AudioFormat::default())) as Box<dyn Sink>
                });
                let mut events = player.get_player_event_channel();
                let conf = ConnectConfig { name: crate::device_name(), device_type: DeviceType::Computer, initial_volume: (volume as u32 * u16::MAX as u32 / 100) as u16, ..Default::default() };
                // Just after sleep the network may still be coming back: give up after 30 s.
                let (spirc, task) = tokio::time::timeout(Duration::from_secs(30), Spirc::new(conf, session.clone(), cred, player, mixer))
                    .await
                    .map_err(|_| "the connection took longer than 30 s".to_string())?
                    .map_err(|e| e.to_string())?;
                if let Ok(mut c) = control.lock() {
                    *c = Some(Arc::new(spirc));
                }
                log(&format!("device: connected as {}", session.username()));
                send2(Inner::User(session.username()));
                if let Ok(mut x) = live.lock() {
                    *x = Some((tokio::runtime::Handle::current(), session.clone()));
                }
                // What was heard goes to Spotify on a task of its own, so the events never wait for it.
                let (heard_tx, mut heard_rx) = tokio::sync::mpsc::unbounded_channel::<(Heard, End)>();
                let mut reporter = Reporter::new(session.clone());
                let pending = LOG_DIR.lock().ok().and_then(|d| d.clone()).map(|d| Arc::new(Pending::new(d)));
                let book = pending.clone();
                tokio::spawn(async move {
                    // First what a run before left: the song cut off when Smooth closed, and the plays
                    // the network did not let through.
                    let mut left = book.as_ref().map(|b| b.take()).unwrap_or_default().into_iter();
                    loop {
                        let (h, end) = match left.next() {
                            Some(x) => x,
                            None => match heard_rx.recv().await {
                                Some(x) => x,
                                None => break,
                            },
                        };
                        let uri = h.uri.to_uri().unwrap_or_default();
                        let keep = book.as_ref().map(|b| (b.clone(), Heard::copy(&h)));
                        match reporter.report(h, end).await {
                            Ok(done) if !done.is_empty() => log(&format!("listens: reported {done}")),
                            Ok(_) => {}
                            Err(e) if e.again => {
                                log(&format!("listens: {uri}: {e} (kept for later)"));
                                if let Some((b, h)) = keep {
                                    b.later(&h, end);
                                }
                            }
                            Err(e) => log(&format!("listens: {uri}: {e}")),
                        }
                    }
                });
                let s = send2.clone();
                let listen = async move {
                    use librespot::metadata::audio::UniqueFields;
                    use librespot::playback::player::PlayerEvent as E;
                    let mut heard: Option<Heard> = None;
                    let done = |h: Option<Heard>, end: End| {
                        if let Some(mut h) = h {
                            h.pause();
                            if let Some(p) = &pending {
                                p.now(None);
                            }
                            let _ = heard_tx.send((h, end));
                        }
                    };
                    // The song under way is written down only when it pauses or Smooth closes: nothing
                    // is written to the disk while it simply plays.
                    loop {
                        let Some(e) = events.recv().await else {
                            if let (Some(p), Some(h)) = (&pending, heard.as_ref().filter(|h| h.played() >= Duration::from_secs(1))) {
                                p.now(Some(h));
                            }
                            break;
                        };
                        match &e {
                            // Back to the start of the same song after a real listen (the "previous"
                            // button, or a repeat by hand) is a play of its own, as in the app.
                            E::Seeked { track_id, position_ms, .. } if *position_ms < 3000 && heard.as_ref().is_some_and(|h| &h.uri == track_id && h.played() >= Duration::from_secs(30)) => {
                                let was = heard.as_ref().is_some_and(|h| h.playing());
                                done(heard.take(), End::Cut);
                                let mut h = Heard::new(track_id.clone());
                                if was {
                                    h.play();
                                }
                                heard = Some(h);
                            }
                            E::Playing { track_id, .. } => {
                                if heard.as_ref().is_some_and(|h| &h.uri != track_id) {
                                    done(heard.take(), End::Cut);
                                }
                                heard.get_or_insert_with(|| Heard::new(track_id.clone())).play();
                            }
                            E::Paused { track_id, .. } => {
                                if let Some(h) = heard.as_mut().filter(|h| &h.uri == track_id) {
                                    h.pause();
                                    if let Some(p) = &pending {
                                        p.now(Some(h));
                                    }
                                }
                            }
                            E::EndOfTrack { track_id, .. } if heard.as_ref().is_some_and(|h| &h.uri == track_id) => done(heard.take(), End::Done),
                            E::Loading { track_id, .. } if heard.as_ref().is_some_and(|h| &h.uri != track_id) => done(heard.take(), End::Cut),
                            E::Stopped { .. } | E::SessionDisconnected { .. } => done(heard.take(), End::Cut),
                            _ => {}
                        }
                        let m = match e {
                            E::TrackChanged { audio_item: a } => {
                                let artist = match &a.unique_fields {
                                    UniqueFields::Track { artists, .. } => artists.iter().map(|x| x.name.clone()).collect::<Vec<_>>().join(", "),
                                    UniqueFields::Episode { show_name, .. } => show_name.clone(),
                                    UniqueFields::Local { artists, .. } => artists.clone().unwrap_or_default(),
                                };
                                let cover = a.covers.iter().max_by_key(|c| c.width).map(|c| c.url.clone()).unwrap_or_default();
                                Inner::Track { title: a.name.clone(), artist, duration_ms: a.duration_ms, cover, uri: a.uri.clone() }
                            }
                            E::Playing { position_ms, .. } | E::PositionCorrection { position_ms, .. } | E::Seeked { position_ms, .. } | E::PositionChanged { position_ms, .. } => {
                                Inner::Playing(position_ms)
                            }
                            E::Paused { position_ms, .. } => Inner::Paused(position_ms),
                            E::Stopped { .. } | E::SessionDisconnected { .. } => Inner::Stopped,
                            E::VolumeChanged { volume } => Inner::Volume(volume),
                            E::ShuffleChanged { shuffle } => Inner::Shuffle(shuffle),
                            E::RepeatChanged { context, track } => Inner::Repeat(context || track),
                            _ => continue,
                        };
                        if !s(m) {
                            if let (Some(p), Some(h)) = (&pending, heard.as_ref().filter(|h| h.played() >= Duration::from_secs(1))) {
                                p.now(Some(h));
                            }
                            break;
                        }
                    }
                };
                // The playlists: now and every ten minutes.
                let (s, s2) = (send2.clone(), session.clone());
                let lists = async move {
                    loop {
                        match playlists(&s2).await {
                            Ok(v) => {
                                let _ = s(Inner::Playlists(v));
                            }
                            Err(e) => log(&format!("playlists: {e}")),
                        }
                        tokio::time::sleep(Duration::from_secs(600)).await;
                    }
                };
                // The connection may drop silently (sleep, a shaky network) with the Spirc's task
                // still there, and commands then go nowhere. An invalid session, or the control
                // thread asking (a play with no answer), ends it all and the loop connects again.
                let (s3, again2) = (session.clone(), again.clone());
                let watch = async move {
                    loop {
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        if s3.is_invalid() {
                            log("watch: session invalid, connecting again");
                            break;
                        }
                        if again2.swap(false, Ordering::SeqCst) {
                            log("watch: asked to connect again");
                            break;
                        }
                    }
                };
                tokio::select! {
                    _ = task => log("device: the Spirc task ended"),
                    _ = listen => log("device: the player's events closed"),
                    _ = lists => {}
                    _ = watch => {}
                }
                Ok(())
            });
            if let Ok(mut c) = control.lock() {
                *c = None;
            }
            if let Ok(mut x) = live.lock() {
                *x = None;
            }
            send(Inner::Stopped);
            match r {
                Ok(()) => attempt = 0,
                Err(e) => {
                    attempt += 1;
                    log(&format!("device: failed: {e}"));
                    send(Inner::Problem(e));
                }
            }
            std::thread::sleep(Duration::from_secs(if attempt > 3 { 60 } else { 2 }));
        }
    });
}

/// Runs `f` on the device's tokio and answers with a list.
fn ask<F, Fut>(live: &Live, tx: &mpsc::Sender<Msg>, tab: Tab, f: F) -> bool
where
    F: FnOnce(Session) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<Vec<Entry>, String>> + Send + 'static,
{
    let Some((h, s)) = live.lock().ok().and_then(|x| x.clone()) else { return false };
    let t = tx.clone();
    h.spawn(async move {
        let m = match f(s).await {
            Ok(items) => Inner::List { tab, items },
            Err(e) => {
                log(&format!("list: {e}"));
                Inner::ListFailed { tab }
            }
        };
        let _ = t.send(Msg::In(m));
    });
    true
}

/// The small covers of a list, four at a time, sent on in batches as they come.
fn fetch_covers(urls: Vec<String>, http: &reqwest::blocking::Client, tx: &mpsc::Sender<Msg>) {
    let urls: Vec<String> = urls.into_iter().filter(|u| !u.is_empty()).collect();
    if urls.is_empty() {
        return;
    }
    let urls = Arc::new(urls);
    let next = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    for _ in 0..4 {
        let (tx, http, urls, next) = (tx.clone(), http.clone(), urls.clone(), next.clone());
        std::thread::spawn(move || {
            let mut got = vec![];
            loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= urls.len() {
                    break;
                }
                let get = || http.get(&urls[i]).send().ok()?.bytes().ok().map(|b| b.to_vec());
                // Twice: the CDN sometimes refuses when there are many in a row.
                if let Some(b) = get().or_else(|| {
                    std::thread::sleep(Duration::from_millis(300));
                    get()
                }) {
                    got.push((urls[i].clone(), b));
                }
                if got.len() >= 8 {
                    let _ = tx.send(Msg::In(Inner::Covers(std::mem::take(&mut got))));
                }
            }
            if !got.is_empty() {
                let _ = tx.send(Msg::In(Inner::Covers(got)));
            }
        });
    }
}

// ------------------------------------------------------------------ the main thread

/// Starts Spotify, which keeps its things in `dir`. `on` hears everything, from any thread.
pub fn start(dir: PathBuf, on: impl Fn(Event) + Send + 'static) -> Spotify {
    // librespot's player makes a runtime with a worker for every processor (12 here) that waits
    // nearly always. Two are plenty for one song at a time.
    if std::env::var_os("TOKIO_WORKER_THREADS").is_none() {
        std::env::set_var("TOKIO_WORKER_THREADS", "2");
    }
    let (tx, rx) = mpsc::channel::<Msg>();
    let me = Spotify(tx.clone());
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut d) = LOG_DIR.lock() {
        *d = Some(dir.clone());
    }
    let _ = std::thread::Builder::new().name("spotify".into()).stack_size(1024 * 1024).spawn(move || run(Paths { dir }, tx, rx, on));
    me
}

struct Run<F: Fn(Event)> {
    on: F,
    p: Paths,
    saved: Saved,
    api: Api,
    http: reqwest::blocking::Client,
    client_id: String,
    /// The Web API's token, from the person's own app.
    web: Option<Token>,
    /// The volume last asked for, and when: the device's late answers are not shown meanwhile.
    moved_volume: Option<(u8, Instant)>,
    /// The volume still to send to the device, and when the last one went.
    volume_due: Option<u8>,
    volume_sent: Instant,
    tx: mpsc::Sender<Msg>,
    control: Control,
    live: Live,
    access: Arc<Mutex<String>>,
    again: Arc<AtomicBool>,
    started: bool,
    track: Option<Playing>,
    /// The position, and when it was read: in between it moves by itself.
    position: (u32, Instant),
    user: String,
    /// What plays (playlist or album) and the song.
    context: String,
    song: String,
    playlists: Vec<Entry>,
    lists: [Vec<Entry>; 5],
    open: Option<Tab>,
    told: Option<Playing>,
    state: State,
}

impl<F: Fn(Event)> Run<F> {
    fn state(&mut self, s: State) {
        if self.state != s {
            self.state = s.clone();
            (self.on)(Event::State(s));
        }
    }
    fn spirc(&self) -> Result<Arc<Spirc>, String> {
        self.control.lock().ok().and_then(|c| c.clone()).ok_or_else(|| "the device is still connecting".to_string())
    }
    fn liked(&self) -> String {
        format!("spotify:user:{}:collection", self.user)
    }
    /// A list for the shell, with what plays marked; its covers follow.
    fn show(&self, tab: Tab, note: Note) {
        let entries = &self.lists[tab.index()];
        let now = if matches!(tab, Tab::Queue | Tab::Search | Tab::Home) { &self.song } else { &self.context };
        let items = entries.iter().map(|e| Item { current: !now.is_empty() && (e.uri == *now || e.uri.is_empty() && *now == self.liked()), ..e.item.clone() }).collect::<Vec<_>>();
        let note = if note == Note::None && items.is_empty() { Note::Empty } else { note };
        (self.on)(Event::List { tab, items, note });
        fetch_covers(entries.iter().map(|e| e.item.cover.clone()).collect(), &self.http, &self.tx);
    }
    fn tell(&mut self) {
        let now = self.track.as_ref().map(|t| {
            let moved = if t.playing { self.position.1.elapsed().as_millis() as u64 } else { 0 };
            Playing { position_ms: (self.position.0 as u64 + moved).min(t.duration_ms), ..t.clone() }
        });
        // The position moves by itself: only news is told.
        let same = match (&now, &self.told) {
            (Some(a), Some(b)) => Playing { position_ms: 0, ..a.clone() } == Playing { position_ms: 0, ..b.clone() } && a.position_ms.abs_diff(b.position_ms) < 1500,
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.told = now.clone();
            (self.on)(Event::Playing(now));
        }
    }
    fn connect(&mut self) {
        if self.saved.refresh_token.is_empty() || self.started {
            return;
        }
        match self.api.access(&mut self.saved, &self.p) {
            Ok(a) => {
                if let Ok(mut x) = self.access.lock() {
                    *x = a;
                }
                let sh = Shared { access: self.access.clone(), control: self.control.clone(), live: self.live.clone(), again: self.again.clone(), tx: self.tx.clone() };
                device(self.saved.device_id.clone(), self.saved.volume.max(1), self.p.cache(), sh);
                self.started = true;
                self.state(State::Connecting);
            }
            Err(e) => {
                log(&format!("token: {e}"));
                self.state(State::Out);
                (self.on)(Event::Problem("The login expired; log in again".into()));
            }
        }
    }
    /// A token for the Web API: from the person's own app when there is one, which has a
    /// quota of its own; otherwise the shared one.
    fn web_access(&mut self) -> Result<String, String> {
        if self.saved.web_id.is_empty() || self.saved.web_refresh.is_empty() {
            return self.api.access(&mut self.saved, &self.p);
        }
        if let Some(t) = &self.web {
            if t.expires > SystemTime::now() + Duration::from_secs(60) {
                return Ok(t.access.clone());
            }
        }
        match ask_token(&self.http, &[("grant_type", "refresh_token"), ("refresh_token", &self.saved.web_refresh), ("client_id", &self.saved.web_id)]) {
            Ok((t, new)) => {
                if let Some(r) = new {
                    self.saved.web_refresh = r;
                    self.p.save(&self.saved);
                }
                let a = t.access.clone();
                self.web = Some(t);
                Ok(a)
            }
            Err(e) => {
                log(&format!("web token: {e}"));
                self.api.access(&mut self.saved, &self.p)
            }
        }
    }
    /// The permission for the person's own app, in the browser.
    fn web_login(&mut self) -> Result<(), String> {
        if self.saved.web_id.is_empty() || self.saved.refresh_token.is_empty() {
            return Ok(());
        }
        let id = self.saved.web_id.clone();
        let (t, refresh) = login(&self.http, &id)?;
        self.saved.web_refresh = refresh;
        self.saved.web_scope = SCOPES.to_string();
        self.p.save(&self.saved);
        self.web = Some(t);
        log("web: own app logged in");
        Ok(())
    }
    /// What was played last, read in the background.
    fn fetch_recent(&mut self) -> Result<(), String> {
        let token = self.web_access().unwrap_or_default();
        let (http, tx) = (self.http.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let m = match recent(&http, &token) {
                Ok(v) => Inner::Recent(v),
                Err(e) => {
                    log(&e);
                    Inner::Recent(vec![])
                }
            };
            let _ = tx.send(Msg::In(m));
        });
        Ok(())
    }
    /// The volume waiting to go to the device, if it is time.
    fn send_volume(&mut self) {
        let Some(v) = self.volume_due else { return };
        if self.volume_sent.elapsed() < Duration::from_millis(250) {
            return;
        }
        if let Ok(x) = self.spirc() {
            let _ = x.set_volume((v.min(100) as u32 * u16::MAX as u32 / 100) as u16);
        }
        self.volume_due = None;
        self.volume_sent = Instant::now();
    }
    fn fresh_token(&mut self) {
        if let Ok(a) = self.api.access(&mut self.saved, &self.p) {
            if let Ok(mut x) = self.access.lock() {
                *x = a;
            }
        }
    }
    fn inner(&mut self, m: Inner) -> bool {
        match m {
            Inner::Track { title, artist, duration_ms, cover, uri } => {
                // Kept as played: newest first, each song once.
                if !uri.is_empty() {
                    let at = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
                    let mut v = self.p.played();
                    v.retain(|p| p.uri != uri);
                    v.insert(0, Played { name: title.clone(), by: artist.clone(), cover: cover.clone(), uri: uri.clone(), context: self.context.clone(), ms: duration_ms, at });
                    v.truncate(50);
                    self.p.keep_played(&v);
                }
                self.song = uri;
                let keep = self.track.as_ref().map(|t| (t.volume, t.shuffle, t.repeat)).unwrap_or((self.saved.volume, false, false));
                self.track = Some(Playing { title, artist, cover, duration_ms: duration_ms as u64, volume: keep.0, shuffle: keep.1, repeat: keep.2, ..Default::default() });
                self.position = (0, Instant::now());
                if self.open == Some(Tab::Queue) {
                    self.show(Tab::Queue, Note::None);
                }
                return true;
            }
            Inner::Playing(p) => {
                self.position = (p, Instant::now());
                if let Some(t) = &mut self.track {
                    t.playing = true;
                }
                return true;
            }
            Inner::Paused(p) => {
                self.position = (p, Instant::now());
                if let Some(t) = &mut self.track {
                    t.playing = false;
                }
            }
            Inner::Stopped => self.track = None,
            Inner::Volume(v) => {
                let v = ((v as u32 * 100 + u16::MAX as u32 / 2) / u16::MAX as u32) as u8;
                // While the slider moves, the device answers each step late: the old ones must not pull it back.
                if let Some((want, at)) = self.moved_volume {
                    if at.elapsed() < Duration::from_secs(6) && v != want {
                        return false;
                    }
                }
                if let Some(t) = &mut self.track {
                    t.volume = v;
                }
                if v > 0 && v != self.saved.volume {
                    self.saved.volume = v;
                    self.p.save(&self.saved);
                }
            }
            Inner::Shuffle(b) => {
                if let Some(t) = &mut self.track {
                    t.shuffle = b;
                }
            }
            Inner::Repeat(b) => {
                if let Some(t) = &mut self.track {
                    t.repeat = b;
                }
            }
            Inner::User(u) => {
                self.user = u;
                self.state(State::Ready);
                // The first tab is ready before it is opened.
                let _ = self.fetch_recent();
            }
            Inner::Playlists(v) => {
                let mut all = vec![Entry { item: Item { name: "Liked Songs".into(), ..Default::default() }, uri: String::new() }];
                all.extend(v);
                let first = self.playlists.is_empty();
                self.playlists = all;
                // The shortcuts name playlists: now they can.
                if first {
                    let _ = self.fetch_recent();
                }
                // No history kept here yet: the songs told to Spotify before make the first one.
                let file = self.p.dir.join("spotify-recent.json");
                if first && !file.exists() {
                    let mut heard: Vec<(String, i64)> = vec![];
                    for name in ["spotify.log.old", "spotify.log"] {
                        let text = std::fs::read_to_string(self.p.dir.join(name)).unwrap_or_default();
                        for l in text.lines() {
                            let mut w = l.split(' ');
                            let (Some(at), Some("listens:"), Some("reported"), Some(uri)) = (w.next(), w.next(), w.next(), w.next()) else { continue };
                            let uri = uri.trim_end_matches(':').to_string();
                            heard.retain(|h| h.0 != uri);
                            heard.push((uri, at.parse().unwrap_or(0)));
                        }
                    }
                    heard.reverse();
                    heard.truncate(50);
                    if let (false, Some((h, s))) = (heard.is_empty(), self.live.lock().ok().and_then(|x| x.clone())) {
                        let t = self.tx.clone();
                        h.spawn(async move {
                            let v = seed(&s, heard).await;
                            let _ = t.send(Msg::In(Inner::Seed(v)));
                        });
                    }
                }
                if self.open == Some(Tab::Playlists) {
                    self.lists[Tab::Playlists.index()] = self.playlists.clone();
                    self.show(Tab::Playlists, Note::None);
                }
            }
            Inner::Seed(mut v) => {
                v.sort_by_key(|p| std::cmp::Reverse(p.at));
                let mut have = self.p.played();
                have.extend(v);
                self.p.keep_played(&have);
                let _ = self.fetch_recent();
            }
            Inner::Recent(mut songs) => {
                // Spotify's history and what was played here, together.
                for p in self.p.played() {
                    let album = String::new();
                    songs.push(Item { name: p.name, sub: p.by, cover: p.cover, uri: p.uri, ms: p.ms, at: p.at, context: p.context, album, ..Default::default() });
                }
                songs.sort_by_key(|s| std::cmp::Reverse(s.at));
                let mut seen = std::collections::HashSet::new();
                songs.retain(|s| seen.insert(s.uri.clone()));
                // Shortcuts: where the last songs were played, each once; then the playlists, to fill six.
                let mut cuts: Vec<Item> = vec![];
                let mut add = |it: Item| {
                    if cuts.len() < 6 && !cuts.iter().any(|c| c.uri == it.uri) {
                        cuts.push(it);
                    }
                };
                for s in &songs {
                    let (album, album_name) = s.album.split_once('\u{1f}').unwrap_or((&s.album, ""));
                    let ctx = if s.context.is_empty() { album } else { &s.context };
                    if ctx.ends_with(":collection") {
                        if let Some(e) = self.playlists.first() {
                            add(e.item.clone());
                        }
                    } else if let Some(e) = self.playlists.iter().find(|e| e.uri == ctx) {
                        add(Item { uri: e.uri.clone(), ..e.item.clone() });
                    } else if ctx.starts_with("spotify:album:") && ctx == album {
                        add(Item { name: album_name.to_string(), sub: s.sub.clone(), cover: s.cover.clone(), uri: album.to_string(), ..Default::default() });
                    }
                }
                for e in self.playlists.clone() {
                    add(Item { uri: e.uri.clone(), ..e.item });
                }
                let covers = cuts.iter().map(|c| c.cover.clone()).collect();
                (self.on)(Event::Shortcuts(cuts));
                fetch_covers(covers, &self.http, &self.tx);
                self.lists[Tab::Home.index()] = songs
                    .into_iter()
                    .take(30)
                    .map(|mut s| {
                        s.album = s.album.split_once('\u{1f}').map_or(s.album.clone(), |(a, _)| a.to_string());
                        Entry { uri: s.uri.clone(), item: s }
                    })
                    .collect();
                self.show(Tab::Home, Note::None);
            }
            Inner::List { tab, items } => {
                self.lists[tab.index()] = items;
                self.show(tab, Note::None);
            }
            Inner::ListFailed { tab } => {
                if self.lists[tab.index()].is_empty() {
                    (self.on)(Event::List { tab, items: vec![], note: Note::Failed });
                }
            }
            Inner::Page(mut p) => {
                for s in &mut p.songs {
                    s.current = !self.song.is_empty() && s.uri == self.song;
                }
                let covers = std::iter::once(&p.cover).chain(p.songs.iter().chain(&p.albums).chain(&p.singles).map(|i| &i.cover)).cloned().collect();
                (self.on)(Event::Page(p));
                fetch_covers(covers, &self.http, &self.tx);
            }
            Inner::PageFailed(uri) => (self.on)(Event::Page(Page { uri, note: Note::Failed, ..Default::default() })),
            Inner::Covers(c) => (self.on)(Event::Covers(c)),
            Inner::Found(f) => (self.on)(Event::Found(f)),
            Inner::Problem(e) => (self.on)(Event::Problem(e)),
        }
        false
    }
    /// `Ok(true)`: something should start playing, and the player should say so.
    fn cmd(&mut self, c: Cmd) -> Result<bool, String> {
        let opts = || LoadRequestOptions { start_playing: true, ..Default::default() };
        match c {
            Cmd::LogIn => {
                self.state(State::LoggingIn);
                match login(&self.http, &self.client_id) {
                    Ok((t, refresh)) => {
                        self.saved.refresh_token = refresh;
                        self.p.save(&self.saved);
                        self.api.token = Some(t);
                        // The session's old credentials go.
                        let _ = std::fs::remove_file(self.p.cache().join("credentials.json"));
                        if self.started {
                            self.again.store(true, Ordering::SeqCst);
                        }
                        self.connect();
                        if !self.saved.web_id.is_empty() {
                            self.web_login()?;
                        }
                    }
                    Err(e) => {
                        self.state(if self.saved.refresh_token.is_empty() { State::Out } else { State::Connecting });
                        return Err(e);
                    }
                }
            }
            Cmd::LogOut => {
                if let Ok(x) = self.spirc() {
                    let _ = x.shutdown();
                }
                self.saved.refresh_token.clear();
                self.saved.web_refresh.clear();
                self.web = None;
                self.p.save(&self.saved);
                let _ = std::fs::remove_file(self.p.cache().join("credentials.json"));
                self.api.token = None;
                self.track = None;
                self.state(State::Out);
            }
            Cmd::PlayPause | Cmd::Play | Cmd::Pause => {
                let x = self.spirc()?;
                let playing = self.track.as_ref().is_some_and(|t| t.playing);
                if self.track.is_none() {
                    // Nothing here: bring what plays elsewhere.
                    x.transfer(None).map_err(|e| e.to_string())?;
                    return Ok(true);
                }
                match (c, playing) {
                    (Cmd::Play, true) | (Cmd::Pause, false) => {}
                    (_, false) => {
                        x.play().map_err(|e| e.to_string())?;
                        return Ok(true);
                    }
                    _ => x.pause().map_err(|e| e.to_string())?,
                }
            }
            Cmd::Prev => self.spirc()?.prev().map_err(|e| e.to_string())?,
            Cmd::Next => self.spirc()?.next().map_err(|e| e.to_string())?,
            Cmd::Volume(v) => {
                // A slider sends many steps; the device takes each one slowly and they pile up.
                // Only the last one goes, at most a few times a second.
                self.moved_volume = Some((v, Instant::now()));
                self.volume_due = Some(v);
                if let Some(t) = &mut self.track {
                    t.volume = v;
                }
                self.send_volume();
            }
            Cmd::Shuffle(b) => self.spirc()?.shuffle(b).map_err(|e| e.to_string())?,
            Cmd::Repeat(b) => self.spirc()?.repeat(b).map_err(|e| e.to_string())?,
            Cmd::Seek(ms) => {
                self.spirc()?.set_position_ms(ms).map_err(|e| e.to_string())?;
                // At once, before the player says so.
                self.position = (ms, Instant::now());
            }
            Cmd::Bring => self.spirc()?.transfer(None).map_err(|e| e.to_string())?,
            Cmd::List(tab) => {
                self.open = Some(tab);
                match tab {
                    Tab::Queue if self.context.is_empty() => (self.on)(Event::List { tab, items: vec![], note: Note::PickFirst }),
                    Tab::Queue => {
                        // What there was, and the rest when it comes.
                        self.show(tab, if self.lists[0].is_empty() { Note::Loading } else { Note::None });
                        let ctx = self.context.clone();
                        ask(&self.live, &self.tx, tab, move |s| async move { tracks(&s, &ctx, 100).await });
                    }
                    Tab::Playlists => {
                        self.lists[tab.index()] = self.playlists.clone();
                        self.show(tab, if self.playlists.is_empty() { Note::Loading } else { Note::None });
                        // Read again: one saved on the phone just now shows up.
                        if let Some((h, s)) = self.live.lock().ok().and_then(|x| x.clone()) {
                            let t = self.tx.clone();
                            h.spawn(async move {
                                if let Ok(v) = playlists(&s).await {
                                    let _ = t.send(Msg::In(Inner::Playlists(v)));
                                }
                            });
                        }
                    }
                    Tab::Albums => {
                        self.show(tab, if self.lists[tab.index()].is_empty() { Note::Loading } else { Note::None });
                        ask(&self.live, &self.tx, tab, |s| async move { albums(&s).await });
                    }
                    Tab::Search => self.show(tab, if self.lists[tab.index()].is_empty() { Note::Type } else { Note::None }),
                    Tab::Home => {
                        self.show(tab, if self.lists[tab.index()].is_empty() { Note::Loading } else { Note::None });
                        // The own app was allowed less before: it is asked once more, in the browser.
                        if !self.saved.web_id.is_empty() && !self.saved.web_refresh.is_empty() && self.saved.web_scope != SCOPES {
                            self.saved.web_refresh.clear();
                            self.web = None;
                            self.web_login()?;
                        }
                        self.fetch_recent()?;
                    }
                }
            }
            Cmd::Pick(tab, i) => {
                let x = self.spirc()?;
                let e = self.lists[tab.index()].get(i).cloned().ok_or("that item is gone")?;
                x.activate().map_err(|e| e.to_string())?;
                let r = match tab {
                    // A song of what plays: from there on, in the same playlist.
                    Tab::Queue if !self.context.is_empty() => x.load(LoadRequest::from_context_uri(
                        self.context.clone(),
                        LoadRequestOptions { start_playing: true, playing_track: Some(librespot::connect::PlayingTrack::Uri(e.uri.clone())), ..Default::default() },
                    )),
                    Tab::Playlists | Tab::Albums => {
                        self.context = if e.uri.is_empty() { self.liked() } else { e.uri.clone() };
                        self.lists[0].clear();
                        x.load(LoadRequest::from_context_uri(self.context.clone(), opts()))
                    }
                    _ => {
                        self.context.clear();
                        x.load(LoadRequest::from_tracks(vec![e.uri.clone()], opts()))
                    }
                };
                r.map_err(|e| e.to_string())?;
                return Ok(true);
            }
            Cmd::Open(uri) => {
                let uri = if uri.is_empty() { self.liked() } else { uri };
                let liked = uri == self.liked();
                let mut known = self.playlists.iter().find(|e| e.uri == uri || e.uri.is_empty() && liked).map(|e| e.item.clone()).unwrap_or_default();
                if known.name.is_empty() {
                    known = self.lists.iter().flatten().find(|e| e.uri == uri).map(|e| e.item.clone()).unwrap_or_default();
                }
                let kind = if uri.starts_with("spotify:album:") {
                    Kind::Album
                } else if uri.starts_with("spotify:artist:") {
                    Kind::Artist
                } else {
                    Kind::Playlist
                };
                (self.on)(Event::Page(Page { kind, uri: uri.clone(), name: known.name.clone(), cover: known.cover.clone(), note: Note::Loading, ..Default::default() }));
                let (h, s) = self.live.lock().ok().and_then(|x| x.clone()).ok_or("the device is still connecting")?;
                let t = self.tx.clone();
                h.spawn(async move {
                    let m = match page(&s, uri.clone(), known).await {
                        Ok(p) => Inner::Page(p),
                        Err(e) => {
                            log(&format!("page {uri}: {e}"));
                            Inner::PageFailed(uri)
                        }
                    };
                    let _ = t.send(Msg::In(m));
                });
            }
            Cmd::PlayIn { context, track, shuffle } => {
                use librespot::connect::{LoadContextOptions, Options, PlayingTrack};
                // Nothing named: the liked songs, whose address the shell does not know.
                let context = if context.is_empty() && track.is_empty() { self.liked() } else { context };
                // A song of what plays (the queue on the left): in the same playlist.
                let context = if context.is_empty() && self.lists[0].iter().any(|e| e.uri == track) { self.context.clone() } else { context };
                let x = self.spirc()?;
                x.activate().map_err(|e| e.to_string())?;
                let options = LoadRequestOptions {
                    start_playing: true,
                    playing_track: (!track.is_empty()).then(|| PlayingTrack::Uri(track.clone())),
                    context_options: shuffle.then_some(LoadContextOptions::Options(Options { shuffle: true, repeat: false, repeat_track: false })),
                    ..Default::default()
                };
                let r = if context.is_empty() {
                    self.context.clear();
                    x.load(LoadRequest::from_tracks(vec![track], options))
                } else {
                    self.context = context.clone();
                    self.lists[0].clear();
                    x.load(LoadRequest::from_context_uri(context, options))
                };
                r.map_err(|e| e.to_string())?;
                return Ok(true);
            }
            Cmd::Queue(uri) => {
                // The device's own queue: librespot has no way in, the Web API does.
                let token = self.web_access()?;
                let url = format!("https://api.spotify.com/v1/me/player/queue?uri={}&device_id={}", enc(&uri), self.saved.device_id);
                let r = self.http.post(url).bearer_auth(token).header("content-length", "0").send().map_err(|e| e.to_string())?;
                if !r.status().is_success() {
                    return Err(format!("could not add to the queue (HTTP {})", r.status().as_u16()));
                }
                // The queue tab is read again.
                if self.open == Some(Tab::Queue) {
                    return self.cmd(Cmd::List(Tab::Queue));
                }
            }
            Cmd::Radio(seed) => {
                let (h, s) = self.live.lock().ok().and_then(|x| x.clone()).ok_or("the device is still connecting")?;
                let t = self.tx.clone();
                h.spawn(async move {
                    let m = match radio(&s, &seed).await {
                        Ok(context) => Msg::Cmd(Cmd::PlayIn { context, track: String::new(), shuffle: false }),
                        Err(e) => Msg::In(Inner::Problem(format!("No radio for this: {e}"))),
                    };
                    let _ = t.send(m);
                });
            }
            Cmd::Follow { uri, follow: on } => {
                let (h, s) = self.live.lock().ok().and_then(|x| x.clone()).ok_or("the device is still connecting")?;
                let t = self.tx.clone();
                h.spawn(async move {
                    let m = match follow(&s, &uri, on).await {
                        // The list of playlists, read again.
                        Ok(()) => Msg::Cmd(Cmd::List(Tab::Playlists)),
                        Err(e) => {
                            log(&format!("follow: {e}"));
                            Msg::In(Inner::Problem(if on { "Could not follow the playlist".into() } else { "Could not unfollow the playlist".into() }))
                        }
                    };
                    let _ = t.send(m);
                });
            }
            Cmd::WebId { id, login } => {
                let id = id.trim().to_string();
                if id != self.saved.web_id {
                    self.saved.web_id = id;
                    self.saved.web_refresh.clear();
                    self.web = None;
                    self.p.save(&self.saved);
                }
                if login && self.saved.web_refresh.is_empty() {
                    self.web_login()?;
                }
            }
            Cmd::Search(q) => {
                let q = q.trim().to_string();
                if q.is_empty() {
                    return Ok(false);
                }
                self.open = Some(Tab::Search);
                (self.on)(Event::List { tab: Tab::Search, items: vec![], note: Note::Loading });
                (self.on)(Event::Found(crate::Found::default()));
                // The rest of what it finds, beside the songs.
                if let Ok(token) = self.web_access() {
                    let (http, tx, words) = (self.http.clone(), self.tx.clone(), q.clone());
                    std::thread::spawn(move || match find(&http, &token, &words) {
                        Ok(f) => {
                            let covers = f.artists.iter().chain(&f.albums).chain(&f.playlists).map(|i| i.cover.clone()).collect();
                            let _ = tx.send(Msg::In(Inner::Found(f)));
                            fetch_covers(covers, &http, &tx);
                        }
                        Err(e) => log(&e),
                    });
                }
                if !ask(&self.live, &self.tx, Tab::Search, move |s| async move { search(&s, &q).await }) {
                    return Err("the device is still connecting".into());
                }
            }
        }
        Ok(false)
    }
}

fn run(p: Paths, tx: mpsc::Sender<Msg>, rx: mpsc::Receiver<Msg>, on: impl Fn(Event)) {
    take_xiby(&p);
    let mut saved = p.load();
    if saved.device_id.is_empty() {
        saved.device_id = format!("{:040x}", SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(7));
        saved.volume = saved.volume.max(50);
        p.save(&saved);
    }
    let client_id = SessionConfig::default().client_id;
    let http = reqwest::blocking::Client::builder().timeout(Duration::from_secs(15)).build().unwrap_or_default();
    let api = Api { http: http.clone(), client_id: client_id.clone(), token: None };
    let mut r = Run {
        on,
        p,
        saved,
        api,
        http,
        client_id,
        web: None,
        moved_volume: None,
        volume_due: None,
        volume_sent: Instant::now(),
        tx,
        control: Arc::new(Mutex::new(None)),
        live: Arc::new(Mutex::new(None)),
        access: Arc::new(Mutex::new(String::new())),
        again: Arc::new(AtomicBool::new(false)),
        started: false,
        track: None,
        position: (0, Instant::now()),
        user: String::new(),
        context: String::new(),
        song: String::new(),
        playlists: vec![],
        lists: Default::default(),
        open: None,
        told: None,
        state: State::Connecting,
    };
    if r.saved.refresh_token.is_empty() {
        r.state(State::Out);
    }
    // A play waiting for the player to answer: (when, what, already the second try).
    let mut waiting: Option<(Instant, Cmd, bool)> = None;
    // To be tried again once connected again.
    let mut retry: Option<(Instant, Cmd)> = None;
    let mut clock = SystemTime::now();
    let mut token_at = SystemTime::now();
    loop {
        r.connect();
        // Back from sleep: the connection to Spotify does not survive it.
        let now = SystemTime::now();
        let slept = now.duration_since(clock).unwrap_or_default() > Duration::from_secs(60);
        clock = now;
        if r.started && (slept || now.duration_since(token_at).unwrap_or_default() > Duration::from_secs(40 * 60)) {
            r.fresh_token();
            token_at = now;
        }
        if r.started && slept {
            log("the computer stood still (sleep?), connecting again");
            r.again.store(true, Ordering::SeqCst);
        }
        r.tell();
        // A play with no answer in 8 s: the connection dropped without a word. Again, once.
        if let Some((at, c, second)) = &waiting {
            if at.elapsed() > Duration::from_secs(8) {
                log(&format!("no answer to a play in 8 s (second try: {second})"));
                if *second {
                    (r.on)(Event::Problem("Spotify did not answer; try again".into()));
                } else {
                    retry = Some((Instant::now() + Duration::from_secs(60), c.clone()));
                    r.again.store(true, Ordering::SeqCst);
                }
                waiting = None;
            }
        }
        r.send_volume();
        let wait = if r.volume_due.is_some() {
            Duration::from_millis(100)
        } else if waiting.is_some() || retry.is_some() {
            Duration::from_millis(500)
        } else {
            Duration::from_secs(20)
        };
        let (c, second) = match rx.recv_timeout(wait) {
            Ok(Msg::In(m)) => {
                let user = matches!(m, Inner::User(_));
                if r.inner(m) {
                    waiting = None;
                }
                // Connected again: what was lost is tried again, a moment later.
                if let (true, Some((_, c))) = (user, retry.take()) {
                    std::thread::sleep(Duration::from_secs(2));
                    (c, true)
                } else {
                    continue;
                }
            }
            Ok(Msg::Cmd(c)) => (c, false),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if retry.as_ref().is_some_and(|(until, _)| Instant::now() > *until) {
                    retry = None;
                }
                continue;
            }
            Err(_) => break,
        };
        match r.cmd(c.clone()) {
            Ok(true) => waiting = Some((Instant::now(), c, second)),
            Ok(false) => {}
            // The device refused (its channel closed): connect again and try once more.
            Err(_) if r.started && !second && matches!(c, Cmd::Pick(..) | Cmd::PlayPause | Cmd::Play) => {
                retry = Some((Instant::now() + Duration::from_secs(60), c));
                r.again.store(true, Ordering::SeqCst);
            }
            Err(e) => (r.on)(Event::Problem(e)),
        }
    }
}
