//! Spotify inside Smooth. On the left what plays (with its keys, volume and what comes next); on the
//! right the library: covers of the playlists and albums, a page for each (playlist, album, artist),
//! and the search. A right click on any song or cover opens its menu.
use crate::state::*;
use crate::ui::Kind as Kind_;
use crate::ui::*;
use smooth_core::date::countdown;
use smooth_core::i18n::tr;
use smooth_core::{rect, Rect};
use smooth_spotify::{Cmd, Item, Kind, Note, Page, State as Sp, Tab};

const W: f32 = 820.0;
const H: f32 = 620.0;
const PAD: f32 = 16.0;
const LEFT: f32 = 220.0;
const ROW: f32 = 46.0;
const COLS: f32 = 4.0;
const GAP: f32 = 12.0;
const BAND: f32 = 128.0;
const TITLE: f32 = 32.0;
const TABS: [Tab; 4] = [Tab::Home, Tab::Playlists, Tab::Albums, Tab::Search];
/// The shortcuts of the first tab: three in a row.
const CUT: f32 = 52.0;

pub fn size(ctx: Ctx) -> (f32, f32) {
    (W.min(ctx.w - 24.0), H.min(ctx.h - 24.0))
}

fn tab_name(t: Tab) -> &'static str {
    match t {
        Tab::Playlists => tr("Playlists"),
        Tab::Albums => tr("Albums"),
        Tab::Queue => tr("Playing"),
        Tab::Search => tr("Search"),
        Tab::Home => tr("For you"),
    }
}

fn note(n: Note) -> (&'static str, &'static str) {
    match n {
        Note::Loading => (tr("Loading…"), ""),
        Note::PickFirst => (tr("Nothing chosen yet"), tr("Pick a playlist or an album to see its songs here")),
        Note::Type => (tr("Search for songs"), tr("Type and press Enter")),
        Note::Failed => (tr("Could not load this"), tr("Try again in a moment")),
        Note::Empty | Note::None => (tr("Nothing here"), ""),
    }
}

fn name(it: &Item) -> String {
    if it.name == "Liked Songs" {
        tr("Liked Songs").to_string()
    } else {
        it.name.clone()
    }
}

/// How large covers are kept, in pixels.
pub const COVER: u32 = 192;

/// A cover of the library, or its place while it comes.
fn cover(ui: &Ui, url: &str, r: Rect, radius: f32) {
    let key = format!("spotify:{url}");
    let known = ui.st.icons.borrow().get(&key).cloned();
    let b = match known {
        Some(b) => b,
        // Let go when the library last closed: made again from what came.
        None => {
            let b = ui
                .st
                .spotify
                .saved
                .contains(url)
                .then(|| std::fs::read(cover_file(url)).ok())
                .flatten()
                .and_then(|raw| smooth_platform::image::decode(&raw, COVER).ok())
                .map(|p| smooth_compose::Bitmap::new(p.w, p.h, p.bgra));
            ui.st.icons.borrow_mut().insert(key, b.clone());
            b
        }
    };
    match b {
        Some(b) => ui.p.image(&b, r, radius, 1.0),
        None => {
            ui.p.fill(r, radius, ui.c.track);
            ui.p.icon(g::HEADPHONES, r, (r.h / 4.0).clamp(11.0, 26.0), ui.c.faint);
        }
    }
}

pub fn draw(ui: &mut Ui) {
    let (st, c) = (ui.st, ui.c);
    let sp = &st.spotify;
    let mut a = ui.p.area().inset(PAD, PAD);
    let mut head = a.cut_top(30.0);
    ui.icon_button(head.cut_right(32.0).center(30.0, 30.0), g::CLOSE, tr("Close"), Act::Close);
    ui.p.icon(g::HEADPHONES, head.cut_left(22.0), 15.0, c.accent);
    head.cut_left(8.0);
    ui.text("Spotify", head, 16.0, 600, c.text);
    a.cut_top(12.0);
    match sp.state {
        Some(Sp::Ready) => {}
        Some(Sp::Connecting) => return ui.empty(a, g::HEADPHONES, tr("Connecting to Spotify…"), ""),
        Some(Sp::LoggingIn) => return ui.empty(a, g::HEADPHONES, tr("Log in in the browser"), tr("It opened by itself; or open 127.0.0.1:8898")),
        _ => {
            ui.empty(rect(a.x, a.y, a.w, a.h - 50.0), g::HEADPHONES, tr("Not logged in to Spotify"), tr("Needs Spotify Premium"));
            ui.button(rect(a.cx() - 80.0, a.bottom() - 44.0, 160.0, 34.0), None, tr("Log in"), Kind_::Primary, Act::Spotify(Cmd::LogIn));
            return;
        }
    }
    let left = a.cut_left(LEFT);
    a.cut_left(PAD);
    ui.p.fill(rect(a.x - PAD / 2.0 - 0.5, a.y, 1.0, a.h), 0.0, c.track);
    a.cut_left(PAD / 2.0);
    now(ui, left);
    right(ui, a);
}

