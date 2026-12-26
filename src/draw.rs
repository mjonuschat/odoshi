//! Draws a [`View`] into an image of 128 by 64 pixels.

use core::convert::Infallible;
use core::fmt::Write;

use embedded_graphics::Pixel;
use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::mono_font::ascii::{FONT_5X8, FONT_10X20};
use embedded_graphics::mono_font::iso_8859_1::FONT_6X13;
use embedded_graphics::pixelcolor::BinaryColor;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{Circle, PrimitiveStyle, Rectangle};
use embedded_graphics::text::{Baseline, Text};

use crate::code::{Code, Codes, PAGE_URL};
use crate::feeder::PULSES_PER_FILL;
use crate::screen::View;
use crate::setup::{JoinError, SetupView};

/// Width of the display in pixels.
pub const WIDTH: usize = 128;

/// Height of the display in pixels.
pub const HEIGHT: usize = 64;

/// Rows of 8 pixels that the display takes at once.
pub const PAGES: usize = HEIGHT / 8;

/// How many parts a screen is drawn in: the title and three rows.
pub const PARTS: usize = 4;

/// Top edge of each part, and the bottom of the last one.
const EDGES: [i32; PARTS + 1] = [0, 22, 36, 50, HEIGHT as i32];

const DOT_SIZE: u32 = 9;

/// Segments of the bar.
const SEGMENTS: i32 = PULSES_PER_FILL as i32;

/// Width of the bar.
const BAR: i32 = 86;

/// An image in the layout that the display takes: pages of columns, with the lowest bit on top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pages: [[u8; WIDTH]; PAGES],
}

impl Default for Frame {
    fn default() -> Frame {
        Frame::new()
    }
}

impl Frame {
    /// An empty image.
    pub const fn new() -> Frame {
        Frame {
            pages: [[0; WIDTH]; PAGES],
        }
    }

    /// The page `index` from the top.
    pub fn page(&self, index: usize) -> &[u8; WIDTH] {
        &self.pages[index]
    }
}

impl OriginDimensions for Frame {
    fn size(&self) -> Size {
        Size::new(WIDTH as u32, HEIGHT as u32)
    }
}

impl DrawTarget for Frame {
    type Color = BinaryColor;
    type Error = Infallible;

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Infallible>
    where
        I: IntoIterator<Item = Pixel<BinaryColor>>,
    {
        for Pixel(point, color) in pixels {
            if !self.bounding_box().contains(point) {
                continue;
            }
            let (x, y) = (point.x as usize, point.y as usize);
            let bit = 1 << (y % 8);
            let column = &mut self.pages[y / 8][x];
            if color.is_on() {
                *column |= bit;
            } else {
                *column &= !bit;
            }
        }
        Ok(())
    }

    /// Fills whole bytes, because pixel by pixel takes too long on the feeder.
    fn fill_solid(&mut self, area: &Rectangle, color: BinaryColor) -> Result<(), Infallible> {
        let area = area.intersection(&self.bounding_box());
        let Some(corner) = area.bottom_right() else {
            return Ok(());
        };
        let (left, top) = (area.top_left.x as usize, area.top_left.y as usize);
        let (right, bottom) = (corner.x as usize, corner.y as usize);
        let pages = self.pages.iter_mut().enumerate();
        for (index, page) in pages.take(bottom / 8 + 1).skip(top / 8) {
            let first = top.saturating_sub(index * 8);
            let last = (bottom - index * 8).min(7);
            let mask = (0xFF << first) & (0xFF >> (7 - last));
            for column in &mut page[left..=right] {
                if color.is_on() {
                    *column |= mask;
                } else {
                    *column &= !mask;
                }
            }
        }
        Ok(())
    }
}

