//! Bench test of the no-feed alarm: makes the feeder believe that a print uses filament.
//!
//! Only the feeder is told. The pause rules keep hearing the real printer, which must be idle, so
//! no pause is sent.

use crate::moonraker::PrintState;
use crate::pause::Report;

/// One run of the test.
#[derive(Debug, Clone, Default)]
pub struct NoFeedTest {
    /// Updates since the start, while a run is under way.
    step: Option<u8>,
}

impl NoFeedTest {
    /// The report for the feeder in this update. `start` asks for a run, which needs an idle
    /// printer and a feeder that feeds by itself. Losing either ends it.
    pub fn report(&mut self, start: bool, real: Option<Report>, automatic: bool) -> Option<Report> {
        let idle = real.is_some_and(|report| report.state == PrintState::NoPrint);
        if !idle || !automatic {
            self.step = None;
            return real;
        }
        if start {
            self.step = Some(0);
        }
        // First a print that has used nothing, then the same print 100 mm further.
        let used_mm = match self.step {
            Some(0) => 0.0,
            Some(1) => 100.0,
            _ => {
                self.step = None;
                return real;
            }
        };
        self.step = self.step.map(|step| step + 1);
        Some(Report {
            state: PrintState::Printing,
            used_mm,
        })
    }
}
