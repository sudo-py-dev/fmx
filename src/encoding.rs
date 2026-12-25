//! Turns the bytes of a text file into text. Old files name no encoding, so it
//! is found from a mark at their start, or from the letters themselves.

use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
use encoding_rs::{Encoding, UTF_16BE, UTF_16LE};

/// How much of a file is looked at to find out about it.
const SAMPLE_BYTES: usize = 64 << 10;
/// A page must name its encoding within this many bytes.
const HTML_HEAD_BYTES: usize = 1024;

/// Decodes `bytes`: by the mark at their start, as UTF-8 when they are, as
/// `named` when the file says so, and otherwise by what the letters look like.
pub fn decode(bytes: &[u8], named: Option<&'static Encoding>) -> String {
    if let Some((encoding, mark)) = Encoding::for_bom(bytes) {
        return encoding
            .decode_without_bom_handling(&bytes[mark..])
            .0
            .into_owned();
    }
    let encoding = match utf16_without_mark(bytes) {
        Some(encoding) => encoding,
        None => match std::str::from_utf8(bytes) {
            Ok(text) => return text.to_owned(),
            Err(_) => named.unwrap_or_else(|| guess(bytes)),
        },
    };
    encoding.decode_without_bom_handling(bytes).0.into_owned()
}

/// The encoding a web page names in its head.
pub fn named_in_html(bytes: &[u8]) -> Option<&'static Encoding> {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(HTML_HEAD_BYTES)]);
    let head = head.to_ascii_lowercase();
    let (_, value) = head.split_once("charset=")?;
    let label = value
        .trim_start_matches(['"', '\'', ' '])
        .split(['"', '\'', ' ', ';', '>', '/'])
        .next()?;
    Encoding::for_label(label.as_bytes())
}

/// UTF-16 has a zero byte beside each Latin letter, space and line end; other
/// text has none. On which side tells the order.
fn utf16_without_mark(bytes: &[u8]) -> Option<&'static Encoding> {
    let sample = &bytes[..bytes.len().min(SAMPLE_BYTES)];
    let zeros = |first: usize| {
        sample
            .iter()
            .skip(first)
            .step_by(2)
            .filter(|b| **b == 0)
            .count()
    };
    let (even, odd) = (zeros(0), zeros(1));
    // One unit in twenty: a text in any script has that many spaces.
    let enough = sample.len() / 40;
    if !bytes.len().is_multiple_of(2) || even + odd == 0 {
        None
    } else if odd > enough && even * 10 < odd {
        Some(UTF_16LE)
    } else if even > enough && odd * 10 < even {
        Some(UTF_16BE)
    } else {
        None
    }
}

/// The most likely encoding of an old text; the app's language breaks ties.
fn guess(bytes: &[u8]) -> &'static Encoding {
    let country: &[u8] = match crate::i18n::active_language() {
        "he" => b"il",
        "ar" => b"sa",
        "ru" => b"ru",
        "de" => b"de",
        "es" => b"es",
        "fr" => b"fr",
        _ => b"com",
    };
    let mut detector = EncodingDetector::new(Iso2022JpDetection::Deny);
    detector.feed(bytes, true);
    detector.guess(Some(country), Utf8Detection::Deny)
}
