//! Tells Spotify what was heard here, so it counts in the account's history, its stats and its
//! year in review, as the official app does. librespot plays without ever saying so
//! (librespot-org/librespot#913).
//!
//! The way is the one found in librespot-org/librespot#1759: one `RawCoreStream` event per song,
//! to the event service (gabo), with the fields of the desktop app 1.2.96.518. The event service
//! takes other values too, but then the play never reaches the history.
//!
//! The protobufs are written by hand, like the collection's in `pb`: librespot builds none of them.
use librespot::core::{session::Session, SpotifyUri};
use librespot::metadata::{audio::AudioFileFormat, audio::AudioFiles, Episode, Metadata, Track};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

const VERSION: &str = "1.2.96.518";
const VERSION_CODE: i64 = 129_600_518;
const CORE_VERSION: i64 = 6_005_400_000_002_005;
const SDK: &str = "0.9.4-rl-essopt-loginsend-onlinesend-bcdsend-heartbeat300.0s/30.0s-modern-payload125kB-batch100";
const EVENTS: &str = "https://spclient.wg.spotify.com/gabo-receiver-service/v3/events/";

/// Why a song stopped being heard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum End {
    /// It played to the end.
    Done,
    /// Something else came, or it stopped.
    Cut,
}

/// One song as it was heard: time counts only while it plays, not paused.
pub struct Heard {
    pub uri: SpotifyUri,
    started: SystemTime,
    played: Duration,
    since: Option<Instant>,
    /// Known for a song that a run before this one left behind.
    ended: Option<SystemTime>,
}
impl Heard {
    pub fn new(uri: SpotifyUri) -> Heard {
        Heard { uri, started: SystemTime::now(), played: Duration::ZERO, since: None, ended: None }
    }
    /// The same play, frozen: kept to be sent again if this attempt fails.
    pub fn copy(h: &Heard) -> Heard {
        Heard { uri: h.uri.clone(), started: h.started, played: h.played(), since: None, ended: Some(h.ended.unwrap_or_else(SystemTime::now)) }
    }
    pub fn playing(&self) -> bool {
        self.since.is_some()
    }
    fn line(&self, end: End) -> Line {
        let played = self.played();
        Line {
            uri: self.uri.to_uri().unwrap_or_default(),
            started: millis(self.started),
            played: played.as_millis() as u64,
            ended: self.ended.map_or_else(|| millis(SystemTime::now()), millis),
            done: end == End::Done,
        }
    }
    fn from_line(l: &Line) -> Option<(Heard, End)> {
        let at = |ms: i64| SystemTime::UNIX_EPOCH + Duration::from_millis(ms.max(0) as u64);
        let h = Heard { uri: SpotifyUri::from_uri(&l.uri).ok()?, started: at(l.started), played: Duration::from_millis(l.played), since: None, ended: Some(at(l.ended)) };
        Some((h, if l.done { End::Done } else { End::Cut }))
    }
    pub fn play(&mut self) {
        self.since.get_or_insert_with(Instant::now);
    }
    pub fn pause(&mut self) {
        if let Some(t) = self.since.take() {
            self.played += t.elapsed();
        }
    }
    pub fn played(&self) -> Duration {
        self.played + self.since.map_or(Duration::ZERO, |t| t.elapsed())
    }
}

/// Who is reporting: the same for every song of one connection, as in the app.
pub struct Reporter {
    session: Session,
    app_session: [u8; 16],
    sequence_id: [u8; 20],
    sequence: i64,
    clock: Instant,
}
impl Reporter {
    pub fn new(session: Session) -> Reporter {
        let mut sequence_id = [0; 20];
        sequence_id.copy_from_slice(&random(20));
        let mut app_session = [0; 16];
        app_session.copy_from_slice(&random(16));
        Reporter { session, app_session, sequence_id, sequence: 0, clock: Instant::now() }
    }

