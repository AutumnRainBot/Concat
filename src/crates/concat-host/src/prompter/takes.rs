// SPDX-License-Identifier: AGPL-3.0-or-later
//! The takes: one file for each sentence said, in the project's own audio
//! folder, so a script is read over as many days as it needs; and the voice
//! they make, laid end to end at one loudness.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::ear::LEAD;

/// A sentence said.
#[derive(Clone, Debug)]
pub struct Take {
    /// The sound, as loud as sixteen bits hold.
    pub pcm: Arc<Vec<i16>>,
    /// What it was multiplied by to get there.
    pub gain: f32,
    /// Samples a second.
    pub rate: u32,
    /// Seconds from the first word to the last.
    pub seconds: f64,
}

/// Every take of a project.
#[derive(Default)]
pub struct Shelf {
    folder: PathBuf,
    takes: HashMap<String, Take>,
    version: u64,
    level: Option<(u64, f32)>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Entry {
    file: String,
    gain: f32,
    seconds: f64,
}

/// The name of a take's file: the words it is of, as a number that stays.
fn file_of(key: &str) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in key.bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    }
    format!("phrase-{hash:016x}.wav")
}

/// A mono sixteen-bit WAV.
pub fn wav(rate: u32, pcm: &[i16]) -> Vec<u8> {
    let size = (pcm.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + pcm.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + size).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(2 * rate).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&size.to_le_bytes());
    for sample in pcm {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

/// Reads what [`wav`] wrote.
fn unwav(bytes: &[u8]) -> Option<(u32, Vec<i16>)> {
    if bytes.get(..4)? != b"RIFF" {
        return None;
    }
    let mut at = 12;
    let mut rate = 48_000;
    while at + 8 <= bytes.len() {
        let size = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().ok()?) as usize;
        let body = &bytes[at + 8..(at + 8 + size).min(bytes.len())];
        match &bytes[at..at + 4] {
            b"fmt " => rate = u32::from_le_bytes(body.get(4..8)?.try_into().ok()?),
            b"data" => {
                return Some((
                    rate,
                    body.as_chunks::<2>()
                        .0
                        .iter()
                        .map(|pair| i16::from_le_bytes(*pair))
                        .collect(),
                ));
            }
            _ => {}
        }
        at += 8 + size + (size & 1);
    }
    None
}

/// Writes `bytes` beside `path` first, so what is there is whole or not at
/// all.
pub fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let said = |error: std::io::Error| format!("{}: {error}", path.display());
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(said)?;
    }
    let half = path.with_extension("tmp");
    std::fs::write(&half, bytes).map_err(said)?;
    std::fs::rename(&half, path).map_err(said)
}

/// Loud parts rounded off rather than cut.
fn soften(x: f32) -> f32 {
    let loud = x.abs();
    if loud > 0.7 {
        x.signum() * (0.7 + 0.28 * ((loud - 0.7) / 0.28).tanh())
    } else {
        x
    }
}

