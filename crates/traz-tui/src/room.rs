//! Cuby's room: what a project did, as things to walk to.
//!
//! There is a book for every decision, a firefly for every bug that was fixed,
//! a plant that grows with the features, and the notes on a board. While Claude
//! Code works, Cuby types along at its desk, and what is saved flies to its
//! place. All of it comes from the memory: nothing is made up, and nothing needs
//! care. [`crate::room_view`] draws it.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::Result;
use chrono::{DateTime, TimeDelta, Utc};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::style::Color;
use serde::{Deserialize, Serialize};
use traz_core::{Event, NoteState, TrazConfig};
use traz_db::{Db, MAX_FIELD_LEN};
use traz_integrations::hooks::{OpenTurn, open_turns};

use crate::app::{App, AppMode, in_one_line};
use crate::cuby::{complaint, is_tired, last_saved};
use crate::facts::{Facts, THINGS, Thing, how_long, since, today, without_number};
use crate::input::{PASTE_IGNORED, typed_char};
use crate::pixels::{Eyes, is_light};
use crate::ui::page_below;

/// Things move this often.
pub const FRAME: Duration = Duration::from_millis(80);

const fn seconds(n: u64) -> u64 {
    n * 1000 / FRAME.as_millis() as u64
}

/// After so long without a key, Cuby goes back to what it was doing…
const PATIENCE: u64 = seconds(8);
/// …or, if there is nothing to do, back to its rug.
const LONG_PATIENCE: u64 = seconds(60);

/// How often to look at what Claude Code is doing.
const LOOK_EVERY: Duration = Duration::from_secs(1);

/// Somebody was away if they did not look for so long.
const AWAY: TimeDelta = TimeDelta::minutes(10);

/// How often to note that somebody is here.
const VISIT: TimeDelta = TimeDelta::minutes(1);

/// Cuby is small until it remembers so many things.
pub const GROWN_UP: usize = 20;

/// The most memories that Ask finds.
const ANSWERS: u32 = 8;

/// Characters in a name.
const MAX_NAME: usize = 12;

// ── The Cuby of a project ───────────────────────────────────────────

const NAMES: [&str; 16] = [
    "Taco", "Bit", "Nimbus", "Rosie", "Merlin", "Mochi", "Waffle", "Ziggy", "Pepper", "Cosmo",
    "Kiwi", "Biscuit", "Olive", "Pico", "Sunny", "Bean",
];

/// The colours that a Cuby can have: the name, and how it looks on a dark and on
/// a light background. Yellow and red are for what is wrong.
pub const COLORS: [(&str, Color, Color); 6] = [
    ("blue", Color::Rgb(137, 180, 250), Color::Rgb(30, 102, 245)),
    ("peach", Color::Rgb(250, 179, 135), Color::Rgb(254, 100, 11)),
    ("green", Color::Rgb(166, 227, 161), Color::Rgb(64, 160, 43)),
    ("mauve", Color::Rgb(203, 166, 247), Color::Rgb(136, 57, 239)),
    ("pink", Color::Rgb(245, 194, 231), Color::Rgb(234, 118, 203)),
    ("teal", Color::Rgb(148, 226, 213), Color::Rgb(23, 146, 153)),
];

/// Every project has its own Cuby, with a name and a colour that stay the same.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pet {
    pub name: String,
    /// One of [`COLORS`].
    pub color: usize,
    /// The folder of the project. None for the memory that is not in one.
    pub project: Option<String>,
}

impl Default for Pet {
    fn default() -> Self {
        Self {
            name: "Cuby".into(),
            color: 0,
            project: None,
        }
    }
}

impl Pet {
    /// Its colour, so that it can be seen on this background.
    pub fn color_on(&self, background: Color) -> Color {
        let (_, on_dark, on_light) = COLORS[self.color];
        match is_light(background) {
            true => on_light,
            false => on_dark,
        }
    }

    /// The one that belongs to the memory at `db`, with the name and the colour
    /// that it has in the settings, if it was given any.
    fn new(db: &Path, config: Option<&TrazConfig>) -> Self {
        let memory = db.parent().filter(|dir| dir.ends_with(".traz"));
        let project = memory.and_then(Path::parent).and_then(Path::file_name);
        let mut pet = Self::default();
        if let Some(project) = project.map(|name| name.to_string_lossy().into_owned()) {
            // FNV-1a: the same on every computer and in every version. On Windows
            // "Shop" is the folder "shop", however somebody typed it.
            let small = project.to_lowercase();
            let hash = small.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
                (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
            });
            pet = Self {
                name: NAMES[(hash % 16) as usize].into(),
                color: (hash >> 32) as usize % COLORS.len(),
                project: Some(project),
            };
        }
        let Some(config) = config else {
            return pet;
        };
        let name = config.cuby_name.as_deref().unwrap_or_default().trim();
        let name = name.chars().filter(|c| !c.is_control()).take(MAX_NAME);
        let name = name.collect::<String>();
        if !name.trim().is_empty() {
            pet.name = name.trim().into();
        }
        if let Some(chosen) = &config.cuby_color {
            let chosen = COLORS.iter().position(|(name, ..)| name == chosen);
            pet.color = chosen.unwrap_or(pet.color);
        }
        pet
    }
}

// ── Where things are ────────────────────────────────────────────────

/// Where Cuby stands, as the left end of it in pixels of the room.
const RUG: i32 = 48;
const DOOR: i32 = 60;
/// From here it jumps onto its seat behind the desk.
const DESK: i32 = 75;
/// The floor, and the seat, as the top of Cuby.
pub const FLOOR: i32 = 19;
const SEAT: (i32, i32) = (81, 8);
/// The way up, and whether the desk is in front of Cuby by then.
const JUMP: [(i32, i32, bool); 5] = [
    (77, 14, false),
    (78, 9, false),
    (79, 5, false),
    (80, 4, true),
    (81, 6, true),
];
/// How high it jumps for joy, picture by picture.
const JOY: [i32; 12] = [0, 2, 3, 3, 2, 0, 0, 2, 3, 3, 2, 0];

impl Thing {
    /// Where Cuby stands to look at it, and in which direction. The notes hang
    /// over its desk.
    fn stop(self) -> (i32, i32) {
        match self {
            Thing::Books => (14, 0),
            Thing::Fireflies => (45, -1),
            Thing::Plant => (50, 1),
            Thing::Notes => (SEAT.0, 0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Place {
    #[default]
    Floor,
    /// On this step of [`JUMP`], up or down.
    Jump(usize),
    Seat,
}

/// Something new on its way from the laptop to its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Flight {
    pub thing: Thing,
    /// How many there are more of it. They count when it lands.
    more: usize,
    pub frame: u64,
}

/// How long it flies, in pictures.
pub const FLIGHT: u64 = 18;

// ── What Cuby says and what the keys are for ────────────────────────

/// Something to say for a while, in a few lengths.
struct Speech {
    forms: Vec<String>,
    /// For so many pictures more.
    left: u64,
    when: When,
}

/// When Cuby says something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum When {
    /// At once and to the end: it is about what the user just did.
    Reply,
    /// At once, until there is something newer to say.
    Now,
    /// When what came before is said.
    Later,
}

/// What is typed at the moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// A question to the memory.
    Question,
    /// Something to remember.
    Food,
    Name,
}

pub struct Typing {
    pub what: Ask,
    pub text: String,
}

impl Typing {
    /// Add text as one line, as much of it as can be saved.
    fn push(&mut self, text: &str) {
        let most = match self.what {
            Ask::Name => MAX_NAME,
            Ask::Question | Ask::Food => MAX_FIELD_LEN,
        };
        for c in text.chars() {
            let c = if c.is_whitespace() { ' ' } else { c };
            let is_double = c == ' ' && (self.text.is_empty() || self.text.ends_with(' '));
            let size = match self.what {
                Ask::Name => self.text.chars().count() + 1,
                Ask::Question | Ask::Food => self.text.len() + c.len_utf8(),
            };
            if size <= most && !c.is_control() && !is_double {
                self.text.push(c);
            }
        }
    }
}

/// What the memory has about a question.
pub struct Answer {
    question: String,
    /// The best match first.
    pub events: Vec<Event>,
}

impl Answer {
    fn sentence(&self) -> String {
        match self.events.len() {
            0 => "I remember nothing about that.".into(),
            1 => "I remember this about it.".into(),
            n => format!("I remember {n} things about it."),
        }
    }
}

/// The state of the room.
#[derive(Default)]
pub struct Room {
    pub pet: Pet,
    pub facts: Facts,
    /// How many there are of each thing.
    counts: [usize; 4],
    /// The titles of the events that Cuby talks about.
    titles: HashMap<i64, String>,

    /// The thing that the user walked to.
    pub near: Option<Thing>,
    /// The selected one of the memories below the room.
    pub selected: Option<i64>,
    pub typing: Option<Typing>,
    pub answer: Option<Answer>,
    /// Which of the stories comes next.
    story: usize,
    backed_up: Option<Instant>,

    /// When somebody was here last.
    seen: Option<DateTime<Utc>>,
    /// What Claude Code is working on.
    pub work: Option<OpenTurn>,
    looked: Option<Instant>,

    /// The number of the picture, and when it was drawn. Without a time the
    /// room is not on the screen.
    pub frame: u64,
    clock: Option<Instant>,
    /// When the last key came.
    touched: u64,
    x: i32,
    place: Place,
    step: usize,
    look: i32,
    /// Something surprised Cuby, for so many pictures more.
    surprised: u64,
    /// The picture of [`JOY`] while it jumps, and until when Cuby stays glad.
    joy: Option<usize>,
    glad: u64,
    pub flights: VecDeque<Flight>,
    /// What landed last, and when.
    landed: Option<(Thing, u64)>,
    /// Something to eat falls down, and the hearts of petting go up.
    pub treat: Option<u64>,
    pub hearts: Option<u64>,
    speech: VecDeque<Speech>,
}

impl Room {
    // ── What there is to see ──

