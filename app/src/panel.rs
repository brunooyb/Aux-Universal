//! The flyout's content: what it shows, how it is laid out and drawn, and which control is where.
//! Sizes are in layout units (1/96 inch); the window scales them to the monitor.
//!
//! Layout (the approved design, flyout C): a 48-unit header, then the open players (or
//! Settings), with the player docked at the bottom.

use std::collections::HashMap;
use std::time::Instant;

use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap;

use crate::gfx::{self, rect, Align, Font, Icon, Paint, Rgb, Theme};
use crate::look::{self, tr};
use crate::glass;

pub const WIDTH: f32 = 300.0;
const HEADER: f32 = 48.0;
/// Space around the rows of a list.
const INSET: f32 = 6.0;
const ROW: f32 = 40.0;
const SONG_ROW: f32 = 44.0;
/// The docked player's cover.
const COVER: f32 = 36.0;
/// The play button's diameter, and the other controls' square.
const PLAY: f32 = 30.0;
const CTRL: f32 = 28.0;
/// The docked player, top to bottom: a hairline, padding, the song row (the cover's height), the
/// gap to the seek bar, the bar to its times, the times, the gap to the controls, the controls
/// and padding.
const DOCK: f32 = 1.0 + 12.0 + COVER + 14.0 + 6.0 + 13.0 + 4.0 + PLAY + 10.0;
/// The volume pop-up above the player's speaker button.
const POP_W: f32 = 184.0;
const POP_H: f32 = 40.0;
/// The flyout's height on every screen (it doesn't change between them): 220 units of list
/// above the player. The screen may make it
/// shorter.
pub const HEIGHT: f32 = HEADER + 1.0 + INSET + ROW * 5.5 + DOCK;
/// The side margin: text, icons and controls start and end this far in, on every screen; hover
/// fills reach 8 further, to the rows' INSET.
const EDGE: f32 = 14.0;
/// The right margin, where row controls, counts, header buttons and the footer end.
const ROW_END: f32 = WIDTH - EDGE;
/// The column every row starts with: a player's cover, the back arrow. The text
/// after it starts at the same place on every screen.
const SLOT: f32 = 28.0;
const TEXT_X: f32 = EDGE + SLOT + 10.0;
/// Icons in controls.
const ICON: f32 = 16.0;
/// Corners: covers, tick boxes and swatches; buttons and rows; and what floats above the rest.
const R_SMALL: f32 = 4.0;
const R_CTRL: f32 = 6.0;
const R_POP: f32 = 8.0;
/// The flyout's own corners as a sheet of glass.
const R_SHEET: f32 = 26.0;
/// How far the list fades out under the header and above the player, on glass.
const FADE: f32 = 16.0;
/// The scroll step for the wheel and the arrow keys.
pub const STEP: f32 = ROW;
/// The list's note with no player open.
fn empty() -> &'static str {
    tr("Open a player and put on some music.", "Abre un reproductor y pon m\u{fa}sica.")
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Act {
    Retry,
    Toggle,
    Prev,
    Next,
    Shuffle,
    Repeat,
    Seek,
    Volume,
    Mute,
    /// Open or close the volume pop-up.
    VolumeMenu,
    /// Control the player in this row.
    Player(usize),
    Back,
    Settings,
    /// Settings: the theme (0 follows Windows, 1 light, 2 dark, 3 black).
    Theme(u8),
    /// Settings: the accent colour (an index into `gfx::ACCENTS`).
    Accent(usize),
    /// Settings: the background takes its colour from the cover of the song playing.
    CoverColour,
    /// Settings: the flyout is one sheet of glass over the screen behind it.
    Glass,
    /// Settings: show the song's name and artist in the taskbar widget.
    BandText,
    /// Settings: start with Windows.
    Startup,
    Quit,
}

impl Act {
    pub fn slider(self) -> bool {
        matches!(self, Act::Seek | Act::Volume)
    }

    /// A list row: the arrow keys move between these.
    fn row(self) -> Option<usize> {
        match self {
            Act::Player(i) => Some(i),
            _ => None,
        }
    }

    /// The control's id for screen readers (MSAA child id): stable while the list changes.
    pub fn child_id(self) -> i32 {
        match self {
            Act::Player(i) => 100_000 + i as i32,
            Act::Theme(i) => 200 + i as i32,
            Act::Accent(i) => 300 + i as i32,
            Act::Retry => 2,
            Act::Toggle => 4,
            Act::Prev => 5,
            Act::Next => 6,
            Act::Shuffle => 7,
            Act::Repeat => 8,
            Act::Seek => 9,
            Act::Volume => 10,
            Act::Mute => 11,
            Act::VolumeMenu => 12,
            Act::Back => 13,
            Act::Settings => 16,
            Act::BandText => 17,
            Act::Startup => 18,
            Act::Quit => 22,
            Act::CoverColour => 25,
            Act::Glass => 26,
        }
    }
}

/// What kind of control a screen reader is told it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlKind {
    Button,
    /// One of a set (theme, accent); true when chosen.
    Choice(bool),
    /// A tick box or an on/off button; true when on.
    Toggle(bool),
    Slider,
    /// A button that opens a pop-up; true while it is open.
    Menu(bool),
}

/// A drawn control as a screen reader sees it.
#[derive(Clone, PartialEq)]
pub struct Control {
    pub area: D2D_RECT_F,
    pub action: Act,
    pub name: String,
    pub value: Option<String>,
    pub kind: ControlKind,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    /// The engine is reaching Windows' media controls.
    Starting,
    Ready,
    /// Windows' media controls can't be had.
    Failed,
}

/// An open player, as the engine lists it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Player {
    pub id: String,
    /// The program's name.
    pub name: String,
    pub title: String,
    pub artists: String,
    pub img: String,
    pub paused: bool,
}

impl Player {
    /// The row's two lines.
    pub fn lines(&self) -> (String, String) {
        let title = if self.title.is_empty() { &self.name } else { &self.title };
        let sub = if self.artists.is_empty() { self.name.clone() } else { format!("{} \u{00B7} {}", self.name, self.artists) };
        (title.clone(), sub)
    }
}

/// What the controlled player lets be done.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Can {
    pub toggle: bool,
    pub prev: bool,
    pub next: bool,
    pub seek: bool,
    pub shuffle: bool,
    pub repeat: bool,
    pub volume: bool,
}

/// How the engine does shuffle or repeat for this player.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum By {
    /// Set to a value.
    #[default]
    Set,
    /// Only one song can be repeated.
    One,
    /// Presses the player's own button.
    Press,
    /// The same, but the button doesn't tell whether it is on.
    Blind,
}

impl By {
    pub fn from(s: &str) -> By {
        match s {
            "one" => By::One,
            "press" => By::Press,
            "blind" => By::Blind,
            _ => By::Set,
        }
    }
}

pub struct Playing {
    pub active: bool,
    pub paused: bool,
    pub pos_ms: f64,
    pub dur_ms: f64,
    /// When `pos_ms` was reported.
    pub at: Instant,
    pub shuffle: bool,
    /// 0 off, 1 the list, 2 the song.
    pub repeat: u8,
    /// The controlled player's id.
    pub ctx: String,
    pub name: String,
    pub artists: String,
    pub uri: String,
    pub img: String,
    pub can: Can,
    /// Shuffle, repeat.
    pub by: (By, By),
}

