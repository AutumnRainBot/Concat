// SPDX-License-Identifier: AGPL-3.0-or-later
//! The ear: when the reader speaks, whispers included, and when the
//! sentence is over.
//!
//! The microphone is heard ten milliseconds at a time, in the band a voice
//! is in, against the noise of the room, which is learnt as it goes. What
//! stands out is gathered into pieces; one is kept once it repeats as a
//! voice does, has two syllables, or is as loud as this reader usually is,
//! so a breath is not one; air blown on a headset's microphone is as loud
//! as a voice, but all of it is under one. At each silence the pieces are laid against the
//! sentence's own runs of words: if they fit its end the wait is short, if
//! they fit a comma or a pause of its middle it is long, and if the reader
//! stumbled and began again the pieces before that are let go.

use std::collections::VecDeque;

/// Ten milliseconds of sound.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    /// Its first sample, counted from when the ear opened.
    pub at: u64,
    /// How loud, in decibels.
    pub db: f64,
    /// It repeats as a voice does.
    pub voiced: bool,
    /// How much louder it is under a voice than in one, in decibels.
    pub rumble: f64,
}

/// A piece of speech.
#[derive(Clone, Copy, Debug)]
pub struct Piece {
    /// First and last frames, as samples.
    pub from: u64,
    /// The last frame that belonged to it.
    pub to: u64,
    /// Where its last word has faded, in the breath that follows it.
    faded: u64,
    /// Frames heard in it.
    pub frames: u32,
    /// Bumps of loudness: syllables, near enough.
    pub bumps: u32,
    voiced: u32,
    first_voiced: u64,
    /// The loudest it was.
    pub loud: f64,
    kept: bool,
    low: f64,
    crest: f64,
    rising: bool,
    last_bump: i64,
}

/// What has been heard of the sentence on the screen.
#[derive(Clone, Debug)]
pub struct Heard {
    /// The pieces kept.
    pub pieces: Vec<Piece>,
    current: Option<Piece>,
    current_kept: bool,
    level: f64,
    smooth: Option<f64>,
    /// How far into the closing silence, `0..=1`.
    pub closing: f64,
    /// The silence so far, in seconds.
    pub silence: f64,
    /// The last air blown on the microphone.
    breath: u64,
    seen: u32,
    /// The piece the last whole reading starts at.
    pub start: usize,
    /// How long a silence ends the sentence here.
    pub wait: f64,
}

impl Heard {
    fn new() -> Heard {
        Heard {
            pieces: Vec::new(),
            current: None,
            current_kept: false,
            level: -199.0,
            smooth: None,
            closing: 0.0,
            silence: 0.0,
            breath: 0,
            seen: 0,
            start: 0,
            wait: 1e9,
        }
    }
}

/// What the ear is listening for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Listening {
    /// Nothing: paused, or playing a take back.
    Not,
    /// Anything, to say whether the microphone hears.
    Test,
    /// The sentence on the screen.
    Sentence,
}

/// What of the sentence the ear needs to know.
#[derive(Clone, Debug, Default)]
pub struct Expected {
    /// Its syllables.
    pub syllables: f64,
    /// Its runs of words; see `script::Layout`.
    pub groups: Vec<(f64, u8)>,
    /// Read slowly.
    pub slow: bool,
    /// It has a pause marked in it.
    pub paused: bool,
}

/// A sentence as it was said, cut out of the sound.
#[derive(Clone, Debug)]
pub struct Said {
    /// The sound, a little silence at both ends.
    pub samples: Vec<f32>,
    /// Seconds from the first word to the last.
    pub seconds: f64,
}

/// Air blown on the microphone is this much louder below 200 hertz than
/// above 400; a voice is not, on the same microphone. In decibels.
const RUMBLE: f64 = 18.0;
/// What is this far below the loudest of a sentence is not of it: a chair,
/// the breath taken before it. In decibels.
const FAINT: f64 = 24.0;
/// The silence kept before the first word of a take, in seconds.
pub const LEAD: f64 = 0.2;
/// And after the last.
pub const TAIL: f64 = 0.32;