    /// Sends one song. Under a second is not worth it; Spotify itself counts a play from 30 s.
    pub async fn report(&mut self, heard: Heard, end: End) -> Result<String, Failed> {
        let played = heard.played();
        if played < Duration::from_secs(1) || !matches!(heard.uri, SpotifyUri::Track { .. } | SpotifyUri::Episode { .. }) {
            return Ok(String::new());
        }
        let ended = heard.ended.unwrap_or_else(SystemTime::now);
        // The file that was played (the device asks for 320 kbps) and the song's audio identity. A song
        // may have no files of its own and play from another release of it, as librespot does.
        let mut source = heard.uri.clone();
        let mut files = files_of(&self.session, &heard.uri).await.map_err(Failed::now)?;
        if file_of(&files.0).is_none() {
            for alt in files.1.clone() {
                if let Ok(f) = files_of(&self.session, &alt).await {
                    if file_of(&f.0).is_some() {
                        (files, source) = (f, alt);
                        break;
                    }
                }
            }
        }
        let (file, format) = file_of(&files.0).ok_or(Failed::never("no audio file"))?;
        let mut audio_id = None;
        for uri in [&heard.uri, &source] {
            let kind = librespot::protocol::extension_kind::ExtensionKind::AUDIO_FILES;
            if let Ok(files) = self.session.spclient().get_metadata(kind, uri).await {
                audio_id = field(&files, 4).filter(|a| !a.is_empty());
                if audio_id.is_some() {
                    break;
                }
            }
        }
        let audio_id = audio_id.ok_or(Failed::never("no audio id"))?;

        let uri = heard.uri.to_uri().map_err(Failed::never)?;
        let ms = played.as_millis().min(i32::MAX as u128) as i64;
        let mut m = Vec::new();
        bytes(&mut m, 1, &random(16)); // playback_id
        bytes(&mut m, 2, &[0; 16]); // parent_playback_id
        bytes(&mut m, 53, &random(16)); // stream_id
        bytes(&mut m, 4, &file); // media_id
        bytes(&mut m, 63, hex(&audio_id).as_bytes()); // audio_id
        text(&mut m, 5, "audio"); // media_type
        text(&mut m, 3, ""); // video_session_id
        text(&mut m, 24, &uri); // content_uri
        text(&mut m, 23, &uri); // play_context
        text(&mut m, 25, ""); // displayed_content_uri
        text(&mut m, 22, format); // audio_format
        int(&mut m, 13, millis(heard.started)); // playback_start_time
        int(&mut m, 56, millis(ended)); // end_timestamp
        int(&mut m, 14, ms); // ms_played
        int(&mut m, 15, ms); // ms_played_nominal
        for f in [16, 17, 19, 40, 67, 46, 50, 51] {
            int(&mut m, f, 0); // overlapping, video, fullscreen, external, nominal overlapping, narration, trimmed
        }
        text(&mut m, 10, "playbtn"); // reason_start
        text(&mut m, 12, if end == End::Done { "trackdone" } else { "endplay" }); // reason_end
        text(&mut m, 9, "librespot"); // source_start
        text(&mut m, 11, "librespot"); // source_end
        text(&mut m, 29, "unknown"); // referrer
        text(&mut m, 28, "context"); // provider
        text(&mut m, 32, "none"); // streaming_rule
        for f in [20, 26, 27, 42, 43] {
            int(&mut m, f, 0); // live, downloaded, incognito, offline at start, social listening
        }
        int(&mut m, 39, 1); // is_assumed_premium
        text(&mut m, 44, "local"); // connect_controller_device_id_v2
        int(&mut m, 37, CORE_VERSION); // core_version
        text(&mut m, 38, "full"); // core_bundle
        text(&mut m, 45, "boombox"); // playback_stack
        text(&mut m, 69, "boombox"); // playback_stacks
        text(&mut m, 71, "context-player"); // orchestration_stack
        text(&mut m, 78, "librespot"); // controlling_device_brand
        text(&mut m, 79, "librespot"); // controlling_device_model
        text(&mut m, 80, "computer"); // controlling_device_type
        text(&mut m, 59, &hex(&self.app_session)); // player_session_id

        let device = self.session.device_id().to_string();
        let client = unhex(&self.session.client_id()).ok_or(Failed::never("client id"))?;
        let mut fragments = vec![("message", m)];
        fragments.push(("context_client_id", message(|v| bytes(v, 1, &client))));
        fragments.push(("context_installation_id", message(|v| bytes(v, 1, &Sha1::digest(device.as_bytes())[..16]))));
        fragments.push((
            "context_application_desktop",
            message(|v| {
                text(v, 1, VERSION);
                int(v, 2, VERSION_CODE);
                bytes(v, 3, &self.app_session);
            }),
        ));
        fragments.push((
            "context_device_desktop",
            message(|v| {
                text(v, 1, librespot::core::config::OS);
                text(v, 2, "librespot");
                text(v, 3, "librespot");
                text(v, 4, &device);
                text(v, 5, &librespot::core::config::os_version());
            }),
        ));
        fragments.push(("context_time", message(|v| int(v, 1, millis(ended)))));
        let clock = self.clock.elapsed().as_millis() as i64;
        fragments.push((
            "context_monotonic_clock",
            message(|v| {
                int(v, 1, 1);
                int(v, 2, clock);
            }),
        ));
        fragments.push((
            "context_sdk",
            message(|v| {
                text(v, 1, SDK);
                text(v, 2, "cpp");
            }),
        ));
        fragments.push(("context_client_context_id", Vec::new()));

        self.sequence += 1;
        let mut envelope = Vec::new();
        text(&mut envelope, 2, "RawCoreStream");
        for (name, data) in &fragments {
            let f = message(|v| {
                text(v, 1, name);
                bytes(v, 2, data);
            });
            bytes(&mut envelope, 3, &f);
        }
        bytes(&mut envelope, 4, &self.sequence_id);
        int(&mut envelope, 5, self.sequence);
        let request = message(|v| bytes(v, 1, &envelope));
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(&request).map_err(Failed::never)?;
        let body = gz.finish().map_err(Failed::never)?;

        // A network that fails is tried again, with the same event: never a second play.
        let mut wait = Duration::from_secs(5);
        for attempt in 1.. {
            match self.send(&body).await {
                Err(e) if e.again && attempt < 3 => {
                    tokio::time::sleep(wait).await;
                    wait *= 6;
                }
                Err(e) => return Err(e),
                Ok(()) => break,
            }
        }
        Ok(format!("{uri}: {} s", played.as_secs()))
    }