    /// How many of a thing the room shows. What still flies does not count.
    pub fn count(&self, thing: Thing) -> usize {
        let flying = self.flights.iter().filter(|flight| flight.thing == thing);
        let count = self.counts[thing as usize];
        count.saturating_sub(flying.map(|flight| flight.more).sum())
    }

    /// The upper left corner of Cuby, and whether it is behind the desk.
    pub fn cuby(&self) -> (i32, i32, bool) {
        let joy = self.joy.map_or(0, |n| JOY[n]);
        let walks = i32::from(self.step > 0) * (self.frame % 2) as i32;
        match self.place {
            Place::Floor => (self.x, FLOOR - joy - walks, false),
            Place::Jump(n) => JUMP[n],
            Place::Seat => {
                let types = i32::from(self.is_typing_along()) * (self.frame / 2 % 2) as i32;
                (SEAT.0, SEAT.1 - joy / 2 + types, true)
            }
        }
    }

    /// Where Cuby is while it stays there, for the part of the room to show.
    pub fn place(&self) -> (i32, i32) {
        match self.place {
            Place::Floor => (self.x, FLOOR),
            Place::Jump(n) => (JUMP[n].0, JUMP[n].1),
            Place::Seat => SEAT,
        }
    }

    pub fn step(&self) -> usize {
        self.step
    }

    pub fn is_small(&self) -> bool {
        self.facts.total < GROWN_UP
    }

    /// Whether the laptop is on.
    pub fn is_lit(&self) -> bool {
        self.work.is_some() || !self.flights.is_empty()
    }

    /// Whether Cuby types along with Claude Code.
    pub fn is_typing_along(&self) -> bool {
        self.place == Place::Seat
            && self.work.is_some()
            && self.flights.is_empty()
            && self.near.is_none()
    }

    /// Whether there is something behind the thing that Cuby stands at.
    fn can_open(&self) -> bool {
        // The page with the notes also says how to write the first one.
        let has_some = |thing| thing == Thing::Notes || self.count(thing) > 0;
        self.near.is_some_and(has_some)
    }

    /// Whether the thing got something new a moment ago.
    pub fn is_new(&self, thing: Thing) -> bool {
        self.landed.is_some_and(|(landed, _)| landed == thing)
    }

    /// The thing on which something landed just now, and how many pictures ago.
    pub fn just_landed(&self) -> Option<(Thing, u64)> {
        let (thing, at) = self.landed?;
        Some((thing, self.frame - at)).filter(|(_, age)| *age < 12)
    }

    /// Where Cuby looks: -1 is to the left, 1 to the right.
    pub fn look(&self) -> i32 {
        let is_idle = self.near.is_none() && self.landed.is_none() && self.typing.is_none();
        match (self.place, self.frame / 40 % 9) {
            // It looks around a little.
            (Place::Floor, 3) if is_idle && self.step == 0 => -1,
            (Place::Floor, 6) if is_idle && self.step == 0 => 1,
            _ => self.look,
        }
    }

    /// Whether its eyes are closed for a moment.
    pub fn blinks(&self) -> bool {
        self.frame % 47 < 2
    }

    fn eyes(&self, is_asleep: bool) -> Eyes {
        let stands = self.step == 0 && !matches!(self.place, Place::Jump(_));
        let is_near = self.near.is_some_and(|thing| self.count(thing) > 0);
        let is_glad = self.glad > self.frame || !self.flights.is_empty();
        let answer = self.answer.as_ref().filter(|_| self.near.is_none());
        let knows_nothing = answer.is_some_and(|answer| answer.events.is_empty());
        if self.surprised > 0 || self.typing.is_some() || knows_nothing {
            Eyes::Wide
        } else if is_glad || (stands && (is_near || self.landed.is_some())) {
            Eyes::Happy
        } else if self.is_typing_along() {
            Eyes::Down
        } else if is_asleep && self.sleeps_if_tired() {
            Eyes::Closed
        } else {
            Eyes::Open
        }
    }

    /// Whether nothing keeps Cuby awake.
    fn sleeps_if_tired(&self) -> bool {
        let is_alone = self.frame - self.touched > seconds(20);
        let is_idle = self.near.is_none() && self.speech.is_empty();
        is_alone && is_idle && self.place == Place::Floor && self.step == 0
    }

    // ── What moves ──

    /// The time goes on by one picture.
    fn tick(&mut self) {
        self.frame += 1;
        self.surprised = self.surprised.saturating_sub(1);
        self.joy = self.joy.map(|n| n + 1).filter(|n| *n < JOY.len());
        if let Some(speech) = self.speech.front_mut() {
            speech.left = speech.left.saturating_sub(1);
            if speech.left == 0 {
                self.speech.pop_front();
            }
        }
        self.landed = self.landed.filter(|(_, at)| self.frame - at < seconds(5));
        self.hearts = self.hearts.map(|n| n + 1).filter(|n| *n < 20);
        self.treat = self.treat.map(|n| n + 1).filter(|n| *n < 9);
        if self.treat == Some(8) {
            self.cheer();
        }
        if let Some(flight) = self.flights.front_mut() {
            flight.frame += 1;
            if flight.frame >= FLIGHT {
                self.land();
            }
        }
        let is_busy = self.is_lit() || self.landed.is_some();
        let patience = if is_busy { PATIENCE } else { LONG_PATIENCE };
        if self.frame - self.touched > patience {
            self.near = None;
        }
        self.walk();
    }

    /// Cuby jumps, and stays glad for a while.
    fn cheer(&mut self) {
        self.joy = Some(0);
        self.glad = self.frame + seconds(3);
    }

    /// The first of the flights is in its place.
    fn land(&mut self) {
        let Some(flight) = self.flights.pop_front() else {
            return;
        };
        self.landed = Some((flight.thing, self.frame));
        // That it is on its way is not to be said any more. The rest is, and the
        // reply to a key even before this.
        self.speech.retain(|speech| speech.when != When::Now);
        let is_reply = |speech: &&Speech| speech.when == When::Reply;
        let replies = self.speech.iter().take_while(is_reply).count();
        let landed = Speech {
            forms: vec![flight.thing.landed(self.count(flight.thing))],
            left: seconds(5),
            when: When::Now,
        };
        self.speech.insert(replies, landed);
        self.cheer();
    }

    /// Cuby goes one step to where it wants to be. The user's keys come first,
    /// then what is new, then the work.
    fn walk(&mut self) {
        const PACE: i32 = 3;
        if self.surprised > 0 {
            return;
        }
        let landed = self.landed.filter(|_| self.flights.is_empty());
        // From its seat Cuby first sees off what flies.
        let is_sitting = self.place != Place::Floor && !self.flights.is_empty();
        let (to, look) = match self.near.or(landed.map(|(thing, _)| thing)) {
            Some(thing) => thing.stop(),
            None if self.work.is_some() || is_sitting => (SEAT.0, 0),
            None => (RUG, 0),
        };
        let to_seat = to == SEAT.0;
        self.place = match (self.place, to_seat) {
            (Place::Floor, _) => {
                let to = if to_seat { DESK } else { to };
                let by = (to - self.x).clamp(-PACE, PACE);
                self.x += by;
                self.look = if by == 0 { look } else { by.signum() };
                self.step = match by {
                    0 => 0,
                    _ => 1 + (self.frame % 2) as usize,
                };
                match by == 0 && to_seat {
                    true => Place::Jump(0),
                    false => Place::Floor,
                }
            }
            (Place::Jump(n), true) if n + 1 < JUMP.len() => Place::Jump(n + 1),
            (Place::Jump(_), true) => Place::Seat,
            (Place::Jump(0), false) => Place::Floor,
            (Place::Jump(n), false) => Place::Jump(n - 1),
            (Place::Seat, false) => Place::Jump(JUMP.len() - 1),
            (Place::Seat, true) => Place::Seat,
        };
    }

    // ── What Cuby says ──

    /// Say something now, for so many seconds, and forget the rest. Only the
    /// reply to a key comes first.
    fn say(&mut self, time: u64, forms: Vec<String>) {
        self.speech.retain(|speech| speech.when == When::Reply);
        self.speak(When::Now, time, forms);
    }

    /// Say something after that.
    fn say_next(&mut self, time: u64, forms: Vec<String>) {
        self.speak(When::Later, time, forms);
    }

    /// Say something about what the user just did.
    fn reply(&mut self, time: u64, forms: Vec<String>) {
        self.speech.clear();
        self.speak(When::Reply, time, forms);
    }

    fn speak(&mut self, when: When, time: u64, forms: Vec<String>) {
        let left = seconds(time);
        self.speech.push_back(Speech { forms, left, when });
    }

    /// What Cuby says about a thing: the newest that it stands for.
    fn about(&self, thing: Thing, note: Option<&str>) -> Vec<String> {
        let newest = match thing {
            Thing::Notes => note,
            _ => {
                let newest = self.facts.events(thing).last();
                newest
                    .and_then(|id| self.titles.get(id))
                    .map(String::as_str)
            }
        };
        match newest {
            _ if self.count(thing) == 0 => thing.explained().map(String::from).into(),
            Some(title) if thing == Thing::Notes => vec![format!("On top: {title}")],
            Some(title) => vec![format!("The newest: {title}")],
            None => vec![thing.label(self.count(thing))],
        }
    }

    // ── What happens ──

    /// What Claude Code does now.
    fn see_claude(&mut self, turns: Vec<OpenTurn>) {
        let now = turns.iter().find(|turn| turn.is_working).cloned();
        match (&self.work, &now) {
            (None, Some(_)) => {
                self.surprised = 9;
                self.joy = Some(0);
                self.say(2, vec!["Claude Code starts to work!".into()]);
            }
            // A turn that ended is gone. One that is still there was stopped.
            (Some(work), None) if turns.iter().all(|turn| turn.chat != work.chat) => {
                self.glad = self.frame + seconds(4);
                self.say_next(6, vec!["Claude Code is done.".into()]);
            }
            _ => {}
        }
        self.work = now;
    }

