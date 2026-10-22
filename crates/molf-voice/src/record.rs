//! The recorder: a microphone — the system's default, or one the person
//! named in the settings window — through the platform's own audio stack,
//! PipeWire on Linux, CoreAudio on macOS, by way of cpal (V3, D135).
//!
//! In-process rather than an external command (D100 said the opposite): a
//! command has to be installed — macOS ships none — cannot be asked which
//! microphones there are, and names a device in its own syntax each; a
//! settings window with a list of inputs needs the library anyway.
//!
//! The stream is opened in the device's own format and rate, and the
//! recording is brought to mono 16 kHz here, once, at the stop. Asking the
//! device for 16 kHz is not free: CoreAudio sets the hardware to it, and
//! PipeWire moves the whole graph's clock when the rate is allowed — the
//! person's music would change rate because they are dictating.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

use parking_lot::Mutex;

use cpal::{
    Data, FromSample, SampleFormat, SizedSample,
    traits::{DeviceTrait as _, HostTrait as _, StreamTrait as _},
};
use rubato::{
    Fft, FixedSync, Resampler as _, audioadapter::Adapter as _, audioadapter_buffers::direct::InterleavedSlice,
};

use crate::{Error, MAX_AUDIO_BYTES, SAMPLE_RATE};

/// A recording in progress. Dropping it without `stop` or `abort` closes the
/// microphone and throws the audio away.
pub struct Recorder {
    /// What keeps the audio coming: the cpal stream, or nothing for a
    /// recorder a test feeds. Dropped at `stop`, which halts the callbacks.
    source: Option<Box<dyn Send>>,
    capture: Arc<Mutex<Capture>>,
    /// The device's rate, which the samples are in until `stop`.
    rate: u32,
    level: Level,
}

struct Capture {
    /// Mono, at the device's rate.
    samples: Vec<i16>,
    /// The most samples kept: `MAX_AUDIO_BYTES` once brought to 16 kHz.
    room: usize,
    /// More came than `room` holds. The length is refused at `stop` with a
    /// message, not cut off in silence.
    overflow: bool,
    /// Why the microphone went away mid-way, if it did.
    lost: Option<String>,
    /// Told once when the microphone goes away on its own.
    ended: Option<Box<dyn FnOnce() + Send>>,
    /// Set when this side ends the recording: an end it caused is not news
    /// to it, and nothing is kept after it.
    closed: bool,
}

/// The writing end of a recording: what the audio callback hands samples
/// to. Public so that a test can be the microphone.
#[derive(Clone)]
pub struct Feed {
    capture: Arc<Mutex<Capture>>,
    level: Level,
}

impl Feed {
    /// Mono samples at the recorder's rate, as they come.
    pub fn push(&self, samples: &[i16]) {
        let mut capture = self.capture.lock();
        if capture.closed {
            return;
        }
        let take = samples.len().min(capture.room - capture.samples.len());
        capture.samples.extend_from_slice(&samples[..take]);
        capture.overflow |= take < samples.len();
        drop(capture);
        self.level.set(rms(samples));
    }

    /// The microphone went away: unplugged, the sound server gone, the
    /// stream invalidated. The owner hears of it at once rather than at the
    /// next "stop", having spoken into nothing meanwhile.
    pub fn lose(&self, why: String) {
        let ended = {
            let mut capture = self.capture.lock();
            if capture.closed || capture.lost.is_some() {
                return;
            }
            capture.lost = Some(why);
            capture.ended.take()
        };
        self.level.set(0.0);
        if let Some(ended) = ended {
            ended();
        }
    }
}

/// How loud the microphone is right now, for a meter (V5): the RMS of the
/// last stretch the microphone gave, 0.0–1.0 of full scale.
///
/// An `f32` in an atomic, because the audio callback writes it every few
/// milliseconds and the window reads it on every frame; a lock would make
/// either wait for the other.
#[derive(Clone, Default)]
pub struct Level(Arc<AtomicU32>);