impl Default for Playing {
    fn default() -> Self {
        Playing {
            active: false,
            paused: true,
            pos_ms: 0.0,
            dur_ms: 0.0,
            at: Instant::now(),
            shuffle: false,
            repeat: 0,
            ctx: String::new(),
            name: String::new(),
            artists: String::new(),
            uri: String::new(),
            img: String::new(),
            can: Can::default(),
            by: Default::default(),
        }
    }
}

impl Playing {
    pub fn position(&self, now: Instant) -> f64 {
        let run = if self.paused { 0.0 } else { now.saturating_duration_since(self.at).as_secs_f64() * 1000.0 };
        (self.pos_ms + run).clamp(0.0, self.dur_ms.max(0.0))
    }
}

#[derive(Default)]
pub struct Img {
    pub size: u32,
    pub px: Vec<u8>,
    pub bmp: Option<ID2D1Bitmap>,
    /// When fetching it last failed: it is asked for again once `COVER_RETRY` has passed.
    pub failed: Option<Instant>,
}

/// The widest cover asked for, in pixels.
pub const COVER_MAX: u32 = 256;
/// The taskbar widget's art is fetched at a size the docked player and the list share.
pub const COVER_DIP: f32 = 40.0;
/// How long a cover whose fetch failed waits before it is asked for again.
const COVER_RETRY: std::time::Duration = std::time::Duration::from_secs(30);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    Main,
    Settings,
}

/// The choices in Settings, as last read or set.
#[derive(Clone, Copy, Debug, Default)]
pub struct Flags {
    pub startup: bool,
    /// 0 follows Windows, 1 light, 2 dark, 3 black.
    pub theme: u8,
    /// An index into `gfx::ACCENTS`.
    pub accent: usize,
    /// The widget shows the song's name and artist (else only the cover and buttons).
    pub band_text: bool,
    pub cover_colour: bool,
    pub glass: bool,
}

pub struct Ui {
    pub status: Status,
    pub status_msg: String,
    pub players: Option<Vec<Player>>,
    pub now: Playing,
    pub volume: f32,
    pub muted_from: Option<f32>,
    /// The volume pop-up is open.
    pub vol_open: bool,
    pub view: View,
    pub flags: Flags,
    pub scroll: f32,
    /// The list's scroll position, kept while Settings is open.
    pub main_scroll: f32,
    /// Where the list is gliding to (wheel and arrow keys), in this view; `scroll` follows it a
    /// frame at a time. None when still.
    goal: Option<(View, f32)>,
    pub hover: Option<Act>,
    pub pressed: Option<Act>,
    /// The control the keyboard is on (Tab, the arrow keys); its ring shows while `keyboard`.
    pub focus: Option<Act>,
    /// The keyboard was used last, so the focus ring shows (a click hides it).
    pub keyboard: bool,
    /// A slider being dragged, and its value (0 to 1).
    pub drag: Option<(Act, f32)>,
    /// The sheet of glass the flyout is made of while open, when Settings asks for it: where it was
    /// last pressed, how strongly it glows there, and Windows' transparency effects being off.
    pub sheet: Option<glass::Sheet>,
    pub touched: (f32, f32),
    pub glow: f32,
    pub frosted: bool,
    pub toast: Option<String>,
    /// The cover whose colour the background has, and its hue and saturation.
    pub tint: Option<(String, (f32, f32))>,
    pub images: HashMap<String, Img>,
    /// Covers to fetch: (url, pixels).
    pub want: Vec<(String, u32)>,
    /// Device pixels per layout unit.
    pub scale: f32,
    /// The window's height in layout units, set by the window.
    pub viewport: f32,
    hits: Vec<(D2D_RECT_F, Act)>,
    vol_bar: (f32, f32),
    seek_bar: (f32, f32),
    /// The volume pop-up while it shows, and where its own hit areas start in `hits`.
    pop: Option<(D2D_RECT_F, usize)>,
    list_top: f32,
    pub list_height: f32,
    dock_top: Option<f32>,
}

