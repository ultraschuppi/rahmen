//! Four greys for controllers of the UC8179 kind: a pixel's two bits go into the controller's two
//! pictures, the high one into the new picture (command 0x13), the low one into the old (0x10).
//! Plain code without the ESP's crates, so that the server's tests run it on its own frames
//! (`src/inks.rs`).

/// Two bytes of the frame (eight pixels of two bits) → a byte of the new and of the old picture.
pub fn split(a: u8, b: u8) -> (u8, u8) {
    let pixels = u16::from_be_bytes([a, b]);
    let (mut new, mut old) = (0u8, 0u8);
    for i in (0..8).rev() {
        let pixel = pixels >> (2 * i);
        new = new << 1 | (pixel >> 1 & 1) as u8;
        old = old << 1 | (pixel & 1) as u8;
    }
    (new, old)
}

/// Splits a frame that arrives in pieces of any length.
#[derive(Default)]
pub struct Splitter {
    /// The first byte of a pair whose second one is still to come.
    half: Option<u8>,
}

impl Splitter {
    /// Appends what `data` completes to both pictures.
    pub fn feed(&mut self, data: &[u8], new: &mut Vec<u8>, old: &mut Vec<u8>) {
        for &b in data {
            match self.half.take() {
                None => self.half = Some(b),
                Some(a) => {
                    let (n, o) = split(a, b);
                    new.push(n);
                    old.push(o);
                }
            }
        }
    }
}