/// The ear.
pub struct Ear {
    rate: f64,
    high: [f64; 5],
    low: [f64; 5],
    dark: [f64; 5],
    memory: [f64; 8],
    /// What is under a voice, and what is in one: twice each, to be steep.
    under: [Filter; 2],
    above: [Filter; 2],
    under_power: f64,
    above_power: f64,
    /// The rumble of the last three frames.
    rumbles: [f64; 3],
    skip: u32,
    skipped: u32,
    ring: [f32; 512],
    rung: usize,
    power: f64,
    counted: usize,
    /// Samples heard since it opened.
    pub heard: u64,
    blocks: VecDeque<(u64, Vec<f32>)>,
    trail: VecDeque<f64>,
    /// The noise of the room.
    pub floor: Option<f64>,
    ticks: u32,
    margin: f64,
    /// Nothing before this sample counts: a key was pressed.
    deaf_until: u64,
    /// The sentence so far.
    pub now: Heard,
    /// How loud this reader usually is.
    pub usual: Option<f64>,
    pace: [Option<f64>; 2],
    paces: [Vec<f64>; 2],
    /// The loudest thing the test heard.
    pub tested: Option<f64>,
}

/// The value a fraction `at` of the way up `values`.
fn percentile(values: impl Iterator<Item = f64>, at: f64) -> f64 {
    let mut sorted: Vec<f64> = values.collect();
    sorted.sort_by(f64::total_cmp);
    let index = ((at * sorted.len() as f64).floor() as usize).min(sorted.len().saturating_sub(1));
    sorted.get(index).copied().unwrap_or(-199.0)
}

/// A filter and what it remembers.
#[derive(Clone, Copy, Debug)]
struct Filter {
    by: [f64; 5],
    held: [f64; 2],
}

impl Filter {
    fn new(cutoff: f64, rate: f64, high: bool) -> Filter {
        Filter {
            by: biquad(cutoff, rate, high),
            held: [0.0; 2],
        }
    }

    fn run(&mut self, x: f64) -> f64 {
        let [a, b, c, d, e] = self.by;
        let y = a * x + self.held[0];
        self.held[0] = b * x - d * y + self.held[1];
        self.held[1] = c * x - e * y;
        y
    }
}

fn biquad(cutoff: f64, rate: f64, high: bool) -> [f64; 5] {
    let w = 2.0 * std::f64::consts::PI * cutoff / rate;
    let c = w.cos();
    let l = w.sin() / 1.41421;
    let k = if high {
        (1.0 + c) / 2.0
    } else {
        (1.0 - c) / 2.0
    };
    let z = 1.0 + l;
    [
        k / z,
        if high { -2.0 } else { 2.0 } * k / z,
        k / z,
        -2.0 * c / z,
        (1.0 - l) / z,
    ]
}

impl Ear {
    /// An ear for a microphone of `rate` samples a second.
    pub fn new(rate: u32) -> Ear {
        let rate = f64::from(rate.max(8000));
        Ear {
            rate,
            high: biquad(150.0, rate, true),
            low: biquad(3600.0, rate, false),
            dark: biquad(1000.0, rate, false),
            memory: [0.0; 8],
            under: [Filter::new(200.0, rate, false); 2],
            above: [Filter::new(400.0, rate, true); 2],
            under_power: 0.0,
            above_power: 0.0,
            rumbles: [0.0; 3],
            skip: (rate / 4000.0).round() as u32,
            skipped: 0,
            ring: [0.0; 512],
            rung: 0,
            power: 0.0,
            counted: 0,
            heard: 0,
            blocks: VecDeque::new(),
            trail: VecDeque::new(),
            floor: None,
            ticks: 0,
            margin: 10.0,
            deaf_until: 0,
            now: Heard::new(),
            usual: None,
            pace: [None; 2],
            paces: [Vec::new(), Vec::new()],
            tested: None,
        }
    }