    /// Something was saved. What there is more of than `before` flies to its
    /// place; about the rest Cuby `says` something.
    fn see_news(&mut self, before: [usize; 4], says: Option<Vec<String>>) {
        let grown: Vec<_> = THINGS
            .into_iter()
            .map(|thing| (thing, self.counts[thing as usize]))
            .filter(|(thing, count)| *count > before[*thing as usize])
            .map(|(thing, count)| (thing, count - before[thing as usize]))
            .collect();
        if let Some((thing, more)) = grown.first() {
            let came = thing.came(*more);
            self.say(2, vec![format!("Got it! {came}"), came]);
        } else if let Some(says) = says {
            self.say(6, says);
            self.cheer();
        }
        self.flights
            .extend(grown.into_iter().map(|(thing, more)| Flight {
                thing,
                more,
                frame: 0,
            }));
    }

    /// Cuby is not small any more if there were less memories `before`.
    fn grow_up(&mut self, before: usize) {
        if before < GROWN_UP && !self.is_small() {
            let grown_up = format!("{} memories! I have grown up.", self.facts.total);
            self.say_next(6, vec![grown_up]);
        }
    }

    // ── The keys ──

    /// Walk to the next thing on the left (-1) or on the right (1).
    fn go(&mut self, by: isize) {
        let (x, _) = self.place();
        let now = self
            .near
            .and_then(|near| THINGS.iter().position(|t| *t == near));
        let next = match now {
            Some(n) => n.saturating_add_signed(by).min(THINGS.len() - 1),
            None if by < 0 => {
                let left = THINGS.iter().rposition(|thing| thing.stop().0 < x);
                left.unwrap_or_default()
            }
            None => {
                let right = THINGS.iter().position(|thing| thing.stop().0 > x);
                right.unwrap_or(THINGS.len() - 1)
            }
        };
        self.near = Some(THINGS[next]);
        self.selected = None;
        self.speech.clear();
    }
}

// ── The room and the memory ─────────────────────────────────────────

/// Whether the room is on the screen.
fn is_open(app: &App) -> bool {
    page_below(app) == AppMode::Cuby
}

/// Whether typing goes into a text here, so that keys are not commands.
pub fn is_typing(app: &App) -> bool {
    app.mode == AppMode::Cuby && app.room.typing.is_some()
}

/// Cuby's eyes on this page, without the blinking.
pub fn eyes(app: &App) -> Eyes {
    match app.watch.stopped {
        Some(_) => Eyes::Dead,
        None => app.room.eyes(is_tired(app)),
    }
}

/// The place of the selected memory among them.
pub fn row(app: &App) -> Option<usize> {
    let id = app.room.selected?;
    listed(app).iter().position(|event| event.id == Some(id))
}

/// Select the next of the memories below the room, or the one before.
fn select(app: &mut App, down: bool) {
    let row = match (row(app), down) {
        (None, true) => Some(0),
        (Some(row), true) => Some((row + 1).min(listed(app).len() - 1)),
        (row, false) => row.and_then(|row| row.checked_sub(1)),
    };
    app.room.selected = row.and_then(|row| listed(app).get(row)?.id);
    app.room.near = None;
}

/// The keys that are most useful right now.
pub fn hints(app: &App) -> &'static str {
    let room = &app.room;
    match &room.typing {
        Some(typing) if typing.what == Ask::Question => return "Enter Ask  •  Esc Cancel",
        Some(_) => return "Enter Save  •  Esc Cancel",
        None => {}
    }
    match (&room.answer, room.near, room.selected) {
        _ if room.can_open() => {
            "←/→ Walk  •  Enter Open  •  a Ask  •  f Feed  •  b Backup  •  p Pet  •  ? All keys"
        }
        (_, Some(_), _) | (None, None, None) => {
            "←/→ Walk  •  a Ask  •  f Feed  •  b Backup  •  p Pet  •  ? All keys"
        }
        (Some(answer), ..) if answer.events.is_empty() => "a Ask  •  Esc Close  •  ? All keys",
        (Some(_), ..) => "↑/↓ Select  •  Enter Open  •  a Ask  •  Esc Close  •  ? All keys",
        (None, ..) => "↑/↓ Select  •  Enter Open  •  Esc Back  •  ? All keys",
    }
}

/// What Cuby says, in a few lengths, and whether that is good.
pub fn sentence(app: &App) -> (Vec<String>, bool) {
    let room = &app.room;
    let speech = room.speech.front();
    let is_reply = speech.is_some_and(|speech| speech.when == When::Reply);
    if let Some(stopped) = app.watch.stopped
        // First what the user asks for.
        && !(is_reply || room.answer.is_some() || room.near.is_some())
    {
        return (complaint(stopped), false);
    }
    let mut notes = app.notes.all.iter();
    let note = notes.find(|note| note.state() == NoteState::Open);
    let note = note.map(|note| note.title.as_str());
    let quiet = last_saved(app).map(|at| how_long(Utc::now() - at));
    // What the user did last comes first: walking after a question, too.
    let forms = match (speech, room.near, &room.answer, &room.work) {
        (Some(speech), ..) => speech.forms.clone(),
        (_, Some(thing), ..) => room.about(thing, note),
        (_, _, Some(answer), _) => vec![answer.sentence()],
        (.., Some(work)) => {
            let files = match work.files.len() {
                0 => return (vec!["Claude Code is working.".into()], true),
                1 => "1 file".into(),
                n => format!("{n} files"),
            };
            vec![
                format!("Claude Code is working: {files} so far"),
                format!("Claude Code is working: {files}"),
                format!("Claude Code: {files}"),
            ]
        }
        _ if room.facts.total == 0 => vec![
            "Make a commit, or press f to feed me a memory.".into(),
            "Press f to feed me a memory.".into(),
        ],
        _ if room.eyes(is_tired(app)) == Eyes::Closed => {
            let quiet = quiet.unwrap_or_default();
            vec![format!("Zzz… Nothing new for {quiet}."), "Zzz…".into()]
        }
        _ => {
            let things = match room.facts.total {
                1 => "I remember 1 thing".into(),
                n => format!("I remember {n} things"),
            };
            let project = room.pet.project.as_ref();
            let whole = project.map(|project| format!("{things} about {project}."));
            whole.into_iter().chain([format!("{things}.")]).collect()
        }
    };
    (forms, true)
}

/// More about what Cuby says, in a few lengths: what the question was, or what
/// Claude Code works on.
pub fn under(app: &App) -> Option<Vec<String>> {
    let room = &app.room;
    if !room.speech.is_empty() || room.near.is_some() {
        return None;
    }
    if let Some(answer) = &room.answer {
        return Some(vec![answer.question.clone()]);
    }
    let is_fine = app.watch.stopped.is_none();
    let work = room.work.as_ref().filter(|_| is_fine)?;
    if work.files.is_empty() {
        return work.title.clone().map(|title| vec![title]);
    }
    // The latest first. Those that do not fit are counted.
    let files: Vec<&str> = work.files.iter().rev().map(String::as_str).collect();
    let forms = (1..=files.len().min(6)).rev().map(|n| {
        let shown = files[..n].join("   ");
        match files.len() - n {
            0 => shown,
            more => format!("{shown}   +{more}"),
        }
    });
    Some(forms.collect())
}

/// The project and how long it has been going on, for the header.
pub fn project_and_day(app: &App) -> String {
    let project = app.room.pet.project.as_ref();
    let project = project.map(|name| crate::timeline::clip(name, 32));
    let day = app.room.facts.day(today());
    let parts = project.into_iter().chain(day.map(|n| format!("day {n}")));
    parts.collect::<Vec<_>>().join("  ")
}

/// The memories below the room: the answer, or the newest ones.
pub fn listed(app: &App) -> &[Event] {
    match &app.room.answer {
        Some(answer) => &answer.events,
        None => &app.all_events,
    }
}

/// The events behind a thing, newest first.
pub async fn events_of(db: &Db, thing: Thing) -> Result<Vec<Event>> {
    let facts = Facts::new(&db.headlines().await?);
    db.events_with(facts.events(thing)).await
}

/// Count everything again. Returns what happened since `seen`.
async fn recount(app: &mut App, seen: Option<DateTime<Utc>>) -> Result<Option<Vec<String>>> {
    let headlines = app.db.headlines().await?;
    let facts = Facts::new(&headlines);
    let newest = THINGS
        .iter()
        .filter_map(|thing| facts.events(*thing).last());
    let told: Vec<i64> = newest.copied().chain(facts.first.map(|f| f.0)).collect();
    let told = app.db.events_with(&told).await?;
    let room = &mut app.room;
    room.titles = told
        .into_iter()
        .filter_map(|event| Some((event.id?, without_number(&event.title).into())))
        .collect();
    room.counts = THINGS.map(|thing| match thing {
        Thing::Notes => app.notes.open_count(),
        _ => facts.events(thing).len(),
    });
    room.facts = facts;
    if let Some(answer) = &mut room.answer {
        // What was deleted is no answer any more.
        let ids: HashSet<i64> = headlines.iter().map(|h| h.id).collect();
        let is_there = |event: &Event| event.id.is_some_and(|id| ids.contains(&id));
        answer.events.retain(is_there);
    }
    if row(app).is_none() {
        app.room.selected = None;
    }
    // It can have another name by now. While somebody still writes the settings,
    // it keeps the one it has.
    if let Ok(config) = settings(app) {
        app.room.pet = Pet::new(app.db.path(), Some(&config));
    }
    Ok(seen.and_then(|seen| since(&headlines, seen)))
}

/// Find out which Cuby this project has.
pub fn meet(app: &mut App) {
    app.room.pet = Pet::new(app.db.path(), settings(app).ok().as_ref());
}

