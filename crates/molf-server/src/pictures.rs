//! The pictures of a session as PNG, for the clients that are not on the
//! daemon's machine (D363): made once a picture, whoever asks and however
//! many, and kept while the screen still has the picture.
//!
//! A client here is sent the engine's own bytes and none of this is used.
//! Over `ssh` or to a phone a screenshot would be megabytes of raw pixels;
//! PNG with its fastest compression makes it several times smaller for
//! tens of milliseconds of work — done on a thread of its own, since the
//! connection that asked has keystrokes to carry meanwhile, and outside
//! the engine's lock, which is held only to copy the pixels out.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use molf_session::{ImageInfo, PixelFormat};

/// A picture as a PNG file, and what it is a picture of.
pub struct Png {
    pub info: ImageInfo,
    pub bytes: Vec<u8>,
}

/// Told the PNG, or `None` when there is no such picture to make one of.
type Waiter = Box<dyn FnOnce(Option<Arc<Png>>) + Send>;

enum Made {
    /// A thread is at it; these wait for it.
    Making(Vec<Waiter>),
    Done(Arc<Png>),
}

/// One session's pictures as PNG, by the picture's key.
#[derive(Default)]
pub struct Encoded {
    made: Mutex<HashMap<u64, Made>>,
}

impl Encoded {
    /// The PNG of picture `key`, to `then` — now, when it is made already,
    /// or when the thread making it is done. `pixels` reads the picture
    /// out of the engine, and is called only by the first to ask: whoever
    /// asks while it is being made waits for the same one.
    pub fn get(
        self: &Arc<Self>,
        key: u64,
        pixels: impl FnOnce() -> Option<(ImageInfo, Vec<u8>)>,
        then: impl FnOnce(Option<Arc<Png>>) + Send + 'static,
    ) {
        {
            let mut made = self.made.lock().unwrap();
            match made.get_mut(&key) {
                Some(Made::Done(png)) => {
                    let png = png.clone();
                    drop(made);
                    return then(Some(png));
                }
                Some(Made::Making(waiters)) => return waiters.push(Box::new(then)),
                // Taken before the pixels are read, in the one lock that
                // asked whether anybody had: two who ask at once make one.
                None => made.insert(key, Made::Making(vec![Box::new(then)])),
            };
        }
        let Some((info, pixels)) = pixels() else { return self.finish(key, None) };
        let store = self.clone();
        let spawned = std::thread::Builder::new().name("encode-png".into()).spawn(move || {
            let started = std::time::Instant::now();
            let png = encode(info, &pixels);
            tracing::debug!(
                picture = key,
                pixels = pixels.len(),
                png = png.as_ref().map_or(0, |png| png.len()),
                elapsed = ?started.elapsed(),
                "picture encoded"
            );
            store.finish(key, png.map(|bytes| Arc::new(Png { info, bytes })));
        });
        if let Err(error) = spawned {
            tracing::warn!(picture = key, "no thread to encode a picture on: {error}");
            self.finish(key, None);
        }
    }

    /// The making of `key` is over. Nothing waits for it any more if the
    /// screen dropped the picture meanwhile ([`Encoded::keep`]): then the
    /// PNG is nobody's and is not kept.
    fn finish(&self, key: u64, png: Option<Arc<Png>>) {
        let waiters = {
            let mut made = self.made.lock().unwrap();
            let Some(Made::Making(_)) = made.get(&key) else { return };
            let waiters = match png.clone() {
                Some(png) => made.insert(key, Made::Done(png)),
                None => made.remove(&key),
            };
            match waiters {
                Some(Made::Making(waiters)) => waiters,
                _ => Vec::new(),
            }
        };
        // Not under the lock: a waiter queues an answer, and may be
        // anybody's code.
        for waiter in waiters {
            waiter(png.clone());
        }
    }

    /// `len` bytes of the PNG of `key` from `offset`; `None` when there is
    /// no such PNG, or no such bytes in it.
    pub fn piece(&self, key: u64, offset: u64, len: u32) -> Option<Vec<u8>> {
        let made = self.made.lock().unwrap();
        let Some(Made::Done(png)) = made.get(&key) else { return None };
        let start = usize::try_from(offset).ok()?;
        png.bytes.get(start..start.checked_add(len as usize)?).map(<[u8]>::to_vec)
    }