/// Draws the part `part` of `view` over whatever was there. `network` is the last line, except
/// during Wi-Fi setup, which shows the `codes` instead, and during an update.
///
/// Drawing in parts lets the firmware run other tasks in between.
pub fn draw_part<D>(
    target: &mut D,
    view: &View,
    codes: &Codes,
    network: &str,
    part: usize,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    match view {
        View::Setup(SetupView::JoinCode) => {
            return draw_code(target, &codes.join, JOIN_LINES, part);
        }
        View::Setup(SetupView::PageCode) => {
            return draw_code(target, &codes.page, PAGE_LINES, part);
        }
        _ => {}
    }

    let top = EDGES[part];
    let height = (EDGES[part + 1] - top) as u32;
    Rectangle::new(Point::new(0, top), Size::new(WIDTH as u32, height))
        .into_styled(PrimitiveStyle::with_fill(BinaryColor::Off))
        .draw(target)?;

    match (part, view) {
        (_, View::Setup(setup)) => setup_text(target, setup, codes, part),
        (0, View::Status { title, .. } | View::Message { title, .. }) => large(target, title),
        (1, View::Status { inlet, gear, .. }) => {
            dot(target, "Inlet", 0, top, *inlet)?;
            dot(target, "Gear", 66, top, *gear)
        }
        (2, View::Status { buffer, .. }) => {
            small(target, "Buffer", 0, top)?;
            bar(target, WIDTH as i32 - BAR, top, i32::from(*buffer))
        }
        (1 | 2, View::Message { lines, .. }) => small(target, lines[part - 1], 0, top),
        (0, View::Ready) => large(target, "READY"),
        (1, View::Ready) => small(target, "Load: feed", 0, top),
        (2, View::Ready) => small(target, "Retract: unload", 0, top),
        (0, View::Updating { .. }) => large(target, "UPDATING"),
        (1, View::Updating { percent }) => {
            bar(target, 0, top, i32::from(percent / 20))?;
            let mut text = heapless::String::<5>::new();
            let _ = write!(text, "{percent:>3} %");
            small(target, &text, BAR + 8, top)
        }
        (2, View::Updating { .. }) => Ok(()),
        (_, View::Updating { .. }) => small(target, "Keep it switched on", 0, top),
        _ => small(target, network, 0, top),
    }
}

/// Draws the part `part` of a setup screen without a code.
fn setup_text<D>(
    target: &mut D,
    setup: &SetupView,
    codes: &Codes,
    part: usize,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    /// Characters of the small font that fit beside each other.
    const COLUMNS: usize = 21;

    let mut text = heapless::String::<COLUMNS>::new();
    // Cannot fail where it matters: only the name of a network is longer, and it is cut on purpose.
    let _ = match (setup, part) {
        (SetupView::JoinCode | SetupView::PageCode, _) => Ok(()),
        (SetupView::Text, 0) => return large(target, "Wi-Fi setup"),
        (SetupView::Text, 1) => write!(text, "Name {}", codes.hotspot.name),
        (SetupView::Text, 2) => write!(text, "Password {}", codes.hotspot.password),
        (SetupView::Text, _) => write!(text, "{}", PAGE_URL.trim_start_matches("http://")),
        (SetupView::Connecting(_), 0) => return large(target, "CONNECTING"),
        (SetupView::Connecting(name), 1) => name
            .chars()
            .map(|c| {
                if matches!(c, ' '..='~' | '\u{a1}'..='\u{ff}') {
                    c
                } else {
                    '?'
                }
            })
            .try_for_each(|c| text.push(c).map_err(|_| core::fmt::Error)),
        (SetupView::Connected(_), 0) => return large(target, "CONNECTED"),
        (SetupView::Connected(address), 1) => write!(text, "{address}"),
        (SetupView::Connected(_), 2) => write!(text, "Open it in a browser"),
        (SetupView::Failed(_), 0) => return large(target, "NO WI-FI"),
        (SetupView::Failed(error), 1) => write!(
            text,
            "{}",
            match error {
                JoinError::WrongPassword => "Wrong password",
                JoinError::NotFound => "Network not found",
                JoinError::NoConnection => "No connection",
            }
        ),
        (SetupView::Failed(_), 2) => write!(text, "Retry on your phone"),
        _ => Ok(()),
    };
    small(target, &text, 0, EDGES[part])
}

/// Draws the part `part` of a screen with `code` on the left and `lines` beside it, over whatever
/// was there.
fn draw_code<D>(
    target: &mut D,
    code: &Code,
    lines: [&str; PARTS],
    part: usize,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    /// Pixels along each side of a module.
    const MODULE: i32 = 2;
    const SIDE: i32 = HEIGHT as i32;

    let (top, bottom) = (EDGES[part], EDGES[part + 1]);
    let fill = |target: &mut D, x: i32, y: i32, width: i32, height: i32, color| {
        let size = Size::new(width as u32, height as u32);
        target.fill_solid(&Rectangle::new(Point::new(x, y), size), color)
    };
    // Lit pixels are the paper, because many phones do not read a code with light modules.
    fill(target, 0, top, SIDE, bottom - top, BinaryColor::On)?;
    let beside = WIDTH as i32 - SIDE;
    fill(target, SIDE, top, beside, bottom - top, BinaryColor::Off)?;

    let margin = (SIDE - code.size() * MODULE) / 2;
    for y in top.max(margin)..bottom.min(SIDE - margin) {
        for x in 0..code.size() {
            if code.dark(x, (y - margin) / MODULE) {
                fill(target, margin + x * MODULE, y, MODULE, 1, BinaryColor::Off)?;
            }
        }
    }

    let style = MonoTextStyle::new(&FONT_5X8, BinaryColor::On);
    let corner = Point::new(SIDE + 4, top + 3);
    Text::with_baseline(lines[part], corner, style, Baseline::Top).draw(target)?;
    Ok(())
}

