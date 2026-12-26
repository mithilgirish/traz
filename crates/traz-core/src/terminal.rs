//! What a terminal can show: colours, symbols and links, and why traz thinks so.
//!
//! There is no way to ask a terminal about all of this, so traz goes by the variables that
//! terminals set. The commands, the TUI and `traz doctor` all use what is decided here.

use crate::redact::strip_controls;
use std::borrow::Cow;
use std::io::IsTerminal;

/// How many colours to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Colors {
    None,
    /// The 256 colours of the palette.
    Palette,
    /// All 24-bit colours.
    Full,
}

/// What traz decided, and because of what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice<T> {
    pub value: T,
    pub why: String,
}

impl<T> Choice<T> {
    fn new(value: T, why: impl Into<String>) -> Self {
        let why = why.into();
        Self { value, why }
    }
}

/// What to use in the terminal that a stream goes to.
#[derive(Debug, Clone)]
pub struct Terminal {
    pub name: String,
    /// Whether the cursor can move, for what is drawn over itself.
    pub can_move: bool,
    pub colors: Choice<Colors>,
    /// Whether to replace symbols with plain characters (see [`to_ascii`]).
    pub plain: Choice<bool>,
    /// Whether links to web pages work.
    pub links: Choice<bool>,
    /// Whether links to files work.
    pub file_links: Choice<bool>,
}

impl Terminal {
    /// The terminal that `stream` goes to.
    pub fn of(stream: &impl IsTerminal) -> Self {
        Self::seen(&Surroundings {
            variable: &|name| {
                std::env::var_os(name).map(|value| value.to_string_lossy().into_owned())
            },
            is_terminal: stream.is_terminal(),
            is_windows: cfg!(windows),
        })
    }

    fn seen(around: &Surroundings) -> Self {
        let links = links(around);
        Self {
            name: name(around),
            can_move: around.is_terminal && !around.is("TERM", "dumb"),
            colors: colors(around),
            plain: plain(around),
            file_links: file_links(around, &links),
            links,
        }
    }
}

/// What the decisions rest on.
struct Surroundings<'a> {
    variable: &'a dyn Fn(&str) -> Option<String>,
    is_terminal: bool,
    is_windows: bool,
}

/// Terminals by the name they give in `TERM_PROGRAM`, what people call them, and whether
/// they show links.
const PROGRAMS: [(&str, &str, bool); 10] = [
    ("Apple_Terminal", "macOS Terminal", false),
    ("ghostty", "Ghostty", true),
    ("Hyper", "Hyper", true),
    ("iTerm.app", "iTerm2", true),
    ("mintty", "mintty", true),
    ("tmux", "tmux", false),
    ("vscode", "VS Code", true),
    ("WarpTerminal", "Warp", true),
    ("WezTerm", "WezTerm", true),
    ("zed", "Zed", true),
];

/// Terminals by a part of `TERM`. All of them have 24-bit colours and show links.
const TERMS: [(&str, &str); 6] = [
    ("alacritty", "Alacritty"),
    ("contour", "Contour"),
    ("foot", "foot"),
    ("ghostty", "Ghostty"),
    ("kitty", "kitty"),
    ("wezterm", "WezTerm"),
];

/// The first build of macOS Terminal with 24-bit colours, which came with macOS 26.
const APPLE_WITH_ALL_COLORS: u32 = 464;

/// Longest value of a variable in a reason, in characters.
const LONGEST_VALUE: usize = 40;