/// What plays: its cover, keys, volume, and the songs that follow it.
fn now(ui: &mut Ui, r: Rect) {
    let (st, c) = (ui.st, ui.c);
    let Some(p) = &st.spotify.playing else {
        ui.empty(rect(r.x, r.y, r.w, r.h - 50.0), g::HEADPHONES, tr("Nothing playing"), tr("Pick something on the right"));
        ui.button(rect(r.cx() - 80.0, r.bottom() - 44.0, 160.0, 34.0), Some(g::PLAY), tr("Play here"), Kind_::Normal, Act::Spotify(Cmd::Bring));
        return;
    };
    let mut a = r;
    let side = a.w.min(a.h * 0.42);
    let pic = a.cut_top(side);
    // The picture already made for the pill: the first player's, or the one beside it, whichever
    // is Spotify. A video playing at the same time must not lend its picture.
    let t = st.track.as_ref();
    let mine = if t.is_some_and(|t| st.ours(&t.title)) {
        st.cover.as_ref().map(|k| (k.1.clone(), k.2))
    } else if t.and_then(|t| t.beside.as_ref()).is_some_and(|b| st.ours(&b.title)) {
        st.beside_cover.as_ref().map(|k| (k.1.clone(), k.2))
    } else {
        None
    };
    let tint = mine.as_ref().and_then(|k| k.1).unwrap_or(c.accent);
    match &mine {
        Some(k) => ui.p.image(&k.0, pic, 12.0, 1.0),
        None => cover(ui, &p.cover, pic, 12.0),
    }
    a.cut_top(10.0);
    ui.text(&p.title, a.cut_top(21.0), 14.5, 600, c.text);
    ui.text(&p.artist, a.cut_top(18.0), 12.5, 400, c.dim);
    a.cut_top(6.0);
    // Where in the song: drag it.
    let line = a.cut_top(14.0);
    let bar = rect(line.x, line.cy() - 2.0, line.w, 4.0);
    let v = if p.duration_ms > 0 { (p.position_ms as f32 / p.duration_ms as f32).clamp(0.0, 1.0) } else { 0.0 };
    ui.p.fill(bar, 2.0, c.track);
    ui.p.fill(rect(bar.x, bar.y, (bar.w * v).max(4.0), 4.0), 2.0, tint);
    ui.p.circle(bar.x + bar.w * v, bar.cy(), 5.0, tint.mix(c.text, 0.3));
    let s = ui.spot(line, tr("Position"), 0.0, Act::Slide(Slide::SpotifySeek));
    s.role = Role::Slider;
    s.glow = None;
    s.value = v;
    let mut times = a.cut_top(16.0);
    ui.text(&countdown((p.position_ms / 1000) as i64), times.cut_left(60.0), 11.5, 400, c.dim);
    ui.right(&countdown((p.duration_ms / 1000) as i64), times.cut_right(60.0), 11.5, 400, c.dim);
    a.cut_top(4.0);
    // Shuffle, back, play, next, repeat: in one row.
    let keys = a.cut_top(36.0);
    let step = keys.w / 5.0;
    let at = |i: f32, w: f32| rect(keys.x + step * i + (step - w) / 2.0, keys.cy() - w / 2.0, w, w);
    let lit = |on: bool| if on { c.accent } else { c.dim };
    ui.p.icon(g::SHUFFLE, at(0.0, 30.0), 13.0, lit(p.shuffle));
    ui.spot(at(0.0, 30.0), tr("Shuffle"), 15.0, Act::Spotify(Cmd::Shuffle(!p.shuffle)));
    ui.icon_button(at(1.0, 32.0), g::PREV, tr("Previous"), Act::Spotify(Cmd::Prev));
    let k = at(2.0, 34.0);
    ui.p.circle(k.cx(), k.cy(), 17.0, c.text);
    let ink = if c.dark { smooth_core::color::rgb(0x111114) } else { smooth_core::color::Color::WHITE };
    ui.p.icon(if p.playing { g::PAUSE } else { g::PLAY }, k, 14.0, ink);
    ui.spot(k, if p.playing { tr("Pause") } else { tr("Play") }, 17.0, Act::Spotify(Cmd::PlayPause));
    ui.icon_button(at(3.0, 32.0), g::NEXT, tr("Next"), Act::Spotify(Cmd::Next));
    ui.p.icon(g::REPEAT, at(4.0, 30.0), 13.0, lit(p.repeat));
    ui.spot(at(4.0, 30.0), tr("Repeat"), 15.0, Act::Spotify(Cmd::Repeat(!p.repeat)));
    a.cut_top(6.0);
    let vol = a.cut_top(26.0);
    ui.slider(vol, p.volume as f32 / 100.0, Some(g::VOLUME[2]), tr("Volume"), Slide::SpotifyVolume);
    // What comes after it in the playlist or album.
    let Some((list, _)) = st.spotify.lists.get(&Tab::Queue) else { return };
    let here = list.iter().position(|i| i.current).or_else(|| list.iter().position(|i| i.name == p.title));
    let Some(here) = here else { return };
    a.cut_top(14.0);
    if a.h < 60.0 {
        return;
    }
    ui.text(tr("Up next"), a.cut_top(20.0), 12.0, 600, c.dim);
    for (i, it) in list.iter().enumerate().skip(here + 1) {
        if a.h < 40.0 {
            break;
        }
        let mut row = a.cut_top(40.0);
        let s = ui.spot(row, &name(it), 8.0, Act::Spotify(Cmd::Pick(Tab::Queue, i)));
        s.alt = Act::Open(What::Menu(Menu::Spotify(it.clone(), String::new())));
        cover(ui, &it.cover, row.cut_left(32.0).center(32.0, 32.0), 6.0);
        row.cut_left(10.0);
        ui.text(&name(it), rect(row.x, row.y + 3.0, row.w, 18.0), 12.5, 600, c.text);
        ui.text(&it.sub, rect(row.x, row.y + 20.0, row.w, 16.0), 11.5, 400, c.dim);
    }
}

