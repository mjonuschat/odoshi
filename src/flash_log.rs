//! Layout of the log stored in NOR flash, readable after power is cut in the middle of a write.

use crate::report::{LINE_CAPACITY, Line};

/// Bytes between the places where reading picks up again after a damaged record.
pub const PAGE: u32 = 256;

/// The last line of a log without room for more.
pub const FULL_LINE: &str = "log full\r\n";

/// Bytes before the text of a record: its length and its CRC.
const HEADER: usize = 4;

/// Bytes of the largest record.
const MAX_RECORD: usize = record_size(LINE_CAPACITY) as usize;

const ERASED: u8 = 0xFF;

/// The NOR flash holding a log. Offsets start at 0, and offsets and lengths are multiples of 4.
pub trait LogFlash {
    /// Why an access failed.
    type Error;

    /// Fills `bytes` from `offset` on.
    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Self::Error>;

    /// Writes `bytes` to erased flash at `offset`.
    fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Self::Error>;
}

/// A log of lines in flash that is only ever appended to.
///
/// A record is the text's length, a CRC-16/CCITT-FALSE over the length and the text, both
/// little-endian `u16`, then the text, padded to a multiple of 4. The last page is kept for
/// [`FULL_LINE`].
pub struct FlashLog<F> {
    flash: F,
    capacity: u32,
    /// Where the next record goes.
    end: u32,
    full: bool,
}

impl<F: LogFlash> FlashLog<F> {
    /// Opens the log in the first `capacity` bytes of `flash`, a multiple of [`PAGE`].
    pub fn open(mut flash: F, capacity: u32) -> Result<Self, F::Error> {
        let mut bytes = [0; PAGE as usize];
        let mut end = capacity;
        // Writing continues on a fresh page: a cut write can leave cells partly written, and flash
        // cannot be rewritten without erasing.
        while end > 0 {
            flash.read(end - PAGE, &mut bytes)?;
            if bytes.iter().any(|&byte| byte != ERASED) {
                break;
            }
            end -= PAGE;
        }
        Ok(Self {
            flash,
            capacity,
            end,
            // Data in the last page means that the log had run out of room.
            full: end == capacity,
        })
    }

    /// Stores `line`, which must be neither empty nor longer than [`LINE_CAPACITY`]. A [`Line`] is
    /// never too long but can be empty; no caller passes an empty one.
    ///
    /// A line that does not fit is lost: [`FULL_LINE`] is stored instead, and later lines are
    /// ignored. After an error the log must be reopened before anything is appended again.
    pub fn append(&mut self, line: &str) -> Result<(), F::Error> {
        debug_assert!((1..=LINE_CAPACITY).contains(&line.len()));
        if self.full {
            return Ok(());
        }
        let last_page = self.capacity - PAGE;
        if self.end + record_size(line.len()) <= last_page {
            return self.write_record(line);
        }
        self.end = last_page;
        self.full = true;
        self.write_record(FULL_LINE)
    }

    /// Whether the log takes no more lines.
    pub fn is_full(&self) -> bool {
        self.full
    }

    /// The offset behind the last stored data.
    pub fn end(&self) -> u32 {
        self.end
    }

    /// The first intact line at or after `from` that ends by `until`, and the offset to continue
    /// from.
    pub fn next_line(&mut self, from: u32, until: u32) -> Result<Option<(Line, u32)>, F::Error> {
        let limit = until.min(self.capacity);
        // Cannot overflow: rounding up stays within the capacity, a multiple of 4.
        let mut offset = from.min(limit).next_multiple_of(4);
        let mut record = [0; MAX_RECORD];
        while offset < limit && limit - offset >= HEADER as u32 {
            self.flash.read(offset, &mut record[..HEADER])?;
            let length = usize::from(u16::from_le_bytes([record[0], record[1]]));
            if (1..=LINE_CAPACITY).contains(&length) && record_size(length) <= limit - offset {
                let size = record_size(length);
                self.flash
                    .read(offset + HEADER as u32, &mut record[HEADER..size as usize])?;
                let text = &record[HEADER..HEADER + length];
                let crc = u16::from_le_bytes([record[2], record[3]]);
                if crc16(&record[..2], text) == crc
                    && let Ok(text) = core::str::from_utf8(text)
                {
                    let mut line = Line::new();
                    // Cannot fail: `length` is at most `LINE_CAPACITY`.
                    let _ = line.push_str(text);
                    return Ok(Some((line, offset + size)));
                }
            }
            // Text is ASCII, so two of its characters never pass for a length. Skipping into the
            // middle of a record therefore finds nothing false.
            offset = (offset / PAGE + 1) * PAGE;
        }
        Ok(None)
    }

