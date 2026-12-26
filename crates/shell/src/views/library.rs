//! Spotify's library: playlists, saved albums, the songs of what plays, and the search.
use crate::state::*;
use crate::ui::*;
use smooth_core::i18n::tr;
use smooth_core::{rect, Rect};
use smooth_spotify::{Cmd, Note, State as Sp, Tab};

const W: f32 = 430.0;
const H: f32 = 560.0;
const PAD: f32 = 18.0;
const ROW: f32 = 54.0;

pub fn size(ctx: Ctx) -> (f32, f32) {
    (W, H.min(ctx.h - 24.0))
}

fn tab_name(t: Tab) -> &'static str {
    match t {
        Tab::Playlists => tr("Playlists"),
        Tab::Albums => tr("Albums"),
        Tab::Queue => tr("Playing"),
        Tab::Search => tr("Search"),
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
            ui.button(rect(a.cx() - 80.0, a.bottom() - 44.0, 160.0, 34.0), None, tr("Log in"), Kind::Primary, Act::Spotify(Cmd::LogIn));
            return;
        }
    }
    let items: Vec<_> = Tab::ALL.iter().map(|t| (tab_name(*t).to_string(), *t == sp.tab, Act::Spotify(Cmd::List(*t)))).collect();
    ui.segments(a.cut_top(34.0), &items);
    a.cut_top(10.0);
    if sp.tab == Tab::Search {
        ui.field(a.cut_top(36.0), Field::SpotifySearch, tr("Songs, artists…"), Some(g::SEARCH), 13.0);
        a.cut_top(8.0);
    }
    let (list, n) = sp.lists.get(&sp.tab).map_or((&[][..], Note::Loading), |(v, n)| (&v[..], *n));
    if list.is_empty() {
        let (t, s) = note(n);
        return ui.empty(a, g::HEADPHONES, t, s);
    }
    ui.out.body = Some((a, list.len() as f32 * ROW));
}

pub fn body(ui: &mut Ui) {
    let (st, c) = (ui.st, ui.c);
    let sp = &st.spotify;
    let Some((list, _)) = sp.lists.get(&sp.tab) else { return };
    let mut a = ui.p.area();
    for (i, it) in list.iter().enumerate() {
        let mut r = a.cut_top(ROW);
        let hit = rect(r.x, r.y + 1.0, r.w, ROW - 2.0);
        let name = if it.name == "Liked Songs" { tr("Liked Songs").to_string() } else { it.name.clone() };
        let sub = match sp.tab {
            Tab::Playlists if it.sub.is_empty() => tr("Your saved songs").to_string(),
            Tab::Playlists => tr("{} songs").replace("{}", &it.sub),
            _ => it.sub.clone(),
        };
        if it.current {
            ui.p.fill(hit, 12.0, c.accent.alpha(0.14));
        }
        ui.spot(hit, &format!("{}: {name}", tr("Play")), 12.0, Act::Spotify(Cmd::Pick(sp.tab, i)));
        r.cut_left(6.0);
        let cover = r.cut_left(42.0).center(42.0, 42.0);
        match st.icons.borrow().get(&format!("spotify:{}", it.cover)).cloned().flatten() {
            Some(b) => ui.p.image(&b, cover, 8.0, 1.0),
            None => {
                ui.p.fill(cover, 8.0, c.track);
                ui.p.icon(g::HEADPHONES, cover, 14.0, c.faint);
            }
        }
        r.cut_left(12.0);
        if it.current {
            ui.p.icon(g::PLAY, r.cut_right(24.0), 11.0, c.accent);
        }
        ui.text(&name, rect(r.x, r.y + 8.0, r.w, 20.0), 13.5, 600, if it.current { c.accent } else { c.text });
        ui.text(&sub, rect(r.x, r.y + 28.0, r.w, 17.0), 11.5, 400, c.dim);
    }
}

/// A button that opens the library, for the music in Home.
pub fn button(ui: &mut Ui, r: Rect) {
    ui.icon_button(r, g::HEADPHONES, tr("Spotify library"), Act::Open(What::Library));
}