impl Surroundings<'_> {
    /// The value of a variable, unless it is empty.
    fn get(&self, name: &str) -> Option<String> {
        (self.variable)(name).filter(|value| !value.is_empty())
    }

    fn has(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    fn is(&self, name: &str, value: &str) -> bool {
        self.get(name)
            .is_some_and(|is| is.eq_ignore_ascii_case(value))
    }

    /// A variable that turns something on or off.
    fn switch(&self, name: &str) -> Option<bool> {
        let value = self.get(name)?.trim().to_ascii_lowercase();
        Some(!matches!(value.as_str(), "0" | "false" | "no" | "off"))
    }

    /// `NAME=value`, to say what decided.
    fn shown(&self, name: &str) -> String {
        let value = self.get(name).unwrap_or_default();
        let value = strip_controls(&value).replace(['\n', '\r', '\t'], " ");
        let mut short: String = value.chars().take(LONGEST_VALUE).collect();
        if short.len() < value.len() {
            short.push('…');
        }
        format!("{name}={short}")
    }

    /// The first number of `TERM_PROGRAM_VERSION`: 3 for `3.5.1`.
    fn program_version(&self) -> u32 {
        let version = self.get("TERM_PROGRAM_VERSION").unwrap_or_default();
        let first = version.split('.').next().unwrap_or_default();
        first.trim().parse().unwrap_or(0)
    }

    /// The entry of [`PROGRAMS`] for `TERM_PROGRAM`.
    fn program(&self) -> Option<&'static (&'static str, &'static str, bool)> {
        PROGRAMS.iter().find(|(id, ..)| self.is("TERM_PROGRAM", id))
    }

    /// The entry of [`TERMS`] for `TERM`, such as `xterm-kitty` or `foot-extra`.
    fn term(&self) -> Option<&'static (&'static str, &'static str)> {
        let term = self.get("TERM")?.to_ascii_lowercase();
        let known = |(id, _): &&(&str, &str)| term.split('-').any(|part| part == *id);
        TERMS.iter().find(known)
    }

    fn is_in_tmux(&self) -> bool {
        let term = self.get("TERM").unwrap_or_default();
        self.has("TMUX") || self.is("TERM_PROGRAM", "tmux") || term.starts_with("tmux")
    }

    /// GNU screen. tmux can have a `TERM` of screen, too.
    fn is_in_screen(&self) -> bool {
        let term = self.get("TERM").unwrap_or_default();
        !self.is_in_tmux() && (self.has("STY") || term.starts_with("screen"))
    }

    /// Why there must not be a single escape code, if so.
    fn must_be_text(&self) -> Option<String> {
        if !self.is_terminal {
            return Some("the output does not go to a terminal".to_owned());
        }
        // Set to nothing, it does not count: https://no-color.org
        if self.has("NO_COLOR") {
            return Some(self.shown("NO_COLOR"));
        }
        self.is("TERM", "dumb").then(|| self.shown("TERM"))
    }
}

fn name(around: &Surroundings) -> String {
    let with_version = |name: &str| match around.get("TERM_PROGRAM_VERSION") {
        Some(_) => {
            let version = around.shown("TERM_PROGRAM_VERSION");
            let version = version.split_once('=').map_or("", |(_, version)| version);
            format!("{name} {version}")
        }
        None => name.to_owned(),
    };
    // These run in another terminal, whose variables can still be there.
    if around.is_in_tmux() && !around.is("TERM_PROGRAM", "tmux") {
        return "tmux".to_owned();
    }
    if around.is_in_screen() {
        return "GNU screen".to_owned();
    }
    if let Some((_, name, _)) = around.program() {
        return with_version(name);
    }
    if around.is("TERM", "linux") {
        return "the console of Linux".to_owned();
    }
    if around.has("WT_SESSION") {
        return "Windows Terminal".to_owned();
    }
    if let Some((_, name)) = around.term() {
        return (*name).to_owned();
    }
    for name in ["TERM_PROGRAM", "TERM"] {
        if around.has(name) {
            return format!("not known to traz ({})", around.shown(name));
        }
    }
    match around.is_windows {
        // Windows Terminal says nothing either if a program was started without it.
        true => "a console of Windows".to_owned(),
        false => "not known to traz".to_owned(),
    }
}