    /// The screen has these pictures now, and no others: the PNG of any
    /// other goes, and whoever waits for one being made is told there is
    /// none. A picture that comes back — the other screen's, after a
    /// full-screen program leaves — is made again if anybody asks; a
    /// client that had it does not.
    pub fn keep(&self, live: &[u64]) {
        let waiters: Vec<Waiter> = {
            let mut made = self.made.lock().unwrap();
            if made.is_empty() {
                return;
            }
            let gone: Vec<u64> = made.keys().filter(|key| !live.contains(key)).copied().collect();
            gone.into_iter()
                .filter_map(|key| match made.remove(&key) {
                    Some(Made::Making(waiters)) => Some(waiters),
                    _ => None,
                })
                .flatten()
                .collect()
        };
        for waiter in waiters {
            waiter(None);
        }
    }
}

/// PNG of the pixels as the engine keeps them, in the same layout: nothing
/// is converted, only packed. `None` when the encoder refuses — pixels
/// that are not `info`'s, which the engine does not hand out.
fn encode(info: ImageInfo, pixels: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, info.width, info.height);
    encoder.set_color(match info.format {
        PixelFormat::Rgb => png::ColorType::Rgb,
        PixelFormat::Rgba => png::ColorType::Rgba,
        PixelFormat::Gray => png::ColorType::Grayscale,
        PixelFormat::GrayAlpha => png::ColorType::GrayscaleAlpha,
    });
    encoder.set_depth(png::BitDepth::Eight);
    // The link is what is slow, not this machine — but the person waits
    // for both, and the fast mode already takes a screenshot down several
    // times.
    encoder.set_compression(png::Compression::Fast);
    let written = encoder.write_header().and_then(|mut writer| writer.write_image_data(pixels));
    match written {
        Ok(()) => Some(out),
        Err(error) => {
            tracing::warn!(width = info.width, height = info.height, "a picture could not be encoded: {error}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, channel};

    use super::*;

    const INFO: ImageInfo = ImageInfo { width: 2, height: 2, format: PixelFormat::Rgba };

    fn pixels() -> Vec<u8> {
        (0..16).collect()
    }

    /// Asks for the PNG of `key`; the answer comes through the channel.
    fn ask(store: &Arc<Encoded>, key: u64, read: bool) -> Receiver<Option<Arc<Png>>> {
        let (said, hears) = channel();
        store.get(key, || read.then(|| (INFO, pixels())), move |png| drop(said.send(png)));
        hears
    }

    fn decode(png: &[u8]) -> (png::ColorType, Vec<u8>) {
        let mut reader = png::Decoder::new(std::io::Cursor::new(png)).read_info().unwrap();
        let mut out = vec![0; reader.output_buffer_size().unwrap()];
        let frame = reader.next_frame(&mut out).unwrap();
        (frame.color_type, out)
    }

    #[test]
    fn a_picture_is_encoded_once_and_served_in_pieces() {
        let store = Arc::new(Encoded::default());
        let png = ask(&store, 7, true).recv().unwrap().expect("a png");
        assert_eq!(decode(&png.bytes), (png::ColorType::Rgba, pixels()), "the same pixels, packed");

        // Asked again: the same one, and the engine is not read.
        let again = ask(&store, 7, false).recv().unwrap().expect("kept");
        assert!(Arc::ptr_eq(&png, &again));

        let size = png.bytes.len() as u64;
        let mut whole = store.piece(7, 0, 10).unwrap();
        whole.extend(store.piece(7, 10, (size - 10) as u32).unwrap());
        assert_eq!(whole, png.bytes);
        assert_eq!(store.piece(7, size - 1, 2), None, "past its end");
        assert_eq!(store.piece(8, 0, 1), None, "no such picture");
    }

    #[test]
    fn every_layout_the_engine_keeps_is_packed_as_it_is() {
        for (format, color, each) in [
            (PixelFormat::Rgb, png::ColorType::Rgb, 3),
            (PixelFormat::Gray, png::ColorType::Grayscale, 1),
            (PixelFormat::GrayAlpha, png::ColorType::GrayscaleAlpha, 2),
        ] {
            let pixels: Vec<u8> = (0..4 * each).collect();
            let png = encode(ImageInfo { width: 2, height: 2, format }, &pixels).unwrap();
            assert_eq!(decode(&png), (color, pixels));
        }
        assert!(encode(INFO, &[1, 2, 3]).is_none(), "not this picture's pixels");
    }

    /// A picture the screen no longer has is not kept, and asking for one
    /// the engine has not is answered with none — and not remembered: it
    /// may be there the next time.
    #[test]
    fn what_the_screen_dropped_is_dropped_here() {
        let store = Arc::new(Encoded::default());
        for key in [1, 2] {
            ask(&store, key, true).recv().unwrap().expect("a png");
        }
        store.keep(&[2, 3]);
        assert_eq!(store.piece(1, 0, 1), None);
        assert!(store.piece(2, 0, 1).is_some());

        assert!(ask(&store, 5, false).recv().unwrap().is_none());
        assert!(ask(&store, 5, true).recv().unwrap().is_some());
    }
}
