//! The photo of the card. The card is not trusted, so the size of the image is
//! checked before it is decoded.

use std::fmt;

use adw::prelude::*;
use gtk::{gdk, glib};
use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

/// The photo of a real card has some tens of kilobytes.
const MAX_BYTES: usize = 1 << 20;
/// The width and the height in pixels.
const MAX_SIDE: usize = 2000;

/// A JPEG photo within the limits, with its pixels.
pub struct Portrait {
    jpeg: Vec<u8>,
    width: u16,
    height: u16,
    /// 3 bytes for each pixel: red, green, blue.
    pixels: glib::Bytes,
}

/// The photo is personal data.
impl fmt::Debug for Portrait {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Portrait")
    }
}

impl Portrait {
    /// `None` when the data is not a JPEG image or the image is too large.
    /// It takes time, so do not call it on the thread of the interface.
    #[must_use]
    pub fn decode(jpeg: Vec<u8>) -> Option<Self> {
        if jpeg.len() > MAX_BYTES {
            return None;
        }
        let options = DecoderOptions::default()
            .set_max_width(MAX_SIDE)
            .set_max_height(MAX_SIDE)
            .jpeg_set_out_colorspace(ColorSpace::RGB);
        let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg.as_slice()), options);
        // A large image fails here, before there is memory for its pixels.
        decoder.decode_headers().ok()?;
        let info = decoder.info()?;
        let pixels = decoder.decode().ok()?;
        let size = usize::from(info.width) * usize::from(info.height) * 3;
        (size > 0 && pixels.len() == size).then(|| Self {
            width: info.width,
            height: info.height,
            pixels: glib::Bytes::from_owned(pixels),
            jpeg,
        })
    }

    /// The image as the card has it.
    #[must_use]
    pub fn jpeg(&self) -> &[u8] {
        &self.jpeg
    }

    /// The image for a widget. It copies nothing and decodes nothing.
    #[must_use]
    pub fn texture(&self) -> gdk::Texture {
        gdk::MemoryTexture::new(
            self.width.into(),
            self.height.into(),
            gdk::MemoryFormat::R8g8b8,
            &self.pixels,
            usize::from(self.width) * 3,
        )
        .upcast()
    }
}

#[cfg(test)]
mod tests {
    use steel_card::{Card, DocumentKind};
    use steel_virtual_card::{Scenario, VirtualCard};

    use super::*;

    fn jpeg() -> Vec<u8> {
        Card::new(VirtualCard::new(
            DocumentKind::IdentityCard,
            Scenario::Normal,
        ))
        .read_photo()
        .unwrap()
    }

    /// The photo with another size in its header.
    fn with_size(width: u16, height: u16) -> Vec<u8> {
        let mut jpeg = jpeg();
        // The frame header: marker, length, precision, height, width.
        let frame = jpeg
            .windows(2)
            .position(|bytes| bytes == [0xFF, 0xC0] || bytes == [0xFF, 0xC2])
            .expect("a frame header");
        jpeg[frame + 5..frame + 7].copy_from_slice(&height.to_be_bytes());
        jpeg[frame + 7..frame + 9].copy_from_slice(&width.to_be_bytes());
        jpeg
    }

    #[test]
    fn decodes_the_photo_of_a_card() {
        let portrait = Portrait::decode(jpeg()).expect("a photo");
        assert_eq!(portrait.jpeg(), jpeg());
        assert!(portrait.width > 0 && portrait.height > 0);
    }

    #[test]
    fn refuses_a_large_image() {
        for (width, height) in [(2001, 10), (10, 2001), (u16::MAX, u16::MAX), (0, 0)] {
            assert!(
                Portrait::decode(with_size(width, height)).is_none(),
                "{width}x{height}"
            );
        }
        let mut long = jpeg();
        long.resize(MAX_BYTES + 1, 0);
        assert!(Portrait::decode(long).is_none());
    }

    #[test]
    fn damaged_data_does_not_panic() {
        let jpeg = jpeg();
        for end in 0..jpeg.len() {
            let _ = Portrait::decode(jpeg[..end].to_vec());
        }
        assert!(Portrait::decode(b"not an image".to_vec()).is_none());
    }
}
