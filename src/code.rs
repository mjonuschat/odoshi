//! QR codes for joining the feeder's own Wi-Fi and for opening its page.

use core::fmt::Write;

use qrcodegen_no_heap::{QrCode, QrCodeEcc, Version};

/// Address of the feeder in its own Wi-Fi.
pub const PAGE_URL: &str = "http://192.168.33.1";

/// Where every other address in the feeder's own Wi-Fi leads.
pub const SETUP_URL: &str = "http://192.168.33.1/wifi";

/// Characters of the password, without those that look alike.
const ALPHABET: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";

// Otherwise some characters would be more likely than others.
const _: () = assert!(256 % ALPHABET.len() == 0);

/// The largest code that fits on the display at two pixels per module.
const MAX_VERSION: Version = Version::new(3);

const MAX_SIZE: usize = 29;

/// Name and password of the feeder's own Wi-Fi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hotspot {
    /// The name, which tells several feeders apart.
    pub name: heapless::String<12>,
    /// The password.
    pub password: heapless::String<10>,
}

impl Hotspot {
    /// Takes the name from the MAC address and the password from `random` bytes.
    pub fn new(mac: [u8; 6], random: [u8; 10]) -> Hotspot {
        let mut name = heapless::String::new();
        write!(name, "odoshi-{:02x}{:02x}", mac[4], mac[5]).expect("the name has 11 characters");
        let characters =
            random.map(|byte| char::from(ALPHABET[usize::from(byte) % ALPHABET.len()]));
        Hotspot {
            name,
            password: characters.into_iter().collect(),
        }
    }
}

/// A QR code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Code {
    size: i32,
    /// One bit for each dark module, the leftmost in the lowest bit.
    rows: [u32; MAX_SIZE],
}

impl Code {
    /// The code that lets a phone join `hotspot`.
    pub fn join(hotspot: &Hotspot) -> Code {
        let mut text = heapless::String::<48>::new();
        write!(
            text,
            "WIFI:T:WPA;S:{};P:{};;",
            hotspot.name, hotspot.password
        )
        .expect("the text has 39 characters");
        Code::new(&text)
    }

    /// The code that opens [`PAGE_URL`].
    pub fn page() -> Code {
        Code::new(PAGE_URL)
    }

    fn new(text: &str) -> Code {
        let mut scratch = [0; MAX_VERSION.buffer_len()];
        let mut modules = [0; MAX_VERSION.buffer_len()];
        let code = QrCode::encode_text(
            text,
            &mut scratch,
            &mut modules,
            QrCodeEcc::Medium,
            Version::MIN,
            MAX_VERSION,
            None,
            false,
        )
        .expect("both texts fit into the largest code");
        let row =
            |y| (0..code.size()).fold(0, |row, x| row | u32::from(code.get_module(x, y)) << x);
        Code {
            size: code.size(),
            rows: core::array::from_fn(|y| row(y as i32)),
        }
    }

    /// Modules along each side.
    pub fn size(&self) -> i32 {
        self.size
    }

    /// Whether the module at `x` and `y` is dark. Everything around the code is light.
    pub fn dark(&self, x: i32, y: i32) -> bool {
        let inside = 0..self.size;
        inside.contains(&x) && inside.contains(&y) && self.rows[y as usize] >> x & 1 == 1
    }
}

/// The feeder's own Wi-Fi with both of its codes.
#[derive(Debug, Clone)]
pub struct Codes {
    /// Name and password.
    pub hotspot: Hotspot,
    /// The code for joining it.
    pub join: Code,
    /// The code for the page.
    pub page: Code,
}

impl Codes {
    /// Makes the codes for `hotspot`.
    pub fn new(hotspot: Hotspot) -> Codes {
        Codes {
            join: Code::join(&hotspot),
            page: Code::page(),
            hotspot,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: [u8; 6] = [0x98, 0xA3, 0x16, 0xC6, 0x58, 0x88];

    #[test]
    fn hotspot_names_and_passwords_are_plain() {
        let hotspot = Hotspot::new(MAC, [0, 31, 32, 255, 0, 0, 0, 0, 0, 1]);
        assert_eq!(hotspot.name, "odoshi-5888");
        assert_eq!(hotspot.password, "a9a9aaaaab");
        let different: std::collections::HashSet<_> = ALPHABET.iter().collect();
        assert_eq!(different.len(), 32);
    }

    #[test]
    fn codes_have_the_expected_size() {
        for byte in 0..=255 {
            assert_eq!(Code::join(&Hotspot::new(MAC, [byte; 10])).size(), 29);
        }
        assert_eq!(Code::page().size(), 25);
    }
}