impl Ui {
    pub fn new(flags: Flags) -> Ui {
        Ui {
            status: Status::Starting,
            status_msg: String::new(),
            players: None,
            now: Playing::default(),
            // Until the engine says: the app never sets a volume by itself.
            volume: 1.0,
            muted_from: None,
            vol_open: false,
            view: View::Main,
            flags,
            scroll: 0.0,
            main_scroll: 0.0,
            goal: None,
            hover: None,
            pressed: None,
            focus: None,
            keyboard: false,
            drag: None,
            sheet: None,
            touched: (0.0, 0.0),
            glow: 0.0,
            frosted: !crate::store::transparency_on(),
            toast: None,
            tint: None,
            images: HashMap::new(),
            want: Vec::new(),
            scale: 1.0,
            viewport: HEIGHT,
            hits: Vec::new(),
            vol_bar: (0.0, 1.0),
            seek_bar: (0.0, 1.0),
            pop: None,
            list_top: HEADER,
            list_height: 0.0,
            dock_top: None,
        }
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Act> {
        let inside = |r: &D2D_RECT_F| x >= r.left && x < r.right && y >= r.top && y < r.bottom;
        // The volume pop-up covers the list: only its own controls answer under it.
        let from = match self.pop {
            Some((r, from)) if inside(&r) => from,
            _ => 0,
        };
        self.hits[from..].iter().rev().find(|(r, _)| inside(r)).map(|(_, a)| *a)
    }

    /// The controls the keyboard can reach now, in drawing order: only the volume pop-up's own
    /// while it is open.
    fn reachable(&self) -> &[(D2D_RECT_F, Act)] {
        match self.pop {
            Some((_, from)) if self.vol_open => &self.hits[from..],
            _ => &self.hits,
        }
    }

    /// Moves the keyboard focus to the next control (Tab) or the previous one (Shift+Tab),
    /// wrapping round. The list counts once: Tab goes from its row to the next control.
    pub fn move_focus(&mut self, backwards: bool) {
        self.keyboard = true;
        let mut order: Vec<Act> = Vec::new();
        for &(_, a) in self.reachable() {
            // One stop for the list: the focused row, else the first row drawn.
            if a.row().is_some() {
                if order.iter().any(|o| o.row().is_some()) {
                    continue;
                }
                let here = self.focus.filter(|f| f.row().is_some() && self.hits.iter().any(|h| h.1 == *f));
                order.push(here.unwrap_or(a));
            } else {
                order.push(a);
            }
        }
        if order.is_empty() {
            self.focus = None;
            return;
        }
        let at = self.focus.and_then(|f| order.iter().position(|o| *o == f));
        let n = order.len();
        let next = match (at, backwards) {
            (Some(i), false) => (i + 1) % n,
            (Some(i), true) => (i + n - 1) % n,
            (None, false) => 0,
            (None, true) => n - 1,
        };
        self.focus = Some(order[next]);
        self.reveal_focus();
    }

    /// Up and Down on a list row: the row above or below. False when the focus isn't on a row.
    pub fn move_row(&mut self, up: bool) -> bool {
        let Some(i) = self.focus.and_then(Act::row) else { return false };
        self.keyboard = true;
        let n = self.players.as_ref().map_or(0, |l| l.len());
        if let Some(j) = if up { i.checked_sub(1) } else { Some(i + 1).filter(|&j| j < n) } {
            self.focus = Some(Act::Player(j));
        }
        self.reveal_focus();
        true
    }

    /// Scrolls the focused list row into view.
    pub fn reveal_focus(&mut self) {
        let Some(i) = self.focus.and_then(Act::row) else { return };
        let (top, bottom) = (i as f32 * SONG_ROW, INSET * 2.0 + (i + 1) as f32 * SONG_ROW);
        let at = match self.goal {
            Some((v, g)) if v == self.view => g,
            _ => self.scroll,
        };
        if top < at {
            self.glide_by(top - at);
        } else if bottom > at + self.list_height {
            self.glide_by(bottom - at - self.list_height);
        }
    }

    /// The controls as a screen reader sees them: what each is called, what it is and its value.
    pub fn controls(&self) -> Vec<Control> {
        self.reachable()
            .iter()
            .map(|&(area, action)| {
                let (name, kind, value) = self.describe(action);
                Control { area, action, name, value, kind }
            })
            .collect()
    }

    fn describe(&self, a: Act) -> (String, ControlKind, Option<String>) {
        use ControlKind::*;
        let s = |x: &str| x.to_string();
        let percent = format!("{}%", (self.volume * 100.0).round());
        match a {
            Act::Retry => (s(tr("Retry", "Reintentar")), Button, None),
            Act::Toggle => (s(if self.now.active && !self.now.paused { tr("Pause", "Pausar") } else { tr("Play", "Reproducir") }), Button, None),
            Act::Prev => (s(tr("Previous", "Anterior")), Button, None),
            Act::Next => (s(tr("Next", "Siguiente")), Button, None),
            Act::Shuffle => (s(tr("Shuffle", "Aleatorio")), Toggle(self.now.shuffle), None),
            Act::Repeat => (s(tr("Repeat", "Repetir")), Button, Some(s([tr("Off", "No"), tr("List", "Lista"), tr("Song", "Canci\u{f3}n")][self.now.repeat.min(2) as usize]))),
            Act::Seek => {
                let pos = self.now.position(Instant::now());
                (s(tr("Position", "Posici\u{f3}n")), Slider, Some(format!("{} {} {}", clock(pos), tr("of", "de"), clock(self.now.dur_ms))))
            }
            Act::Volume => (s(tr("Volume", "Volumen")), Slider, Some(percent)),
            Act::Mute => (s(tr("Mute", "Silenciar")), Toggle(self.muted_from.is_some()), None),
            Act::VolumeMenu => (s(tr("Volume", "Volumen")), Menu(self.vol_open), Some(percent)),
            Act::Player(i) => {
                let Some(pl) = self.players.as_ref().and_then(|l| l.get(i)) else { return (s(tr("Player", "Reproductor")), Button, None) };
                let (title, sub) = pl.lines();
                let mut name = format!("{title}, {sub}");
                if self.controls_player(&pl.id) {
                    name += if pl.paused { tr(", in control", ", en control") } else { tr(", in control, playing", ", en control, reproduciendo") };
                }
                (name, Button, None)
            }
            Act::Back => (s(tr("Back", "Volver")), Button, None),
            Act::Settings => (s(tr("Settings", "Ajustes")), Button, None),
            Act::Theme(i) => {
                let name = [tr("System theme", "Tema del sistema"), tr("Light theme", "Tema claro"), tr("Dark theme", "Tema oscuro"), tr("Black theme", "Tema negro")][i.min(3) as usize];
                (s(name), Choice(self.flags.theme == i), None)
            }
            Act::Accent(i) => {
                let names = [tr("purple", "morado"), tr("blue", "azul"), tr("teal", "turquesa"), tr("green", "verde"), tr("orange", "naranja"), tr("pink", "rosa")];
                (format!("Color: {}", names.get(i).unwrap_or(&tr("other", "otro"))), Choice(self.flags.accent == i), None)
            }
            Act::CoverColour => (s(tr("Cover color", "Color de portada")), Toggle(self.flags.cover_colour), None),
            Act::Glass => (s(tr("Glass", "Cristal")), Toggle(self.flags.glass), None),
            Act::BandText => (s(tr("Song title", "T\u{ed}tulo de la canci\u{f3}n")), Toggle(self.flags.band_text), None),
            Act::Startup => (s(tr("Start with Windows", "Iniciar con Windows")), Toggle(self.flags.startup), None),
            Act::Quit => (s(tr("Quit", "Salir")), Button, None),
        }
    }

    /// Whether the player `id` is the one being controlled.
    fn controls_player(&self, id: &str) -> bool {
        self.now.active && self.now.ctx == id
    }

    /// What the flyout is called for a screen reader.
    pub fn accessible_name(&self) -> &'static str {
        match self.view {
            View::Settings => tr("Aux Universal settings", "Ajustes de Aux Universal"),
            View::Main => "Aux Universal",
        }
    }

    /// The status a screen reader can read out: what is wrong, or what is happening.
    pub fn accessible_status(&self) -> Option<String> {
        if let Some(t) = &self.toast {
            return Some(t.clone());
        }
        match self.status {
            Status::Ready => (self.view == View::Main && self.players.as_ref().is_some_and(|l| l.is_empty())).then(|| empty().to_string()),
            Status::Starting => Some(tr("Starting", "Iniciando").into()),
            Status::Failed => Some(self.failure()),
        }
    }

    /// Why the engine can't work.
    fn failure(&self) -> String {
        if self.status_msg.is_empty() { tr("Couldn't reach Windows' media controls.", "No se pudo acceder a los controles multimedia de Windows.").to_string() } else { self.status_msg.clone() }
    }

    /// Whether (x, y) is outside the volume pop-up and its speaker button, so a click there
    /// closes it.
    pub fn off_volume_menu(&self, x: f32, y: f32) -> bool {
        let over = self.pop.is_some_and(|(r, _)| x >= r.left && x < r.right && y >= r.top && y < r.bottom);
        !over && self.hit(x, y) != Some(Act::VolumeMenu)
    }

    /// Whether (x, y) is over the docked player or its volume pop-up (where the wheel sets the
    /// volume).
    pub fn in_dock(&self, x: f32, y: f32) -> bool {
        let over_pop = self.pop.is_some_and(|(r, _)| x >= r.left && x < r.right && y >= r.top && y < r.bottom);
        over_pop || self.dock_top.is_some_and(|d| y >= d)
    }

    /// A slider's value at x.
    pub fn slider_value(&self, a: Act, x: f32) -> f32 {
        let (x0, x1) = if a == Act::Seek { self.seek_bar } else { self.vol_bar };
        ((x - x0) / (x1 - x0).max(1.0)).clamp(0.0, 1.0)
    }

    /// Jumps the list by `dy` (dragging the scroll bar), ending any glide.
    pub fn scroll_by(&mut self, dy: f32) {
        let max = self.max_scroll();
        self.scroll = (self.scroll + dy).clamp(0.0, max);
        self.goal = None;
    }

    /// Keeps the list's position within its content. It leaves a glide going: this runs every
    /// frame, and ending the glide here stopped each wheel notch after one frame's step.
    fn keep_in_range(&mut self) {
        self.scroll = self.scroll.clamp(0.0, self.max_scroll());
    }