/// The right side: a page, or the covers (or search) of the tab.
fn right(ui: &mut Ui, mut a: Rect) {
    let st = ui.st;
    let sp = &st.spotify;
    if let Some(pg) = sp.pages.last() {
        return page(ui, a, pg);
    }
    let items: Vec<_> = TABS.iter().map(|t| (tab_name(*t).to_string(), *t == sp.tab, Act::Spotify(Cmd::List(*t)))).collect();
    ui.segments(a.cut_top(34.0), &items);
    a.cut_top(10.0);
    if sp.tab == Tab::Search {
        ui.field(a.cut_top(36.0), Field::SpotifySearch, tr("Songs, artists…"), Some(g::SEARCH), 13.0);
        a.cut_top(8.0);
    }
    let (list, n) = sp.lists.get(&sp.tab).map_or((&[][..], Note::Loading), |(v, n)| (&v[..], *n));
    if sp.tab == Tab::Home && !(list.is_empty() && sp.shortcuts.is_empty()) {
        let h = home_height(sp, list.len());
        ui.out.body = Some((a, h));
        return;
    }
    if list.is_empty() {
        let (t, s) = note(n);
        return ui.empty(a, g::HEADPHONES, t, s);
    }
    let h = if sp.tab == Tab::Search { search_height(sp, list.len(), a.w) } else { grid_height(list.len(), a.w) };
    ui.out.body = Some((a, h));
}

fn home_height(sp: &crate::state::Spot, songs: usize) -> f32 {
    let cuts = (sp.shortcuts.len() as f32 / 3.0).ceil();
    let mut h = cuts * CUT + (cuts - 1.0).max(0.0) * 8.0;
    if songs > 0 {
        h += 14.0 + TITLE + songs as f32 * ROW;
    }
    h
}

