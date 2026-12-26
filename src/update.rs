//! Checks a firmware image before the feeder switches to it.

use sha2::{Digest, Sha256};

/// The first byte of every image for Espressif chips.
const MAGIC: u8 = 0xE9;

/// The number of the ESP32-S3 in an image header.
const CHIP: u8 = 9;

/// Length of the fingerprint at the end of an image, a SHA-256 of everything before it.
const FINGERPRINT: usize = 32;

/// The part of an image that [`fits`] needs.
pub const HEADER: usize = 24;

/// Whether an image of `length` bytes that begins with `start` is for this chip, ends with a
/// fingerprint and can go into a partition of `capacity` bytes. It says nothing about whether the
/// image works.
pub fn fits(start: &[u8], length: usize, capacity: usize) -> bool {
    let header = start.first() == Some(&MAGIC)
        && start.get(12) == Some(&CHIP)
        // Says that the fingerprint is there.
        && start.get(23) == Some(&1);
    header && (HEADER + FINGERPRINT..=capacity).contains(&length)
}

/// How much of `length` bytes `done` is, from 0 to 100.
pub fn percent(done: usize, length: usize) -> u8 {
    (done * 100)
        .checked_div(length)
        .map_or(100, |part| part as u8)
}

/// Compares an image, given piece by piece, with its fingerprint.
pub struct Check {
    /// Bytes that are still to come before the fingerprint.
    left: usize,
    sha: Sha256,
    fingerprint: heapless::Vec<u8, FINGERPRINT>,
    /// More came than the image has.
    too_long: bool,
}

impl Check {
    /// For an image of `length` bytes with its fingerprint.
    pub fn new(length: usize) -> Check {
        Check {
            left: length.saturating_sub(FINGERPRINT),
            sha: Sha256::new(),
            fingerprint: heapless::Vec::new(),
            too_long: false,
        }
    }

    /// Takes in the next piece.
    pub fn add(&mut self, bytes: &[u8]) {
        let (body, end) = bytes.split_at(self.left.min(bytes.len()));
        self.sha.update(body);
        self.left -= body.len();
        self.too_long |= self.fingerprint.extend_from_slice(end).is_err();
    }

    /// Whether the image is intact.
    pub fn intact(self) -> bool {
        !self.too_long && self.fingerprint == self.sha.finalize().as_slice()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    #[test]
    fn only_images_for_this_chip_that_fit_are_accepted() {
        let mut start = [0; HEADER];
        (start[0], start[12], start[23]) = (0xE9, 9, 1);
        assert!(fits(&start, 1000, 1000));
        assert!(!fits(&start, 1001, 1000));
        assert!(!fits(&start, HEADER + FINGERPRINT - 1, 1000));
        assert!(!fits(&start[..12], 1000, 1000));
        // Another kind of file, another chip, no fingerprint.
        for (at, byte) in [(0, 0x7F), (12, 0), (23, 0)] {
            let mut other = start;
            other[at] = byte;
            assert!(!fits(&other, 1000, 1000));
        }
    }

    #[test]
    fn progress_ends_at_100() {
        let length = 1_080_704;
        for (done, expected) in [(0, 0), (4096, 0), (length / 2, 50), (length - 1, 99)] {
            assert_eq!(percent(done, length), expected);
        }
        assert_eq!(percent(length, length), 100);
        assert_eq!(percent(0, 0), 100);
    }

    fn intact(image: &[u8], length: usize, piece: usize) -> bool {
        let mut check = Check::new(length);
        image.chunks(piece).for_each(|bytes| check.add(bytes));
        check.intact()
    }

    /// "abc" and its SHA-256 from the standard, FIPS 180-2.
    fn image() -> Vec<u8> {
        let mut image = b"abc".to_vec();
        image.extend([
            0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae,
            0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61,
            0xf2, 0x00, 0x15, 0xad,
        ]);
        image
    }

    #[test]
    fn an_intact_image_passes_whatever_the_pieces() {
        for piece in 1..=35 {
            assert!(intact(&image(), 35, piece), "{piece}");
        }
    }

    #[test]
    fn damage_anywhere_is_noticed() {
        for at in 0..35 {
            let mut image = image();
            image[at] ^= 1;
            assert!(!intact(&image, 35, 10), "{at}");
        }
        assert!(!intact(&image()[..34], 35, 10));
        assert!(!intact(&image()[..34], 34, 10));
        let mut longer = image();
        longer.push(0);
        assert!(!intact(&longer, 35, 10));
    }
}
