//! Shows the screen on the display.

use embassy_futures::yield_now;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use esp_hal::Blocking;
use esp_hal::gpio::Output;
use esp_hal::spi::master::Spi;
use odoshi::code::Codes;
use odoshi::draw::{Frame, PAGES, PARTS, draw_part, draw_start};
use odoshi::link::Link;
use odoshi::pause::Print;
use odoshi::screen::{View, last_line};
use odoshi::settings::PrinterLink;

/// What the display shows: the view, and for the last line the print and the
/// connections to the printer and to Wi-Fi.
pub type Shown = (View, Option<Print>, PrinterLink, Link);

/// What to show from now on, or `None` to switch the display off.
pub static SHOW: Signal<CriticalSectionRawMutex, Option<Shown>> = Signal::new();

/// Where the visible area starts in the 132 columns that the SH1106 has.
const FIRST_COLUMN: u8 = 2;

const SWITCH_OFF: u8 = 0xAE;
const SWITCH_ON: u8 = 0xAF;

/// Sets up an SH1106 with 128 by 64 pixels and leaves it switched off.
const SETUP: [u8; 21] = [
    SWITCH_OFF, //
    0xD5, 0x80, // clock
    0xA8, 0x3F, // 64 rows
    0xD3, 0x00, // no vertical offset
    0x40, // first row at the top
    0xAD, 0x8B, // supply for the pixels on
    0xA1, 0xC8, // columns from the right, rows from the bottom
    0xDA, 0x12, // wiring of the rows
    0x81, 0x60, // brightness
    0xD9, 0x22, // charge times
    0xDB, 0x35, // voltage level
    0xA4, // show the memory
];

/// The wires to the display.
pub struct Panel {
    /// Clock and data.
    pub spi: Spi<'static, Blocking>,
    /// Low while the display listens.
    pub select: Output<'static>,
    /// Low for commands, high for pixels.
    pub data: Output<'static>,
}

impl Panel {
    fn command(&mut self, bytes: &[u8]) {
        self.data.set_low();
        self.send(bytes);
    }

    /// Sends the pages that differ from `sent`, and brings `sent` up to date.
    async fn show(&mut self, frame: &Frame, sent: &mut Option<Frame>) {
        for index in 0..PAGES {
            let page = frame.page(index);
            if sent.as_ref().is_some_and(|sent| sent.page(index) == page) {
                continue;
            }
            self.command(&[
                0xB0 | index as u8,
                FIRST_COLUMN & 0x0F,
                0x10 | FIRST_COLUMN >> 4,
            ]);
            self.data.set_high();
            self.send(page);
            yield_now().await;
        }
        *sent = Some(frame.clone());
    }

    fn send(&mut self, bytes: &[u8]) {
        self.select.set_low();
        self.spi.write(bytes).expect("SPI writes do not fail");
        self.select.set_high();
    }
}

/// Serves [`SHOW`]. Yields often, because feeding comes first. `codes` are for Wi-Fi setup.
#[embassy_executor::task]
pub async fn display_task(mut panel: Panel, codes: Codes) {
    panel.command(&SETUP);
    let mut frame = Frame::new();
    let mut sent = None;
    let Ok(()) = draw_start(&mut frame);
    panel.show(&frame, &mut sent).await;
    panel.command(&[SWITCH_ON]);

    let mut on = true;
    loop {
        let Some((view, print, printer, link)) = SHOW.wait().await else {
            panel.command(&[SWITCH_OFF]);
            on = false;
            continue;
        };
        let last_line = last_line(&view, print, printer, &link);
        for part in 0..PARTS {
            let Ok(()) = draw_part(&mut frame, &view, &codes, &last_line, part);
            yield_now().await;
        }
        panel.show(&frame, &mut sent).await;
        if !on {
            panel.command(&[SWITCH_ON]);
            on = true;
        }
    }
}