/// The first tab: shortcuts to where the last songs were played, then those songs, newest first.
fn home(ui: &mut Ui, a: &mut Rect, list: &[Item]) {
    let (st, c) = (ui.st, ui.c);
    let sp = &st.spotify;
    let w = ((a.w - 16.0) / 3.0).floor();
    for (k, chunk) in sp.shortcuts.chunks(3).enumerate() {
        if k > 0 {
            a.cut_top(8.0);
        }
        let row = a.cut_top(CUT);
        for (j, it) in chunk.iter().enumerate() {
            let r = rect(row.x + j as f32 * (w + 8.0), row.y, w, CUT);
            ui.p.fill(r, 8.0, c.text.alpha(0.06));
            let s = ui.spot(r, &name(it), 8.0, Act::Spotify(Cmd::Open(it.uri.clone())));
            s.alt = Act::Open(What::Menu(Menu::Spotify(it.clone(), String::new())));
            let mut q = r;
            cover(ui, &it.cover, q.cut_left(CUT), 8.0);
            q.cut_left(10.0);
            q.cut_right(8.0);
            ui.text(&name(it), rect(q.x, q.cy() - 9.0, q.w, 18.0), 12.5, 600, c.text);
        }
    }
    if list.is_empty() {
        return;
    }
    a.cut_top(14.0);
    ui.text(tr("Keep listening"), a.cut_top(TITLE), 14.0, 700, c.text);
    let songs: Vec<Item> = list.iter().map(|it| Item { sub: if it.at > 0 { format!("{} · {}", it.sub, super::home::ago(st, it.at)) } else { it.sub.clone() }, ..it.clone() }).collect();
    rows(ui, a, &songs, "", true, false, |i, it| {
        if it.context.is_empty() {
            Act::Spotify(Cmd::Pick(Tab::Home, i))
        } else {
            Act::Spotify(Cmd::PlayIn { context: it.context.clone(), track: it.uri.clone(), shuffle: false })
        }
    });
}

fn tile(w: f32) -> (f32, f32) {
    let side = ((w - GAP * (COLS - 1.0)) / COLS).floor();
    (side, side + 40.0)
}
fn grid_height(n: usize, w: f32) -> f32 {
    let rows = (n as f32 / COLS).ceil();
    let (_, h) = tile(w);
    rows * h + (rows - 1.0).max(0.0) * GAP
}
/// Covers of the same size, four in a row. A click opens one; a right click, its menu.
fn grid(ui: &mut Ui, a: &mut Rect, items: &[Item], round: bool) {
    let c = ui.c;
    let (side, h) = tile(a.w);
    for (k, chunk) in items.chunks(COLS as usize).enumerate() {
        if k > 0 {
            a.cut_top(GAP);
        }
        let row = a.cut_top(h);
        for (j, it) in chunk.iter().enumerate() {
            let x = row.x + j as f32 * (side + GAP);
            let pic = rect(x, row.y, side, side);
            let radius = if round { side / 2.0 } else { 8.0 };
            let s = ui.spot(rect(x - 4.0, row.y - 4.0, side + 8.0, h + 4.0), &name(it), 10.0, Act::Spotify(Cmd::Open(it.uri.clone())));
            s.alt = Act::Open(What::Menu(Menu::Spotify(it.clone(), String::new())));
            cover(ui, &it.cover, pic, radius);
            if it.current {
                ui.p.stroke(pic.inset(-3.0, -3.0), radius + 3.0, 2.0, c.accent);
            }
            ui.text(&name(it), rect(x, row.y + side + 6.0, side, 18.0), 12.5, 600, if it.current { c.accent } else { c.text });
            let sub = if it.uri.starts_with("spotify:playlist:") || it.uri.is_empty() { tr("{} songs").replace("{}", &it.sub) } else { it.sub.clone() };
            ui.text(&sub, rect(x, row.y + side + 23.0, side, 16.0), 11.5, 400, c.dim);
        }
    }
}