    fn write_record(&mut self, line: &str) -> Result<(), F::Error> {
        let length = (line.len() as u16).to_le_bytes();
        let mut record = [ERASED; MAX_RECORD];
        record[..2].copy_from_slice(&length);
        record[2..HEADER].copy_from_slice(&crc16(&length, line.as_bytes()).to_le_bytes());
        record[HEADER..HEADER + line.len()].copy_from_slice(line.as_bytes());
        let size = record_size(line.len());
        self.flash.write(self.end, &record[..size as usize])?;
        self.end += size;
        Ok(())
    }
}

/// Bytes taken by the record of a line of `length` bytes.
const fn record_size(length: usize) -> u32 {
    (HEADER + length).next_multiple_of(4) as u32
}

/// CRC-16/CCITT-FALSE over `head` followed by `tail`.
fn crc16(head: &[u8], tail: &[u8]) -> u16 {
    head.iter().chain(tail).fold(0xFFFF, |crc, &byte| {
        (0..8).fold(crc ^ (u16::from(byte) << 8), |crc, _| {
            if crc & 0x8000 == 0 {
                crc << 1
            } else {
                (crc << 1) ^ 0x1021
            }
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NOR flash: writing only clears bits. Fails after `budget` bytes, like a power cut.
    struct Nor {
        bytes: Vec<u8>,
        budget: usize,
    }

    impl LogFlash for &mut Nor {
        type Error = ();
        fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), ()> {
            assert!(offset.is_multiple_of(4) && bytes.len().is_multiple_of(4));
            bytes.copy_from_slice(&self.bytes[offset as usize..][..bytes.len()]);
            Ok(())
        }
        fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), ()> {
            assert!(offset.is_multiple_of(4) && bytes.len().is_multiple_of(4));
            for (i, byte) in bytes.iter().enumerate() {
                if self.budget == 0 {
                    return Err(());
                }
                self.budget -= 1;
                let cell = &mut self.bytes[offset as usize + i];
                assert_eq!(*cell, 0xFF, "written twice");
                *cell = *byte;
            }
            Ok(())
        }
    }

    const CAPACITY: u32 = 1280;

    fn erased() -> Nor {
        Nor {
            bytes: vec![0xFF; CAPACITY as usize],
            budget: usize::MAX,
        }
    }

    fn append(nor: &mut Nor, lines: &[&str]) -> Result<(), ()> {
        let mut log = FlashLog::open(nor, CAPACITY)?;
        lines.iter().try_for_each(|line| log.append(line))
    }

    fn lines(nor: &mut Nor) -> Vec<String> {
        let mut log = FlashLog::open(nor, CAPACITY).unwrap();
        let (mut from, until, mut found) = (0, log.end(), Vec::new());
        while let Some((line, next)) = log.next_line(from, until).unwrap() {
            found.push(line.as_str().to_owned());
            from = next;
        }
        found
    }

    #[test]
    fn lines_survive_reopening() {
        let mut nor = erased();
        assert!(lines(&mut nor).is_empty());
        append(&mut nor, &["one\r\n", "second\r\n"]).unwrap();
        append(&mut nor, &["three\r\n"]).unwrap();
        assert_eq!(lines(&mut nor), ["one\r\n", "second\r\n", "three\r\n"]);
    }

    /// Expects that of the lines around a write of `torn` cut after `cut` bytes, only `torn` is
    /// lost.
    fn assert_only_torn_is_lost(nor: &mut Nor, torn: &str, cut: usize) {
        nor.budget = usize::MAX;
        append(nor, &["after\r\n"]).unwrap();
        let mut found = lines(nor);
        if cut >= 4 + torn.len() {
            // Only padding is missing, so the line may have survived.
            found.retain(|line| line != torn);
        }
        assert_eq!(found, ["one\r\n", "after\r\n"], "{torn:?} cut at {cut}");
    }

    #[test]
    fn a_write_cut_at_any_byte_loses_only_that_line() {
        let long = "x".repeat(LINE_CAPACITY);
        for torn in ["second\r\n", "torn\r\n", long.as_str()] {
            let size = (4 + torn.len()).next_multiple_of(4);
            for cut in 0..size {
                let mut nor = erased();
                append(&mut nor, &["one\r\n"]).unwrap();
                nor.budget = cut;
                assert_eq!(append(&mut nor, &[torn]), Err(()));
                assert_only_torn_is_lost(&mut nor, torn, cut);
            }
        }
    }

    #[test]
    fn a_record_torn_right_behind_another_loses_only_that_line() {
        let torn = "torn\r\n";
        for cut in 0..(4 + torn.len()).next_multiple_of(4) {
            let mut nor = erased();
            let mut log = FlashLog::open(&mut nor, CAPACITY).unwrap();
            log.append("one\r\n").unwrap();
            log.flash.budget = cut;
            assert_eq!(log.append(torn), Err(()));
            assert_only_torn_is_lost(&mut nor, torn, cut);
        }
    }

    #[test]
    fn a_cut_full_line_keeps_the_earlier_lines_and_the_log_full() {
        let line = "y".repeat(96);
        for cut in 0..(4 + FULL_LINE.len()).next_multiple_of(4) {
            let mut nor = erased();
            append(&mut nor, &[line.as_str(); 10]).unwrap();
            nor.budget = cut;
            assert_eq!(append(&mut nor, &["more\r\n"]), Err(()));
            let mut found = lines(&mut nor);
            if cut >= 4 + FULL_LINE.len() {
                found.retain(|line| line != FULL_LINE);
            }
            assert_eq!(found, [line.as_str(); 10], "cut at {cut}");
            let log = FlashLog::open(&mut nor, CAPACITY).unwrap();
            assert_eq!(log.is_full(), cut > 0, "cut at {cut}");
        }
    }

    #[test]
    fn a_second_torn_record_is_survived_too() {
        let mut nor = erased();
        for line in ["one\r\n", "two\r\n"] {
            append(&mut nor, &[line]).unwrap();
            nor.budget = 7;
            assert_eq!(append(&mut nor, &["torn line\r\n"]), Err(()));
            nor.budget = usize::MAX;
        }
        assert_eq!(lines(&mut nor), ["one\r\n", "two\r\n"]);
    }

    #[test]
    fn a_full_log_says_so_once_and_stays_unchanged() {
        let mut nor = erased();
        let line = "y".repeat(96);
        append(&mut nor, &vec![line.as_str(); 20]).unwrap();
        let found = lines(&mut nor);
        assert_eq!(found.len(), 11); // ten records of 100 bytes fit into 1024
        assert_eq!(found.last().unwrap(), FULL_LINE);
        let before = nor.bytes.clone();
        append(&mut nor, &["more\r\n"]).unwrap();
        assert_eq!(nor.bytes, before);
        assert!(FlashLog::open(&mut nor, CAPACITY).unwrap().is_full());
    }

    #[test]
    fn crc_matches_the_check_value() {
        assert_eq!(crc16(b"1234", b"56789"), 0x29B1);
    }

    /// Reads of an inner [`Nor`] that must stay below `limit`, counted in `reads`.
    struct Bounded<'a> {
        nor: &'a mut Nor,
        limit: u32,
        reads: usize,
    }

    impl LogFlash for Bounded<'_> {
        type Error = ();
        fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), ()> {
            assert!(
                offset + bytes.len() as u32 <= self.limit,
                "read past the limit"
            );
            self.reads += 1;
            (&mut self.nor).read(offset, bytes)
        }
        fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), ()> {
            (&mut self.nor).write(offset, bytes)
        }
    }

    fn bounded(nor: &mut Nor) -> Bounded<'_> {
        Bounded {
            nor,
            limit: CAPACITY,
            reads: 0,
        }
    }

    #[test]
    fn opening_stops_at_the_first_page_with_data() {
        let mut nor = erased();
        append(&mut nor, &["one\r\n"]).unwrap();
        let log = FlashLog::open(bounded(&mut nor), CAPACITY).unwrap();
        assert_eq!(log.end(), PAGE);
        assert_eq!(log.flash.reads, (CAPACITY / PAGE) as usize);
        append(&mut nor, &vec!["z"; 60]).unwrap();
        let log = FlashLog::open(bounded(&mut nor), CAPACITY).unwrap();
        assert_eq!(log.flash.reads, 3);
    }

    #[test]
    fn reading_any_content_moves_forward_and_stays_below_the_limit() {
        // A plausible length in every word, so that records run over every limit.
        for word in [[0x00, 0x00], [0x08, 0x00], [0x00, 0x01], [0xFF, 0xFF]] {
            let mut nor = erased();
            nor.bytes
                .chunks_mut(4)
                .for_each(|cell| cell[..2].copy_from_slice(&word));
            for until in [0, 3, 4, 7, 255, 256, 260, CAPACITY, u32::MAX] {
                for from in [0, 1, 252, 1020, CAPACITY, u32::MAX] {
                    let mut log = FlashLog::open(bounded(&mut nor), CAPACITY).unwrap();
                    log.flash.limit = until.min(CAPACITY);
                    assert_eq!(log.next_line(from, until), Ok(None));
                }
            }
        }
    }
}
