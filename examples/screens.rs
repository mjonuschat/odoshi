//! Writes a picture of every screen to `target/screens.png`.

use embedded_graphics::pixelcolor::BinaryColor;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{PrimitiveStyle, Rectangle};
use embedded_graphics_simulator::{BinaryColorTheme, OutputSettingsBuilder, SimulatorDisplay};
use odoshi::draw::{HEIGHT, PARTS, WIDTH, draw_part, draw_start};
use odoshi::screen::every_view;

const COLUMNS: usize = 4;
const GAP: usize = 8;

fn main() {
    let views: Vec<_> = every_view().collect();
    let rows = (views.len() + 1).div_ceil(COLUMNS);
    let (cell_width, cell_height) = (WIDTH + GAP, HEIGHT + GAP);
    let mut sheet = SimulatorDisplay::<BinaryColor>::new(Size::new(
        (COLUMNS * cell_width) as u32,
        (rows * cell_height) as u32,
    ));

    for index in 0..=views.len() {
        let corner = Point::new(
            (index % COLUMNS * cell_width + GAP / 2) as i32,
            (index / COLUMNS * cell_height + GAP / 2) as i32,
        );
        Rectangle::new(
            corner - Point::new(2, 2),
            Size::new(WIDTH as u32 + 4, HEIGHT as u32 + 4),
        )
        .into_styled(PrimitiveStyle::with_stroke(BinaryColor::On, 1))
        .draw(&mut sheet)
        .unwrap();
        let mut cell = sheet.translated(corner);
        match index.checked_sub(1) {
            None => draw_start(&mut cell).unwrap(),
            Some(index) => {
                for part in 0..PARTS {
                    draw_part(&mut cell, &views[index], "No Wi-Fi", part).unwrap();
                }
            }
        }
    }

    let settings = OutputSettingsBuilder::new()
        .scale(3)
        .theme(BinaryColorTheme::OledWhite)
        .build();
    sheet
        .to_rgb_output_image(&settings)
        .save_png("target/screens.png")
        .unwrap();
}
