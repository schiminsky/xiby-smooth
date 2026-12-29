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
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

const VERSION: &str = "1.2.96.518";
const VERSION_CODE: i64 = 129_600_518;
const CORE_VERSION: i64 = 6_005_400_000_002_005;
const SDK: &str = "0.9.4-rl-essopt-loginsend-onlinesend-bcdsend-heartbeat300.0s/30.0s-modern-payload125kB-batch100";
const EVENTS: &str = "https://spclient.wg.spotify.com/gabo-receiver-service/v3/events/";
/// The account's play history, which Recently played shows on every device.
const HISTORY: &str = "https://spclient.wg.spotify.com/herodotus/spotify.resumption.v1.ResumePointRevisionService/CreateResumePointRevision";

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
    /// Each kind of event counts on its own, from 1.
    sequences: std::collections::HashMap<&'static str, i64>,
    clock: Instant,
}
impl Reporter {
    pub fn new(session: Session) -> Reporter {
        let mut sequence_id = [0; 20];
        sequence_id.copy_from_slice(&random(20));
        let mut app_session = [0; 16];
        app_session.copy_from_slice(&random(16));
        Reporter { session, app_session, sequence_id, sequences: Default::default(), clock: Instant::now() }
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
        let duration = files.2;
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
        let (start, stop) = (millis(heard.started), millis(ended));
        let done = end == End::Done;
        let reason_end = if done { "trackdone" } else { "endplay" };
        // Played from here without a context: the song is its own, as the app writes it.
        let (context, source) = (uri.as_str(), if matches!(heard.uri, SpotifyUri::Episode { .. }) { "episode" } else { "track" });
        // One play is one id in every event about it, as in the app.
        let (playback_id, stream_id) = (random(16), random(16));
        let session_id = self.session.session_id();

        let mut m = Vec::new();
        bytes(&mut m, 1, &playback_id); // playback_id
        bytes(&mut m, 2, &[0; 16]); // parent_playback_id
        bytes(&mut m, 4, &file); // media_id
        text(&mut m, 5, "audio"); // media_type
        text(&mut m, 9, source); // source_start
        text(&mut m, 10, "clickrow"); // reason_start
        text(&mut m, 11, source); // source_end
        text(&mut m, 12, reason_end); // reason_end
        int(&mut m, 13, start); // playback_start_time
        int(&mut m, 14, ms); // ms_played
        int(&mut m, 15, ms); // ms_played_nominal
        text(&mut m, 22, format); // audio_format
        text(&mut m, 23, context); // play_context
        text(&mut m, 24, &uri); // content_uri
        text(&mut m, 28, "context"); // provider
        text(&mut m, 32, "none"); // streaming_rule
        int(&mut m, 21, 0); // shuffle
        int(&mut m, 39, 1); // is_assumed_premium
        bytes(&mut m, 53, &stream_id); // stream_id
        int(&mut m, 54, 0); // repeating track
        int(&mut m, 55, 0); // repeating context
        int(&mut m, 56, stop); // end_timestamp
        text(&mut m, 59, &session_id); // player_session_id
        text(&mut m, 64, ""); // jam_session_id
        text(&mut m, 3, ""); // video_session_id
        for f in [16, 17, 19, 40, 46, 50, 51, 67] {
            int(&mut m, f, 0); // overlapping, video, fullscreen, external, narration, trimmed, nominal overlapping
        }
        text(&mut m, 25, ""); // displayed_content_uri
        for f in [20, 26, 27] {
            int(&mut m, f, 0); // live, downloaded, incognito
        }
        text(&mut m, 29, "unknown"); // referrer
        int(&mut m, 37, CORE_VERSION); // core_version
        text(&mut m, 38, "full"); // core_bundle
        int(&mut m, 42, 0); // offline at start
        int(&mut m, 43, 0); // social listening
        text(&mut m, 44, "local"); // connect_controller_device_id_v2
        text(&mut m, 45, "boombox"); // playback_stack
        bytes(&mut m, 63, hex(&audio_id).as_bytes()); // audio_id
        text(&mut m, 69, "boombox"); // playback_stacks
        text(&mut m, 71, "context-player"); // orchestration_stack
        text(&mut m, 78, "librespot"); // controlling_device_brand
        text(&mut m, 79, "librespot"); // controlling_device_model
        text(&mut m, 80, "computer"); // controlling_device_type

        // The audio session around it: opened when the song started, closed when it ended.
        const NO_POSITION: i64 = -1; // u64::MAX on the wire, "no value" as the app writes it
        let open = message(|v| {
            text(v, 1, "open");
            bytes(v, 4, &playback_id);
            int(v, 7, 0);
            int(v, 8, 0);
            int(v, 9, 1);
            for f in [10, 11, 13] {
                int(v, f, NO_POSITION);
            }
        });
        let close = message(|v| {
            text(v, 1, "close");
            bytes(v, 4, &playback_id);
            text(v, 5, reason_end);
            text(v, 6, source);
        });
        // A song heard whole, without stops, is one segment from start to end.
        let whole = done && duration > 0 && (ms - duration).abs() <= 3000;
        let segment = message(|v| {
            bytes(v, 1, &playback_id);
            int(v, 2, 0);
            int(v, 3, ms);
            int(v, 4, ms);
            text(v, 5, "clickrow");
            text(v, 6, reason_end);
            double(v, 7, 1.0);
            int(v, 8, start);
            int(v, 9, stop);
            text(v, 13, "audio");
            text(v, 15, &uri);
            int(v, 18, 1);
            text(v, 19, "context");
            bytes(v, 22, &stream_id);
            text(v, 25, context);
            int(v, 33, ms);
            int(v, 34, ms);
            text(v, 56, format);
            text(v, 58, "none");
            text(v, 62, source);
            text(v, 63, source);
            int(v, 73, start);
        });

        let device = self.session.device_id().to_string();
        let client = unhex(&self.session.client_id()).ok_or(Failed::never("client id"))?;
        // The installation is this computer's Connect device, the same between runs.
        let installation: Vec<u8> = unhex(&device).unwrap_or_default().into_iter().take(16).collect();
        let clock_started = self.clock;
        let app_session = self.app_session;
        let sequence_id = self.sequence_id;
        let sequences = &mut self.sequences;
        let mut envelope = |name: &'static str, data: &[u8], at: i64| -> Vec<u8> {
            let n = sequences.entry(name).or_insert(0);
            *n += 1;
            // An event of the past (the opening of the song): its clock goes back as far.
            let ago = (millis(SystemTime::now()) - at).max(0);
            let fragments: Vec<(&str, Vec<u8>)> = vec![
                ("message", data.to_vec()),
                ("context_client_id", message(|v| bytes(v, 1, &client))),
                ("context_installation_id", message(|v| bytes(v, 1, &installation))),
                (
                    "context_application_desktop",
                    message(|v| {
                        text(v, 1, VERSION);
                        int(v, 2, VERSION_CODE);
                        bytes(v, 3, &app_session);
                    }),
                ),
                (
                    "context_device_desktop",
                    message(|v| {
                        text(v, 1, librespot::core::config::OS);
                        text(v, 4, &device);
                    }),
                ),
                ("context_time", message(|v| int(v, 1, at))),
                (
                    "context_monotonic_clock",
                    message(|v| {
                        int(v, 1, 1);
                        int(v, 2, (clock_started.elapsed().as_millis() as i64 - ago).max(0));
                    }),
                ),
                (
                    "context_sdk",
                    message(|v| {
                        text(v, 1, SDK);
                        text(v, 2, "cpp");
                    }),
                ),
                ("context_client_context_id", Vec::new()),
            ];
            let mut e = Vec::new();
            text(&mut e, 2, name);
            for (name, data) in &fragments {
                bytes(
                    &mut e,
                    3,
                    &message(|v| {
                        text(v, 1, name);
                        bytes(v, 2, data);
                    }),
                );
            }
            bytes(&mut e, 4, &sequence_id);
            int(&mut e, 5, *n);
            e
        };
        let mut events = vec![envelope("AudioSessionEvent", &open, start)];
        if whole {
            events.push(envelope("RawCoreStreamSegment", &segment, stop));
        }
        events.push(envelope("AudioSessionEvent", &close, stop));
        events.push(envelope("RawCoreStream", &m, stop));
        let request = message(|v| events.iter().for_each(|e| bytes(v, 1, e)));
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
        // Recently played, on every device: the play history of the account, as the app writes it.
        // Not for a skip of a few seconds: from 30 s, or to the end.
        if ms >= 30_000 || done {
            let snapshot = message(|v| text(v, 6, &uri));
            let time = message(|v| {
                int(v, 1, start.div_euclid(1000));
                int(v, 2, start.rem_euclid(1000) * 1_000_000);
            });
            let revision = message(|v| {
                bytes(v, 2, &snapshot);
                bytes(v, 3, &time);
            });
            let history = message(|v| {
                text(v, 2, "spotify:list:play-history:v1");
                bytes(v, 4, &revision);
            });
            if let Err(e) = self.post(HISTORY, &history, false).await {
                return Ok(format!("{uri}: {} s (history: {e})", played.as_secs()));
            }
        }
        Ok(format!("{uri}: {} s", played.as_secs()))
    }

    async fn send(&self, body: &[u8]) -> Result<(), Failed> {
        let answer = self.post(EVENTS, body, true).await?;
        // PublishEventsResponse { 1 repeated EventError { 1 index, 2 transient, 3 reason } }
        if let Some(e) = field(&answer, 1) {
            let again = varint_field(&e, 2) == Some(1);
            return Err(Failed { why: format!("refused (reason {})", varint_field(&e, 3).unwrap_or(0)), again });
        }
        Ok(())
    }

    /// One protobuf to Spotify's own servers, with the session's tokens; the answer when it worked.
    async fn post(&self, url: &str, body: &[u8], gzip: bool) -> Result<Vec<u8>, Failed> {
        let token = self.session.login5().auth_token().await.map_err(|e| Failed::now(format!("token: {e}")))?;
        let mut req = reqwest::Client::new()
            .post(url)
            .header("authorization", format!("{} {}", token.token_type, token.access_token))
            .header("content-type", "application/x-protobuf")
            .header("app-platform", "Win32")
            .header("spotify-app-version", VERSION_CODE.to_string())
            .timeout(Duration::from_secs(30))
            .body(body.to_vec());
        if gzip {
            req = req.header("content-encoding", "gzip");
        }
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
        Ok(answer.to_vec())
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
async fn files_of(session: &Session, uri: &SpotifyUri) -> Result<(AudioFiles, Vec<SpotifyUri>, i64), String> {
    match uri {
        SpotifyUri::Episode { .. } => Episode::get(session, uri).await.map(|e| (e.audio, vec![], e.duration as i64)).map_err(|e| format!("episode: {e}")),
        _ => Track::get(session, uri).await.map(|t| (t.files, t.alternatives.0, t.duration as i64)).map_err(|e| format!("track: {e}")),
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
fn double(v: &mut Vec<u8>, field: u64, x: f64) {
    varint(v, field << 3 | 1);
    v.extend_from_slice(&x.to_le_bytes());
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
