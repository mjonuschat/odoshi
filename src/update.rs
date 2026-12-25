//! Checks a firmware image before it is written.

/// The first byte of every image for Espressif chips.
const MAGIC: u8 = 0xE9;

/// The number of the ESP32-S3 in an image header.
const CHIP: u8 = 9;

/// Whether an image of `length` bytes that begins with `start` can go into a partition of
/// `capacity` bytes. It says nothing about whether the image works.
pub fn fits(start: &[u8], length: usize, capacity: usize) -> bool {
    let header = start.first() == Some(&MAGIC) && start.get(12) == Some(&CHIP);
    header && (24..=capacity).contains(&length)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_images_for_this_chip_that_fit_are_accepted() {
        let mut start = [0; 24];
        (start[0], start[12]) = (0xE9, 9);
        assert!(fits(&start, 1000, 1000));
        assert!(!fits(&start, 1001, 1000));
        assert!(!fits(&start, 23, 1000));
        assert!(!fits(&start[..12], 1000, 1000));
        for (at, byte) in [(0, 0x7F), (12, 0)] {
            let mut other = start;
            other[at] = byte;
            assert!(!fits(&other, 1000, 1000));
        }
    }
}