impl Shelf {
    /// The takes kept in `folder`, or an empty shelf that will be kept
    /// there.
    pub fn open(folder: PathBuf) -> Shelf {
        let index: HashMap<String, Entry> = std::fs::read(folder.join("prises.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let takes = index
            .into_iter()
            .filter_map(|(key, entry)| {
                let bytes = std::fs::read(folder.join(&entry.file)).ok()?;
                let (rate, pcm) = unwav(&bytes)?;
                Some((
                    key,
                    Take {
                        pcm: Arc::new(pcm),
                        gain: entry.gain,
                        rate,
                        seconds: entry.seconds,
                    },
                ))
            })
            .collect();
        Shelf {
            folder,
            takes,
            version: 1,
            level: None,
        }
    }

    fn save(&self) -> Result<(), String> {
        let index: std::collections::BTreeMap<&str, Entry> = self
            .takes
            .iter()
            .map(|(key, take)| {
                (
                    key.as_str(),
                    Entry {
                        file: file_of(key),
                        gain: take.gain,
                        seconds: take.seconds,
                    },
                )
            })
            .collect();
        let bytes = serde_json::to_vec_pretty(&index).map_err(|error| error.to_string())?;
        write(&self.folder.join("prises.json"), &bytes)
    }

    /// Whether a sentence has been said.
    pub fn has(&self, key: &str) -> bool {
        self.takes.contains_key(key)
    }

    /// A sentence's take.
    pub fn get(&self, key: &str) -> Option<&Take> {
        self.takes.get(key)
    }

    /// Keeps a take, in place of the one before it.
    pub fn put(
        &mut self,
        key: &str,
        samples: &[f32],
        seconds: f64,
        rate: u32,
    ) -> Result<(), String> {
        let peak = samples.iter().fold(1e-6f32, |peak, x| peak.max(x.abs()));
        let gain = (0.95 / peak).min(64.0);
        let pcm: Vec<i16> = samples
            .iter()
            .map(|x| (x * gain * 32_767.0).round() as i16)
            .collect();
        let bytes = wav(rate, &pcm);
        self.takes.insert(
            key.to_owned(),
            Take {
                pcm: Arc::new(pcm),
                gain,
                rate,
                seconds,
            },
        );
        self.version += 1;
        write(&self.folder.join(file_of(key)), &bytes)?;
        self.save()
    }

    /// Lets every take go: their files stay, out of the index, until each
    /// sentence is said again.
    pub fn clear(&mut self) -> Result<(), String> {
        self.takes.clear();
        self.version += 1;
        self.save()
    }

    /// What every take is multiplied by to be heard at one loudness, read
    /// from the parts where there is a voice.
    pub fn loudness(&mut self) -> f32 {
        if let Some((version, level)) = self.level
            && version == self.version
        {
            return level;
        }
        let mut powers = Vec::new();
        for take in self.takes.values() {
            let span = ((0.05 * f64::from(take.rate)).round() as usize).max(1);
            let mut at = 0;
            while at + span < take.pcm.len() {
                let sum: f64 = take.pcm[at..at + span]
                    .iter()
                    .map(|x| (f64::from(*x) / f64::from(take.gain) / 32_767.0).powi(2))
                    .sum();
                powers.push((sum / span as f64).sqrt());
                at += span * 3;
            }
        }
        powers.sort_by(f64::total_cmp);
        let loud = powers
            .get((powers.len() as f64 * 0.88) as usize)
            .copied()
            .unwrap_or(0.01);
        let level = (0.125 / loud.max(1e-5)).clamp(1.0, 90.0) as f32;
        self.level = Some((self.version, level));
        level
    }

    /// One take as it is heard in the voice: its samples and their rate.
    pub fn listen(&mut self, key: &str) -> Option<(Vec<f32>, u32)> {
        let level = self.loudness();
        let take = self.takes.get(key)?;
        let by = level / take.gain / 32_767.0;
        Some((
            take.pcm
                .iter()
                .map(|x| soften(f32::from(*x) * by))
                .collect(),
            take.rate,
        ))
    }

    /// The voice: each take with its first word at the second beside it.
    pub fn mix(&mut self, places: &[(&str, f64)]) -> Option<(u32, Vec<i16>)> {
        let level = self.loudness();
        let takes: Vec<(&Take, f64)> = places
            .iter()
            .filter_map(|(key, at)| Some((self.takes.get(*key)?, *at)))
            .collect();
        let rate = takes.first()?.0.rate;
        let sr = f64::from(rate);
        let length = takes
            .iter()
            .map(|(take, at)| at - LEAD + take.pcm.len() as f64 / f64::from(take.rate))
            .fold(0.0, f64::max)
            + 0.2;
        let mut voice = vec![0.0f32; (length * sr).ceil().max(1.0) as usize];
        for (take, at) in takes {
            let first = ((at - LEAD) * sr).round() as i64;
            let by = level / take.gain / 32_767.0;
            let step = f64::from(take.rate) / sr;
            let count = (take.pcm.len() as f64 / step) as usize;
            for i in 0..count {
                let place = first + i as i64;
                let Some(out) = usize::try_from(place).ok().and_then(|at| voice.get_mut(at)) else {
                    continue;
                };
                let from = i as f64 * step;
                let whole = from as usize;
                let part = (from - whole as f64) as f32;
                let a = f32::from(take.pcm[whole]);
                let b = f32::from(*take.pcm.get(whole + 1).unwrap_or(&0));
                *out += (a + (b - a) * part) * by;
            }
        }
        Some((
            rate,
            voice
                .into_iter()
                .map(|x| (soften(x) * 32_767.0).round() as i16)
                .collect(),
        ))
    }
}