    fn max_scroll(&self) -> f32 {
        (self.content_height() - self.list_height).max(0.0)
    }

    /// Starts (or extends) a glide of the list by `dy`.
    pub fn glide_by(&mut self, dy: f32) {
        let from = match self.goal {
            Some((v, g)) if v == self.view => g,
            _ => self.scroll,
        };
        self.goal = Some((self.view, (from + dy).clamp(0.0, self.max_scroll())));
    }

    /// Whether the list is still gliding in this view.
    pub fn gliding(&self) -> bool {
        self.goal.is_some_and(|(v, _)| v == self.view)
    }

    /// Puts the list where it was gliding to, for when Windows' animations are off.
    pub fn glide_end(&mut self) {
        if let Some((_, g)) = self.goal.take_if(|(v, _)| *v == self.view) {
            self.scroll = g;
        }
    }

    /// Moves the list one frame (`dt` seconds) toward where it is gliding. Returns true while it
    /// is still moving.
    pub fn glide_step(&mut self, dt: f32) -> bool {
        let Some((v, g)) = self.goal else { return false };
        if v != self.view {
            self.goal = None;
            return false;
        }
        let g = g.clamp(0.0, self.max_scroll());
        let d = g - self.scroll;
        if d.abs() < 0.5 {
            self.scroll = g;
            self.goal = None;
            return false;
        }
        // Eases out: about 90% of the way in 110 ms, whatever the frame rate.
        self.scroll += d * (1.0 - (-dt / 0.048).exp());
        true
    }

    /// Moves the light under a press one frame (`dt` seconds) on. Returns true while it is changing.
    pub fn glow_step(&mut self, dt: f32) -> bool {
        if self.sheet.is_none() {
            return false;
        }
        let on = self.drag.is_some() || self.pressed.is_some_and(|a| self.held(a));
        self.glow = if on { (self.glow + dt / 0.09).min(1.0) } else { (self.glow - dt / 0.4).max(0.0) };
        self.glow != f32::from(u8::from(on))
    }

    fn content_height(&self) -> f32 {
        match self.view {
            View::Main => self.players.as_ref().map_or(0.0, |p| p.len() as f32 * SONG_ROW + INSET * 2.0),
            View::Settings => 0.0,
        }
    }

    pub fn drop_bitmaps(&mut self) {
        for i in self.images.values_mut() {
            i.bmp = None;
        }
        if let Some(s) = &mut self.sheet {
            s.drop_bitmap();
        }
    }

    /// Forgets covers that were asked for but not delivered (the engine stopped), so they are
    /// asked for again.
    pub fn forget_pending(&mut self) {
        self.images.retain(|_, i| !i.px.is_empty());
    }

    /// Asks for url at px pixels unless it is already here or on its way (the taskbar widget).
    pub fn request_cover(&mut self, url: &str, px: u32) {
        let retry = self.images.get(url).is_some_and(|i| i.failed.is_some_and(|t| t.elapsed() > COVER_RETRY));
        if !url.is_empty() && (retry || !self.images.contains_key(url)) {
            self.images.insert(url.to_string(), Img::default());
            self.want.push((url.to_string(), px.clamp(16, COVER_MAX)));
        }
    }

    /// The cover for `url` drawn `dip` units wide, once it has arrived.
    fn image(&mut self, p: &Paint, url: &str, dip: f32) -> Option<ID2D1Bitmap> {
        if url.is_empty() {
            return None;
        }
        self.request_cover(url, (dip * self.scale).ceil() as u32);
        let i = self.images.get_mut(url)?;
        if i.bmp.is_none() && !i.px.is_empty() {
            i.bmp = gfx::bitmap(p.rt, i.size, &i.px);
        }
        i.bmp.clone()
    }

    fn add(&mut self, r: D2D_RECT_F, a: Act) {
        self.hits.push((r, a));
    }

    fn hot(&self, a: Act) -> bool {
        self.hover == Some(a) || self.drag.is_some_and(|d| d.0 == a)
    }

    /// Under the pointer with the button down: letting go here does it.
    fn held(&self, a: Act) -> bool {
        self.pressed == Some(a) && self.hover == Some(a)
    }

    /// The hover or pressed fill of `a`, if it is either.
    fn wash(&self, p: &Paint, t: &Theme, r: D2D_RECT_F, a: Act) {
        if self.hot(a) {
            wash(p, t, r, self.held(a));
        }
    }

    /// The fill of a solid button on `under`: the text colour, fading towards it under the
    /// pointer and further while pressed.
    fn solid(&self, t: &Theme, under: Rgb, a: Act) -> Rgb {
        t.text.mix(under, if self.held(a) { 0.3 } else if self.hot(a) { 0.15 } else { 0.0 })
    }

    /// A square icon button: its hover fill (when enabled) and its hit area.
    fn button(&mut self, p: &Paint, t: &Theme, r: D2D_RECT_F, a: Act, enabled: bool) {
        if enabled {
            self.wash(p, t, r, a);
            self.add(r, a);
        }
    }

    /// An outlined text button (Retry), `r` tall as given.
    fn outlined(&mut self, p: &Paint, t: &Theme, r: D2D_RECT_F, label: &str, font: Font, a: Act) {
        self.wash(p, t, r, a);
        p.outline(r, R_CTRL, t.edge.mix(t.text, 0.12), (t.solid * 1.5).min(1.0), 1.0);
        p.text(label, font, r, t.text, Align::Center, true);
        self.add(r, a);
    }

    /// The width of a small outlined button for `label`.
    fn outlined_w(p: &Paint, label: &str) -> f32 {
        p.g.measure(label, Font::Label, 100.0).0.ceil() + 24.0
    }

    /// The hue and saturation the background takes from the cover playing. The colour before stays
    /// until the next song's cover is here, so changing song doesn't flash the plain background.
    fn cover_tint(&mut self) -> Option<(f32, f32)> {
        if !self.flags.cover_colour || !self.now.active {
            self.tint = None;
        } else if self.tint.as_ref().is_none_or(|(url, _)| *url != self.now.img) {
            match self.images.get(&self.now.img) {
                Some(i) if !i.px.is_empty() => self.tint = Some((self.now.img.clone(), look::cover_tint(&i.px))),
                Some(i) if i.failed.is_some() => self.tint = None,
                _ => {}
            }
        }
        self.tint.as_ref().map(|t| t.1)
    }