/// What stands beside the code for joining.
const JOIN_LINES: [&str; PARTS] = ["Wi-Fi setup", "", "Scan with", "your phone"];

/// What stands beside the code for the page.
const PAGE_LINES: [&str; PARTS] = ["Wi-Fi setup", "", "Scan to", "continue"];

/// Draws what is shown until there is something to report.
pub fn draw_start<D>(target: &mut D) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    large(target, "odoshi")?;
    small(target, env!("CARGO_PKG_VERSION"), 0, EDGES[1])
}

fn large<D>(target: &mut D, text: &str) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    let style = MonoTextStyle::new(&FONT_10X20, BinaryColor::On);
    Text::with_baseline(text, Point::zero(), style, Baseline::Top).draw(target)?;
    Ok(())
}

fn small<D>(target: &mut D, text: &str, x: i32, top: i32) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    let style = MonoTextStyle::new(&FONT_6X13, BinaryColor::On);
    Text::with_baseline(text, Point::new(x, top), style, Baseline::Top).draw(target)?;
    Ok(())
}

/// A name followed by a dot, which is filled if there is `filament`.
fn dot<D>(target: &mut D, name: &str, x: i32, top: i32, filament: bool) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    small(target, name, x, top)?;
    let style = if filament {
        PrimitiveStyle::with_fill(BinaryColor::On)
    } else {
        PrimitiveStyle::with_stroke(BinaryColor::On, 1)
    };
    let after_name = x + FONT_6X13.character_size.width as i32 * name.len() as i32 + 5;
    Circle::new(Point::new(after_name, top + 2), DOT_SIZE)
        .into_styled(style)
        .draw(target)
}