    /// Samples a second.
    pub fn rate(&self) -> f64 {
        self.rate
    }

    /// A key was pressed: what is heard of it is not the reader.
    pub fn deafen(&mut self) {
        self.deaf_until = self.heard + (0.3 * self.rate) as u64;
    }

    /// Forgets the sentence so far, for the next one or another try.
    pub fn fresh(&mut self) {
        self.now = Heard::new();
        self.keep((0.7 * self.rate) as u64);
    }

    fn keep(&mut self, samples: u64) {
        while let Some((at, block)) = self.blocks.front()
            && at + (block.len() as u64) + samples < self.heard
        {
            self.blocks.pop_front();
        }
    }

    /// Takes in what the microphone heard, and hands it back as frames.
    pub fn hear(&mut self, block: &[f32], listening: Listening) -> Vec<Frame> {
        let first = self.heard;
        self.heard += block.len() as u64;
        self.blocks.push_back((first, block.to_vec()));
        if self.now.pieces.is_empty() || listening != Listening::Sentence {
            self.keep((2.5 * self.rate) as u64);
        }
        let size = (self.rate / 100.0).round() as usize;
        let mut frames = Vec::new();
        let (a, b, c) = (self.high, self.low, self.dark);
        for (at, sample) in block.iter().enumerate() {
            let x = f64::from(*sample);
            let h = &mut self.memory;
            let y = a[0] * x + a[1] * h[0] + a[2] * h[1] - a[3] * h[2] - a[4] * h[3];
            let z = b[0] * y + b[1] * h[2] + b[2] * h[3] - b[3] * h[4] - b[4] * h[5];
            let g = c[0] * z + c[1] * h[4] + c[2] * h[5] - c[3] * h[6] - c[4] * h[7];
            h[1] = h[0];
            h[0] = x;
            h[3] = h[2];
            h[2] = y;
            h[5] = h[4];
            h[4] = z;
            h[7] = h[6];
            h[6] = g;
            self.power += z * z;
            let [one, two] = &mut self.under;
            self.under_power += two.run(one.run(x)).powi(2);
            let [one, two] = &mut self.above;
            self.above_power += two.run(one.run(x)).powi(2);
            self.skipped += 1;
            if self.skipped >= self.skip {
                self.skipped = 0;
                self.ring[self.rung & 511] = g as f32;
                self.rung += 1;
            }
            self.counted += 1;
            if self.counted == size {
                let loud = |power: f64| 10.0 * (power / size as f64 + 1e-13).log10();
                frames.push(Frame {
                    at: (first + at as u64 + 1).saturating_sub(size as u64),
                    db: loud(self.power),
                    voiced: self.repeats(),
                    rumble: loud(self.under_power) - loud(self.above_power),
                });
                self.power = 0.0;
                self.under_power = 0.0;
                self.above_power = 0.0;
                self.counted = 0;
            }
        }
        frames
    }

    /// A voice repeats 70 to 400 times a second; a breath does not.
    fn repeats(&self) -> bool {
        const SPAN: usize = 160;
        if self.rung < SPAN + 60 {
            return false;
        }
        let at = |back: usize| f64::from(self.ring[(self.rung - back) & 511]);
        let own: f64 = (1..=SPAN).map(|i| at(i) * at(i)).sum::<f64>() + 1e-15;
        (10..58).any(|lag| {
            let mut both = 0.0;
            let mut other = 1e-15;
            for i in 1..=SPAN {
                let y = at(i + lag);
                both += at(i) * y;
                other += y * y;
            }
            both > 0.62 * (own * other).sqrt()
        })
    }

    fn usually(&self) -> f64 {
        if !self.now.pieces.is_empty() {
            percentile(self.now.pieces.iter().map(|piece| piece.loud), 0.5)
        } else if let Some(usual) = self.usual {
            usual - 4.0
        } else {
            self.floor.unwrap_or(-90.0) + 26.0
        }
    }