impl Level {
    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }

    fn set(&self, value: f32) {
        self.0.store(value.to_bits(), Ordering::Relaxed);
    }
}

/// The RMS of `samples`, 0.0–1.0.
fn rms(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f32 = samples.iter().map(|&sample| (sample as f32 / 32768.0).powi(2)).sum();
    (sum / samples.len() as f32).sqrt()
}

/// How long opening the stream may take. cpal's own default is to wait
/// forever, and the window waits for the open on a thread of its own.
const OPEN_TIMEOUT: Duration = Duration::from_secs(2);

/// A recording this long or longer that is nothing but zeros did not come
/// from a microphone: a real one hisses. Shorter, and it may be a device
/// still waking up under a press and a second press.
const SILENCE_WORTH_NAMING: Duration = Duration::from_millis(500);

/// The microphones there are, by the name the sound system gives each: what
/// `microphone.device` in settings.json names.
pub fn microphones() -> Vec<String> {
    let host = cpal::default_host();
    let mut names: Vec<String> = match host.input_devices() {
        Ok(devices) => devices.filter_map(|device| name_of(&device)).collect(),
        Err(error) => {
            tracing::debug!(%error, "no list of microphones");
            Vec::new()
        }
    };
    names.dedup();
    names
}

/// The system's default microphone by name, if there is one.
pub fn default_microphone() -> Option<String> {
    cpal::default_host().default_input_device().and_then(|device| name_of(&device))
}

/// A device's name, `None` when the system will not tell it. Not cpal's
/// `Display`: it fails on such a device, and `to_string` panics on that —
/// macOS from an ssh session, the settings page drawn in the tests.
fn name_of(device: &cpal::Device) -> Option<String> {
    device.description().ok().map(|description| description.name().to_string())
}

/// The named microphone, or the default one: a name that is not there any
/// more — unplugged, renamed — falls back rather than failing.
fn input_device(host: &cpal::Host, name: Option<&str>) -> Option<cpal::Device> {
    let named =
        name.and_then(|name| host.input_devices().ok()?.find(|device| name_of(device).as_deref() == Some(name)));
    named.or_else(|| host.default_input_device())
}

impl Recorder {
    /// Open the default microphone and start recording.
    ///
    /// `ended` is called, from the audio thread, when the microphone goes
    /// away on its own — and never after `stop` or `abort`: those the owner
    /// knows of already.
    pub fn open(ended: impl FnOnce() + Send + 'static) -> Result<Recorder, Error> {
        Recorder::open_named(None, ended)
    }

    /// Open the microphone called `name` — the default one for `None` or a
    /// name not found — and start recording.
    pub fn open_named(name: Option<&str>, ended: impl FnOnce() + Send + 'static) -> Result<Recorder, Error> {
        let started = Instant::now();
        let host = cpal::default_host();
        let device = input_device(&host, name).ok_or(Error::NoMicrophone)?;
        let config = device.default_input_config().map_err(|error| Error::MicrophoneOpen(error.to_string()))?;
        let format = config.sample_format();
        let channels = config.channels() as usize;
        let (mut recorder, feed) = Recorder::fed(config.sample_rate(), ended);
        let convert = converter(format).ok_or_else(|| Error::MicrophoneOpen(format!("sample format {format}")))?;
        let lost = feed.clone();
        let mut mono = Vec::new();
        let stream = device
            .build_input_stream_raw(
                config.config(),
                format,
                move |data: &Data, _: &_| {
                    convert(data, channels, &mut mono);
                    feed.push(&mono);
                },
                move |error: cpal::Error| match error.kind() {
                    // Rerouted to the new default and still running.
                    cpal::ErrorKind::DeviceChanged | cpal::ErrorKind::RealtimeDenied => {
                        tracing::debug!(%error, "microphone stream")
                    }
                    _ => lost.lose(error.to_string()),
                },
                Some(OPEN_TIMEOUT),
            )
            .map_err(|error| Error::MicrophoneOpen(error.to_string()))?;
        stream.start().map_err(|error| Error::MicrophoneOpen(error.to_string()))?;
        tracing::debug!(
            host = ?host.id(),
            rate = recorder.rate,
            channels,
            %format,
            took = ?started.elapsed(),
            "microphone open"
        );
        recorder.source = Some(Box::new(stream));
        Ok(recorder)
    }