/// A box with one segment for each step.
fn bar<D>(target: &mut D, left: i32, top: i32, steps: i32) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    const SEGMENT: Size = Size::new(14, 7);
    const GAP: i32 = 3;

    Rectangle::new(Point::new(left, top + 1), Size::new(BAR as u32, 11))
        .into_styled(PrimitiveStyle::with_stroke(BinaryColor::On, 1))
        .draw(target)?;
    for step in 0..steps.min(SEGMENTS) {
        let x = left + 2 + step * (SEGMENT.width as i32 + GAP);
        Rectangle::new(Point::new(x, top + 3), SEGMENT)
            .into_styled(PrimitiveStyle::with_fill(BinaryColor::On))
            .draw(target)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The longest last line.
    const NETWORK: &str = "Print NOT paused";

    /// Panics on every pixel outside the given rows.
    struct Strict {
        rows: core::ops::Range<i32>,
        lit: usize,
    }

    impl OriginDimensions for Strict {
        fn size(&self) -> Size {
            Size::new(WIDTH as u32, HEIGHT as u32)
        }
    }

    impl DrawTarget for Strict {
        type Color = BinaryColor;
        type Error = Infallible;

        fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Infallible>
        where
            I: IntoIterator<Item = Pixel<BinaryColor>>,
        {
            for Pixel(point, color) in pixels {
                assert!((0..WIDTH as i32).contains(&point.x), "{point:?}");
                assert!(self.rows.contains(&point.y), "{point:?}");
                self.lit += usize::from(color.is_on());
            }
            Ok(())
        }
    }

    fn codes() -> Codes {
        Codes::new(crate::code::Hotspot::new(
            [0, 0, 0, 0, 0x58, 0x88],
            *b"0123456789",
        ))
    }

    fn frame(view: &View) -> Frame {
        let mut frame = Frame::new();
        redraw(&mut frame, view);
        frame
    }

    fn redraw(frame: &mut Frame, view: &View) {
        for part in 0..PARTS {
            draw_part(frame, view, &codes(), NETWORK, part).unwrap();
        }
    }

    #[test]
    fn every_screen_fits() {
        for view in crate::screen::every_view() {
            for part in 0..PARTS {
                let rows = EDGES[part]..EDGES[part + 1];
                let mut target = Strict { rows, lit: 0 };
                draw_part(&mut target, &view, &codes(), NETWORK, part).unwrap();
                let blank = match &view {
                    View::Message { lines, .. } => part == 2 && lines[1].is_empty(),
                    View::Updating { .. } => part == 2,
                    View::Setup(SetupView::Connecting(_)) => part >= 2,
                    View::Setup(SetupView::Connected(_) | SetupView::Failed(_)) => part == 3,
                    _ => false,
                };
                assert_eq!(target.lit == 0, blank, "part {part} of {view:?}");
            }
        }
        let rows = 0..HEIGHT as i32;
        draw_start(&mut Strict { rows, lit: 0 }).unwrap();
    }

    /// Reads the code in the image of `view` with a real decoder.
    fn read_back(view: SetupView) -> String {
        let frame = frame(&View::Setup(view));
        // Enlarged, and with the dark surroundings of the display.
        const SCALE: usize = 4;
        const EDGE: usize = 8;
        let side = (HEIGHT + 2 * EDGE) * SCALE;
        let mut image = rqrr::PreparedImage::prepare_from_greyscale(side, side, |x, y| {
            let pixel = |at: usize| (at / SCALE).checked_sub(EDGE).filter(|&at| at < HEIGHT);
            let lit = pixel(x)
                .zip(pixel(y))
                .is_some_and(|(x, y)| frame.page(y / 8)[x] >> (y % 8) & 1 == 1);
            if lit { 255 } else { 0 }
        });
        let grids = image.detect_grids();
        grids[0].decode().unwrap().1
    }

    #[test]
    fn the_codes_on_the_display_read_back() {
        let password = codes().hotspot.password;
        let text = format!("WIFI:T:WPA;S:odoshi-5888;P:{password};;");
        assert_eq!(read_back(SetupView::JoinCode), text);
        assert_eq!(read_back(SetupView::PageCode), "http://192.168.33.1");
    }

    #[test]
    fn pages_are_laid_out_as_the_display_takes_them() {
        let mut frame = Frame::new();
        let points = [Point::new(0, 0), Point::new(127, 0), Point::new(5, 63)];
        frame
            .draw_iter(points.map(|point| Pixel(point, BinaryColor::On)))
            .unwrap();
        assert_eq!((frame.page(0)[0], frame.page(0)[127]), (0x01, 0x01));
        assert_eq!(frame.page(7)[5], 0x80);
    }

    #[test]
    fn filling_an_area_sets_exactly_its_pixels() {
        for (x, y, width, height) in [
            (0, 0, 128, 64),
            (3, 5, 10, 2),
            (3, 5, 10, 20),
            (0, 22, 128, 14),
            (120, 60, 20, 20),
            (-5, -5, 8, 8),
            (4, 4, 0, 3),
            (200, 0, 5, 5),
        ] {
            let area = Rectangle::new(Point::new(x, y), Size::new(width, height));
            for color in [BinaryColor::On, BinaryColor::Off] {
                let start = Frame {
                    pages: [[if color.is_on() { 0 } else { 0xFF }; WIDTH]; PAGES],
                };
                let (mut filled, mut expected) = (start.clone(), start);
                filled.fill_solid(&area, color).unwrap();
                expected
                    .draw_iter(area.points().map(|point| Pixel(point, color)))
                    .unwrap();
                assert_eq!(filled, expected, "{area:?}");
            }
        }
    }

    #[test]
    fn an_update_fills_a_segment_every_20_percent() {
        /// Lit pixels in the row through the middle of the bar, left of the figure.
        fn filled(percent: u8) -> usize {
            let frame = frame(&View::Updating { percent });
            let row = EDGES[1] as usize + 6;
            let lit = |x: &usize| frame.page(row / 8)[*x] >> (row % 8) & 1 == 1;
            (2..84).filter(lit).count()
        }
        for (percent, segments) in [(0, 0), (19, 0), (20, 1), (60, 3), (99, 4), (100, 5)] {
            assert_eq!(filled(percent), segments * 14, "{percent}");
        }
    }

    #[test]
    fn redrawing_a_part_leaves_no_traces() {
        let [first, second] = ["NO FILAMENT", "READY"].map(|title| View::Status {
            title,
            inlet: title == "READY",
            gear: false,
            buffer: 5 * u8::from(title != "READY"),
        });
        let mut reused = frame(&first);
        redraw(&mut reused, &second);
        assert_eq!(reused, frame(&second));
    }
}