    pub fn render(&mut self, p: &Paint, t: &Theme, now: Instant) {
        let tint = self.cover_tint();
        let own = tint.map(|c| look::tinted(t, c));
        let t = own.as_ref().unwrap_or(t);
        let clear = Self::on_glass(t);
        let t = if self.glass_sheet(p, t) {
            &clear
        } else {
            if let Some(c) = tint {
                let (top, bottom) = look::backdrop(t.dark, c);
                look::gradient(p, rect(0.0, 0.0, WIDTH, self.viewport), top, bottom);
            }
            t
        };
        self.hits.clear();
        self.dock_top = None;
        self.pop = None;
        let top = HEADER + 1.0;
        let bottom = self.viewport;
        match self.view {
            View::Settings => {
                self.header_back(p, t, tr("Settings", "Ajustes"));
                self.header_line(p, t);
                self.settings(p, t, top, bottom);
            }
            View::Main => {
                let dock = (bottom - DOCK).max(top);
                self.header_main(p, t, tr("Players", "Reproductores"));
                self.header_line(p, t);
                let mut list_top = top;
                if self.status == Status::Failed {
                    list_top += INSET + self.banner(p, t, top);
                }
                self.list(p, t, list_top, dock);
                self.dock(p, t, dock, now);
                self.dock_top = Some(dock);
                if self.vol_open && self.now.can.volume {
                    self.volume_menu(p, t, dock);
                }
            }
        }
        if self.dock_top.is_none() || !self.now.can.volume {
            self.vol_open = false;
        }
        self.focus_ring(p, t);
        if let Some(msg) = self.toast.clone() {
            let (w, _) = p.g.measure(&msg, Font::Small, 1000.0);
            let w = (w.ceil() + 24.0).min(WIDTH - INSET * 2.0);
            let y = self.dock_top.unwrap_or(self.viewport) - INSET - 36.0;
            let r = rect(((WIDTH - w) / 2.0).round(), y, w, 36.0);
            self.popover(p, t, r);
            p.text(&msg, Font::Small, rect(r.left + 11.0, r.top, w - 22.0, 36.0), t.text, Align::Center, true);
        }
    }

    /// Draws the sheet of glass and the light under a press, if the flyout is made of it.
    fn glass_sheet(&mut self, p: &Paint, t: &Theme) -> bool {
        let g = self.glass(t, R_SHEET);
        let Some(sheet) = &mut self.sheet else { return false };
        if sheet.draw(p, &g).is_err() {
            self.sheet = None;
            return false;
        }
        if self.glow > 0.0 {
            let a = self.glow * if t.dark { 0.10 } else { 0.45 };
            p.light(rect(0.0, 0.0, WIDTH, self.viewport), R_SHEET, self.touched, 110.0, a);
        }
        true
    }

    /// The line under the header; on glass the list fades out there instead.
    fn header_line(&self, p: &Paint, t: &Theme) {
        if self.sheet.is_none() {
            p.fill(rect(0.0, HEADER, WIDTH, 1.0), 0.0, t.line, t.solid);
        }
    }

    /// The surface of the bar at the foot, from `y` down: on glass only a line inside the margins.
    fn foot(&self, p: &Paint, t: &Theme, y: f32) {
        if self.sheet.is_some() {
            p.fill(rect(EDGE, y, WIDTH - EDGE * 2.0, 1.0), 0.0, t.line, t.solid);
        } else {
            p.fill(rect(0.0, y, WIDTH, self.viewport - y), 0.0, t.dock, 1.0);
            p.fill(rect(0.0, y, WIDTH, 1.0), 0.0, t.line, 1.0);
        }
    }

    /// The keyboard focus: a ring in the text colour just outside the control, round for the
    /// round ones. Shown only while the keyboard is in use, and only for a control drawn now.
    fn focus_ring(&self, p: &Paint, t: &Theme) {
        if !self.keyboard {
            return;
        }
        let Some(f) = self.focus else { return };
        let Some(&(r, _)) = self.reachable().iter().find(|h| h.1 == f) else { return };
        let r = D2D_RECT_F { left: r.left - 2.0, top: r.top - 2.0, right: r.right + 2.0, bottom: r.bottom + 2.0 };
        let radius = match f {
            Act::Toggle | Act::Seek | Act::Volume => (r.bottom - r.top) / 2.0,
            _ => R_CTRL + 2.0,
        };
        p.outline(r, radius, t.text, 0.9, 2.0);
    }

    // ---- Headers --------------------------------------------------------------------------------

    /// The screen's title, "Conectando" until the engine is ready (the banner says when it has
    /// failed) and the Settings button.
    fn header_main(&mut self, p: &Paint, t: &Theme, title: &str) {
        p.text(title, Font::Strong, rect(EDGE, 0.0, 120.0, HEADER), t.text, Align::Left, true);
        let gear = icon_box(ROW_END - ICON / 2.0, HEADER / 2.0);
        self.button(p, t, gear, Act::Settings, true);
        p.icon(Icon::Sliders, ROW_END - ICON / 2.0, HEADER / 2.0, ICON, if self.hot(Act::Settings) { t.text } else { t.muted });
        if self.status == Status::Starting {
            let word = tr("Connecting", "Conectando");
            let w = p.g.measure(word, Font::Small, 200.0).0.ceil();
            let right = gear.left - 8.0;
            p.text(word, Font::Small, rect(right - w, 0.0, w + 2.0, HEADER), t.muted, Align::Left, true);
            p.circle(right - w - 6.0 - 3.5, HEADER / 2.0, 3.5, t.warn, 1.0);
        }
    }

    fn back_button(&mut self, p: &Paint, t: &Theme) {
        let cx = EDGE + SLOT / 2.0;
        self.button(p, t, icon_box(cx, HEADER / 2.0), Act::Back, true);
        p.icon(Icon::Back, cx, HEADER / 2.0, ICON, if self.hot(Act::Back) { t.text } else { t.muted });
    }

    fn header_back(&mut self, p: &Paint, t: &Theme, title: &str) {
        self.back_button(p, t);
        p.text(title, Font::Strong, rect(TEXT_X, 0.0, ROW_END - TEXT_X, HEADER), t.text, Align::Left, true);
    }

    /// Why the engine stopped, with Retry, above the list. Returns its height.
    fn banner(&mut self, p: &Paint, t: &Theme, top: f32) -> f32 {
        let msg = self.failure();
        let w = Self::outlined_w(p, tr("Retry", "Reintentar"));
        let tw = WIDTH - INSET * 2.0 - 8.0 - 6.0 - w - 8.0;
        let th = p.g.measure(&msg, Font::Small, tw).1.ceil();
        let h = (th + 20.0).max(ROW);
        let r = rect(INSET, top + INSET, WIDTH - INSET * 2.0, h);
        if self.sheet.is_some() {
            p.fill(r, R_CTRL, t.text, 0.08);
        } else {
            p.fill(r, R_CTRL, t.dock, 1.0);
            p.outline(r, R_CTRL, t.edge, 1.0, 1.0);
        }
        p.text(&msg, Font::Small, rect(r.left + 8.0, r.top + (h - th) / 2.0, tw, th + 2.0), t.text, Align::Left, false);
        let b = rect(r.right - 6.0 - w, r.top + (h - 28.0) / 2.0, w, 28.0);
        self.outlined(p, t, b, tr("Retry", "Reintentar"), Font::Label, Act::Retry);
        h
    }

    // ---- Lists ----------------------------------------------------------------------------------

    /// Grey placeholder rows while the players are on their way, shaped like the rows that will
    /// replace them.
    fn skeleton(&self, p: &Paint, t: &Theme, top: f32, bottom: f32) {
        const W: [f32; 8] = [120.0, 90.0, 140.0, 100.0, 80.0, 130.0, 70.0, 110.0];
        let mut y = top + INSET;
        let mut i = 0;
        while y + SONG_ROW <= bottom {
            let w = W[i % W.len()];
            p.fill(rect(EDGE, y + (SONG_ROW - SLOT) / 2.0, SLOT, SLOT), R_SMALL, t.track, t.solid);
            p.fill(rect(TEXT_X, y + 10.0, w, 9.0), R_SMALL, t.track, t.solid);
            p.fill(rect(TEXT_X, y + 27.0, w * 0.6, 8.0), R_SMALL, t.track, t.solid);
            y += SONG_ROW;
            i += 1;
        }
    }