    /// A recorder with no microphone behind it: whoever holds the `Feed`
    /// is one. `rate` is the rate the feed pushes at.
    pub fn fed(rate: u32, ended: impl FnOnce() + Send + 'static) -> (Recorder, Feed) {
        let room = (MAX_AUDIO_BYTES / 2) as u64 * rate as u64 / SAMPLE_RATE as u64;
        let capture = Arc::new(Mutex::new(Capture {
            samples: Vec::new(),
            room: room as usize,
            overflow: false,
            lost: None,
            ended: Some(Box::new(ended)),
            closed: false,
        }));
        let level = Level::default();
        let feed = Feed { capture: capture.clone(), level: level.clone() };
        (Recorder { source: None, capture, rate, level }, feed)
    }

    /// The meter, to be read while the recording goes on.
    pub fn level(&self) -> Level {
        self.level.clone()
    }

    /// Close the microphone and take what it heard: s16le mono at
    /// `SAMPLE_RATE`. Closing a stream and resampling minutes of audio take
    /// a moment, so this belongs on a thread of its own.
    pub fn stop(mut self) -> Result<Vec<u8>, Error> {
        let (samples, lost, overflow) = self.close();
        if overflow {
            return Err(Error::TooLong);
        }
        if samples.is_empty() {
            return match lost {
                Some(why) => Err(Error::MicrophoneLost(why)),
                None => Ok(Vec::new()),
            };
        }
        // What was heard before the microphone went away is still speech:
        // it is sent, and the loss is only in the log.
        if let Some(why) = lost {
            tracing::warn!("microphone lost mid-recording: {why}");
        }
        let long_enough = samples.len() as u64 * 1000 >= self.rate as u64 * SILENCE_WORTH_NAMING.as_millis() as u64;
        if long_enough && samples.iter().all(|&sample| sample == 0) {
            return Err(Error::Silence);
        }
        let samples = resample(&samples, self.rate)?;
        Ok(samples.iter().flat_map(|sample| sample.to_le_bytes()).collect())
    }

    /// Close the microphone and throw the audio away.
    pub fn abort(mut self) {
        self.close();
    }

    fn close(&mut self) -> (Vec<i16>, Option<String>, bool) {
        let mut capture = self.capture.lock();
        capture.closed = true;
        let taken = (std::mem::take(&mut capture.samples), capture.lost.take(), capture.overflow);
        drop(capture);
        // After `closed`: an error the stream reports as it goes is not the
        // microphone leaving.
        drop(self.source.take());
        self.level.set(0.0);
        taken
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.capture.lock().closed = true;
    }
}

/// The callback's conversion for a device's sample format: interleaved
/// frames of any format in, mono s16 out. `None` for a format no microphone
/// we know of delivers.
type Convert = fn(&Data, usize, &mut Vec<i16>);

fn converter(format: SampleFormat) -> Option<Convert> {
    fn from<T: SizedSample>(data: &Data, channels: usize, out: &mut Vec<i16>)
    where
        f32: FromSample<T>,
    {
        downmix(data.as_slice::<T>().unwrap_or_default(), channels, out)
    }
    Some(match format {
        SampleFormat::F32 => from::<f32>,
        SampleFormat::I16 => from::<i16>,
        SampleFormat::I32 => from::<i32>,
        SampleFormat::F64 => from::<f64>,
        SampleFormat::U16 => from::<u16>,
        SampleFormat::U8 => from::<u8>,
        SampleFormat::I8 => from::<i8>,
        _ => return None,
    })
}