    /// Weighs one frame. True when the sentence has just ended.
    pub fn weigh(&mut self, frame: Frame, listening: Listening, expected: &Expected) -> bool {
        let Frame {
            at,
            db,
            voiced,
            rumble,
        } = frame;
        self.rumbles = [self.rumbles[1], self.rumbles[2], rumble];
        let air = self.rumbles.iter().sum::<f64>() / 3.0 > RUMBLE;
        self.trail.push_back(db);
        if self.trail.len() > 600 {
            self.trail.pop_front();
        }
        if self.floor.is_none() {
            if self.trail.len() < 25 {
                return false;
            }
            self.floor = Some(percentile(self.trail.iter().copied(), 0.2));
        }
        let mut floor = self.floor.unwrap_or(-90.0);
        // The noise of the room.
        self.ticks += 1;
        if self.ticks % 20 == 0 {
            let lately = self.trail.len().saturating_sub(300);
            let recent = || self.trail.iter().skip(lately).copied();
            let lowest = percentile(recent(), 0.12);
            let free = self.now.pieces.is_empty() && self.now.current.is_none();
            if lowest < floor {
                floor = lowest;
            } else if free {
                floor += f64::min(0.4, (percentile(recent(), 0.2) - floor) * 0.2);
            } else if self.trail.len() >= 600
                && percentile(self.trail.iter().copied(), 0.1) > floor + 12.0
            {
                floor += 0.5;
            }
            floor = floor.max(-102.0);
            if free && self.trail.len() - lately >= 250 {
                self.margin =
                    f64::min(self.margin + 0.02, percentile(recent(), 0.96) - floor + 3.5)
                        .clamp(5.5, 10.0);
            }
            self.floor = Some(floor);
        }
        if listening == Listening::Not {
            return false;
        }
        let rate = self.rate;
        let over = (floor + self.margin).max(-92.0).max(self.now.level - 26.0);
        let heard = db > over && at >= self.deaf_until;
        let loud = heard && !air;
        if heard && air {
            self.now.breath = at;
        }
        self.now.level -= 0.02;
        let smooth = self
            .now
            .smooth
            .map_or(db, |smooth| smooth + 0.34 * (db - smooth));
        self.now.smooth = Some(smooth);
        if loud {
            let mut piece = match self.now.current.take() {
                Some(piece) if at as f64 - piece.to as f64 <= 0.26 * rate => piece,
                _ => {
                    self.now.current_kept = false;
                    Piece {
                        from: at,
                        to: at,
                        faded: at,
                        frames: 0,
                        bumps: 0,
                        voiced: 0,
                        first_voiced: at,
                        loud: -199.0,
                        kept: false,
                        low: smooth,
                        crest: smooth,
                        rising: false,
                        last_bump: -1_000_000_000,
                    }
                }
            };
            piece.to = at;
            piece.faded = at;
            piece.frames += 1;
            piece.loud = piece.loud.max(smooth);
            if voiced {
                if piece.voiced == 0 {
                    piece.first_voiced = at;
                }
                piece.voiced += 1;
            }
            // A syllable is a bump of three decibels.
            piece.low = piece.low.min(smooth);
            if !piece.rising && (smooth > piece.low + 3.0 || piece.frames == 4) {
                piece.rising = true;
                piece.crest = smooth;
                if at as i64 - piece.last_bump > (rate * 0.085) as i64 {
                    piece.bumps += 1;
                    piece.last_bump = at as i64;
                }
            } else if piece.rising {
                piece.crest = piece.crest.max(smooth);
                if smooth < piece.crest - 3.0 {
                    piece.rising = false;
                    piece.low = smooth;
                }
            }
            if !piece.kept
                && (piece.voiced >= 4
                    || piece.bumps >= 2 && piece.frames >= 16
                    || piece.frames >= 7 && piece.loud >= self.usually() - 10.0)
            {
                piece.kept = true;
                if piece.voiced >= 4 {
                    piece.from = piece
                        .from
                        .max(piece.first_voiced.saturating_sub((0.25 * rate) as u64));
                }
                self.now.pieces.push(piece);
                self.now.current_kept = true;
                self.now.seen = 0;
            }
            self.now.current = Some(piece);
            if piece.kept {
                if self.now.current_kept
                    && let Some(last) = self.now.pieces.last_mut()
                {
                    *last = piece;
                }
                self.now.level = self.now.level.max(db);
                let faint = self.now.level - FAINT;
                let count = self.now.pieces.len();
                let mut index = 0;
                self.now.pieces.retain(|piece| {
                    index += 1;
                    index == count || piece.loud > faint
                });
                self.now.closing = 0.0;
                return false;
            }
        }
        let Some(last) = self.now.pieces.last_mut() else {
            return false;
        };
        // The end of a word can be all breath: it does not hold the next
        // sentence back, but it is kept in the take.
        if heard
            && at as f64 - last.faded as f64 <= 0.03 * rate
            && at - last.to <= (0.25 * rate) as u64
        {
            last.faded = at;
        }
        let last = *last;
        let since = (at as f64 - last.to as f64) / rate;
        if listening == Listening::Test {
            self.tested = Some(self.tested.unwrap_or(-199.0).max(last.loud));
            if last.bumps >= 2 {
                self.usual = Some(last.loud);
            }
            if since > 0.7 {
                self.fresh();
            }
            return false;
        }
        let still = (at as f64 - last.to.max(self.now.breath) as f64) / rate;
        self.silent(since, still, expected)
    }