    /// A short message where the rows would be.
    fn note(&self, p: &Paint, t: &Theme, msg: &str, top: f32) {
        p.text(msg, Font::Body, rect(EDGE, top + 14.0, WIDTH - EDGE * 2.0, 80.0), t.muted, Align::Left, false);
    }

    /// The open players, each with its cover and two lines, the bars on the one controlled.
    fn list(&mut self, p: &Paint, t: &Theme, top: f32, bottom: f32) {
        self.list_top = top;
        self.list_height = (bottom - top).max(0.0);
        self.keep_in_range();
        let Some(n) = self.players.as_ref().map(|l| l.len()) else {
            if self.status != Status::Failed {
                self.skeleton(p, t, top, bottom);
            }
            return;
        };
        if n == 0 {
            self.note(p, t, empty(), top);
            return;
        }
        let clip = rect(0.0, top, WIDTH, self.list_height);
        let soft = self.clip_list(p, clip);
        let first = ((self.scroll - INSET) / SONG_ROW).floor().max(0.0) as usize;
        let last = (((self.scroll + self.list_height) / SONG_ROW).ceil() as usize + 1).min(n);
        for i in first..last {
            let Some(pl) = self.players.as_ref().and_then(|l| l.get(i)).cloned() else { break };
            let y = top + INSET + i as f32 * SONG_ROW - self.scroll;
            let row = rect(INSET, y, WIDTH - INSET * 2.0, SONG_ROW);
            self.wash(p, t, row, Act::Player(i));
            let cover = rect(EDGE, y + (SONG_ROW - SLOT) / 2.0, SLOT, SLOT);
            // Asked for at the widget's size, as the docked player shares the copy.
            match self.image(p, &pl.img, COVER_DIP) {
                Some(b) => p.image(&b, cover, R_SMALL),
                None => {
                    p.fill(cover, R_SMALL, t.track, t.solid);
                    p.icon(Icon::Note, cover.left + SLOT / 2.0, y + SONG_ROW / 2.0, 14.0, t.faint);
                }
            }
            let (title, sub) = pl.lines();
            Self::row_text(p, t, &title, &sub, y, self.controls_player(&pl.id));
            if row.bottom > clip.top && row.top < clip.bottom {
                self.add(clip_rect(row, clip), Act::Player(i));
            }
        }
        p.unclip_soft(soft);
        self.scrollbar(p, t);
    }

    /// A row's two lines, with the bars at the right when `bars`.
    fn row_text(p: &Paint, t: &Theme, title: &str, sub: &str, y: f32, bars: bool) {
        let right = WIDTH - INSET - 8.0;
        let side = if bars {
            p.icon(Icon::Bars, right - 6.0, y + SONG_ROW / 2.0, 12.0, t.accent_text);
            12.0
        } else {
            0.0
        };
        let tw = right - side - 12.0 - TEXT_X;
        p.text(title, Font::Body, rect(TEXT_X, y + 5.5, tw, 17.0), t.text, Align::Left, true);
        p.text(sub, Font::Small, rect(TEXT_X, y + 22.5, tw, 16.0), t.muted, Align::Left, true);
    }

    /// Clips to the list: on glass it fades out at both ends instead of being cut off.
    fn clip_list(&self, p: &Paint, clip: D2D_RECT_F) -> bool {
        if self.sheet.is_none() {
            p.clip(clip);
            return false;
        }
        p.clip_soft(clip, FADE, (self.scroll / FADE).min(1.0))
    }

    /// The flyout's glass, as a piece with corners of `radius`.
    fn glass(&self, t: &Theme, radius: f32) -> glass::Glass {
        glass::Glass {
            dark: t.dark,
            radius,
            tint: if t.dark { t.dock.mix(t.text, 0.07) } else { t.dock.mix(Rgb(0xFFFFFF), 0.6) },
            frosted: self.frosted,
        }
    }

    /// The colours of what is on glass: whatever is passing behind takes some of their contrast.
    fn on_glass(t: &Theme) -> Theme {
        let ink = t.muted.mix(t.text, 0.5);
        // The dark theme's accents are no lighter than they need to be on its own background.
        let accent_text = if t.dark { t.accent_text.mix(t.text, 0.2) } else { t.accent_text };
        Theme { muted: ink, faint: ink, track: t.text, line: t.text, edge: t.text, solid: 0.14, accent_text, ..*t }
    }

    /// What floats above the rest (the volume pop-up and messages): glass too when the flyout is.
    fn popover(&self, p: &Paint, t: &Theme, r: D2D_RECT_F) {
        if self.sheet.is_none() || glass::draw(p, r, &self.glass(t, (r.bottom - r.top) / 2.0)).is_err() {
            popover(p, t, r);
        }
    }

    fn scrollbar(&self, p: &Paint, t: &Theme) {
        let content = self.content_height();
        let overflow = content - self.list_height;
        if overflow > 0.5 && self.list_height > 0.0 {
            let h = (self.list_height * self.list_height / content).max(20.0);
            let y = self.list_top + 3.0 + (self.list_height - 6.0 - h) * self.scroll / overflow;
            p.fill(rect(WIDTH - 5.0, y, 3.0, h), 1.5, t.muted, 0.4);
        }
    }

    // ---- The docked player ----------------------------------------------------------------------

