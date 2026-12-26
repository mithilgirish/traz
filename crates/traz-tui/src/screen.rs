//! Makes a drawn page fit the terminal: colours that it does not have become similar ones,
//! and symbols that it cannot show become plain characters.
//!
//! The pages draw as if a terminal could show everything. This happens at the end, for the
//! whole screen, so it also covers colours that are mixed on the way, such as in Cuby's
//! room, and those of a `theme.json`.

use std::collections::HashMap;
use std::sync::LazyLock;

use ratatui::buffer::{Buffer, Cell};
use ratatui::style::{Color, Modifier, Style};
use traz_core::terminal::{Colors, Terminal, plain_symbol};
use unicode_width::UnicodeWidthStr;

type Rgb = [u8; 3];

/// What to change in each page before it is shown.
pub struct Look {
    colors: Colors,
    plain: bool,
    /// Colours that were looked up before.
    known: HashMap<Rgb, u8>,
}

impl Look {
    pub fn of_terminal() -> Self {
        let terminal = Terminal::of(&std::io::stdout());
        Self::new(terminal.colors.value, terminal.plain.value)
    }

    fn new(colors: Colors, plain: bool) -> Self {
        let known = HashMap::new();
        Self {
            colors,
            plain,
            known,
        }
    }

    pub fn adapt(&mut self, page: &mut Buffer) {
        if self.plain {
            let width = usize::from(page.area.width).max(1);
            for row in page.content.chunks_mut(width) {
                use_plain_characters(row, self.colors != Colors::None);
            }
        }
        if self.colors != Colors::Full {
            for cell in &mut page.content {
                cell.fg = self.color(cell.fg);
                cell.bg = self.color(cell.bg);
            }
        }
    }

    fn color(&mut self, color: Color) -> Color {
        match (self.colors, color) {
            (Colors::None, _) => Color::Reset,
            (Colors::Palette, Color::Rgb(r, g, b)) => {
                let rgb = [r, g, b];
                Color::Indexed(*self.known.entry(rgb).or_insert_with(|| nearest(rgb)))
            }
            (_, color) => color,
        }
    }
}

/// Replace the symbols in a row. Each keeps its width, so nothing moves.
fn use_plain_characters(row: &mut [Cell], has_colors: bool) {
    for column in 0..row.len() {
        let cell = &mut row[column];
        let symbol = cell.symbol();
        let Some(plain) = symbol.chars().next().and_then(plain_symbol) else {
            continue;
        };
        let is_wide = symbol.width() > 1;
        // A picture is made of colours, so a space can be a part of it, too. A whole block is
        // also the cursor, which must stay visible without colours.
        let is_picture = matches!(symbol, "▀" | "▄") || (symbol == "█" && has_colors);
        if is_picture && cell.fg != Color::Reset {
            cell.set_symbol(" ").bg = cell.fg;
        } else {
            cell.set_symbol(if plain.is_empty() { " " } else { plain });
        }
        // The second column of a wide symbol gets a cell of its own again.
        let (color, modifier) = (cell.bg, cell.modifier);
        if is_wide && let Some(next) = row.get_mut(column + 1) {
            next.set_symbol(" ");
            next.set_style(style(color, modifier));
        }
    }
}

fn style(background: Color, modifier: Modifier) -> Style {
    Style::new().bg(background).add_modifier(modifier)
}

/// The first 16 colours of the palette look different in each terminal, so they are not
/// used.
const FIRST: u8 = 16;

/// The colours of the palette from [`FIRST`] on, as [`oklab`] has them.
static PALETTE: LazyLock<Vec<[f32; 3]>> =
    LazyLock::new(|| (FIRST..=255).map(|n| oklab(in_palette(n))).collect());

/// Colour `n` of the palette: a cube of 6 x 6 x 6 colours, and then 24 greys.
fn in_palette(n: u8) -> Rgb {
    match n.saturating_sub(FIRST) {
        n @ 0..=215 => [n / 36, n / 6 % 6, n % 6].map(|step| match step {
            0 => 0,
            step => 55 + 40 * step,
        }),
        n => [8 + 10 * (n - 216); 3],
    }
}

/// The colour of the palette that looks most like `rgb`.
///
/// It is compared the way eyes do it. By the plain numbers, the panels of the light theme
/// would get the same grey as what is behind them.
fn nearest(rgb: Rgb) -> u8 {
    let wanted = oklab(rgb);
    let distance = |color: &[f32; 3]| -> f32 {
        let parts = color.iter().zip(wanted);
        parts.map(|(a, b)| (a - b) * (a - b)).sum()
    };
    let palette = (FIRST..=255).zip(PALETTE.iter());
    palette
        .min_by(|(_, a), (_, b)| distance(a).total_cmp(&distance(b)))
        .map_or(FIRST, |(n, _)| n)
}