    /// Seconds a syllable takes this reader.
    fn pace_of(&self, slow: bool) -> f64 {
        self.pace[usize::from(slow)].unwrap_or(if slow { 0.18 } else { 0.155 })
    }

    fn weight(piece: &Piece, pace: f64) -> f64 {
        0.5 * f64::from(piece.frames) / 100.0 / pace + 0.5 * f64::from(piece.bumps) / 0.92
    }

    /// How much of the sentence has been said, `1` being all of it.
    pub fn progress(&self, expected: &Expected) -> f64 {
        let pace = self.pace_of(expected.slow);
        self.now
            .pieces
            .iter()
            .map(|piece| Self::weight(piece, pace))
            .sum::<f64>()
            / expected.syllables.max(1.0)
    }

    /// Lays the pieces heard against the sentence's runs of words: how much
    /// better they fit its end than its middle, whether the middle they
    /// would fit is a marked pause, and the piece the last whole reading
    /// starts at.
    pub fn place(&self, expected: &Expected) -> (f64, bool, usize) {
        let pieces = &self.now.pieces;
        let groups = &expected.groups;
        let last = groups.len();
        let pace = self.pace_of(expected.slow);
        let weights: Vec<f64> = pieces
            .iter()
            .map(|piece| Self::weight(piece, pace))
            .collect();
        let (mut end, mut middle, mut pause, mut start) = (1e9f64, 1e9f64, false, 0);
        let mut said = 0.0;
        for from in 0..pieces.len() {
            if from > 0 {
                said += weights[from - 1];
                let gap = pieces[from].from as f64 - pieces[from - 1].to as f64;
                if gap < 0.35 * self.rate
                    || said < 0.16 * expected.syllables
                    || pieces.len() > 14 && from + 10 < pieces.len()
                {
                    continue;
                }
            }
            let run = &weights[from..];
            let count = run.len();
            let again = if from > 0 { 0.6 } else { 0.0 };
            for speed in [0.7f64, 0.84, 1.0, 1.2, 1.45] {
                let mut cost = vec![vec![1e9f64; last + 1]; count + 1];
                cost[0][0] = (speed.ln() / 0.22).powi(2) + again;
                for a in 1..=count {
                    for b in 1..=last {
                        let mut spoken = 0.0;
                        for i in (0..a).rev() {
                            spoken += run[i];
                            let mut written = 0.0;
                            let mut skipped = 0.0;
                            for j in (0..b).rev() {
                                written += groups[j].0;
                                if j < b - 1 {
                                    skipped += [0.1, 0.35, 1.6][usize::from(groups[j].1.min(2))];
                                }
                                if cost[i][j] > 1e8 {
                                    continue;
                                }
                                let fits = ((spoken + 0.45) / (speed * written + 0.45)).ln() / 0.3;
                                let total = cost[i][j]
                                    + fits * fits
                                    + skipped
                                    + 1.1 * (a - 1 - i) as f64
                                    + if b < last && groups[b - 1].1 == 0 {
                                        0.4
                                    } else {
                                        0.0
                                    };
                                if total < cost[a][b] {
                                    cost[a][b] = total;
                                }
                            }
                        }
                    }
                }
                if cost[count][last] < end {
                    end = cost[count][last];
                    start = from;
                }
                for b in 1..last {
                    if cost[count][b] < middle {
                        middle = cost[count][b];
                        pause = groups[b - 1].1 == 2;
                    }
                }
            }
        }
        (middle - end, pause, start)
    }