fn colors(around: &Surroundings) -> Choice<Colors> {
    if let Some(why) = around.must_be_text() {
        return Choice::new(Colors::None, why);
    }
    let wanted = around.get("TRAZ_COLORS").unwrap_or_default();
    match wanted.trim().to_ascii_lowercase().as_str() {
        "256" => return Choice::new(Colors::Palette, around.shown("TRAZ_COLORS")),
        "full" => return Choice::new(Colors::Full, around.shown("TRAZ_COLORS")),
        _ => {}
    }
    if around.is_in_tmux() {
        let why = "tmux changes them itself where the terminal does not have them";
        return Choice::new(Colors::Full, why);
    }
    if around.is_in_screen() {
        return Choice::new(Colors::Palette, "GNU screen");
    }
    // Before COLORTERM, which a file such as `.zshrc` can set in every terminal.
    if around.is("TERM_PROGRAM", "Apple_Terminal") {
        let colors = match around.program_version() >= APPLE_WITH_ALL_COLORS {
            true => Colors::Full,
            false => Colors::Palette,
        };
        let why = match around.has("TERM_PROGRAM_VERSION") {
            true => around.shown("TERM_PROGRAM_VERSION"),
            false => around.shown("TERM_PROGRAM"),
        };
        return Choice::new(colors, why);
    }
    if around.is("TERM_PROGRAM", "iTerm.app") && around.program_version() < 3 {
        return Choice::new(Colors::Palette, around.shown("TERM_PROGRAM_VERSION"));
    }
    if around.is("COLORTERM", "truecolor") || around.is("COLORTERM", "24bit") {
        return Choice::new(Colors::Full, around.shown("COLORTERM"));
    }
    // Windows Terminal has them, but does not set COLORTERM, not in WSL either.
    if around.has("WT_SESSION") {
        return Choice::new(Colors::Full, "WT_SESSION is set");
    }
    if around.program().is_some() {
        return Choice::new(Colors::Full, around.shown("TERM_PROGRAM"));
    }
    let term = around.get("TERM").unwrap_or_default();
    if around.term().is_some() || term.ends_with("-direct") {
        return Choice::new(Colors::Full, around.shown("TERM"));
    }
    if around.is_windows {
        return Choice::new(Colors::Full, "every console since Windows 10 has them");
    }
    Choice::new(
        Colors::Palette,
        "no variable says that this terminal has more",
    )
}

fn plain(around: &Surroundings) -> Choice<bool> {
    if let Some(plain) = around.switch("TRAZ_ASCII") {
        return Choice::new(plain, around.shown("TRAZ_ASCII"));
    }
    if !around.is_terminal {
        return Choice::new(false, "the output does not go to a terminal");
    }
    if around.is("TERM", "linux") {
        // The console without a desktop, whose fonts have few signs.
        return Choice::new(true, around.shown("TERM"));
    }
    if !around.is_windows {
        let locale = ["LC_ALL", "LC_CTYPE", "LANG"];
        if let Some(name) = locale.into_iter().find(|name| around.has(name)) {
            let value = around.get(name).unwrap_or_default().to_ascii_lowercase();
            let unicode = value.contains("utf-8") || value.contains("utf8");
            return Choice::new(!unicode, around.shown(name));
        }
    }
    Choice::new(
        false,
        "TRAZ_ASCII=1 replaces them, for example if you see boxes",
    )
}

fn links(around: &Surroundings) -> Choice<bool> {
    if let Some(why) = around.must_be_text() {
        return Choice::new(false, why);
    }
    if let Some(on) = around.switch("FORCE_HYPERLINK") {
        return Choice::new(on, around.shown("FORCE_HYPERLINK"));
    }
    if around.is_in_tmux() {
        let why = "tmux drops them unless its settings allow them; FORCE_HYPERLINK=1 turns them on";
        return Choice::new(false, why);
    }
    if around.is_in_screen() {
        return Choice::new(false, "GNU screen");
    }
    if let Some((_, _, links)) = around.program() {
        return Choice::new(*links, around.shown("TERM_PROGRAM"));
    }
    if around.has("WT_SESSION") {
        return Choice::new(true, "WT_SESSION is set");
    }
    if around.term().is_some() {
        return Choice::new(true, around.shown("TERM"));
    }
    // GNOME Terminal and others. Before 0.50, a link could crash them.
    let vte = around
        .get("VTE_VERSION")
        .and_then(|v| v.parse::<u32>().ok());
    if vte.is_some_and(|version| version >= 5000) {
        return Choice::new(true, around.shown("VTE_VERSION"));
    }
    let why = "no variable says that this terminal shows them; FORCE_HYPERLINK=1 turns them on";
    Choice::new(false, why)
}

