//! Pictures for the terminal: each cell shows two pixels, one above the other,
//! as a half block in one colour on another. And Cuby, drawn with them.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};

/// The red, green and blue of a colour.
fn rgb(color: Color) -> [f32; 3] {
    match color {
        Color::Rgb(r, g, b) => [r, g, b].map(f32::from),
        Color::Black => [0.0; 3],
        // The themes have no other colour without numbers.
        _ => [255.0; 3],
    }
}

/// The colour that is `part` of the way from `a` to `b`.
pub fn mix(a: Color, b: Color, part: f32) -> Color {
    let (a, b) = (rgb(a), rgb(b));
    let [r, g, b] = [0, 1, 2].map(|i| (a[i] + (b[i] - a[i]) * part.clamp(0.0, 1.0)).round() as u8);
    Color::Rgb(r, g, b)
}

/// Whether dark text is what shows on this colour.
pub fn is_light(color: Color) -> bool {
    let [r, g, b] = rgb(color);
    0.299 * r + 0.587 * g + 0.114 * b > 140.0
}

/// A picture. What is drawn outside of it is left out.
pub struct Picture {
    width: i32,
    height: i32,
    pixels: Vec<Color>,
}

impl Picture {
    pub fn new(width: i32, height: i32, color: Color) -> Self {
        let (width, height) = (width.max(0), height.max(0));
        Self {
            width,
            height,
            pixels: vec![color; (width * height) as usize],
        }
    }

    fn index(&self, x: i32, y: i32) -> Option<usize> {
        let inside = (0..self.width).contains(&x) && (0..self.height).contains(&y);
        inside.then(|| (y * self.width + x) as usize)
    }

    pub fn at(&self, x: i32, y: i32) -> Option<Color> {
        self.index(x, y).map(|i| self.pixels[i])
    }

    pub fn dot(&mut self, x: i32, y: i32, color: Color) {
        if let Some(i) = self.index(x, y) {
            self.pixels[i] = color;
        }
    }

    pub fn rect(&mut self, x: i32, y: i32, width: i32, height: i32, color: Color) {
        for y in y..y + height {
            for x in x..x + width {
                self.dot(x, y, color);
            }
        }
    }

    /// Draw `rows` of characters, each a pixel in the colour that `palette`
    /// has for it. The others are see-through.
    pub fn art(&mut self, x: i32, y: i32, rows: &[&str], palette: &[(char, Color)]) {
        for (y, row) in (y..).zip(rows) {
            for (x, pixel) in (x..).zip(row.chars()) {
                if let Some((_, color)) = palette.iter().find(|(name, _)| *name == pixel) {
                    self.dot(x, y, *color);
                }
            }
        }
    }

    /// A small light, which also shines on what is around it.
    pub fn glow(&mut self, x: i32, y: i32, radius: i32, color: Color) {
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                let far = ((dx * dx + dy * dy) as f32).sqrt();
                let light = match far {
                    0.0 => 1.0,
                    far if far < 1.1 => 0.55,
                    far if far <= radius as f32 => 0.22,
                    _ => continue,
                };
                if let Some(below) = self.at(x + dx, y + dy) {
                    self.dot(x + dx, y + dy, mix(below, color, light));
                }
            }
        }
    }

    /// Show the picture in `area`, from its pixel at `left` and `top` on.
    pub fn draw(&self, buffer: &mut Buffer, area: Rect, left: i32, top: i32) {
        let area = area.intersection(buffer.area);
        for row in 0..area.height {
            for column in 0..area.width {
                let (x, y) = (left + i32::from(column), top + 2 * i32::from(row));
                let (Some(upper), Some(lower)) = (self.at(x, y), self.at(x, y + 1)) else {
                    continue;
                };
                let cell = &mut buffer[(area.x + column, area.y + row)];
                cell.reset();
                if upper == lower {
                    cell.set_style(Style::new().bg(upper));
                } else {
                    cell.set_char('▀');
                    cell.set_style(Style::new().fg(upper).bg(lower));
                }
            }
        }
    }
}

/// Cuby's size, with the feet.
pub const CUBY: (i32, i32) = (16, 12);

/// The dark screen in Cuby's face, and what shows on it.
const SCREEN: Color = Color::Rgb(17, 17, 27);
const LIGHT: Color = Color::White;
const CHEEKS: Color = Color::Rgb(245, 194, 231);

