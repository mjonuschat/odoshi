//! Talks to the motor driver over its UART.

use embassy_time::{Duration, Timer, with_timeout};
use esp_hal::Async;
use esp_hal::uart::Uart;
use odoshi::motion::MoveError;
use odoshi::tmc2209::{
    CHOPCONF, DriverProblem, GCONF, Register, SETUP, find_reply, is_tmc2209, problem, read_request,
    write_request, writes_confirmed,
};

/// Baud rate of the driver UART.
pub const BAUD_RATE: u32 = 38_400;

const ATTEMPTS: u8 = 3;

const ATTEMPT_TIMEOUT: Duration = Duration::from_millis(20);

/// The driver keeps driving the shared line for four bit times (104 µs) after its answer. The
/// rest is margin for the driver's own clock.
const LINE_RELEASE: Duration = Duration::from_micros(150);

/// More than the line can carry during one attempt.
const RECEIVE_CAPACITY: usize = 128;

/// Most reads that empty the receive buffer before a request. Reading does not wait, so without a
/// limit a line that keeps causing errors would block every other task.
const DRAIN_ROUNDS: u8 = 8;

/// The TMC2209 motor driver.
pub struct Driver {
    uart: Uart<'static, Async>,
}

impl Driver {
    /// Uses `uart`, which must run at [`BAUD_RATE`].
    pub fn new(uart: Uart<'static, Async>) -> Driver {
        Driver { uart }
    }

    /// Reads `register`, trying up to three times.
    pub async fn read(&mut self, register: Register) -> Result<u32, MoveError> {
        for _ in 0..ATTEMPTS {
            if let Ok(Some(value)) = with_timeout(ATTEMPT_TIMEOUT, self.exchange(register)).await {
                Timer::after(LINE_RELEASE).await;
                return Ok(value);
            }
        }
        Err(MoveError::NotAnswering)
    }

    /// Sends one read request and waits for its reply. `None` if only noise arrived.
    async fn exchange(&mut self, register: Register) -> Option<u32> {
        let mut received = [0; RECEIVE_CAPACITY];

        // An abandoned exchange can leave bytes in both directions.
        self.flush().await;
        // An error is cleared by reporting it, and the bytes are read in the next round.
        // A line that is still noisy after the last round costs this attempt.
        for _ in 0..DRAIN_ROUNDS {
            if self.uart.read_buffered(&mut received) == Ok(0) {
                break;
            }
        }

        self.send(&read_request(register)).await;
        let mut length = 0;
        while length < received.len() {
            // Damaged bytes are not received, so after an error the checksum decides.
            length += self
                .uart
                .read_async(&mut received[length..])
                .await
                .unwrap_or(0);
            if let Some(value) = find_reply(&received[..length], register) {
                return Some(value);
            }
        }
        None
    }

    /// Writes `value` to `register`. The driver does not reply to this.
    pub async fn write(&mut self, register: Register, value: u32) {
        self.send(&write_request(register, value)).await;
    }

    /// Checks that the driver is a TMC2209, writes all settings and confirms them.
    pub async fn configure(&mut self) -> Result<(), MoveError> {
        if !is_tmc2209(self.read(Register::Ioin).await?) {
            return Err(MoveError::WrongDriver);
        }
        let before = self.read(Register::Ifcnt).await?;
        for (register, value) in SETUP {
            self.write(register, value).await;
        }
        let after = self.read(Register::Ifcnt).await?;
        if !writes_confirmed(before, after) {
            return Err(MoveError::SettingsNotAccepted);
        }
        self.healthy().await
    }

    /// Checks that the driver is healthy and still has its settings.
    pub async fn verify(&mut self) -> Result<(), MoveError> {
        self.healthy().await?;
        if self.read(Register::Gconf).await? == GCONF
            && self.read(Register::Chopconf).await? == CHOPCONF
        {
            Ok(())
        } else {
            Err(MoveError::Restarted)
        }
    }

    /// Checks that the driver was not reset and reports no error.
    pub async fn healthy(&mut self) -> Result<(), MoveError> {
        let gstat = self.read(Register::Gstat).await?;
        let drv_status = self.read(Register::DrvStatus).await?;
        match problem(gstat, drv_status) {
            None => Ok(()),
            Some(DriverProblem::Restarted) => Err(MoveError::Restarted),
            Some(DriverProblem::Fault) => Err(MoveError::Fault),
        }
    }

    /// Sends `datagram` and waits until it is out. The transmit buffer must be empty, so that
    /// all of it fits.
    async fn send(&mut self, datagram: &[u8]) {
        let sent = self
            .uart
            .write_async(datagram)
            .await
            .expect("UART writes do not fail");
        debug_assert_eq!(sent, datagram.len());
        self.flush().await;
    }

    async fn flush(&mut self) {
        self.uart
            .flush_async()
            .await
            .expect("UART writes do not fail");
    }
}