/// A file is only where traz runs, and the terminal can be on another computer.
fn file_links(around: &Surroundings, links: &Choice<bool>) -> Choice<bool> {
    let elsewhere = [
        "SSH_CONNECTION",
        "SSH_TTY",
        "WSL_DISTRO_NAME",
        "REMOTE_CONTAINERS",
        "CODESPACES",
    ];
    if !links.value {
        return links.clone();
    }
    if let Some(name) = elsewhere.into_iter().find(|name| around.has(name)) {
        let why = format!("{name} is set, so the terminal may not find the files");
        return Choice::new(false, why);
    }
    if around.is("TERM_PROGRAM", "WarpTerminal") {
        return Choice::new(false, "Warp does not open them yet");
    }
    links.clone()
}

/// The plain character for a symbol that traz uses, or an empty text for one that is only
/// there to look nice. `None` for everything else.
pub fn plain_symbol(symbol: char) -> Option<&'static str> {
    Some(match symbol {
        '─' | '━' | '—' | '–' | '·' => "-",
        '═' => "=",
        '│' | '┃' | '║' => "|",
        // The other lines, which are corners and crossings.
        '\u{2500}'..='\u{257F}' => "+",
        '▏' | '▎' | '▍' | '▌' | '▐' | '▕' => "|",
        // The other blocks, which pictures are made of.
        '\u{2580}'..='\u{259F}' | '■' => "#",
        '●' | '◆' | '•' => "*",
        '○' => "o",
        '✓' => "+",
        '✗' | '❌' => "x",
        '⚠' => "!",
        'ℹ' => "i",
        '❯' | '→' => ">",
        '←' => "<",
        '↑' => "^",
        '↓' => "v",
        '…' => ".",
        '“' | '”' => "\"",
        '‘' | '’' => "'",
        '♪' | '♫' => "~",
        // What asks for the coloured form of the sign before it.
        '\u{fe0f}' => "",
        '⧉' | '☀' | '⚙' | '⚡' | '✨' | '❓' => "",
        '🌀' | '🌙' | '🌟' | '🌸' | '🍕' | '🎉' | '🎨' | '🎶' | '🐈' | '🐛' | '👋' | '💨'
        | '💻' | '📁' | '📝' | '😋' | '😢' | '😵' | '🚀' | '🤔' | '🥰' | '🧘' | '🧠' | '🧹' => {
            ""
        }
        _ => return None,
    })
}