    /// A silence of `seconds` so far, and of `still` since the last breath
    /// blown on the microphone. True when it ends the sentence.
    fn silent(&mut self, seconds: f64, still: f64, expected: &Expected) -> bool {
        let frames: u32 = self.now.pieces.iter().map(|piece| piece.frames).sum();
        if self.now.seen != frames {
            self.now.seen = frames;
            let progress = self.progress(expected);
            let (better, pause, start) = self.place(expected);
            self.now.start = start;
            let groups = &expected.groups;
            let late_pause = groups.len() > 1 && groups[groups.len() - 2].1 == 2;
            let mut wait = if progress < 0.42 {
                1e9
            } else if late_pause {
                if better > 1.4 { 1.15 } else { 3.0 }
            } else if better > 0.3 {
                0.9
            } else if pause {
                3.3
            } else if better > -0.4 {
                1.6
            } else if better > -1.2 {
                2.3
            } else {
                3.2
            };
            // Stopped for good at two thirds of a sentence, nobody is: the
            // reader has lost the line, or their breath.
            if progress < 0.7 && better < -1.2 && wait < 7.0 {
                wait = 7.0;
            }
            // A pace not known yet can be a slower one than it seems.
            let known = self.paces[usize::from(expected.slow)].len() >= 3;
            if !known && groups.len() > 1 && wait < 3.0 {
                wait = f64::min(wait * 1.4, 3.0);
            }
            let bumps: u32 = self.now.pieces.iter().map(|piece| piece.bumps).sum();
            if expected.syllables <= 6.0 && f64::from(bumps) < f64::min(2.0, expected.syllables) {
                wait = f64::max(wait, 1.8);
            }
            self.now.wait = wait;
        }
        let wait = self.now.wait;
        // Out of breath in the middle of a sentence, the reader has the
        // whole wait again; not for ever, a fan can blow as well.
        let seconds = if wait > 1.5 && seconds < wait + 2.5 {
            still
        } else {
            seconds
        };
        self.now.silence = seconds;
        self.now.closing = if seconds < 0.4 || wait > 9.0 {
            0.0
        } else {
            ((seconds - 0.4) / (wait - 0.4)).clamp(0.0, 1.0)
        };
        seconds >= wait
    }

    /// How the end of the sentence was told, for the log: how much of it
    /// was heard, in how many pieces, how much better that fits its end
    /// than its middle, and the silence it took.
    pub fn told(&self, expected: &Expected) -> String {
        let (better, _, start) = self.place(expected);
        let better = better.clamp(-9.9, 9.9);
        format!(
            "{:.0}% of it in {} pieces from {start} · fits {better:.1} · {:.1} s of silence of {:.1}",
            self.progress(expected) * 100.0,
            self.now.pieces.len(),
            self.now.silence,
            self.now.wait.min(99.0),
        )
    }

    /// Anything of the sentence has been heard.
    pub fn speaking(&self) -> bool {
        !self.now.pieces.is_empty()
    }

