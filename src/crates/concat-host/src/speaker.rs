// SPDX-License-Identifier: AGPL-3.0-or-later
//! A take played back: a few seconds of one voice, on the speakers the
//! system calls its default, beside whatever the timeline is doing.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

/// A sound on its way out. Dropping it stops it.
pub struct Speaker {
    stop: Arc<AtomicBool>,
    over: Arc<AtomicBool>,
}

impl Speaker {
    /// Plays `samples`, mono, at `rate` a second.
    pub fn play(samples: Vec<f32>, rate: u32) -> Speaker {
        let speaker = Speaker {
            stop: Arc::new(AtomicBool::new(false)),
            over: Arc::new(AtomicBool::new(false)),
        };
        let stop = Arc::clone(&speaker.stop);
        let over = Arc::clone(&speaker.over);
        let started = std::thread::Builder::new()
            .name("prompter-speaker".into())
            .spawn(move || {
                if let Err(error) = run(&Arc::new(samples), rate, &stop) {
                    log::warn!("prompter: a take could not be played: {error}");
                }
                over.store(true, Ordering::Relaxed);
            });
        if started.is_err() {
            speaker.over.store(true, Ordering::Relaxed);
        }
        speaker
    }

    /// It has been heard to its end, or could not be.
    pub fn over(&self) -> bool {
        self.over.load(Ordering::Relaxed)
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn run(samples: &Arc<Vec<f32>>, rate: u32, stop: &AtomicBool) -> Result<(), String> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .map(|default| crate::record::todays_device(&host, default))
        .ok_or("no audio output device")?;
    let supported = device
        .default_output_config()
        .map_err(|error| error.to_string())?;
    let config: cpal::StreamConfig = supported.config();
    let at = Arc::new(AtomicUsize::new(0));
    let step = f64::from(rate) / f64::from(config.sample_rate);
    let length = (samples.len() as f64 / step) as usize;
    let stream = match supported.sample_format() {
        cpal::SampleFormat::F32 => out::<f32>(&device, &config, samples, step, &at),
        cpal::SampleFormat::I16 => out::<i16>(&device, &config, samples, step, &at),
        cpal::SampleFormat::I32 => out::<i32>(&device, &config, samples, step, &at),
        cpal::SampleFormat::U16 => out::<u16>(&device, &config, samples, step, &at),
        other => Err(format!("the speakers want {other:?} samples")),
    }?;
    stream.play().map_err(|error| error.to_string())?;
    // A device that stops asking is not waited for forever.
    let longest = Duration::from_secs_f64(samples.len() as f64 / f64::from(rate.max(1)) + 2.0);
    let begun = std::time::Instant::now();
    while !stop.load(Ordering::Relaxed)
        && at.load(Ordering::Relaxed) < length
        && begun.elapsed() < longest
    {
        std::thread::sleep(Duration::from_millis(15));
    }
    if !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(120));
    }
    Ok(())
}

fn out<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    samples: &Arc<Vec<f32>>,
    step: f64,
    at: &Arc<AtomicUsize>,
) -> Result<cpal::Stream, String>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    use cpal::traits::DeviceTrait;

    let channels = usize::from(config.channels.max(1));
    let samples = Arc::clone(samples);
    let at = Arc::clone(at);
    device
        .build_output_stream(
            *config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                let mut place = at.load(Ordering::Relaxed);
                for frame in data.chunks_mut(channels) {
                    let from = place as f64 * step;
                    let whole = from as usize;
                    let part = (from - whole as f64) as f32;
                    let a = samples.get(whole).copied().unwrap_or(0.0);
                    let b = samples.get(whole + 1).copied().unwrap_or(0.0);
                    frame.fill(T::from_sample(a + (b - a) * part));
                    place += 1;
                }
                at.store(place, Ordering::Relaxed);
            },
            |error| log::debug!("prompter: speakers: {error}"),
            None,
        )
        .map_err(|error| error.to_string())
}