/// The settings of the project, as they are now.
fn settings(app: &App) -> Result<TrazConfig> {
    TrazConfig::load(app.db.path().to_path_buf())
}

/// Take in what other programs wrote while the room is on the screen.
pub async fn refresh(app: &mut App) -> Result<()> {
    if !is_open(app) || app.room.clock.is_none() {
        return Ok(());
    }
    let (before, total, last) = {
        let room = &app.room;
        (room.counts, room.facts.total, room.facts.last_id)
    };
    recount(app, None).await?;
    let is_new = app.room.facts.last_id > last;
    let says = app.news().filter(|_| is_new).map(|news| news.says.clone());
    app.room.see_news(before, says);
    app.room.grow_up(total);
    note_visit(app);
    Ok(())
}

/// Let the time in the room go on. Called before each picture, on every page:
/// this is also where somebody comes in, or leaves.
pub async fn live(app: &mut App) {
    if !is_open(app) {
        leave(app);
        return;
    }
    if app.room.looked.is_none_or(|at| at.elapsed() >= LOOK_EVERY) {
        let turns = app.db.path().parent().map(open_turns).unwrap_or_default();
        match app.room.clock {
            Some(_) => app.room.see_claude(turns),
            None => app.room.work = turns.into_iter().find(|turn| turn.is_working),
        }
        app.room.looked = Some(Instant::now());
        // The window can be closed at any time. Who comes in just now is asked
        // first how long they were away.
        let is_here = app.room.clock.is_some();
        if is_here && app.room.seen.is_some_and(|seen| Utc::now() - seen >= VISIT) {
            note_visit(app);
        }
    }
    let Some(clock) = app.room.clock else {
        enter(app).await;
        return;
    };
    let frames = clock.elapsed().as_millis() / FRAME.as_millis();
    if frames == 0 {
        return;
    }
    // After a stop, say while the computer slept, it goes on from there.
    app.room.clock = match frames > 5 {
        true => Some(Instant::now()),
        false => Some(clock + FRAME * frames as u32),
    };
    for _ in 0..frames.min(5) {
        app.room.tick();
    }
}

/// How long to wait for a key until there is something new to draw.
pub fn patience(app: &App) -> Duration {
    match app.room.clock {
        Some(clock) => FRAME.saturating_sub(clock.elapsed()),
        None => Duration::from_millis(50),
    }
}

/// Somebody comes in.
async fn enter(app: &mut App) {
    let seen = last_visit(app);
    let was_away = seen.is_none_or(|seen| Utc::now() - seen >= AWAY);
    // What there was, if somebody only looked at another page for a moment.
    let was_here = app.room.seen.is_some() && !was_away;
    let before = was_here.then_some(app.room.counts);
    let counted = recount(app, seen).await;
    note_visit(app);

    let room = &mut app.room;
    room.clock = Some(Instant::now());
    room.touched = room.frame;
    let news = match (counted, before) {
        (Err(e), _) => return app.set_status(&format!("✗ {}", in_one_line(&e))),
        (Ok(_), Some(before)) => return room.see_news(before, None),
        (Ok(news), None) => news,
    };

    (room.x, room.place) = (DOOR, Place::Floor);
    (room.near, room.selected) = (None, None);
    room.speech.clear();
    room.glad = room.frame + seconds(6);
    let hello = format!("Hi! I'm {}", room.pet.name);
    match (seen, news, &room.pet.project) {
        _ if room.facts.total == 0 => {
            let whole = format!("{hello}. I don't know anything yet.");
            room.say(4, vec![whole, format!("{hello}.")]);
        }
        (None, _, project) => {
            let project = project
                .as_ref()
                .map(|name| format!("{hello}, the Cuby of {name}."));
            room.say(
                5,
                project.into_iter().chain([format!("{hello}.")]).collect(),
            );
            for forms in [
                [
                    "Every book is a decision, every firefly a fixed bug.",
                    "Every firefly is a fixed bug.",
                ],
                [
                    "Walk with me: press ← or →, and then Enter.",
                    "Walk with ← and →, then press Enter.",
                ],
            ] {
                room.say_next(7, forms.map(String::from).into());
            }
        }
        (_, Some(news), _) => room.say(12, news),
        _ if was_away => room.say(5, vec![format!("Hi, it's me, {}!", room.pet.name)]),
        _ => room.glad = 0,
    }
}

/// Somebody leaves, or quits.
pub fn leave(app: &mut App) {
    if app.room.clock.take().is_some() {
        app.room.looked = None;
        note_visit(app);
    }
}

/// When somebody looked into the room last, kept beside the memory.
#[derive(Serialize, Deserialize)]
struct Visit {
    seen: DateTime<Utc>,
}

fn visit_file(app: &App) -> Option<PathBuf> {
    // Not for a database that is only in memory.
    app.db.backup_dir()?;
    Some(app.db.path().with_file_name("cuby.json"))
}

fn last_visit(app: &App) -> Option<DateTime<Utc>> {
    if app.room.seen.is_some() {
        return app.room.seen;
    }
    let text = std::fs::read_to_string(visit_file(app)?).ok()?;
    let visit: Visit = serde_json::from_str(&text).ok()?;
    Some(visit.seen)
}

/// If this fails, Cuby only tells some news again.
fn note_visit(app: &mut App) {
    let visit = Visit { seen: Utc::now() };
    app.room.seen = Some(visit.seen);
    if let (Some(file), Ok(text)) = (visit_file(app), serde_json::to_string(&visit)) {
        let _ = std::fs::write(file, text);
    }
}

// ── The keys ────────────────────────────────────────────────────────

/// Handle a key in the room. Returns whether to quit.
pub async fn handle_key(app: &mut App, key: KeyEvent) -> Result<bool> {
    app.room.touched = app.room.frame;
    if app.room.typing.is_some() {
        typing_key(app, key).await;
        return Ok(false);
    }
    if matches!(key.code, KeyCode::Char(_)) && typed_char(&key).is_none() {
        // With Ctrl or Alt it is another key.
        return Ok(false);
    }
    let room = &mut app.room;
    match key.code {
        KeyCode::Char('q') => return Ok(true),
        KeyCode::Esc if room.near.is_some() => room.near = None,
        KeyCode::Esc if room.answer.is_some() || room.selected.is_some() => {
            (room.answer, room.selected) = (None, None);
        }
        KeyCode::Esc => return Ok(app.leave_page()),
        KeyCode::Tab => app.turn_page(1).await,
        KeyCode::BackTab => app.turn_page(-1).await,
        KeyCode::Left | KeyCode::Char('h') => room.go(-1),
        KeyCode::Right | KeyCode::Char('l') => room.go(1),
        KeyCode::Up | KeyCode::Char('k') => select(app, false),
        KeyCode::Down | KeyCode::Char('j') => select(app, true),
        KeyCode::Enter => open(app).await,
        KeyCode::Char('a' | '/') => start_typing(app, Ask::Question),
        KeyCode::Char('f') => start_typing(app, Ask::Food),
        KeyCode::Char('r') => start_typing(app, Ask::Name),
        KeyCode::Char('b') => back_up(app).await,
        KeyCode::Char('p') => pet(app),
        KeyCode::Char('c') => change_color(app),
        KeyCode::Char('n') => {
            app.back = Some(AppMode::Cuby);
            crate::notes::open(app).await;
        }
        KeyCode::Char('s' | ',') => {
            app.previous_mode = Some(AppMode::Cuby);
            app.mode = AppMode::Settings;
            app.selected_setting = 0;
        }
        _ => {}
    }
    Ok(false)
}

/// Open what is selected: a memory below the room, or what a thing stands for.
async fn open(app: &mut App) {
    match (row(app).and(app.room.selected), app.room.near) {
        (Some(id), _) => {
            app.scroll_offset = 0;
            app.opened_from = AppMode::Cuby;
            app.mode = AppMode::Detail(id);
        }
        (None, Some(Thing::Notes)) => {
            app.back = Some(AppMode::Cuby);
            crate::notes::open(app).await;
        }
        // Without any, Cuby says how there will be some.
        (None, Some(thing)) if app.room.can_open() => app.show_only(thing).await,
        _ => {}
    }
}

fn start_typing(app: &mut App, what: Ask) {
    let text = match what {
        Ask::Name => app.room.pet.name.clone(),
        Ask::Question | Ask::Food => String::new(),
    };
    app.room.typing = Some(Typing { what, text });
    (app.room.near, app.room.selected) = (None, None);
}

async fn typing_key(app: &mut App, key: KeyEvent) {
    let Some(typing) = &mut app.room.typing else {
        return;
    };
    match key.code {
        KeyCode::Esc => app.room.typing = None,
        KeyCode::Backspace => _ = typing.text.pop(),
        KeyCode::Enter => {
            let (what, text) = (typing.what, typing.text.trim().to_owned());
            match what {
                Ask::Question if !text.is_empty() => ask(app, text).await,
                Ask::Food if !text.is_empty() => feed(app, text).await,
                Ask::Name => rename(app, text),
                _ => app.room.typing = None,
            }
        }
        _ => {
            if let Some(c) = typed_char(&key) {
                typing.push(&c.to_string());
            }
        }
    }
}

/// Insert pasted text into the line that is typed.
pub fn paste(app: &mut App, text: &str) {
    match &mut app.room.typing {
        Some(typing) => typing.push(text),
        None => app.set_status(PASTE_IGNORED),
    }
}

/// Look for something in the memory.
async fn ask(app: &mut App, question: String) {
    let found = app.db.ask(&question, ANSWERS).await;
    app.room.typing = None;
    match found {
        Ok(events) => {
            app.room.speech.clear();
            app.room.selected = events.first().and_then(|event| event.id);
            app.room.answer = Some(Answer { question, events });
        }
        Err(e) => app.set_status(&format!("✗ {}", in_one_line(&e))),
    }
}