/// The average of each frame's channels. A microphone with one live
/// channel of two comes out half as loud, which recognition does not mind.
fn downmix<T: SizedSample>(samples: &[T], channels: usize, out: &mut Vec<i16>)
where
    f32: FromSample<T>,
{
    out.clear();
    out.extend(samples.chunks_exact(channels.max(1)).map(|frame| {
        let sum: f32 = frame.iter().map(|&sample| f32::from_sample_(sample)).sum();
        i16::from_sample_(sum / frame.len() as f32)
    }));
}

/// From the device's rate to `SAMPLE_RATE`, the whole recording at once.
fn resample(samples: &[i16], rate: u32) -> Result<Vec<i16>, Error> {
    if rate == SAMPLE_RATE {
        return Ok(samples.to_vec());
    }
    let failed = |error: &dyn std::fmt::Display| Error::Convert(format!("resampling: {error}"));
    let mut resampler = Fft::<f32>::new(rate as usize, SAMPLE_RATE as usize, 1024, 1, FixedSync::Input)
        .map_err(|error| failed(&error))?;
    let input: Vec<f32> = samples.iter().map(|&sample| f32::from_sample_(sample)).collect();
    let adapter = InterleavedSlice::new(&input, 1, input.len()).map_err(|error| failed(&error))?;
    let output = resampler.process_all(&adapter, input.len(), None).map_err(|error| failed(&error))?;
    Ok((0..output.frames()).map(|frame| i16::from_sample_(output.read_sample(0, frame).unwrap_or(0.0))).collect())
}

#[cfg(test)]
#[allow(
    clippy::float_cmp,
    reason = "each value compared is exact by construction (a table, a file, a literal, an exact division): equality is the claim"
)]
mod tests {
    use std::{sync::mpsc, thread};

    use super::*;

    fn tone(rate: u32, seconds: f32) -> Vec<i16> {
        let count = (rate as f32 * seconds) as usize;
        (0..count).map(|i| ((i as f32 / rate as f32 * 440.0 * std::f32::consts::TAU).sin() * 16000.0) as i16).collect()
    }

    #[test]
    fn stop_takes_what_was_heard_at_sixteen_kilohertz() {
        let (recorder, feed) = Recorder::fed(SAMPLE_RATE, || {});
        feed.push(&[1, -2, 3]);
        assert_eq!(recorder.stop().unwrap(), [1i16, -2, 3].iter().flat_map(|s| s.to_le_bytes()).collect::<Vec<_>>());
    }

