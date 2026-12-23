//! Copying through the terminal itself (OSC 52), which also works over SSH.

use std::io::{self, Write as _};

/// Longest text that is sent, in bytes. Terminals drop a sequence with more than about 100,000
/// characters, and Base64 makes the text a third longer.
pub(super) const MAX_TEXT_BYTES: usize = 74_000;

/// Ask the terminal to put `text` into the clipboard. It does not say whether it did.
pub(super) fn write_to_terminal(text: &str) -> io::Result<()> {
    let mut terminal = io::stdout().lock();
    terminal.write_all(copy_sequence(text).as_bytes())?;
    terminal.flush()
}

fn copy_sequence(text: &str) -> String {
    format!("\x1b]52;c;{}\x07", base64(text.as_bytes()))
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut encoded = String::with_capacity(bytes.len().div_ceil(3).saturating_mul(4));
    for chunk in bytes.chunks(3) {
        let mut group = [0; 3];
        for (slot, byte) in group.iter_mut().zip(chunk) {
            *slot = *byte;
        }
        let [first, second, third] = group;
        let indexes = [
            first >> 2,
            (first & 0b11) << 4 | second >> 4,
            (second & 0b1111) << 2 | third >> 6,
            third & 0b11_1111,
        ];
        for (position, index) in indexes.into_iter().enumerate() {
            let symbol = ALPHABET.get(usize::from(index)).copied().unwrap_or(b'=');
            let is_padding = position > chunk.len();
            encoded.push(char::from(if is_padding { b'=' } else { symbol }));
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_encoded_as_base64() {
        // The examples of RFC 4648.
        for (text, encoded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(text.as_bytes()), encoded, "{text}");
        }
        assert_eq!(base64("ÿ>?".as_bytes()), "w78+Pw==");
        assert_eq!(copy_sequence("hi"), "\x1b]52;c;aGk=\x07");
    }
}