/// Save something as a memory.
async fn feed(app: &mut App, text: String) {
    let branch = traz_integrations::git::get_current_branch_normalized();
    let event = Event::new("cuby".into(), "note".into(), text, None, None, None);
    let event = event.with_branch(branch);
    let id = match app.db.insert_event(&event).await {
        Ok(id) => id,
        // What was typed stays, to try again.
        Err(e) => return app.set_status(&format!("✗ {}", in_one_line(&e))),
    };
    (app.room.typing, app.room.answer) = (None, None);
    let total = app.room.facts.total;
    let counted = match app.refresh(true).await {
        Ok(()) => recount(app, None).await.map(drop),
        Err(e) => Err(e),
    };
    if let Err(e) = counted {
        app.set_status(&format!("✗ {}", in_one_line(&e)));
    }
    let room = &mut app.room;
    room.treat = Some(0);
    let yum = format!("Yum! I will remember that as #{id}.");
    room.reply(6, vec![yum, format!("Yum! That is #{id}.")]);
    room.grow_up(total);
}

/// Save a copy of the memory.
async fn back_up(app: &mut App) {
    // The key may be held down.
    let just_now = Duration::from_secs(3);
    if app.room.backed_up.is_some_and(|at| at.elapsed() < just_now) {
        return;
    }
    match app.db.backup().await {
        Ok(backup) => {
            let done = match app.room.facts.total {
                1 => "Done! Your memory is backed up.".into(),
                n => format!("Done! All {n} memories are backed up."),
            };
            app.room.reply(6, vec![done, "Backed up!".into()]);
            app.room.cheer();
            app.set_status(&format!("✓ Saved {}", backup.file_name()));
        }
        Err(e) => app.set_status(&format!("✗ {}", in_one_line(&e))),
    }
    app.room.backed_up = Some(Instant::now());
}

/// Cuby likes it, and tells something about the project.
fn pet(app: &mut App) {
    let room = &mut app.room;
    let first = room.facts.first.and_then(|(id, _)| room.titles.get(&id));
    let first = first.map(String::as_str);
    let mut stories = room.facts.stories(first, today());
    if stories.is_empty() {
        stories.push(vec!["That feels good!".into()]);
    }
    let story = stories.swap_remove(room.story % stories.len());
    room.story += 1;
    room.reply(8, story);
    room.hearts = Some(0);
    room.cheer();
}

fn rename(app: &mut App, name: String) {
    app.room.typing = None;
    if change_pet(app, |config| config.set_cuby_name(&name)) {
        let hello = format!("I'm {}!", app.room.pet.name);
        app.room
            .reply(5, vec![format!("{hello} I like that name."), hello]);
        app.room.cheer();
    }
}

fn change_color(app: &mut App) {
    let next = (app.room.pet.color + 1) % COLORS.len();
    if change_pet(app, |config| config.set_cuby_color(COLORS[next].0)) {
        app.room.reply(4, vec!["How do I look?".into()]);
        app.room.glad = app.room.frame + seconds(3);
    }
}