    async fn send(&self, body: &[u8]) -> Result<(), Failed> {
        let token = self.session.login5().auth_token().await.map_err(|e| Failed::now(format!("token: {e}")))?;
        let mut req = reqwest::Client::new()
            .post(EVENTS)
            .header("authorization", format!("{} {}", token.token_type, token.access_token))
            .header("content-type", "application/x-protobuf")
            .header("content-encoding", "gzip")
            .header("app-platform", "Win32")
            .header("spotify-app-version", VERSION_CODE.to_string())
            .timeout(Duration::from_secs(30))
            .body(body.to_vec());
        if let Ok(t) = self.session.spclient().client_token().await {
            req = req.header("client-token", t);
        }
        let res = req.send().await.map_err(|e| Failed::now(format!("send: {e}")))?;
        let status = res.status();
        let answer = res.bytes().await.map_err(|e| Failed::now(e.to_string()))?;
        if !status.is_success() {
            let again = status.is_server_error() || status.as_u16() == 429 || status.as_u16() == 401;
            return Err(Failed { why: format!("HTTP {status}"), again });
        }
        // PublishEventsResponse { 1 repeated EventError { 1 index, 2 transient, 3 reason } }
        if let Some(e) = field(&answer, 1) {
            let again = varint_field(&e, 2) == Some(1);
            return Err(Failed { why: format!("refused (reason {})", varint_field(&e, 3).unwrap_or(0)), again });
        }
        Ok(())
    }
}