/// Songs in rows: a number or a cover, the title, who sings, how long.
fn rows(ui: &mut Ui, a: &mut Rect, items: &[Item], context: &str, covers: bool, numbers: bool, pick: impl Fn(usize, &Item) -> Act) {
    let c = ui.c;
    for (i, it) in items.iter().enumerate() {
        let mut r = a.cut_top(ROW);
        let hit = rect(r.x, r.y + 1.0, r.w, ROW - 2.0);
        if it.current {
            ui.p.fill(hit, 10.0, c.accent.alpha(0.12));
        }
        let s = ui.spot(hit, &format!("{}: {}", tr("Play"), name(it)), 10.0, pick(i, it));
        s.alt = Act::Open(What::Menu(Menu::Spotify(it.clone(), context.to_string())));
        r.cut_left(8.0);
        if numbers {
            let n = r.cut_left(22.0);
            if it.current {
                ui.p.icon(g::VOLUME[2], n, 12.0, c.accent);
            } else {
                ui.text(&(i + 1).to_string(), rect(n.x, n.cy() - 8.0, n.w, 16.0), 11.5, 400, c.dim);
            }
        }
        if covers {
            cover(ui, &it.cover, r.cut_left(34.0).center(34.0, 34.0), 6.0);
            r.cut_left(10.0);
        }
        r.cut_right(8.0);
        if it.ms > 0 {
            ui.right(&countdown((it.ms / 1000) as i64), rect(r.right() - 48.0, r.cy() - 8.0, 48.0, 16.0), 11.5, 400, c.dim);
            r.cut_right(56.0);
        } else if it.current && !numbers {
            ui.p.icon(g::VOLUME[2], r.cut_right(22.0), 12.0, c.accent);
        }
        ui.text(&name(it), rect(r.x, r.y + 6.0, r.w, 19.0), 13.0, 600, if it.current { c.accent } else { c.text });
        ui.text(&it.sub, rect(r.x, r.y + 25.0, r.w, 16.0), 11.5, 400, c.dim);
    }
}

/// A playlist, an album or an artist: a band in the colour of its picture, then its songs.
fn page(ui: &mut Ui, mut a: Rect, pg: &Page) {
    let (st, c) = (ui.st, ui.c);
    let band = a.cut_top(BAND);
    let tint = st.spotify.tints.get(&pg.cover).copied().unwrap_or(c.accent);
    ui.p.fill_gradient(band, 16.0, &[(0.0, tint.alpha(0.30)), (1.0, tint.alpha(0.08))], true);
    let mut b = band.inset(12.0, 12.0);
    let side = b.h;
    let artist = pg.kind == Kind::Artist;
    cover(ui, &pg.cover, b.cut_left(side), if artist { side / 2.0 } else { 10.0 });
    b.cut_left(14.0);
    let back = rect(b.x - 4.0, b.y - 2.0, ui.p.measure(tr("Back"), 11.5, 400) + 26.0, 20.0);
    ui.p.icon(g::BACK, rect(b.x, b.y, 12.0, 16.0), 10.0, c.dim);
    ui.text(tr("Back"), rect(b.x + 16.0, b.y, 80.0, 16.0), 11.5, 400, c.dim);
    ui.spot(back, tr("Back"), 8.0, Act::SpotifyBack);
    b.cut_top(18.0);
    let kind = match pg.kind {
        Kind::Playlist => tr("Playlist").to_string(),
        Kind::Album if pg.year > 0 => format!("{} · {}", tr("Album"), pg.year),
        Kind::Album => tr("Album").to_string(),
        Kind::Artist => tr("Artist").to_string(),
    };
    ui.text(&kind, b.cut_top(16.0), 11.5, 400, c.dim);
    let title = if pg.name == "Liked Songs" { tr("Liked Songs").to_string() } else { pg.name.clone() };
    ui.text(&title, b.cut_top(25.0), 18.0, 700, c.text);
    let mut sub = b.cut_top(18.0);
    if !pg.by.is_empty() {
        let w = ui.p.measure(&pg.by, 12.0, 600);
        let by = sub.cut_left(w);
        ui.text(&pg.by, by, 12.0, 600, c.text);
        ui.spot(by, &pg.by, 4.0, Act::Spotify(Cmd::Open(pg.by_uri.clone())));
        sub.cut_left(6.0);
    }
    if !pg.songs.is_empty() && !artist {
        let n = tr("{} songs").replace("{}", &pg.songs.len().to_string());
        ui.text(&if pg.by.is_empty() { n } else { format!("· {n}") }, sub, 12.0, 400, c.dim);
    }
    let mut keys = b.cut_bottom(28.0);
    let play = keys.cut_left(ui.p.measure(tr("Play"), 13.0, 600) + 52.0);
    ui.button(play, Some(g::PLAY), tr("Play"), Kind_::Primary, Act::Spotify(Cmd::PlayIn { context: pg.uri.clone(), track: String::new(), shuffle: false }));
    keys.cut_left(8.0);
    ui.icon_button(keys.cut_left(28.0), g::SHUFFLE, tr("Play shuffled"), Act::Spotify(Cmd::PlayIn { context: pg.uri.clone(), track: String::new(), shuffle: true }));
    if artist {
        keys.cut_left(8.0);
        ui.button(keys.cut_left(90.0), Some(g::RADIO), tr("Radio"), Kind_::Normal, Act::Spotify(Cmd::Radio(pg.uri.clone())));
    }
    a.cut_top(8.0);
    if pg.note != Note::None && pg.songs.is_empty() && pg.albums.is_empty() {
        let (t, s) = note(pg.note);
        return ui.empty(a, g::HEADPHONES, t, s);
    }
    let h = page_height(pg, a.w);
    ui.out.body = Some((a, h));
}

