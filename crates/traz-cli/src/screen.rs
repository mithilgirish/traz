//! Where everything goes that the commands print.
//!
//! `println!` and its relatives in this crate end here (see `main.rs`), so what a terminal
//! can show is respected in one place, and separately for stdout and stderr: a pipe, a
//! file, `NO_COLOR` and `TERM=dumb` get no escape codes, and `TRAZ_ASCII=1` gets plain
//! characters. The old console of Windows is told to understand escape codes.
//!
//! What another program reads, such as JSON, goes through `print_data!` and stays as it is.

use anstream::{AutoStream, ColorChoice};
use std::borrow::Cow;
use std::fmt::Arguments;
use std::io::{self, ErrorKind, IsTerminal, Write};
use std::sync::OnceLock;
use traz_core::terminal::{Colors, Terminal, to_ascii};

/// The terminal that stdout goes to.
pub fn out() -> &'static Terminal {
    static OUT: OnceLock<Terminal> = OnceLock::new();
    OUT.get_or_init(|| Terminal::of(&io::stdout()))
}

/// The terminal that stderr goes to.
fn err() -> &'static Terminal {
    static ERR: OnceLock<Terminal> = OnceLock::new();
    ERR.get_or_init(|| Terminal::of(&io::stderr()))
}

/// Where errors go, and the log.
pub fn errors() -> AutoStream<io::Stderr> {
    let codes = match err().colors.value {
        Colors::None => ColorChoice::Never,
        // Where a console has no escape codes, this gives it the colours in another way.
        Colors::Palette | Colors::Full => ColorChoice::Always,
    };
    AutoStream::new(io::stderr(), codes)
}

/// What `print!` does.
pub fn print(text: Arguments) {
    let text = text.to_string();
    let text = fitting(&text, out());
    if cfg!(test) {
        // Only this is kept back until a test fails.
        std::print!("{text}");
        return;
    }
    check(match out().colors.value {
        Colors::None => AutoStream::never(io::stdout()).write_all(text.as_bytes()),
        Colors::Palette | Colors::Full => with_codes().write_all(text.as_bytes()),
    });
}

/// What `eprint!` does.
pub fn print_error(text: Arguments) {
    let text = text.to_string();
    let text = fitting(&text, err());
    if cfg!(test) {
        std::eprint!("{text}");
        return;
    }
    // Nobody can be told that this does not work.
    let _ = errors().write_all(text.as_bytes());
}

/// What `print_data!` does: print `text` as it is.
pub fn print_data(text: Arguments) {
    if cfg!(test) {
        std::print!("{text}");
        return;
    }
    check(match out().colors.value {
        Colors::None => io::stdout().write_fmt(text),
        Colors::Palette | Colors::Full => with_codes().write_fmt(text),
    });
}

/// Print `text` with codes that move the cursor or clear something. Only for a terminal
/// where the cursor can move, but also without colours.
pub fn draw(text: &str) {
    if out().can_move {
        let text = fitting(text, out());
        let mut stdout = with_codes();
        check(stdout.write_all(text.as_bytes()));
        check(stdout.flush());
    }
}

fn fitting<'t>(text: &'t str, terminal: &Terminal) -> Cow<'t, str> {
    match terminal.plain.value {
        true => to_ascii(text),
        false => Cow::Borrowed(text),
    }
}

/// Stdout, with escape codes turned on in a console of Windows.
fn with_codes() -> AutoStream<io::Stdout> {
    // The library turns them on for stdout and then for stderr. If only stderr goes to a
    // file, it takes that for a console without them, and would drop links and what moves
    // the cursor.
    let codes = match io::stderr().is_terminal() {
        true => ColorChoice::Always,
        false => ColorChoice::AlwaysAnsi,
    };
    AutoStream::new(io::stdout(), codes)
}

/// `traz recent | head -1` closes the pipe before traz is done, and that is fine.
fn check(printed: io::Result<()>) {
    if let Err(e) = printed
        && e.kind() != ErrorKind::BrokenPipe
    {
        panic!("Cannot print: {e}");
    }
}

#[cfg(test)]
mod tests {
    use traz_core::terminal::plain_symbol;

    /// A symbol that `TRAZ_ASCII=1` does not know would still be there with it.
    #[test]
    fn each_symbol_has_a_plain_character() {
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        for folder in [folder.join("src"), folder.join("../traz-tui/src")] {
            for file in std::fs::read_dir(folder).unwrap() {
                let file = file.unwrap().path();
                let code = std::fs::read_to_string(&file).unwrap();
                let code = code.split("#[cfg(test)]").next().unwrap();
                let lines = code.lines().map(str::trim_start);
                for line in lines.filter(|line| !line.starts_with("//")) {
                    for c in line.chars().filter(|c| !c.is_ascii()) {
                        assert!(plain_symbol(c).is_some(), "{c} in {}", file.display());
                    }
                }
            }
        }
    }
}