const BODY: [&str; 11] = [
    "..BBBBBBBBBBBB..",
    ".BLLLLLLLLLLLLB.",
    ".BLSSSSSSSSSSBD.",
    ".BSSSSSSSSSSSSD.",
    ".BSSSSSSSSSSSSD.",
    ".BSSSSSSSSSSSSD.",
    ".BSSSSSSSSSSSSD.",
    ".BSSSSSSSSSSSSD.",
    ".BBSSSSSSSSSSBD.",
    ".BBBBBBBBBBBBBD.",
    "..DDDDDDDDDDDD..",
];

/// Standing, and the two steps of walking.
const FEET: [&str; 3] = ["...DD......DD...", "....DD....DD....", "..DD........DD.."];

/// A Cuby that does not know much yet.
const SMALL: [&str; 7] = [
    ".BBBBBBBB.",
    "BLLLLLLLLB",
    "BSSSSSSSSD",
    "BSSSSSSSSD",
    "BSSSSSSSSD",
    "BSSSSSSSSD",
    ".DDDDDDDD.",
];
const SMALL_FEET: [&str; 3] = ["..D....D..", "...D..D...", ".D......D."];

/// The size of a small Cuby, with the feet.
pub const SMALL_CUBY: (i32, i32) = (10, 8);

/// How Cuby's eyes look. Each is the same as a face of the header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Eyes {
    #[default]
    Open,
    Happy,
    Wide,
    Closed,
    /// On the keyboard.
    Down,
    Dead,
}

impl Eyes {
    fn art(self) -> [&'static str; 3] {
        match self {
            Eyes::Open => [".WW.", ".WW.", ".WW."],
            Eyes::Happy => [".WW.", "W..W", "...."],
            Eyes::Wide => ["WWWW", "W..W", "WWWW"],
            Eyes::Closed => ["....", "....", "WWWW"],
            Eyes::Down => ["....", ".WW.", ".WW."],
            Eyes::Dead => ["W..W", ".WW.", "W..W"],
        }
    }

    /// One eye of a small Cuby, which has two pixels for it.
    fn small(self) -> [bool; 2] {
        match self {
            Eyes::Open | Eyes::Wide | Eyes::Dead => [true, true],
            Eyes::Happy => [true, false],
            Eyes::Closed | Eyes::Down => [false, true],
        }
    }

    /// The same eyes as text.
    pub fn text(self) -> &'static str {
        match self {
            Eyes::Open => "■ ■",
            Eyes::Happy => "^ ^",
            Eyes::Wide => "O O",
            Eyes::Closed => "- -",
            Eyes::Down => "v v",
            Eyes::Dead => "X X",
        }
    }
}

/// How Cuby looks right now.
#[derive(Debug, Clone, Copy, Default)]
pub struct Pose {
    pub eyes: Eyes,
    /// To the left (-1), straight ahead or to the right (1).
    pub look: i32,
    /// Which of the [`FEET`].
    pub step: usize,
    pub is_small: bool,
}