    fn sound(&self, from: i64, to: i64) -> Vec<f32> {
        let mut out = vec![0.0f32; usize::try_from(to - from).unwrap_or(0).max(1)];
        for (at, block) in &self.blocks {
            let at = *at as i64;
            let start = from.max(at);
            let end = to.min(at + block.len() as i64);
            if end > start {
                out[(start - from) as usize..(end - from) as usize]
                    .copy_from_slice(&block[(start - at) as usize..(end - at) as usize]);
            }
        }
        out
    }

    /// Cuts the sentence out of the sound, its hesitations shortened, and
    /// learns the reader's pace and loudness from it.
    pub fn cut(&mut self, expected: &Expected) -> Option<Said> {
        let pieces: Vec<Piece> = self.now.pieces.get(self.now.start..)?.to_vec();
        let first = pieces.first()?;
        let rate = self.rate;
        let longest = (if expected.paused { 1.1 } else { 0.65 }) * rate;
        let fade = (0.02 * rate) as usize;
        let mut spans: Vec<(i64, i64)> = Vec::new();
        let mut from = first.from as i64 - (LEAD * rate).round() as i64;
        for (at, piece) in pieces.iter().enumerate() {
            match pieces.get(at + 1) {
                Some(next) => {
                    if next.from as f64 - piece.to as f64 > longest {
                        spans.push((from, (piece.to as f64 + longest / 2.0).round() as i64));
                        from = (next.from as f64 - longest / 2.0).round() as i64;
                    }
                }
                None => spans.push((from, piece.faded as i64 + (TAIL * rate).round() as i64)),
            }
        }
        let total: i64 =
            spans.iter().map(|(a, b)| b - a).sum::<i64>() - (fade * (spans.len() - 1)) as i64;
        let total = usize::try_from(total).ok().filter(|total| *total > 0)?;
        let mut samples = vec![0.0f32; total];
        let mut at = 0usize;
        for (number, (from, to)) in spans.iter().enumerate() {
            let sound = self.sound(*from, *to);
            for (i, sample) in sound.iter().enumerate() {
                let Some(out) = samples.get_mut(at + i) else {
                    break;
                };
                let rise = if number > 0 && i < fade {
                    i as f32 / fade as f32
                } else {
                    1.0
                };
                let fall = if number + 1 < spans.len() && i + fade >= sound.len() {
                    (sound.len() - i) as f32 / fade as f32
                } else {
                    1.0
                };
                *out += sample * rise * fall;
            }
            at += sound.len().saturating_sub(fade);
        }
        let opening = (0.03 * rate).round() as usize;
        let ending = (0.16 * rate).round() as usize;
        for i in 0..opening.min(total) {
            samples[i] *= i as f32 / opening as f32;
        }
        for i in 0..ending.min(total) {
            samples[total - 1 - i] *= (i as f32 / ending as f32).powf(1.5);
        }
        let spoken = f64::from(pieces.iter().map(|piece| piece.frames).sum::<u32>()) / 100.0;
        let pace = spoken / expected.syllables.max(1.0);
        if expected.syllables >= 5.0 && pace > 0.06 && pace < 0.4 {
            let slow = usize::from(expected.slow);
            self.paces[slow].push(pace);
            if self.paces[slow].len() > 9 {
                self.paces[slow].remove(0);
            }
            let start = if expected.slow { 0.18 } else { 0.155 };
            let middle = percentile(self.paces[slow].iter().copied(), 0.5);
            let trust = f64::min(1.0, self.paces[slow].len() as f64 / 5.0);
            self.pace[slow] = Some(start + (middle - start) * trust);
        }
        let loud = percentile(pieces.iter().map(|piece| piece.loud), 0.5);
        self.usual = Some(match self.usual {
            Some(usual) => usual + 0.25 * (loud - usual),
            None => loud,
        });
        Some(Said {
            samples,
            seconds: total as f64 / rate - LEAD - TAIL,
        })
    }

    /// Settles where the last whole reading starts, before a cut asked for
    /// by hand.
    pub fn settle(&mut self, expected: &Expected) {
        self.now.start = self.place(expected).2;
    }
}