    #[test]
    fn a_device_at_its_own_rate_is_brought_to_sixteen_kilohertz() {
        for rate in [48_000, 44_100, 24_000] {
            let (recorder, feed) = Recorder::fed(rate, || {});
            let input = tone(rate, 1.0);
            feed.push(&input);
            let bytes = recorder.stop().unwrap();
            let seconds = bytes.len() as f32 / 2.0 / SAMPLE_RATE as f32;
            assert!((seconds - 1.0).abs() < 0.01, "{rate}: {seconds} s");
            // The tone survives: its loudness stays where it was.
            let samples: Vec<i16> = bytes.chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]])).collect();
            let middle = &samples[2000..14000];
            assert!((rms(middle) - rms(&input)).abs() < 0.02, "{rate}: {} vs {}", rms(middle), rms(&input));
        }
    }

    #[test]
    fn frames_of_any_format_become_mono() {
        let mut out = Vec::new();
        let stereo = [0.5f32, -0.5, 1.0, 1.0];
        downmix(&stereo, 2, &mut out);
        assert_eq!(out, [0, i16::MAX]);
        let samples = [i16::MIN, i16::MIN, 100, 300];
        downmix(&samples, 2, &mut out);
        assert_eq!(out, [i16::MIN, 200]);
        assert!(converter(SampleFormat::U24).is_none(), "one we do not expect is refused at open");
    }

    #[test]
    fn a_microphone_lost_with_nothing_heard_says_why() {
        let (sender, receiver) = mpsc::channel();
        let (recorder, feed) = Recorder::fed(SAMPLE_RATE, move || {
            let _ = sender.send(());
        });
        thread::spawn(move || feed.lose("device gone".into()));
        receiver.recv_timeout(Duration::from_secs(2)).expect("the end is heard of before any stop");
        assert_eq!(recorder.stop(), Err(Error::MicrophoneLost("device gone".into())));
    }

    #[test]
    fn what_was_heard_before_the_loss_is_kept() {
        let (recorder, feed) = Recorder::fed(SAMPLE_RATE, || {});
        feed.push(&[5, 6]);
        feed.lose("device gone".into());
        assert_eq!(recorder.stop().unwrap().len(), 4);
    }

    /// An end the owner caused is not news to the owner.
    #[test]
    fn a_stop_or_an_abort_is_not_reported_as_the_microphone_leaving() {
        for abort in [false, true] {
            let (sender, receiver) = mpsc::channel();
            let (recorder, feed) = Recorder::fed(SAMPLE_RATE, move || {
                let _ = sender.send(());
            });
            if abort {
                recorder.abort();
            } else {
                recorder.stop().unwrap();
            }
            feed.lose("the stream closing".into());
            assert!(receiver.try_recv().is_err(), "abort: {abort}");
        }
    }

    #[test]
    fn nothing_but_zeros_is_a_muted_or_forbidden_microphone() {
        let (recorder, feed) = Recorder::fed(SAMPLE_RATE, || {});
        feed.push(&vec![0; SAMPLE_RATE as usize]);
        assert_eq!(recorder.stop(), Err(Error::Silence));
        // A blink of zeros is a press and a second press, not a verdict.
        let (recorder, feed) = Recorder::fed(SAMPLE_RATE, || {});
        feed.push(&[0; 1600]);
        assert_eq!(recorder.stop().unwrap().len(), 3200);
    }

    #[test]
    fn the_level_follows_what_the_microphone_gives() {
        assert_eq!(rms(&[]), 0.0);
        // Full scale either way is 1.0; a square wave's RMS is its amplitude.
        assert!((rms(&[i16::MIN; 400]) - 1.0).abs() < 1e-3);

        let (recorder, feed) = Recorder::fed(SAMPLE_RATE, || {});
        let level = recorder.level();
        feed.push(&[i16::MAX, i16::MIN].repeat(400));
        assert!(level.get() > 0.9, "level {}", level.get());
        recorder.abort();
        assert_eq!(level.get(), 0.0, "a closed microphone reads as silence");
    }

    #[test]
    fn too_much_audio_is_refused_not_truncated() {
        let (recorder, feed) = Recorder::fed(48_000, || {});
        let second = vec![1i16; 48_000];
        for _ in 0..(MAX_AUDIO_BYTES / 32_000 + 1) {
            feed.push(&second);
        }
        assert_eq!(recorder.stop(), Err(Error::TooLong));
    }
}

/// The machine's own microphone, for a person at it: `cargo test -p
/// molf-voice --features microphone -- --ignored --nocapture`. Says which
/// host and format cpal picked, how long the open took, and what a second
/// of the room sounds like.
#[cfg(test)]
#[test]
#[ignore = "needs a microphone"]
fn the_default_microphone_records() {
    let started = Instant::now();
    let recorder = Recorder::open(|| {}).expect("the microphone opens");
    let opened = started.elapsed();
    let level = recorder.level();
    let mut loudest = 0.0f32;
    while started.elapsed() < opened + Duration::from_secs(1) {
        loudest = loudest.max(level.get());
        std::thread::sleep(Duration::from_millis(10));
    }
    let result = recorder.stop();
    let seconds = result.as_ref().map_or(0.0, |bytes| bytes.len() as f32 / 2.0 / SAMPLE_RATE as f32);
    println!("open {opened:?}, loudest {loudest:.4}, {seconds:.2} s at 16 kHz, {:?}", result.as_ref().err());
    assert!(result.is_ok() || result == Err(Error::Silence), "{result:?}");
}