/// Why a play was not sent, and whether trying later may work.
#[derive(Debug)]
pub struct Failed {
    pub why: String,
    pub again: bool,
}
impl Failed {
    fn now(e: impl std::fmt::Display) -> Failed {
        Failed { why: e.to_string(), again: true }
    }
    fn never(e: impl std::fmt::Display) -> Failed {
        Failed { why: e.to_string(), again: false }
    }
}
impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}

/// A song's files and the other releases it can play from; a podcast episode has no others.
async fn files_of(session: &Session, uri: &SpotifyUri) -> Result<(AudioFiles, Vec<SpotifyUri>), String> {
    match uri {
        SpotifyUri::Episode { .. } => Episode::get(session, uri).await.map(|e| (e.audio, vec![])).map_err(|e| format!("episode: {e}")),
        _ => Track::get(session, uri).await.map(|t| (t.files, t.alternatives.0)).map_err(|e| format!("track: {e}")),
    }
}

/// A play kept on disk: the one under way when Smooth closes (or the computer sleeps), and the ones
/// the network did not let through. They are sent the next time the device connects.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Line {
    uri: String,
    started: i64,
    ended: i64,
    played: u64,
    done: bool,
}
#[derive(Serialize, Deserialize, Default)]
struct Book {
    now: Option<Line>,
    queue: Vec<Line>,
}
pub struct Pending(PathBuf);
impl Pending {
    pub fn new(dir: PathBuf) -> Pending {
        Pending(dir.join("spotify-ouvindo.json"))
    }
    fn read(&self) -> Book {
        std::fs::read_to_string(&self.0).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }
    fn write(&self, b: &Book) {
        if b.now.is_none() && b.queue.is_empty() {
            let _ = std::fs::remove_file(&self.0);
        } else if let Ok(t) = serde_json::to_string(b) {
            let _ = std::fs::write(&self.0, t);
        }
    }
    /// The song under way, or none.
    pub fn now(&self, h: Option<&Heard>) {
        let mut b = self.read();
        b.now = h.filter(|h| h.played() >= Duration::from_secs(1)).map(|h| h.line(End::Cut));
        self.write(&b);
    }
    /// A finished play to send later. A few hundred at most: an offline week of music.
    pub fn later(&self, h: &Heard, end: End) {
        let mut b = self.read();
        b.queue.push(h.line(end));
        let n = b.queue.len();
        b.queue.drain(..n.saturating_sub(500));
        self.write(&b);
    }
    /// Everything left behind, taken off the disk.
    pub fn take(&self) -> Vec<(Heard, End)> {
        let b = self.read();
        self.write(&Book::default());
        b.queue.iter().chain(b.now.iter()).filter_map(Heard::from_line).collect()
    }
}

/// The file the player would have taken: Vorbis first, then MP3, best quality first.
fn file_of(files: &AudioFiles) -> Option<([u8; 20], &'static str)> {
    [
        (AudioFileFormat::OGG_VORBIS_320, "Vorbis 320 kbps"),
        (AudioFileFormat::OGG_VORBIS_160, "Vorbis 160 kbps"),
        (AudioFileFormat::OGG_VORBIS_96, "Vorbis 96 kbps"),
        (AudioFileFormat::MP3_320, "MP3 320 kbps"),
        (AudioFileFormat::MP3_256, "MP3 256 kbps"),
        (AudioFileFormat::MP3_160, "MP3 160 kbps"),
        (AudioFileFormat::MP3_96, "MP3 96 kbps"),
    ]
    .into_iter()
    .find_map(|(f, name)| files.get(&f).map(|id| (id.0, name)))
}

fn millis(t: SystemTime) -> i64 {
    t.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}
fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
fn unhex(s: &str) -> Option<Vec<u8>> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}
/// Not for secrets: ids that only need to differ.
fn random(n: usize) -> Vec<u8> {
    use std::hash::{BuildHasher, Hasher};
    let mut out = Vec::with_capacity(n + 8);
    while out.len() < n {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
        h.write_usize(out.len());
        out.extend_from_slice(&h.finish().to_le_bytes());
    }
    out.truncate(n);
    out
}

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
fn bytes(v: &mut Vec<u8>, field: u64, b: &[u8]) {
    varint(v, field << 3 | 2);
    varint(v, b.len() as u64);
    v.extend_from_slice(b);
}
fn text(v: &mut Vec<u8>, field: u64, s: &str) {
    bytes(v, field, s.as_bytes());
}
fn int(v: &mut Vec<u8>, field: u64, n: i64) {
    varint(v, field << 3);
    varint(v, n as u64);
}
fn message(f: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut v = Vec::new();
    f(&mut v);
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
/// Walks a message's fields: (number, wire type, varint value, bytes).
fn fields(b: &[u8]) -> impl Iterator<Item = (u64, u64, u64, &[u8])> {
    let mut i = 0;
    std::iter::from_fn(move || {
        let key = read_varint(b, &mut i)?;
        let (num, wt) = (key >> 3, key & 7);
        match wt {
            0 => Some((num, wt, read_varint(b, &mut i)?, &b[0..0])),
            1 => {
                i += 8;
                (i <= b.len()).then(|| (num, wt, 0, &b[0..0]))
            }
            2 => {
                let len = read_varint(b, &mut i)? as usize;
                let s = b.get(i..i + len)?;
                i += len;
                Some((num, wt, 0, s))
            }
            5 => {
                i += 4;
                (i <= b.len()).then(|| (num, wt, 0, &b[0..0]))
            }
            _ => None,
        }
    })
}
/// The first length-delimited field with this number.
fn field(b: &[u8], n: u64) -> Option<Vec<u8>> {
    fields(b).find(|f| f.0 == n && f.1 == 2).map(|f| f.3.to_vec())
}
fn varint_field(b: &[u8], n: u64) -> Option<u64> {
    fields(b).find(|f| f.0 == n && f.1 == 0).map(|f| f.2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_reads_back() {
        let mut v = Vec::new();
        text(&mut v, 2, "RawCoreStream");
        int(&mut v, 5, 300);
        bytes(&mut v, 4, &[1, 2, 3]);
        assert_eq!(field(&v, 2).unwrap(), b"RawCoreStream");
        assert_eq!(varint_field(&v, 5), Some(300));
        assert_eq!(field(&v, 4).unwrap(), vec![1, 2, 3]);
        assert_eq!(field(&v, 9), None);
    }

    #[test]
    fn a_refusal_is_seen() {
        // PublishEventsResponse.error[0] = { index 0, reason 2 }
        let answer = [0x0a, 0x02, 0x18, 0x02];
        assert_eq!(varint_field(&field(&answer, 1).unwrap(), 3), Some(2));
        assert!(field(&[], 1).is_none());
    }

    #[test]
    fn paused_time_does_not_count() {
        let mut h = Heard::new(SpotifyUri::from_uri("spotify:track:72AZ3V52rs9NfgMNhALxln").unwrap());
        h.play();
        std::thread::sleep(Duration::from_millis(30));
        h.pause();
        let once = h.played();
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(h.played(), once);
    }

    #[test]
    fn what_is_left_comes_back_once() {
        let dir = std::env::temp_dir().join(format!("smooth-listens-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = Pending::new(dir.clone());
        let uri = SpotifyUri::from_uri("spotify:track:72AZ3V52rs9NfgMNhALxln").unwrap();
        let mut h = Heard::new(uri.clone());
        h.played = Duration::from_secs(95);
        p.later(&h, End::Done);
        p.now(Some(&h));
        let back = p.take();
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].0.played(), Duration::from_secs(95));
        assert_eq!(back[0].1, End::Done);
        assert_eq!(back[1].1, End::Cut);
        assert!(p.take().is_empty());
        // Too short to count: nothing is kept.
        p.now(Some(&Heard::new(uri)));
        assert!(p.take().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn hex_both_ways() {
        assert_eq!(hex(&[0xab, 0x01]), "ab01");
        assert_eq!(unhex("ab01"), Some(vec![0xab, 0x01]));
    }
}
