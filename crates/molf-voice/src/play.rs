//! Playing a recording back: the settings window's microphone check, which
//! records a few seconds and lets the person hear them (C13). Through the
//! system's default output, in the output's own rate and format, the way
//! the recorder takes the input's.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use cpal::traits::{DeviceTrait as _, HostTrait as _, StreamTrait as _};

use crate::{Error, SAMPLE_RATE};

/// How long opening the output may take; cpal's default waits for ever.
const OPEN_TIMEOUT: Duration = Duration::from_secs(2);

/// Plays `pcm` — s16le mono at `SAMPLE_RATE`, what `Recorder::stop` gives —
/// and returns when it has been heard or `stop` is raised. Blocks: this
/// belongs on a thread of its own.
pub fn play(pcm: &[u8], stop: Arc<AtomicBool>) -> Result<(), Error> {
    let host = cpal::default_host();
    let device = host.default_output_device().ok_or_else(|| Error::MicrophoneOpen("no sound output".into()))?;
    let config = device.default_output_config().map_err(|error| Error::MicrophoneOpen(error.to_string()))?;
    let (rate, channels, format) = (config.sample_rate(), config.channels() as usize, config.sample_format());
    let samples: Vec<f32> =
        pcm.chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]]) as f32 / 32768.0).collect();
    // Linear: this is a person listening to their own voice once, not the
    // recording the service gets.
    let step = SAMPLE_RATE as f64 / rate as f64;
    let length = (samples.len() as f64 / step) as usize;
    let at = move |index: usize| {
        let position = index as f64 * step;
        let (i, t) = (position as usize, (position.fract()) as f32);
        let a = samples.get(i).copied().unwrap_or(0.0);
        let b = samples.get(i + 1).copied().unwrap_or(a);
        a + (b - a) * t
    };
    let next = Arc::new(AtomicUsize::new(0));
    let done = Arc::new(AtomicBool::new(false));
    let (written, finished) = (next.clone(), done.clone());
    let error = |error: cpal::Error| tracing::debug!(%error, "playback stream");
    let stream = match format {
        cpal::SampleFormat::F32 => device.build_output_stream::<f32, _, _>(
            config.config(),
            move |out, _| fill(out, channels, &written, length, &finished, &at),
            error,
            Some(OPEN_TIMEOUT),
        ),
        cpal::SampleFormat::I16 => device.build_output_stream::<i16, _, _>(
            config.config(),
            move |out, _| fill(out, channels, &written, length, &finished, |i| (at(i) * 32767.0) as i16),
            error,
            Some(OPEN_TIMEOUT),
        ),
        other => return Err(Error::MicrophoneOpen(format!("output sample format {other}"))),
    }
    .map_err(|error| Error::MicrophoneOpen(error.to_string()))?;
    stream.start().map_err(|error| Error::MicrophoneOpen(error.to_string()))?;
    while !done.load(Ordering::Acquire) && !stop.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(20));
    }
    // What the device still holds in its buffer.
    std::thread::sleep(Duration::from_millis(120));
    Ok(())
}

fn fill<T: Copy + Default>(
    out: &mut [T],
    channels: usize,
    next: &AtomicUsize,
    length: usize,
    done: &AtomicBool,
    sample: impl Fn(usize) -> T,
) {
    let mut index = next.load(Ordering::Relaxed);
    for frame in out.chunks_mut(channels.max(1)) {
        let value = if index < length { sample(index) } else { T::default() };
        frame.fill(value);
        index += 1;
    }
    next.store(index, Ordering::Relaxed);
    if index >= length {
        done.store(true, Ordering::Release);
    }
}
