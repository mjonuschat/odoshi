//! TMC2209 UART datagrams, the settings written to the driver and the meaning of its status.

/// Driver registers the firmware uses, by address.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Register {
    /// Global configuration.
    Gconf = 0x00,
    /// Global status flags, cleared by writing ones.
    Gstat = 0x01,
    /// Counter of accepted writes, 8 bits wide.
    Ifcnt = 0x02,
    /// Input pin states and the chip version.
    Ioin = 0x06,
    /// Motor hold and run current.
    IholdIrun = 0x10,
    /// Chopper and microstep configuration.
    Chopconf = 0x6C,
    /// Driver status flags.
    DrvStatus = 0x6F,
}

/// `GCONF`: UART instead of the power-down pin, microsteps from `CHOPCONF`, step pulse filter.
pub const GCONF: u32 = 0x0000_01C0;

/// `CHOPCONF`: chopper on, 1/32 microsteps interpolated to 1/256, low sense resistor voltage range.
pub const CHOPCONF: u32 = 0x1302_8055;

/// `IHOLD_IRUN`: hold current 9, run current 18 (of 31), hold delay 1.
pub const IHOLD_IRUN: u32 = 0x0001_1209;

/// `GSTAT` value that clears all three flags.
pub const GSTAT_CLEAR: u32 = 0b111;

/// Writes that set up the driver, in order.
pub const SETUP: [(Register, u32); 4] = [
    (Register::Gstat, GSTAT_CLEAR),
    (Register::Gconf, GCONF),
    (Register::Chopconf, CHOPCONF),
    (Register::IholdIrun, IHOLD_IRUN),
];

const SYNC: u8 = 0x05;
const DRIVER_ADDRESS: u8 = 0x00;
const REPLY_ADDRESS: u8 = 0xFF;
const WRITE_BIT: u8 = 0x80;
const REPLY_LENGTH: usize = 8;

/// Datasheet CRC: polynomial 0x07, start value 0, each byte taken lowest bit first.
fn crc(bytes: &[u8]) -> u8 {
    let mut crc = 0u8;
    for &byte in bytes {
        for bit in 0..8 {
            let feedback = (crc >> 7) ^ ((byte >> bit) & 1);
            crc <<= 1;
            if feedback != 0 {
                crc ^= 0x07;
            }
        }
    }
    crc
}

/// Datagram that asks for the value of `register`.
pub fn read_request(register: Register) -> [u8; 4] {
    let mut datagram = [SYNC, DRIVER_ADDRESS, register as u8, 0];
    datagram[3] = crc(&datagram[..3]);
    datagram
}

/// Datagram that writes `value` to `register`.
pub fn write_request(register: Register, value: u32) -> [u8; 8] {
    let [a, b, c, d] = value.to_be_bytes();
    let mut datagram = [
        SYNC,
        DRIVER_ADDRESS,
        register as u8 | WRITE_BIT,
        a,
        b,
        c,
        d,
        0,
    ];
    datagram[7] = crc(&datagram[..7]);
    datagram
}

/// Value of the first valid reply for `register` anywhere in `received`, which may also hold the
/// echo of the request and line noise.
pub fn find_reply(received: &[u8], register: Register) -> Option<u32> {
    received
        .windows(REPLY_LENGTH)
        .find_map(|reply| match *reply {
            [SYNC, REPLY_ADDRESS, address, a, b, c, d, checksum]
                if address == register as u8 && checksum == crc(&reply[..7]) =>
            {
                Some(u32::from_be_bytes([a, b, c, d]))
            }
            _ => None,
        })
}

/// Whether the write counter shows that every write in [`SETUP`] was accepted.
pub fn writes_confirmed(before: u32, after: u32) -> bool {
    usize::from((after as u8).wrapping_sub(before as u8)) == SETUP.len()
}

/// Whether the `IOIN` value carries the version of a TMC2209.
pub fn is_tmc2209(ioin: u32) -> bool {
    ioin >> 24 == 0x21
}

/// Why the driver cannot be trusted to keep moving.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverProblem {
    /// The driver was reset, so its settings are lost.
    Restarted,
    /// Driver error, charge pump undervoltage, overheating or a short.
    Fault,
}

/// The problem that the `GSTAT` and `DRV_STATUS` values report, if any.
pub fn problem(gstat: u32, drv_status: u32) -> Option<DriverProblem> {
    if gstat & 0b001 != 0 {
        Some(DriverProblem::Restarted)
    } else if gstat & 0b110 != 0 || drv_status & 0b11_1111 != 0 {
        // Only the overheating and short bits (0-5) count: higher ones, such as standstill and
        // open load, can be set on a healthy driver.
        Some(DriverProblem::Fault)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_carry_the_datasheet_checksum() {
        assert_eq!(read_request(Register::Gconf), [0x05, 0x00, 0x00, 0x48]);
        assert_eq!(read_request(Register::Ioin), [0x05, 0x00, 0x06, 0x6F]);
        assert_eq!(
            write_request(Register::Chopconf, CHOPCONF),
            [0x05, 0x00, 0xEC, 0x13, 0x02, 0x80, 0x55, 0x82]
        );
    }

    #[test]
    fn setup_writes_the_intended_values_in_order() {
        assert_eq!(
            SETUP,
            [
                (Register::Gstat, 0b111),
                (Register::Gconf, 0x1C0),
                (Register::Chopconf, 0x1302_8055),
                (Register::IholdIrun, 0x1_1209),
            ]
        );
    }

    const REPLY: [u8; 8] = [0x05, 0xFF, 0x06, 0x21, 0x00, 0x00, 0x40, 0x4F];

    #[test]
    fn reply_is_found_after_echo_and_noise() {
        assert_eq!(find_reply(&REPLY, Register::Ioin), Some(0x2100_0040));
        let mut bytes = vec![0x00, 0x05, 0xFF];
        bytes.extend(read_request(Register::Ioin));
        bytes.extend(REPLY);
        assert_eq!(find_reply(&bytes, Register::Ioin), Some(0x2100_0040));
    }

    #[test]
    fn bad_replies_are_ignored() {
        let mut corrupt = REPLY;
        corrupt[4] ^= 1;
        assert_eq!(find_reply(&corrupt, Register::Ioin), None);
        assert_eq!(find_reply(&REPLY[..7], Register::Ioin), None);
        assert_eq!(find_reply(&REPLY, Register::Gconf), None);
        assert_eq!(find_reply(&[], Register::Ioin), None);
    }

    #[test]
    fn write_counter_wraps() {
        assert!(writes_confirmed(10, 14));
        assert!(writes_confirmed(254, 2));
        assert!(!writes_confirmed(10, 13));
        assert!(!writes_confirmed(10, 10));
    }

    #[test]
    fn status_bits_map_to_problems() {
        assert_eq!(problem(0, 0), None);
        assert_eq!(problem(0b001, 0), Some(DriverProblem::Restarted));
        assert_eq!(problem(0b011, 0), Some(DriverProblem::Restarted));
        assert_eq!(problem(0b010, 0), Some(DriverProblem::Fault));
        assert_eq!(problem(0b100, 0), Some(DriverProblem::Fault));
        for bit in 0..6 {
            assert_eq!(
                problem(0, 1 << bit),
                Some(DriverProblem::Fault),
                "bit {bit}"
            );
        }
        assert_eq!(problem(0, 0xC000_00C0), None); // standstill, StealthChop, open load
        assert!(is_tmc2209(0x2100_0040));
        assert!(!is_tmc2209(0x2000_0040));
    }
}