/// `text` with plain characters in place of the symbols that traz uses. Everything else
/// stays, such as names in another script.
pub fn to_ascii(text: &str) -> Cow<'_, str> {
    if text.is_ascii() {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, plain_symbol(c)) {
            ('✓', _) => out.push_str("ok"),
            ('…', _) => out.push_str("..."),
            ('\u{fe0f}', _) => {}
            // The space after a small picture goes with it.
            (_, Some("")) => while chars.next_if_eq(&' ').is_some() {},
            (_, Some(plain)) => out.push_str(plain),
            (c, None) => out.push(c),
        }
    }
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A terminal of Linux or macOS with these variables.
    fn with(variables: &[(&str, &str)]) -> Terminal {
        around(variables, true, false)
    }

    fn windows(variables: &[(&str, &str)]) -> Terminal {
        around(variables, true, true)
    }

    fn around(variables: &[(&str, &str)], is_terminal: bool, is_windows: bool) -> Terminal {
        let variable = |name: &str| {
            let found = variables.iter().find(|(known, _)| *known == name);
            found.map(|(_, value)| (*value).to_owned())
        };
        Terminal::seen(&Surroundings {
            variable: &variable,
            is_terminal,
            is_windows,
        })
    }

    const XTERM: (&str, &str) = ("TERM", "xterm-256color");

    #[test]
    fn a_pipe_gets_nothing_but_text() {
        let known = [
            ("TERM_PROGRAM", "ghostty"),
            ("COLORTERM", "truecolor"),
            ("FORCE_HYPERLINK", "1"),
            ("TRAZ_COLORS", "full"),
        ];
        let pipe = around(&known, false, false);
        assert_eq!(pipe.colors.value, Colors::None);
        assert!(!pipe.links.value && !pipe.file_links.value && !pipe.can_move);
        assert_eq!(pipe.colors.why, "the output does not go to a terminal");
        assert_eq!(pipe.links.why, pipe.colors.why);
        assert_eq!(around(&known, true, false).colors.value, Colors::Full);
    }

    #[test]
    fn no_color_and_dumb_terminals_turn_escape_codes_off() {
        for off in [("NO_COLOR", "1"), ("NO_COLOR", "false"), ("TERM", "dumb")] {
            let terminal = with(&[off, ("COLORTERM", "truecolor"), ("FORCE_HYPERLINK", "1")]);
            assert_eq!(terminal.colors.value, Colors::None, "{off:?}");
            assert_eq!(terminal.colors.why, format!("{}={}", off.0, off.1));
            assert!(!terminal.links.value, "{off:?}");
            assert_eq!(terminal.can_move, off.0 != "TERM");
        }
        // Set to nothing, it does not count.
        let terminal = with(&[("NO_COLOR", ""), ("COLORTERM", "truecolor")]);
        assert_eq!(terminal.colors.value, Colors::Full);
    }

    #[test]
    fn each_terminal_gets_the_colors_it_has() {
        use Colors::{Full, Palette};
        let apple = ("TERM_PROGRAM", "Apple_Terminal");
        let tmux = ("TMUX", "/tmp/tmux-501/default,1,0");
        for (variables, colors, why) in [
            (vec![XTERM], Palette, "no variable says"),
            (vec![], Palette, "no variable says"),
            (
                vec![XTERM, ("COLORTERM", "truecolor")],
                Full,
                "COLORTERM=truecolor",
            ),
            (vec![XTERM, ("COLORTERM", "24bit")], Full, "COLORTERM=24bit"),
            (vec![XTERM, ("COLORTERM", "yes")], Palette, "no variable"),
            // Windows Terminal, in WSL.
            (vec![XTERM, ("WT_SESSION", "a-b")], Full, "WT_SESSION is"),
            (vec![("TERM", "xterm-kitty")], Full, "TERM=xterm-kitty"),
            (vec![("TERM", "xterm-ghostty")], Full, "TERM=xterm-ghostty"),
            (vec![("TERM", "alacritty")], Full, "TERM=alacritty"),
            (vec![("TERM", "xterm-direct")], Full, "TERM=xterm-direct"),
            (
                vec![XTERM, ("TERM_PROGRAM", "vscode")],
                Full,
                "TERM_PROGRAM=vscode",
            ),
            // macOS Terminal has them from macOS 26 on, whatever `.zshrc` says.
            (vec![XTERM, apple], Palette, "TERM_PROGRAM=Apple_Terminal"),
            (
                vec![
                    XTERM,
                    apple,
                    ("TERM_PROGRAM_VERSION", "455.1"),
                    ("COLORTERM", "truecolor"),
                ],
                Palette,
                "TERM_PROGRAM_VERSION=455.1",
            ),
            (
                vec![XTERM, apple, ("TERM_PROGRAM_VERSION", "464")],
                Full,
                "TERM_PROGRAM_VERSION=464",
            ),
            (
                vec![XTERM, apple, ("TERM_PROGRAM_VERSION", "470.2")],
                Full,
                "TERM_PROGRAM_VERSION=470.2",
            ),
            // tmux passes them on, or changes them itself. Its TERM can be that of screen.
            (vec![("TERM", "screen-256color"), tmux], Full, "tmux"),
            (vec![("TERM", "tmux-256color")], Full, "tmux"),
            (
                vec![XTERM, apple, ("TERM_PROGRAM_VERSION", "455"), tmux],
                Full,
                "tmux",
            ),
            (
                vec![("TERM", "screen.xterm-256color"), ("COLORTERM", "24bit")],
                Palette,
                "GNU screen",
            ),
            // What the user says comes first.
            (
                vec![("COLORTERM", "truecolor"), ("TRAZ_COLORS", "256")],
                Palette,
                "TRAZ_COLORS=256",
            ),
            (
                vec![XTERM, ("TRAZ_COLORS", "Full")],
                Full,
                "TRAZ_COLORS=Full",
            ),
            (vec![XTERM, ("TRAZ_COLORS", "many")], Palette, "no variable"),
        ] {
            let found = with(&variables).colors;
            assert_eq!(found.value, colors, "{variables:?}");
            assert!(found.why.starts_with(why), "{variables:?}: {}", found.why);
        }
        let iterm = |version| {
            let program = ("TERM_PROGRAM", "iTerm.app");
            with(&[XTERM, program, ("TERM_PROGRAM_VERSION", version)])
        };
        assert_eq!(iterm("2.9.1").colors.value, Palette);
        assert_eq!(iterm("3.5.11").colors.value, Full);
        // No console of Windows sets a variable for them.
        assert_eq!(windows(&[]).colors.value, Full);
        assert_eq!(windows(&[("NO_COLOR", "1")]).colors.value, Colors::None);
    }

    #[test]
    fn links_are_on_where_they_are_known_to_work() {
        let version = ("TERM_PROGRAM_VERSION", "1");
        for program in ["ghostty", "iTerm.app", "vscode", "WezTerm", "zed"] {
            let terminal = with(&[XTERM, ("TERM_PROGRAM", program), version]);
            assert!(
                terminal.links.value && terminal.file_links.value,
                "{program}"
            );
            assert_eq!(terminal.links.why, format!("TERM_PROGRAM={program}"));
        }
        assert!(with(&[("TERM", "xterm-kitty")]).links.value);
        assert!(windows(&[("WT_SESSION", "a-b")]).file_links.value);
        assert!(with(&[XTERM, ("VTE_VERSION", "7600")]).links.value);
        assert!(!with(&[XTERM, ("VTE_VERSION", "4601")]).links.value);

        // The old console of Windows would show nothing of them.
        assert!(!windows(&[]).links.value);
        for variables in [
            vec![XTERM],
            vec![XTERM, ("TERM_PROGRAM", "Apple_Terminal")],
            vec![XTERM, ("TERM_PROGRAM", "tmux"), ("TMUX", "x")],
            // Started in kitty, so the variables of both are there.
            vec![("TERM", "tmux-256color"), ("KITTY_WINDOW_ID", "1")],
            vec![("TERM", "screen"), ("TERM_PROGRAM", "ghostty")],
        ] {
            assert!(!with(&variables).links.value, "{variables:?}");
        }
        let forced = |value| with(&[XTERM, ("FORCE_HYPERLINK", value)]).links;
        assert!(forced("1").value && !forced("0").value && !forced("").value);
        let off = with(&[("TERM", "xterm-kitty"), ("FORCE_HYPERLINK", "0")]);
        assert_eq!(off.links.why, "FORCE_HYPERLINK=0");
        assert!(!off.links.value && !off.file_links.value);
    }

    #[test]
    fn files_open_only_where_the_terminal_finds_them() {
        for elsewhere in [
            "SSH_CONNECTION",
            "SSH_TTY",
            "WSL_DISTRO_NAME",
            "REMOTE_CONTAINERS",
            "CODESPACES",
        ] {
            let terminal = with(&[("TERM", "xterm-ghostty"), (elsewhere, "10.1.2.3 22")]);
            assert!(terminal.links.value, "{elsewhere}");
            assert!(!terminal.file_links.value, "{elsewhere}");
            // The value can be private, and does not matter.
            let why = &terminal.file_links.why;
            assert!(why.starts_with(&format!("{elsewhere} is set")), "{why}");
            assert!(!why.contains("10.1.2.3"), "{why}");
        }
        let warp = with(&[XTERM, ("TERM_PROGRAM", "WarpTerminal")]);
        assert!(warp.links.value && !warp.file_links.value);
    }

    #[test]
    fn symbols_are_replaced_where_they_cannot_be_shown() {
        let plain = |variables: &[(&str, &str)]| with(variables).plain;
        assert!(!plain(&[XTERM]).value);
        assert!(!plain(&[XTERM, ("LANG", "de_DE.UTF-8")]).value);
        assert!(!plain(&[XTERM, ("LC_ALL", ""), ("LANG", "C.utf8")]).value);
        assert!(plain(&[XTERM, ("LANG", "C")]).value);
        // The first of them decides.
        let latin = [("LC_ALL", "de_DE.ISO-8859-1"), ("LANG", "de_DE.UTF-8")];
        assert_eq!(plain(&latin).why, "LC_ALL=de_DE.ISO-8859-1");
        assert!(plain(&latin).value);
        assert!(plain(&[("TERM", "linux"), ("LANG", "C.UTF-8")]).value);
        assert!(plain(&[XTERM, ("TRAZ_ASCII", "1")]).value);
        assert!(!plain(&[("TERM", "linux"), ("TRAZ_ASCII", "0")]).value);
        assert!(!windows(&[("LANG", "C")]).plain.value);

        // In a pipe, only what the user says counts.
        assert!(!around(&[("LANG", "C")], false, false).plain.value);
        assert!(around(&[("TRAZ_ASCII", "1")], false, false).plain.value);
    }

    #[test]
    fn the_terminal_has_a_name() {
        let version = ("TERM_PROGRAM_VERSION", "1.107.0");
        for (variables, name) in [
            (vec![("TERM_PROGRAM", "vscode"), version], "VS Code 1.107.0"),
            (vec![XTERM, ("WT_SESSION", "a-b")], "Windows Terminal"),
            (vec![("TERM", "xterm-kitty")], "kitty"),
            (vec![("TERM", "screen-256color"), ("TMUX", "x")], "tmux"),
            (vec![("TERM_PROGRAM", "vscode"), ("TMUX", "x")], "tmux"),
            (vec![("TERM", "screen")], "GNU screen"),
            (vec![("TERM", "linux")], "the console of Linux"),
            (vec![XTERM], "not known to traz (TERM=xterm-256color)"),
            (vec![], "not known to traz"),
        ] {
            assert_eq!(with(&variables).name, name);
        }
        assert_eq!(windows(&[]).name, "a console of Windows");
    }

    /// Whoever starts traz sets them, and their value is shown.
    #[test]
    fn a_strange_value_does_no_harm() {
        let long = "x".repeat(500);
        let evil = "\u{1b}]0;hi\u{7}\nmore";
        let terminal = with(&[("TERM_PROGRAM", evil), ("TRAZ_ASCII", &long)]);
        assert_eq!(terminal.name, "not known to traz (TERM_PROGRAM=]0;hi more)");
        assert_eq!(terminal.plain.why.chars().count(), 11 + LONGEST_VALUE + 1);
        let version = with(&[("TERM_PROGRAM", "zed"), ("TERM_PROGRAM_VERSION", evil)]);
        assert!(!version.name.contains(char::is_control), "{}", version.name);
    }

    #[test]
    fn plain_text_says_the_same() {
        for (text, plain) in [
            ("  ✓ Saved · 3m ago…", "  ok Saved - 3m ago..."),
            ("├── “Files” → 2", "+-- \"Files\" > 2"),
            ("🎉 All good!", "All good!"),
            ("Let's go! 🚀", "Let's go! "),
            ("⚠️ Careful", "! Careful"),
            ("█ ┌──┐ █", "# +--+ #"),
            // Not traz's own.
            ("Größe, 日本語 👍", "Größe, 日本語 👍"),
        ] {
            assert_eq!(to_ascii(text), plain);
        }
        assert!(matches!(to_ascii("only ascii"), Cow::Borrowed(_)));
    }
}