    /// The player, top to bottom: the song (cover, title and artist, and the speaker button that
    /// opens the volume pop-up); the seek bar with
    /// the times under it; then shuffle, previous, play or pause, next and repeat, spread across the
    /// width.
    fn dock(&mut self, p: &Paint, t: &Theme, y0: f32, now: Instant) {
        self.foot(p, t, y0);
        let live = self.now.active;
        let dur = self.now.dur_ms;
        let can = if live { self.now.can } else { Can::default() };
        let dim = |on: bool, c: Rgb| if on { c } else { c.mix(t.dock, 0.55) };
        let (left, right) = (EDGE, ROW_END);

        // 1. The song: the cover, the title and artist, and the speaker at the right edge.
        let cover = rect(left, y0 + 1.0 + 12.0, COVER, COVER);
        let cy = cover.top + COVER / 2.0;
        let img = self.now.img.clone();
        match self.image(p, &img, COVER).filter(|_| live) {
            Some(b) => p.image(&b, cover, R_SMALL),
            None => {
                p.fill(cover, R_SMALL, t.track, t.solid);
                p.icon(Icon::Note, cover.left + COVER / 2.0, cy, ICON, t.faint);
            }
        }
        let (title, sub) = if !live {
            (tr("Nothing playing", "Nada sonando").to_string(), String::new())
        } else if self.now.name.is_empty() {
            let name = self.players.iter().flatten().find(|pl| pl.id == self.now.ctx).map(|pl| pl.name.clone());
            (name.unwrap_or_default(), self.now.artists.clone())
        } else {
            (self.now.name.clone(), self.now.artists.clone())
        };
        // The speaker's icon ends on the right edge, like the counts in the list.
        let speaker = icon_box(right - ICON / 2.0, cy);
        let tx = cover.right + 10.0;
        let tw = speaker.left - 6.0 - tx;
        let ty = if sub.is_empty() { cy - 8.5 } else { cy - 17.0 };
        p.text(&title, Font::BodyMedium, rect(tx, ty, tw, 17.0), t.text, Align::Left, true);
        p.text(&sub, Font::Small, rect(tx, cy + 1.0, tw, 16.0), t.muted, Align::Left, true);
        let vol = match self.drag {
            Some((Act::Volume, v)) => v,
            _ => self.volume,
        };
        let open = self.vol_open && can.volume;
        if open && !self.hot(Act::VolumeMenu) {
            wash(p, t, speaker, false);
        }
        self.button(p, t, speaker, Act::VolumeMenu, can.volume);
        let ink = if open || can.volume && self.hot(Act::VolumeMenu) { t.text } else { dim(can.volume, t.muted) };
        p.icon(if vol <= 0.001 { Icon::Mute } else { Icon::Volume }, speaker.left + CTRL / 2.0, cy, ICON, ink);

        // 2. Seek: the bar across the full width, the time so far and the song's length under it.
        // It can be clicked or dragged; under the pointer it shows its handle.
        let sy = cover.bottom + 14.0;
        let timed = live && dur > 0.0;
        let pos = match self.drag {
            Some((Act::Seek, v)) => v as f64 * dur,
            _ => self.now.position(now),
        };
        let frac = if timed { (pos / dur).clamp(0.0, 1.0) as f32 } else { 0.0 };
        self.seek_bar = (left, right);
        self.slider(p, t, (left, right), sy, frac, timed && can.seek && self.hot(Act::Seek));
        if timed && can.seek {
            self.add(rect(left - 6.0, sy - 8.0, right - left + 12.0, 16.0), Act::Seek);
        }
        let ty = sy + 6.0;
        if timed {
            p.text(&clock(pos), Font::Tiny, rect(left, ty, 60.0, 13.0), t.faint, Align::Left, true);
            p.text(&clock(dur), Font::Tiny, rect(right - 60.0, ty, 60.0, 13.0), t.faint, Align::Right, true);
        }

        // 3. The controls, evenly spread: play in the middle, and shuffle and repeat with their
        // icons on the ends of the seek bar.
        let cy = ty + 13.0 + 4.0 + PLAY / 2.0;
        let mid = WIDTH / 2.0;
        let gap = (right - left - ICON) / 4.0;
        let (first, last) = (left + ICON / 2.0, right - ICON / 2.0);
        let play = rect(mid - PLAY / 2.0, cy - PLAY / 2.0, PLAY, PLAY);
        // Shuffle and repeat: when on, the accent and a dot under the icon.
        let repeat = if self.now.repeat == 2 { Icon::RepeatOne } else { Icon::Repeat };
        for (cx, act, icon, on, able) in [
            (first, Act::Shuffle, Icon::Shuffle, self.now.shuffle, can.shuffle),
            (last, Act::Repeat, repeat, self.now.repeat > 0, can.repeat),
        ] {
            self.button(p, t, icon_box(cx, cy), act, able);
            let on = able && on;
            p.icon(icon, cx, cy, ICON, if on { t.accent_text } else { dim(able, t.muted) });
            if on {
                p.circle(cx, cy + 12.0, 1.5, t.accent_text, 1.0);
            }
        }
        for (cx, act, icon, able) in [(mid - gap, Act::Prev, Icon::Prev, can.prev), (mid + gap, Act::Next, Icon::Next, can.next)] {
            self.button(p, t, icon_box(cx, cy), act, able);
            p.icon(icon, cx, cy, ICON, dim(able, t.text));
        }
        let fill = if can.toggle { self.solid(t, t.dock, Act::Toggle) } else { t.text.mix(t.dock, 0.55) };
        // The one round control.
        p.circle(mid, cy, PLAY / 2.0, fill, 1.0);
        let glyph = if live && !self.now.paused { Icon::Pause } else { Icon::Play };
        p.icon(glyph, mid, cy, 14.0, t.dock);
        if can.toggle {
            self.add(play, Act::Toggle);
        }
    }

    /// The volume pop-up, above the player's speaker button: mute, the slider and the level.
    fn volume_menu(&mut self, p: &Paint, t: &Theme, dock: f32) {
        let r = rect(WIDTH - INSET - POP_W, dock - INSET - POP_H, POP_W, POP_H);
        self.popover(p, t, r);
        self.pop = Some((r, self.hits.len()));
        let cy = r.top + POP_H / 2.0;
        let vol = match self.drag {
            Some((Act::Volume, v)) => v,
            _ => self.volume,
        };
        let mute = icon_box(r.left + INSET + CTRL / 2.0, cy);
        self.button(p, t, mute, Act::Mute, true);
        p.icon(if vol <= 0.001 { Icon::Mute } else { Icon::Volume }, mute.left + CTRL / 2.0, cy, ICON, if self.hot(Act::Mute) { t.text } else { t.muted });
        let (v0, v1) = (mute.right + 6.0, r.right - 12.0 - 30.0 - 6.0);
        self.vol_bar = (v0, v1);
        self.slider(p, t, (v0, v1), cy, vol.clamp(0.0, 1.0), true);
        self.add(rect(v0 - 6.0, cy - 10.0, v1 - v0 + 12.0, 20.0), Act::Volume);
        let level = format!("{}%", (vol.clamp(0.0, 1.0) * 100.0).round() as u32);
        p.text(&level, Font::Tiny, rect(r.right - 12.0 - 30.0, cy - 7.0, 30.0, 14.0), t.faint, Align::Right, true);
    }

    /// A slider from `x.0` to `x.1`, filled to `frac`, with its handle when `handle`.
    fn slider(&self, p: &Paint, t: &Theme, x: (f32, f32), cy: f32, frac: f32, handle: bool) {
        p.fill(rect(x.0, cy - 2.0, x.1 - x.0, 4.0), 2.0, t.track, t.solid);
        let fx = x.0 + (x.1 - x.0) * frac;
        if frac > 0.0 {
            p.fill(rect(x.0, cy - 2.0, (fx - x.0).max(4.0), 4.0), 2.0, t.accent, 1.0);
        }
        if handle {
            p.circle(fx.clamp(x.0 + 6.0, x.1 - 6.0), cy, 6.0, t.text, 1.0);
        }
    }

    // ---- Settings -------------------------------------------------------------------------------