/// A colour as lightness and two parts for its tint, so that equal steps look equal
/// (<https://bottosson.github.io/posts/oklab/>).
#[allow(clippy::excessive_precision)]
fn oklab(rgb: Rgb) -> [f32; 3] {
    let [r, g, b] = rgb.map(|part| {
        let part = f32::from(part) / 255.0;
        match part <= 0.04045 {
            true => part / 12.92,
            false => ((part + 0.055) / 1.055).powf(2.4),
        }
    });
    let l = (0.412_221_47 * r + 0.536_332_54 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_55 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_84 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::Theme;
    use ratatui::layout::Rect;

    fn adapted(color: Color) -> Color {
        Look::new(Colors::Palette, false).color(color)
    }

    #[test]
    fn a_color_of_the_palette_stays_the_same() {
        assert_eq!(in_palette(16), [0, 0, 0]);
        assert_eq!(in_palette(110), [135, 175, 215]);
        assert_eq!(in_palette(231), [255, 255, 255]);
        assert_eq!(in_palette(232), [8, 8, 8]);
        assert_eq!(in_palette(255), [238, 238, 238]);
        for n in FIRST..=255 {
            assert_eq!(in_palette(nearest(in_palette(n))), in_palette(n), "{n}");
        }
        // These are not changed: the user chose them in the terminal.
        for color in [Color::Reset, Color::White, Color::Indexed(3)] {
            assert_eq!(adapted(color), color);
        }
    }

    /// Panels must not melt into what is behind them, nor red into pink.
    #[test]
    fn the_themes_stay_readable_with_256_colors() {
        for theme in [Theme::dark(), Theme::light()] {
            let grounds = [theme.bg_dark, theme.panel_bg, theme.sel_bg];
            let texts = [
                theme.text_muted,
                theme.text_main,
                theme.blue,
                theme.green,
                theme.pink,
                theme.yellow,
                theme.red,
            ];
            let colors: Vec<_> = grounds.into_iter().chain(texts).map(adapted).collect();
            for (n, color) in colors.iter().enumerate() {
                assert!(!colors[..n].contains(color), "{n}: {colors:?}");
                let kept = matches!(color, Color::Indexed(_) | Color::White);
                assert!(kept, "{color:?}");
            }
        }
        assert_eq!(adapted(Color::Rgb(17, 17, 27)), Color::Indexed(233));
        assert_eq!(adapted(Color::Rgb(230, 233, 240)), Color::Indexed(254));
    }

    fn page(text: &str) -> Buffer {
        let area = Rect::new(0, 0, text.width() as u16, 1);
        let mut page = Buffer::empty(area);
        let blue = Style::new().fg(Color::Rgb(0, 0, 255)).bg(Color::Black);
        page.set_string(0, 0, text, blue);
        page
    }

    fn text(page: &Buffer) -> String {
        page.content.iter().map(Cell::symbol).collect()
    }

    #[test]
    fn plain_characters_take_the_same_room() {
        for (symbols, plain) in [
            ("┌─ Notes ─┐", "+- Notes -+"),
            ("▍ 📁 a.db │", "|    a.db |"),
            ("✓ 1 → 2 …", "+ 1 > 2 ."),
            ("日本語 ok", "日 本 語  ok"),
        ] {
            let mut page = page(symbols);
            Look::new(Colors::Full, true).adapt(&mut page);
            assert_eq!(text(&page), plain);
        }
        let mut wide = page("📁a");
        Look::new(Colors::Full, true).adapt(&mut wide);
        assert_eq!(wide[(1, 0)].bg, Color::Black);
        assert_eq!(wide[(2, 0)].symbol(), "a");
    }

    #[test]
    fn a_picture_without_blocks_is_made_of_colors() {
        let mut picture = page("▀█");
        Look::new(Colors::Palette, true).adapt(&mut picture);
        assert_eq!(text(&picture), "  ");
        assert_eq!(picture[(0, 0)].bg, Color::Indexed(21));

        // Without colours, there is no picture, but still a cursor.
        let mut picture = page("▀ █");
        Look::new(Colors::None, true).adapt(&mut picture);
        assert_eq!(text(&picture), "  #");
    }

    #[test]
    fn no_color_means_none() {
        let mut page = page("▍ text");
        page[(2, 0)].modifier = Modifier::BOLD;
        Look::new(Colors::None, false).adapt(&mut page);
        assert_eq!(text(&page), "▍ text");
        let is_plain = |cell: &Cell| cell.fg == Color::Reset && cell.bg == Color::Reset;
        assert!(page.content.iter().all(is_plain));
        assert_eq!(page[(2, 0)].modifier, Modifier::BOLD);
    }

    #[test]
    fn a_terminal_that_shows_everything_gets_the_page_as_it_is() {
        let before = page("▍ 📁 ▀");
        let mut after = before.clone();
        Look::new(Colors::Full, false).adapt(&mut after);
        assert_eq!(after, before);
    }
}