/// Change this Cuby in the settings of the project. Returns whether it worked.
fn change_pet(app: &mut App, change: impl FnOnce(&mut TrazConfig) -> Result<()>) -> bool {
    let changed = settings(app).and_then(|mut config| {
        change(&mut config)?;
        Ok(Pet::new(app.db.path(), Some(&config)))
    });
    match changed {
        Ok(pet) => {
            app.room.pet = pet;
            true
        }
        Err(e) => {
            app.set_status(&format!("✗ Not saved: {}", in_one_line(&e)));
            false
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::input::handle_input;
    use crossterm::event::KeyModifiers;
    use traz_db::NoteChange;
    use traz_integrations::recording::Stopped;

    /// Who did what, its title, and how many hours ago.
    type Did<'a> = (&'a str, &'a str, &'a str, i64);

    fn event((tool, kind, title, hours): Did<'_>) -> Event {
        let at = Some(Utc::now() - TimeDelta::hours(hours));
        Event::new(tool.into(), kind.into(), title.into(), None, None, at)
    }

    /// The room of a project called "shop", over a memory that a second
    /// connection, `other`, can change as another program would.
    pub(crate) struct Home {
        app: App,
        other: Db,
        // Last, so that it is dropped last: Windows cannot delete an open file.
        dir: tempfile::TempDir,
    }

    impl std::ops::Deref for Home {
        type Target = App;
        fn deref(&self) -> &App {
            &self.app
        }
    }

    impl std::ops::DerefMut for Home {
        fn deref_mut(&mut self) -> &mut App {
            &mut self.app
        }
    }

    impl Home {
        /// Somebody comes in for the first time, after all this was done.
        pub(crate) async fn with(events: &[Did<'_>]) -> Self {
            let events: Vec<_> = events.iter().map(|did| event(*did)).collect();
            Self::after(&events, &[]).await
        }

        /// The same with whole events, and with notes and who wrote them.
        pub(crate) async fn after(events: &[Event], notes: &[(NoteChange<'_>, &str)]) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let other = Db::open(&Self::memory(&dir)).await.unwrap();
            for event in events {
                other.insert_event(event).await.unwrap();
            }
            for (note, by) in notes {
                other.save_note(None, note, by).await.unwrap();
            }
            let app = Self::start(&dir).await;
            Self { app, other, dir }
        }

        fn memory(dir: &tempfile::TempDir) -> PathBuf {
            dir.path().join("shop").join(".traz").join("traz.db")
        }

        /// `traz cuby play`
        async fn start(dir: &tempfile::TempDir) -> App {
            let (memory, user) = (Self::memory(dir), dir.path().join("user"));
            let mut app = crate::load_app_with(&memory, &user).await.unwrap();
            app.data_version = Some(app.db.data_version().await.unwrap());
            (app.home, app.mode) = (AppMode::Cuby, AppMode::Cuby);
            live(&mut app).await;
            app
        }

        /// Quit, and start again so many minutes later.
        async fn come_back(&mut self, minutes: i64) {
            leave(&mut self.app);
            let seen = Utc::now() - TimeDelta::minutes(minutes);
            let visit = serde_json::to_string(&Visit { seen }).unwrap();
            std::fs::write(visit_file(&self.app).unwrap(), visit).unwrap();
            self.app = Self::start(&self.dir).await;
        }

        pub(crate) async fn add(&self, did: Did<'_>) -> i64 {
            self.other.insert_event(&event(did)).await.unwrap()
        }

        pub(crate) async fn add_note(&self, title: &str) {
            let change = NoteChange {
                title: Some(title),
                ..Default::default()
            };
            self.other.save_note(None, &change, "codex").await.unwrap();
        }

        /// Notice what was added, as after two seconds.
        pub(crate) async fn notice(&mut self) {
            self.app.last_poll = None;
            self.app.poll_for_changes().await.unwrap();
        }

        /// Press a key. Returns whether that quits.
        pub(crate) async fn press(&mut self, code: KeyCode) -> bool {
            handle_input(&mut self.app, code.into()).await.unwrap()
        }

        /// Press all these keys; "\n" is Enter and "\u{1b}" is Esc.
        pub(crate) async fn keys(&mut self, keys: &str) {
            for c in keys.chars() {
                let quits = match c {
                    '\n' => self.press(KeyCode::Enter).await,
                    '\u{1b}' => self.press(KeyCode::Esc).await,
                    '\t' => self.press(KeyCode::Tab).await,
                    c => self.press(KeyCode::Char(c)).await,
                };
                assert!(!quits, "{c:?} in {keys:?} quits");
                // As before the next picture.
                live(&mut self.app).await;
            }
        }

        /// Let so many seconds pass.
        pub(crate) fn wait(&mut self, time: u64) {
            for _ in 0..seconds(time) {
                self.app.room.tick();
            }
        }

        /// Let one picture pass.
        pub(crate) fn step(&mut self) {
            self.app.room.tick();
        }

        /// Claude Code works for so many seconds.
        pub(crate) fn work_for(&mut self, time: u64) {
            self.work_on(&["a.rs"], time);
        }

        /// Claude Code has edited these files, and works for so many seconds.
        pub(crate) fn work_on(&mut self, files: &[&str], time: u64) {
            self.app.room.see_claude(vec![turn(files, true)]);
            self.wait(time);
        }

        /// What Cuby says, in its longest form.
        fn says(&self) -> String {
            sentence(&self.app).0[0].clone()
        }

        fn hello(&self) -> String {
            format!("Hi! I'm {}", self.room.pet.name)
        }
    }

    fn turn(files: &[&str], is_working: bool) -> OpenTurn {
        OpenTurn {
            chat: "one".into(),
            title: Some("Fix the login".into()),
            files: files.iter().map(|file| file.to_string()).collect(),
            is_working,
        }
    }

    // ── Which Cuby it is ──

    #[test]
    fn every_project_has_its_own_cuby() {
        let config = TrazConfig::load("nowhere/traz.db".into()).unwrap();
        let pet = |db: &str| {
            let pet = Pet::new(Path::new(db), None);
            assert_eq!(pet, Pet::new(Path::new(db), Some(&config)));
            (pet.name.clone(), COLORS[pet.color].0, pet.project)
        };
        // These must never change: it would be another Cuby after an update.
        let cosmo = ("Cosmo".into(), "blue", Some("shop".into()));
        assert_eq!(pet("/home/me/shop/.traz/traz.db"), cosmo);
        assert_eq!(pet("/work/shop/.traz/traz.db"), cosmo);
        let typed = ("Cosmo".into(), "blue", Some("SHOP".into()));
        assert_eq!(pet("/work/SHOP/.traz/traz.db"), typed);
        let merlin = ("Merlin".into(), "mauve", Some("traz".into()));
        assert_eq!(pet("traz/.traz/traz.db"), merlin);
        // The memory that is not in a project.
        let cuby = ("Cuby".into(), "blue", None);
        for db in ["/home/me/.local/share/traz/traz.db", ".traz/traz.db", ""] {
            assert_eq!(pet(db), cuby, "{db}");
        }

        let mut config = config.clone();
        config.cuby_name = Some("  A name that is too long ".into());
        config.cuby_color = Some("teal".into());
        let db = Path::new("/home/me/shop/.traz/traz.db");
        let pet = Pet::new(db, Some(&config));
        assert_eq!(pet.name, "A name that");
        assert_eq!(COLORS[pet.color].0, "teal");
        // What says nothing does not count.
        config.cuby_name = Some(" ".into());
        config.cuby_color = Some("plaid".into());
        let pet = Pet::new(db, Some(&config));
        assert_eq!((&*pet.name, pet.color), ("Cosmo", 0));
        let light = pet.color_on(Color::White);
        assert_ne!(light, pet.color_on(Color::Black));
    }

    #[tokio::test]
    async fn it_can_have_another_name_and_colour() {
        let mut home = Home::with(&[]).await;
        assert_eq!((&*home.room.pet.name, home.room.pet.color), ("Cosmo", 0));
        home.keys("r").await;
        assert_eq!(home.room.typing.as_ref().unwrap().text, "Cosmo");
        assert_eq!(hints(&home), "Enter Save  •  Esc Cancel");
        for _ in 0..9 {
            home.press(KeyCode::Backspace).await;
        }
        home.keys("Señor  Pixel the first\n").await;
        assert_eq!(home.says(), "I'm Señor Pixel! I like that name.");
        home.keys("cc").await;
        assert_eq!(home.says(), "How do I look?");
        let now = |home: &Home| (home.room.pet.name.clone(), home.room.pet.color);
        assert_eq!(now(&home), ("Señor Pixel".into(), 2));
        home.come_back(0).await;
        assert_eq!(now(&home), ("Señor Pixel".into(), 2));

        // Without a name it is the one from before.
        home.keys("r").await;
        for _ in 0..12 {
            home.press(KeyCode::Backspace).await;
        }
        home.keys("\n").await;
        assert_eq!(now(&home), ("Cosmo".into(), 2));
        home.keys("rx\u{1b}").await;
        assert_eq!(now(&home), ("Cosmo".into(), 2));
        for _ in 2..COLORS.len() {
            home.keys("c").await;
        }
        assert_eq!(now(&home), ("Cosmo".into(), 0));

        // Somebody edits the settings, and is in the middle of it.
        home.keys("c").await;
        let file = home.db.path().with_file_name("config.toml");
        std::fs::write(&file, "cuby_name = \"Pi").unwrap();
        home.add(("cli", "note", "a", 0)).await;
        home.notice().await;
        assert_eq!(home.room.facts.total, 1);
        assert_eq!(now(&home), ("Cosmo".into(), 1));
        home.keys("c").await;
        assert_eq!(now(&home), ("Cosmo".into(), 1));
        let status = home.status_message.clone().unwrap_or_default();
        assert!(status.starts_with("✗ Not saved: "), "{status}");
        assert!(status.contains("config.toml is invalid"), "{status}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "cuby_name = \"Pi");
        // It is the Cuby of the project all the same.
        home.come_back(0).await;
        assert_eq!(now(&home), ("Cosmo".into(), 0));
        std::fs::write(&file, "cuby_name = \"Pixel\"").unwrap();
        home.add(("cli", "note", "b", 0)).await;
        home.notice().await;
        assert_eq!(now(&home), ("Pixel".into(), 0));
    }

    // ── What moves ──

    #[tokio::test]
    async fn the_arrow_keys_walk_to_the_next_thing() {
        let mut home = Home::with(&[]).await;
        home.wait(5);
        assert_eq!((home.room.x, home.room.near), (RUG, None));
        use KeyCode::{Char, Left, Right};
        use Thing::{Books, Fireflies, Notes, Plant};
        for (key, thing) in [
            (Right, Plant),
            (Right, Notes),
            (Right, Notes),
            (Left, Plant),
            (Left, Fireflies),
            (Char('h'), Books),
            (Left, Books),
            (Char('l'), Fireflies),
        ] {
            home.press(key).await;
            assert_eq!(home.room.near, Some(thing));
            home.wait(3);
            assert_eq!(home.room.place().0, thing.stop().0, "{thing:?}");
            assert_eq!(home.room.step(), 0);
            // The notes hang over its desk.
            assert_eq!(home.room.place == Place::Seat, thing == Notes);
        }
        // From anywhere, it goes to the next one in that direction.
        home.press(Left).await;
        home.wait(3);
        home.press(KeyCode::Esc).await;
        home.app.room.tick();
        assert_eq!((home.room.near, home.room.look()), (None, 1));
        assert!(home.room.step() > 0);
        home.press(Right).await;
        assert_eq!(home.room.near, Some(Fireflies));
        home.press(KeyCode::Esc).await;
        home.wait(5);
        assert_eq!(home.room.x, RUG);
        home.press(Left).await;
        assert_eq!(home.room.near, Some(Fireflies));
    }

    #[tokio::test]
    async fn cuby_goes_back_when_no_key_comes() {
        let mut home = Home::with(&[]).await;
        home.wait(5);
        home.press(KeyCode::Left).await;
        home.wait(59);
        assert_eq!(home.room.near, Some(Thing::Fireflies));
        home.wait(5);
        assert_eq!((home.room.near, home.room.x), (None, RUG));
        // With work to do it does not stay as long.
        home.room.see_claude(vec![turn(&[], true)]);
        home.press(KeyCode::Left).await;
        home.wait(7);
        assert_eq!(home.room.near, Some(Thing::Fireflies));
        home.wait(5);
        assert_eq!((home.room.near, home.room.place), (None, Place::Seat));
    }

    #[tokio::test]
    async fn it_sleeps_when_nothing_happens_and_nobody_is_there() {
        let mut home = Home::with(&[("codex", "note", "a", 5)]).await;
        for event in &mut home.app.all_events {
            event.created_at = Some(event.timestamp);
        }
        home.wait(19);
        assert_eq!(eyes(&home), Eyes::Open);
        home.wait(2);
        assert_eq!(eyes(&home), Eyes::Closed);
        assert_eq!(home.says(), "Zzz… Nothing new for 5 hours.");
        home.keys("x").await;
        assert_eq!(eyes(&home), Eyes::Open, "a key wakes it up");
        // Not where the user left it, as long as it stands there.
        home.press(KeyCode::Right).await;
        home.wait(21);
        let is_there = home.room.near == Some(Thing::Plant);
        assert!(is_there && eyes(&home) == Eyes::Open);
        home.keys("\u{1b}").await;
        home.wait(21);
        assert_eq!(eyes(&home), Eyes::Closed);
        home.room.see_claude(vec![turn(&[], true)]);
        assert_ne!(eyes(&home), Eyes::Closed);
    }

    // ── What happens ──

    #[tokio::test]
    async fn cuby_types_along_while_claude_code_works() {
        let mut home = Home::with(&[]).await;
        home.wait(5);
        assert!(!home.room.is_lit());
        home.room.see_claude(vec![turn(&[], true)]);
        assert_eq!(home.says(), "Claude Code starts to work!");
        assert_eq!((eyes(&home), under(&home)), (Eyes::Wide, None));
        home.wait(4);
        assert_eq!(home.says(), "Claude Code is working.");
        assert_eq!(under(&home).unwrap(), ["Fix the login"]);
        assert!(home.room.is_lit() && home.room.is_typing_along());
        assert_eq!(eyes(&home), Eyes::Down);

        home.room.see_claude(vec![turn(&["a.rs", "b.rs"], true)]);
        assert_eq!(home.says(), "Claude Code is working: 2 files so far");
        // The latest first, and as many as fit.
        assert_eq!(under(&home).unwrap(), ["b.rs   a.rs", "b.rs   +1"]);
        let many = ["1", "2", "3", "4", "5", "6", "7", "8"];
        home.room.see_claude(vec![turn(&many, true)]);
        let forms = under(&home).unwrap();
        assert_eq!(forms[0], "8   7   6   5   4   3   +2");
        assert_eq!(forms[5], "8   +7");
        // Who walks around sees what that is about.
        home.press(KeyCode::Left).await;
        assert!(!home.room.is_typing_along() && under(&home).is_none());
        home.press(KeyCode::Esc).await;

        home.room.see_claude(vec![]);
        assert_eq!(home.says(), "Claude Code is done.");
        assert_eq!(eyes(&home), Eyes::Happy);
        home.wait(8);
        assert_eq!((home.room.x, home.room.place), (RUG, Place::Floor));

        // If you stop Claude, it is not done.
        home.room.see_claude(vec![turn(&["a.rs"], true)]);
        home.wait(3);
        home.room.see_claude(vec![turn(&["a.rs"], false)]);
        assert!(home.room.work.is_none());
        assert!(!home.says().contains("Claude"), "{}", home.says());
    }

    #[tokio::test]
    async fn what_is_new_flies_to_its_place_and_counts_there() {
        let mut home = Home::with(&[("codex", "bug_fix", "a", 5)]).await;
        home.wait(30);
        let count = |home: &Home| THINGS.map(|thing| home.room.count(thing));
        assert_eq!(count(&home), [0, 1, 0, 0]);
        home.add(("claude-code", "bug_fix", "b", 0)).await;
        home.add(("claude-code", "bug_fix", "c", 0)).await;
        home.add(("claude-code", "decision", "d", 0)).await;
        home.notice().await;
        assert_eq!(home.says(), "Got it! One more decision.");
        assert_eq!(count(&home), [0, 1, 0, 0], "it is still on its way");
        let fly = |home: &mut Home| (0..FLIGHT).for_each(|_| home.app.room.tick());
        fly(&mut home);
        assert_eq!(home.says(), "Our first book!");
        assert_eq!(count(&home), [1, 1, 0, 0]);
        assert!(home.room.is_new(Thing::Books));
        assert_eq!(home.room.just_landed(), Some((Thing::Books, 0)));
        fly(&mut home);
        assert_eq!(home.says(), "That is firefly number 3!");
        assert_eq!(count(&home), [1, 3, 0, 0]);
        // Cuby goes to see it.
        home.wait(3);
        assert_eq!(home.room.x, Thing::Fireflies.stop().0);
        assert_eq!(eyes(&home), Eyes::Happy);
        home.wait(5);
        assert_eq!((home.room.landed, home.room.x), (None, RUG));

        home.add_note("Try Redis").await;
        home.notice().await;
        assert_eq!(home.says(), "Got it! One more note.");
        fly(&mut home);
        assert_eq!(
            (home.says(), count(&home)[3]),
            ("Our first note!".into(), 1)
        );

        // What has no place in the room is told, too.
        home.wait(20);
        let id = home.add(("git", "commit", "docs: e", 0)).await;
        home.notice().await;
        assert_eq!(home.says(), format!("Got it! The new commit is #{id}."));
        assert!(home.room.flights.is_empty());
        // Something that is gone is no news.
        home.wait(20);
        home.other.delete_event(1).await.unwrap();
        home.notice().await;
        assert_eq!(count(&home), [1, 2, 0, 1]);
        assert_eq!(home.says(), "I remember 4 things about shop.");
        assert!(home.room.flights.is_empty());
    }

    #[tokio::test]
    async fn what_happened_on_another_page_flies_when_you_are_back() {
        let mut home = Home::with(&[("codex", "bug_fix", "a", 5)]).await;
        home.keys("\t").await;
        assert_eq!(home.mode, AppMode::List);
        assert!(home.room.clock.is_none());
        home.add(("codex", "bug_fix", "b", 0)).await;
        home.notice().await;
        assert!(home.room.flights.is_empty());
        home.keys("\t\t\t").await;
        assert_eq!(home.mode, AppMode::Cuby);
        assert_eq!(home.room.count(Thing::Fireflies), 1);
        assert_eq!(home.says(), "Got it! One more bug fixed.");
        home.wait(2);
        assert_eq!(home.room.count(Thing::Fireflies), 2);
    }

    #[tokio::test]
    async fn cuby_says_hello_and_what_happened_meanwhile() {
        let mut home = Home::with(&[("cursor", "bug_fix", "a", 30)]).await;
        let name = home.room.pet.name.clone();
        assert_eq!(home.says(), format!("{}, the Cuby of shop.", home.hello()));
        home.wait(5);
        assert!(home.says().starts_with("Every book is a decision"));
        home.wait(7);
        assert!(home.says().starts_with("Walk with me"));
        home.wait(7);
        assert_eq!(home.says(), "I remember 1 thing about shop.");

        home.come_back(60).await;
        assert_eq!(home.says(), format!("Hi, it's me, {name}!"));
        home.add(("cursor", "bug_fix", "b", 0)).await;
        home.add(("cursor", "bug_fix", "c", 0)).await;
        home.come_back(60).await;
        assert_eq!(home.says(), "While you were away, Grok Build fixed 2 bugs.");
        // Who was here just now needs no hello.
        home.come_back(0).await;
        assert_eq!(home.says(), "I remember 3 things about shop.");
        // It is the same for who looked at another page for so long. What Cuby
        // said before that does not matter any more.
        home.keys("b").await;
        assert!(home.says().starts_with("Done!"), "{}", home.says());
        home.keys("\t").await;
        home.room.seen = Some(Utc::now() - AWAY);
        home.keys("\t\t\t").await;
        assert_eq!(home.says(), "While you were away, Grok Build fixed 2 bugs.");
        // A file that is no visit is like none.
        leave(&mut home);
        std::fs::write(visit_file(&home).unwrap(), "{").unwrap();
        home.app = Home::start(&home.dir).await;
        assert!(home.says().starts_with(&home.hello()));
    }

    #[tokio::test]
    async fn cuby_is_small_in_a_new_project_and_grows_up() {
        let mut home = Home::with(&[]).await;
        let hello = home.hello();
        assert_eq!(home.says(), format!("{hello}. I don't know anything yet."));
        home.wait(4);
        let how = "Make a commit, or press f to feed me a memory.";
        assert_eq!(home.says(), how);
        assert_eq!(project_and_day(&home), "shop");
        assert!(home.room.is_small());
        for n in 2..=GROWN_UP {
            home.add(("cli", "note", "a", 24 * (GROWN_UP - n) as i64))
                .await;
        }
        home.notice().await;
        assert!(home.room.is_small());
        assert_eq!(
            project_and_day(&home),
            format!("shop  day {}", GROWN_UP - 1)
        );
        home.wait(20);
        home.add(("cli", "note", "b", 0)).await;
        home.notice().await;
        assert!(!home.room.is_small());
        home.wait(6);
        assert_eq!(home.says(), "20 memories! I have grown up.");
    }

    #[tokio::test]
    async fn what_is_wrong_comes_before_what_is_nice_to_know() {
        let mut home = Home::with(&[("codex", "bug_fix", "Logout", 5)]).await;
        home.wait(20);
        home.watch.stopped = Some(Stopped::Commits);
        assert_eq!(eyes(&home), Eyes::Dead);
        let (forms, is_good) = sentence(&home);
        assert_eq!(forms[0], "I can't see your commits. Run traz init");
        assert!(!is_good);
        // But the keys do what they say.
        home.press(KeyCode::Left).await;
        assert_eq!(home.says(), "The newest: Logout");
        home.press(KeyCode::Esc).await;
        home.keys("b").await;
        assert_eq!(home.says(), "Done! Your memory is backed up.");
        home.wait(6);
        assert!(!sentence(&home).1);
        home.room.see_claude(vec![turn(&["a.rs"], true)]);
        home.wait(2);
        assert_eq!(under(&home), None);
    }

    #[tokio::test]
    async fn nothing_cuts_the_reply_to_a_key_short() {
        let mut home = Home::with(&[("codex", "bug_fix", "a", 5)]).await;
        home.wait(30);
        let done = "Done! All 2 memories are backed up.";
        // One is on its way already…
        home.add(("codex", "bug_fix", "b", 0)).await;
        home.notice().await;
        home.keys("b").await;
        home.wait(2);
        assert_eq!(
            (home.says().as_str(), home.room.count(Thing::Fireflies)),
            (done, 2)
        );
        // …and more comes.
        home.add(("codex", "decision", "c", 0)).await;
        home.notice().await;
        home.wait(1);
        home.room.see_claude(vec![turn(&["a.rs"], true)]);
        home.room.see_claude(vec![]);
        home.wait(2);
        assert_eq!(
            (home.says().as_str(), home.room.count(Thing::Books)),
            (done, 1)
        );
        // Then it is told what happened, once.
        home.wait(2);
        let mut told = Vec::new();
        for _ in 0..15 {
            told.push(home.says());
            home.wait(1);
        }
        told.dedup();
        assert_eq!(
            told,
            [
                "Our first book!",
                "Claude Code is done.",
                "I remember 3 things about shop."
            ]
        );

        // What is not on its way comes after the reply, too.
        home.room.backed_up = None;
        home.keys("b").await;
        let id = home.add(("git", "commit", "docs: d", 0)).await;
        home.notice().await;
        assert!(home.says().starts_with("Done!"), "{}", home.says());
        home.wait(6);
        assert_eq!(home.says(), format!("Got it! The new commit is #{id}."));
        // But another key gets its reply at once.
        home.keys("p").await;
        assert!(!home.says().starts_with("Got it!"), "{}", home.says());
    }

    // ── What the keys do ──

    #[tokio::test]
    async fn cuby_finds_the_answer_to_a_question() {
        let mut home = Home::with(&[
            ("git", "commit", "1a2b3c4 — fix: Redis timeout", 9),
            ("cli", "decision", "Keep sessions in Redis", 8),
            ("cli", "note", "Logout clears the cookie", 5),
        ])
        .await;
        // While typing, every key is text.
        home.keys("aWhy Redis? q").await;
        assert!(is_typing(&home) && !home.show_help);
        assert_eq!(hints(&home), "Enter Ask  •  Esc Cancel");
        home.keys("\n").await;
        assert_eq!(home.says(), "I remember 2 things about it.");
        assert_eq!(under(&home).unwrap(), ["Why Redis? q"]);
        assert_eq!((listed(&home).len(), row(&home)), (2, Some(0)));
        assert!(hints(&home).contains("Enter Open"), "{}", hints(&home));

        let first = home.room.selected.unwrap();
        home.keys("\n").await;
        assert_eq!(home.mode, AppMode::Detail(first));
        home.keys("\u{1b}").await;
        assert_eq!(home.mode, AppMode::Cuby);
        assert_eq!(listed(&home).len(), 2, "the answer is still there");
        // Something that is deleted leaves the answer, too.
        home.other.delete_event(first).await.unwrap();
        home.notice().await;
        assert_eq!((listed(&home).len(), row(&home)), (1, None));
        assert_eq!(home.says(), "I remember this about it.");

        // Walking is about something else.
        home.press(KeyCode::Left).await;
        assert!(!home.says().contains("remember"), "{}", home.says());
        assert_eq!(under(&home), None);
        home.keys("\u{1b}").await;
        assert_eq!(home.says(), "I remember this about it.");
        home.keys("\u{1b}").await;
        assert!(home.room.answer.is_none());
        home.notice().await;
        assert_eq!(listed(&home).len(), 2);

        home.keys("/postgres\n").await;
        assert_eq!(home.says(), "I remember nothing about that.");
        assert_eq!(eyes(&home), Eyes::Wide);
        assert_eq!(hints(&home), "a Ask  •  Esc Close  •  ? All keys");
        home.keys("\n").await;
        assert_eq!(home.mode, AppMode::Cuby);
        // No question, no answer.
        home.keys("\u{1b}a \n").await;
        assert!(home.room.answer.is_none() && !is_typing(&home));
    }

    #[tokio::test]
    async fn what_cuby_eats_is_a_memory() {
        let mut home = Home::with(&[("cli", "note", "a", 5)]).await;
        home.keys("fnot this\u{1b}f  \n").await;
        assert_eq!(home.db.count_events().await.unwrap(), 1);
        home.keys("fThe login needs ").await;
        paste(&mut home, "a\r\nfaster\t cache");
        home.keys("\n").await;
        let saved = home.other.get_latest_events(1).await.unwrap().remove(0);
        assert_eq!(saved.title, "The login needs a faster cache");
        assert_eq!((&*saved.tool, &*saved.event_type), ("cuby", "note"));
        assert_eq!(home.says(), "Yum! I will remember that as #2.");
        assert_eq!(home.room.facts.total, 2);
        assert_eq!(listed(&home)[0].id, saved.id);
        // Cuby chews and is happy, and does not tell it once more.
        home.wait(1);
        assert_eq!(eyes(&home), Eyes::Happy);
        home.notice().await;
        assert_eq!(home.says(), "Yum! I will remember that as #2.");
        // Without a line to type in, there is nowhere to paste.
        paste(&mut home, "q");
        assert_eq!(home.status_message.as_deref(), Some(PASTE_IGNORED));
    }

    #[tokio::test]
    async fn b_saves_a_copy_but_not_many() {
        let mut home = Home::with(&[("cli", "note", "a", 5), ("cli", "note", "b", 4)]).await;
        let copies = |home: &Home| home.db.backups().unwrap().len();
        home.keys("bbb").await;
        assert_eq!(copies(&home), 1);
        assert_eq!(home.says(), "Done! All 2 memories are backed up.");
        let file = home.db.backups().unwrap()[0].file_name();
        assert_eq!(home.status_message, Some(format!("✓ Saved {file}")));
        home.room.backed_up = Instant::now().checked_sub(Duration::from_secs(4));
        home.keys("b").await;
        assert_eq!(copies(&home), 2);
        let mut home = Home::with(&[("cli", "note", "a", 5)]).await;
        home.keys("b").await;
        assert_eq!(home.says(), "Done! Your memory is backed up.");
    }

    #[tokio::test]
    async fn petting_cuby_tells_a_story() {
        let mut home = Home::with(&[]).await;
        home.keys("p").await;
        assert_eq!(home.says(), "That feels good!");
        assert_eq!((home.room.hearts, eyes(&home)), (Some(0), Eyes::Happy));
        home.wait(3);
        assert_eq!(home.room.hearts, None);

        let mut home = Home::with(&[
            ("codex", "note", "First steps", 60),
            ("codex", "note", "Second steps", 1),
        ])
        .await;
        let mut told = Vec::new();
        for _ in 0..4 {
            home.keys("p").await;
            told.push(home.says());
        }
        assert!(told[0].contains("First steps"), "{told:?}");
        assert!(told[1].contains("Codex"), "{told:?}");
        assert!(told[2].contains("days"), "{told:?}");
        assert_eq!(told[3], told[0]);
    }

    #[tokio::test]
    async fn enter_shows_what_a_thing_stands_for() {
        let mut home = Home::with(&[
            ("codex", "bug_fix", "The old bug", 9),
            ("cli", "note", "Something else", 8),
            ("git", "commit", "1a2b3c4 — fix: the new bug", 4),
        ])
        .await;
        let titles = |home: &Home| -> Vec<String> {
            home.events
                .iter()
                .map(|event| event.title.clone())
                .collect()
        };
        home.wait(20);
        assert!(!hints(&home).contains("Enter"));
        home.keys("\n").await;
        assert_eq!(home.mode, AppMode::Cuby, "there is nothing to open");
        home.press(KeyCode::Left).await;
        assert_eq!(home.says(), "The newest: fix: the new bug");
        assert!(hints(&home).contains("Enter Open"));
        home.keys("\n").await;
        assert_eq!(
            (&home.mode, home.only),
            (&AppMode::List, Some(Thing::Fireflies))
        );
        assert_eq!(titles(&home), ["1a2b3c4 — fix: the new bug", "The old bug"]);
        // What comes meanwhile is in the list, if it is one of them.
        home.add(("codex", "bug_fix", "A third bug", 0)).await;
        home.add(("codex", "feature", "No bug", 0)).await;
        home.notice().await;
        assert_eq!(titles(&home)[0], "A third bug");
        assert_eq!((home.events.len(), home.remaining()), (3, 0));
        home.keys("\u{1b}").await;
        assert_eq!((&home.mode, home.only), (&AppMode::Cuby, None));
        assert_eq!(home.events.len(), 5);
        assert_eq!(home.room.near, Some(Thing::Fireflies));

        // Without any there is nothing to show, but Cuby says what it is for.
        home.press(KeyCode::Left).await;
        assert_eq!(home.says(), Thing::Books.explained()[0]);
        assert!(!hints(&home).contains("Enter"));
        home.keys("\n").await;
        assert_eq!(home.mode, AppMode::Cuby);

        // The notes have their own page.
        for note in ["a", "Try Redis"] {
            home.add_note(note).await;
        }
        home.notice().await;
        home.wait(20);
        home.press(KeyCode::Right).await;
        home.press(KeyCode::Right).await;
        assert_eq!(home.says(), "On top: Try Redis");
        home.keys("\n").await;
        assert_eq!(home.mode, AppMode::Notes);
        home.keys("\u{1b}").await;
        assert_eq!(home.mode, AppMode::Cuby);
    }

    #[tokio::test]
    async fn the_memories_below_can_be_opened() {
        let events = [5, 4, 3, 2, 1].map(|n| ("cli", "note", "a", n));
        let mut home = Home::with(&events).await;
        for (key, row_after) in [
            (KeyCode::Up, None),
            (KeyCode::Down, Some(0)),
            (KeyCode::Char('j'), Some(1)),
            (KeyCode::Char('k'), Some(0)),
            (KeyCode::Up, None),
        ] {
            home.press(key).await;
            assert_eq!(row(&home), row_after);
        }
        home.press(KeyCode::Left).await;
        home.keys("jjjjjjj").await;
        assert_eq!((row(&home), home.room.near), (Some(4), None));
        assert_eq!(home.room.selected, Some(1));
        // It stays selected when a new one comes on top.
        home.add(("cli", "note", "b", 0)).await;
        home.notice().await;
        assert_eq!(row(&home), Some(5));
        home.keys("\nd").await;
        assert_eq!(home.mode, AppMode::Diff(1));
        home.keys("\u{1b}\u{1b}").await;
        assert_eq!((&home.mode, row(&home)), (&AppMode::Cuby, Some(5)));
        home.keys("\nuy").await;
        assert_eq!((&home.mode, row(&home)), (&AppMode::Cuby, None));
        assert_eq!(home.room.facts.total, 5);
    }

    #[tokio::test]
    async fn every_other_key_leads_where_it_says() {
        let mut home = Home::with(&[]).await;
        for (keys, page) in [
            ("n", AppMode::Notes),
            ("\u{1b}", AppMode::Cuby),
            ("s", AppMode::Settings),
            ("\u{1b}", AppMode::Cuby),
            (",", AppMode::Settings),
            ("\u{1b}", AppMode::Cuby),
            ("\t", AppMode::List),
            // Not the page that this one was opened from.
            ("\u{1b}", AppMode::Cuby),
        ] {
            home.keys(keys).await;
            assert_eq!(home.mode, page, "{keys:?}");
        }
        home.press(KeyCode::BackTab).await;
        assert_eq!(home.mode, AppMode::Agents);
        home.press(KeyCode::Tab).await;
        home.keys("?").await;
        assert!(home.show_help);
        home.keys("?").await;

        let with = async |home: &mut Home, key, modifiers| {
            let key = KeyEvent::new(KeyCode::Char(key), modifiers);
            handle_input(&mut home.app, key).await.unwrap()
        };
        assert!(!with(&mut home, 'b', KeyModifiers::CONTROL).await);
        assert!(!with(&mut home, 'q', KeyModifiers::ALT).await);
        assert!(home.db.backups().unwrap().is_empty());
        for quits in [KeyCode::Esc, KeyCode::Char('q')] {
            assert!(home.press(quits).await);
        }
        assert!(with(&mut home, 'c', KeyModifiers::CONTROL).await);
        home.keys("f").await;
        assert!(with(&mut home, 'c', KeyModifiers::CONTROL).await);
    }

    #[tokio::test]
    async fn without_cuby_there_is_no_room() {
        let mut home = Home::with(&[]).await;
        home.app.home = AppMode::List;
        home.keys("s").await;
        home.selected_setting = crate::app::SETTINGS.len() - 1;
        home.keys(" \u{1b}").await;
        assert!(!home.settings.cuby);
        assert_eq!(home.mode, AppMode::List);
        for page in [AppMode::Notes, AppMode::Agents, AppMode::List] {
            home.keys("\t").await;
            assert_eq!(home.mode, page);
        }
        // Unless you ask for it.
        home.app.home = AppMode::Cuby;
        assert!(home.pages().contains(&AppMode::Cuby));

        // Whoever turns it off in a list that was opened there stays in traz.
        let mut home = Home::with(&[("codex", "bug_fix", "a", 5), ("cli", "note", "b", 4)]).await;
        home.app.home = AppMode::List;
        home.wait(5);
        home.press(KeyCode::Left).await;
        home.keys("\ns").await;
        assert_eq!((home.only, home.events.len()), (Some(Thing::Fireflies), 1));
        home.selected_setting = crate::app::SETTINGS.len() - 1;
        home.keys(" \u{1b}").await;
        assert!(!home.settings.cuby);
        home.keys("\u{1b}").await;
        assert_eq!((&home.mode, home.only), (&AppMode::List, None));
        assert_eq!(home.events.len(), 2);
        assert!(home.press(KeyCode::Esc).await);
    }
}