/// The sections of a search beside the songs: artists (round), albums, playlists.
fn found(sp: &crate::state::Spot) -> [(&'static str, &[Item], bool); 3] {
    [(tr("Artists"), &sp.found.artists, true), (tr("Albums"), &sp.found.albums, false), (tr("Playlists"), &sp.found.playlists, false)]
}
fn search_height(sp: &crate::state::Spot, songs: usize, w: f32) -> f32 {
    let more: Vec<_> = found(sp).into_iter().filter(|f| !f.1.is_empty()).collect();
    let mut h = songs as f32 * ROW + if more.is_empty() { 0.0 } else { TITLE };
    for (_, list, _) in more {
        h += 12.0 + TITLE + grid_height(list.len(), w);
    }
    h
}

fn page_height(pg: &Page, w: f32) -> f32 {
    let mut h = pg.songs.len() as f32 * ROW;
    if pg.kind == Kind::Artist && !pg.songs.is_empty() {
        h += TITLE;
    }
    for list in [&pg.albums, &pg.singles] {
        if !list.is_empty() {
            h += 12.0 + TITLE + grid_height(list.len(), w);
        }
    }
    h
}

pub fn body(ui: &mut Ui) {
    let (st, c) = (ui.st, ui.c);
    let sp = &st.spotify;
    let mut a = ui.p.area();
    if let Some(pg) = sp.pages.last() {
        let artist = pg.kind == Kind::Artist;
        if artist && !pg.songs.is_empty() {
            ui.text(tr("Popular"), a.cut_top(TITLE), 14.0, 700, c.text);
        }
        let ctx = pg.uri.clone();
        rows(ui, &mut a, &pg.songs, &pg.uri, pg.kind != Kind::Album, pg.kind != Kind::Playlist, |_, it| Act::Spotify(Cmd::PlayIn { context: ctx.clone(), track: it.uri.clone(), shuffle: false }));
        let more = if artist { tr("Albums").to_string() } else { tr("More by {}").replace("{}", &pg.by) };
        for (title, list) in [(more, &pg.albums), (tr("Singles").to_string(), &pg.singles)] {
            if list.is_empty() {
                continue;
            }
            a.cut_top(12.0);
            ui.text(&title, a.cut_top(TITLE), 14.0, 700, c.text);
            grid(ui, &mut a, list, false);
        }
        return;
    }
    if sp.tab == Tab::Home {
        let list = sp.lists.get(&Tab::Home).map_or(&[][..], |(v, _)| &v[..]);
        return home(ui, &mut a, list);
    }
    let Some((list, _)) = sp.lists.get(&sp.tab) else { return };
    if sp.tab == Tab::Search {
        let more = found(sp);
        if more.iter().any(|f| !f.1.is_empty()) {
            ui.text(tr("Songs"), a.cut_top(TITLE), 14.0, 700, c.text);
        }
        rows(ui, &mut a, list, "", true, false, |i, _| Act::Spotify(Cmd::Pick(Tab::Search, i)));
        for (title, items, round) in more {
            if items.is_empty() {
                continue;
            }
            a.cut_top(12.0);
            ui.text(title, a.cut_top(TITLE), 14.0, 700, c.text);
            grid(ui, &mut a, items, round);
        }
    } else {
        grid(ui, &mut a, list, false);
    }
}