/// Draw Cuby with the upper left corner at `x` and `y`.
pub fn cuby(picture: &mut Picture, x: i32, y: i32, color: Color, pose: Pose) {
    let palette = [
        ('B', color),
        ('L', mix(color, Color::White, 0.42)),
        ('D', mix(color, SCREEN, 0.36)),
        ('S', SCREEN),
    ];
    let has_cheeks = pose.eyes == Eyes::Happy;
    if pose.is_small {
        picture.art(x, y, &SMALL, &palette);
        picture.art(x, y + 7, &[SMALL_FEET[pose.step]], &palette);
        for (row, lit) in (y + 3..).zip(pose.eyes.small()) {
            for eye in [x + 2, x + 7] {
                if lit {
                    picture.dot(eye + pose.look, row, LIGHT);
                }
            }
        }
        if has_cheeks {
            picture.dot(x + 1, y + 5, CHEEKS);
            picture.dot(x + 8, y + 5, CHEEKS);
        }
        return;
    }
    picture.art(x, y, &BODY, &palette);
    picture.art(x, y + 11, &[FEET[pose.step]], &palette);
    for eye in [x + 3, x + 9] {
        let eyes = pose.eyes.art();
        picture.art(eye + pose.look, y + 4, &eyes, &[('W', LIGHT)]);
    }
    if has_cheeks {
        picture.dot(x + 3, y + 7, CHEEKS);
        picture.dot(x + 12, y + 7, CHEEKS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::Theme;

    const RED: Color = Color::Rgb(200, 0, 0);
    const BLUE: Color = Color::Rgb(0, 0, 100);

    #[test]
    fn a_colour_between_two_others() {
        assert_eq!(mix(RED, BLUE, 0.0), RED);
        assert_eq!(mix(RED, BLUE, 0.5), Color::Rgb(100, 0, 50));
        assert_eq!(mix(RED, BLUE, 1.0), BLUE);
        // Out of range is one of the ends.
        assert_eq!(mix(RED, BLUE, 7.0), BLUE);
        assert_eq!(mix(Color::White, Color::Black, 1.0), Color::Rgb(0, 0, 0));
        assert!(is_light(Color::White) && !is_light(BLUE));
        assert!(is_light(Theme::light().bg_dark) && !is_light(Theme::dark().bg_dark));
    }

    #[test]
    fn a_cell_shows_the_pixel_above_and_the_one_below() {
        let mut picture = Picture::new(2, 4, BLUE);
        picture.dot(0, 0, RED);
        picture.dot(1, 3, RED);
        let area = Rect::new(1, 1, 5, 5);
        let mut buffer = Buffer::empty(Rect::new(0, 0, 4, 4));
        buffer.set_string(0, 1, "abcd", Style::default());
        picture.draw(&mut buffer, area, 0, 0);
        let cell = |x: u16, y: u16| {
            let cell = &buffer[(x, y)];
            (cell.symbol().to_owned(), cell.fg, cell.bg)
        };
        assert_eq!(cell(1, 1), ("▀".into(), RED, BLUE));
        assert_eq!(cell(2, 2), ("▀".into(), BLUE, RED));
        // Where both are the same there is nothing to draw but the background.
        assert_eq!(cell(2, 1), (" ".into(), Color::Reset, BLUE));
        // What is beside the picture stays as it is.
        assert_eq!((cell(0, 1).0, cell(3, 1).0), ("a".into(), "d".into()));

        // A part of it, which also begins at an odd row.
        let mut buffer = Buffer::empty(Rect::new(0, 0, 4, 4));
        let area = buffer.area;
        picture.draw(&mut buffer, area, 1, 2);
        assert_eq!(buffer[(0, 0)].bg, RED);
        assert_eq!(buffer[(1, 0)].bg, Color::Reset);
    }

    #[test]
    fn what_does_not_fit_into_a_picture_is_left_out() {
        for (width, height) in [(0, 0), (-3, 5), (1, 1), (20, 14)] {
            let mut picture = Picture::new(width, height, BLUE);
            for (x, y) in [(-100, -100), (-5, -5), (0, 0), (15, 9), (100, 100)] {
                picture.rect(x, y, 30, 30, RED);
                picture.glow(x, y, 3, RED);
                for is_small in [false, true] {
                    let pose = Pose {
                        is_small,
                        ..Pose::default()
                    };
                    cuby(&mut picture, x, y, RED, pose);
                }
            }
            let mut buffer = Buffer::empty(Rect::new(0, 0, 9, 3));
            picture.draw(&mut buffer, Rect::new(5, 2, 50, 50), -4, -7);
        }
        // It does not come in on the other side.
        let mut picture = Picture::new(4, 4, BLUE);
        picture.dot(4, 1, RED);
        picture.dot(-1, 2, RED);
        assert!(picture.pixels.iter().all(|pixel| *pixel == BLUE));
    }

    #[test]
    fn cuby_has_its_size_and_every_face_is_another() {
        for is_small in [false, true] {
            let (width, height) = if is_small { SMALL_CUBY } else { CUBY };
            let mut faces = Vec::new();
            for eyes in [
                Eyes::Open,
                Eyes::Happy,
                Eyes::Wide,
                Eyes::Closed,
                Eyes::Down,
                Eyes::Dead,
            ] {
                let mut picture = Picture::new(width + 2, height + 2, BLUE);
                let pose = Pose {
                    eyes,
                    is_small,
                    ..Pose::default()
                };
                cuby(&mut picture, 1, 1, RED, pose);
                let drawn = |x, y| picture.at(x, y) != Some(BLUE);
                let edge = (0..width + 2).flat_map(|x| [(x, 0), (x, height + 1)]);
                assert!(edge.into_iter().all(|(x, y)| !drawn(x, y)));
                assert!((0..width).any(|x| drawn(x + 1, 1)), "top");
                assert!((0..width).any(|x| drawn(x + 1, height)), "feet");
                faces.push((eyes.text(), picture.pixels));
            }
            let texts: std::collections::HashSet<_> = faces.iter().map(|f| f.0).collect();
            assert_eq!(texts.len(), 6);
            if is_small {
                // Two pixels for an eye are not enough for all of them.
                let small = [Eyes::Open, Eyes::Happy, Eyes::Closed].map(Eyes::text);
                faces.retain(|face| small.contains(&face.0));
            }
            for (n, face) in faces.iter().enumerate() {
                assert!(faces[..n].iter().all(|other| other.1 != face.1));
            }
        }
    }
}