    /// Two groups under one rule, as in AccountSwitcher: the look, then the
    /// options. They are centred above the version and Quit, which are pinned to
    /// the foot of the flyout (as tall as on the players screen).
    fn settings(&mut self, p: &Paint, t: &Theme, top: f32, bottom: f32) {
        const ROW_H: f32 = 34.0;
        let rule_h = INSET + 1.0 + INSET;
        let rows = ROW_H * 6.0 + rule_h;
        let room = bottom - HEADER - 1.0 - top;
        let mut y = top + ((room - rows) / 2.0).max(INSET).round();
        let label = |s: &str, y: f32, w: f32| p.text(s, Font::Body, rect(EDGE, y, w, ROW_H), t.text, Align::Left, true);

        // Theme: the four words, the chosen one on a soft pill; no boxed track.
        label(tr("Theme", "Tema"), y, 100.0);
        let names = [tr("System", "Sistema"), tr("Light", "Claro"), tr("Dark", "Oscuro"), tr("Black", "Negro")];
        let widths: Vec<f32> = names.iter().map(|n| p.g.measure(n, Font::Label, 100.0).0.ceil() + 16.0).collect();
        // The last word ends on the margin; its pill, like every hover fill, reaches 8 past it.
        const GAP: f32 = 4.0;
        let mut x = ROW_END + 8.0 - widths.iter().sum::<f32>() - GAP * (names.len() - 1) as f32;
        for (i, (name, w)) in names.iter().zip(&widths).enumerate() {
            let r = rect(x, y + (ROW_H - 28.0) / 2.0, *w, 28.0);
            let act = Act::Theme(i as u8);
            let on = self.flags.theme == i as u8;
            if on {
                p.fill(r, R_CTRL, t.track, t.solid);
            } else {
                self.wash(p, t, r, act);
            }
            let ink = if on || self.hot(act) { t.text } else { t.muted };
            p.text(name, Font::Label, r, ink, Align::Center, true);
            self.add(r, act);
            x += w + GAP;
        }
        y += ROW_H;

        // Accent: squares like the tick boxes under them, the chosen one ticked.
        label("Color", y, 120.0);
        let n = gfx::ACCENTS.len();
        let step = 28.0;
        let cy = y + ROW_H / 2.0;
        for (i, (c, _)) in gfx::ACCENTS.iter().enumerate() {
            let cx = ROW_END - 8.0 - (n - 1 - i) as f32 * step;
            let act = Act::Accent(i);
            let r = icon_box(cx, cy);
            self.wash(p, t, r, act);
            p.fill(rect(cx - 8.0, cy - 8.0, 16.0, 16.0), R_SMALL, *c, 1.0);
            if self.flags.accent == i {
                tick(p, cx, cy);
            }
            self.add(r, act);
        }
        y += ROW_H;

        let tick_row = |ui: &mut Ui, y: f32, text: &str, act: Act, on: bool| {
            let row = rect(INSET, y, WIDTH - INSET * 2.0, ROW_H);
            ui.wash(p, t, row, act);
            label(text, y, 200.0);
            tick_box(p, t, ROW_END, y + ROW_H / 2.0, on, ui.hot(act));
            ui.add(row, act);
        };
        for (text, act, on) in [(tr("Cover color", "Color de portada"), Act::CoverColour, self.flags.cover_colour), (tr("Glass", "Cristal"), Act::Glass, self.flags.glass)] {
            tick_row(self, y, text, act, on);
            y += ROW_H;
        }

        y += INSET;
        p.fill(rect(EDGE, y, WIDTH - EDGE * 2.0, 1.0), 0.0, t.line, t.solid);
        y += 1.0 + INSET;

        let ticks = [
            // The song's title on the taskbar widget.
            (tr("Song title", "T\u{ed}tulo de la canci\u{f3}n"), Act::BandText, self.flags.band_text),
            (tr("Start with Windows", "Iniciar con Windows"), Act::Startup, self.flags.startup),
        ];
        for (text, act, on) in ticks {
            tick_row(self, y, text, act, on);
            y += ROW_H;
        }

        // Footer: the version and Quit, on the same bar as the player on the other screens.
        let fy = bottom - HEADER;
        self.foot(p, t, fy - 1.0);
        let version = concat!("Aux Universal ", env!("CARGO_PKG_VERSION"));
        p.text(version, Font::Small, rect(EDGE, fy, ROW_END - EDGE, HEADER), t.faint, Align::Left, true);
        let qw = 8.0 + ICON + 6.0 + p.g.measure(tr("Quit", "Salir"), Font::Label, 100.0).0.ceil() + 8.0;
        let quit = rect(ROW_END + 8.0 - qw, fy + (HEADER - 28.0) / 2.0, qw, 28.0);
        self.wash(p, t, quit, Act::Quit);
        // Quiet until under the pointer.
        let ink = if self.hot(Act::Quit) { t.text } else { t.muted };
        p.icon(Icon::Power, quit.left + 8.0 + ICON / 2.0, fy + HEADER / 2.0, ICON, ink);
        p.text(tr("Quit", "Salir"), Font::Label, rect(quit.left + 30.0, quit.top, qw - 30.0 - 8.0 + 2.0, 28.0), ink, Align::Left, true);
        self.add(quit, Act::Quit);
    }
}

/// The one hover fill, for rows and buttons on any surface, and its stronger one while pressed.
fn wash(p: &Paint, t: &Theme, r: D2D_RECT_F, held: bool) {
    let a = if t.dark { 0.07 } else { 0.06 };
    p.fill(r, R_CTRL, t.text, if held { a * 2.0 } else { a });
}

/// The square an icon button takes up, centred on (cx, cy).
fn icon_box(cx: f32, cy: f32) -> D2D_RECT_F {
    rect(cx - CTRL / 2.0, cy - CTRL / 2.0, CTRL, CTRL)
}

/// What floats above the rest (the volume pop-up and messages): a raised surface with an edge and
/// a soft shadow.
fn popover(p: &Paint, t: &Theme, r: D2D_RECT_F) {
    for s in 1..=4 {
        let s = s as f32 * 1.5;
        let shadow = D2D_RECT_F { left: r.left - s, top: r.top - s + 3.0, right: r.right + s, bottom: r.bottom + s + 3.0 };
        p.fill(shadow, R_POP + s, Rgb(0), if t.dark { 0.06 } else { 0.035 });
    }
    p.fill(r, R_POP, if t.dark { t.dock.mix(t.text, 0.05) } else { Rgb(0xFFFFFF) }, 1.0);
    p.outline(r, R_POP, t.edge.mix(t.text, 0.06), 1.0, 1.0);
}

/// The tick on a filled 16-unit square: dark, which reads on every accent.
fn tick(p: &Paint, cx: f32, cy: f32) {
    p.polyline(&[(cx - 3.8, cy + 0.2), (cx - 1.1, cy + 2.9), (cx + 3.8, cy - 2.7)], Rgb(0x111113), 1.75);
}

/// A tick box whose right edge is at `right`, centred on `cy`: filled with the accent and ticked
/// when on, an outline (darker under the pointer) when off.
fn tick_box(p: &Paint, t: &Theme, right: f32, cy: f32, on: bool, hot: bool) {
    let r = rect(right - 16.0, cy - 8.0, 16.0, 16.0);
    if on {
        p.fill(r, R_SMALL, t.accent, 1.0);
        tick(p, right - 8.0, cy);
    } else {
        let edge = if hot { t.muted } else { t.faint };
        p.outline(r, R_SMALL, edge, 1.0, 1.0);
    }
}

fn clip_rect(r: D2D_RECT_F, c: D2D_RECT_F) -> D2D_RECT_F {
    D2D_RECT_F { left: r.left, right: r.right, top: r.top.max(c.top), bottom: r.bottom.min(c.bottom) }
}

/// m:ss, or h:mm:ss for an hour or more.
pub fn clock(ms: f64) -> String {
    let s = (ms.max(0.0) / 1000.0).floor() as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}
