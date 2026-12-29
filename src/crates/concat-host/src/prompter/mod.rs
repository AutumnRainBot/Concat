// SPDX-License-Identifier: AGPL-3.0-or-later
//! The prompter: a script read aloud one whole sentence at a time, at the
//! reader's own pace.
//!
//! Nothing scrolls and nothing hurries. The sentence stays until it has
//! been said; when the reader falls silent it is kept, and the next one
//! comes. A stumble is mended by saying the sentence again from its start.
//! What was said is one file a sentence in the project's audio folder, so a
//! script can be read over several days, and at the end the voice is laid
//! on the timeline with the pictures fitted to it.
//!
//! This is the whole of it but the window: [`script`] reads the text,
//! [`ear`] hears the reader, [`takes`] keeps what was said, [`fit`] and
//! [`blocks`] move the pictures. The window shows [`View`] and [`Live`] and passes keys on.

pub mod blocks;
pub mod ear;
pub mod fit;
pub mod script;
pub mod takes;
mod widths;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ear::{Ear, Expected, Listening};
use script::{Card, Layout, Plan, Script, Sentence};
use takes::Shelf;

/// The script's file, in the project's folder.
pub const SCRIPT: &str = "prompteur.txt";
/// The plan's: where the cut expects each sentence.
pub const PLAN: &str = "prompteur.json";

/// What the prompter is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Said how it works, and trying the microphone.
    Welcome,
    /// Listening for the sentence on the screen.
    Listening,
    /// Held.
    Paused,
    /// Playing a take back.
    Playing,
    /// Everything has been said.
    Done,
    /// The microphone went away.
    Lost,
}

/// How the line under the sentence reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mood {
    /// Waiting.
    #[default]
    Idle,
    /// Hearing the reader.
    Voice,
    /// The sentence is closing.
    Closing,
    /// Nothing is recorded now.
    Still,
}

/// What changes thirty times a second.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Live {
    /// What is going on, in words.
    pub words: String,
    /// And how it is shown.
    pub mood: Mood,
    /// How far into the closing silence, `0..=1`.
    pub closing: f32,
    /// What the microphone test says, and whether it is good news. Empty
    /// until something was heard.
    pub test: String,
    /// The test heard the reader well.
    pub test_good: bool,
}

/// A sentence in the list of them all.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// Its place among the sentences.
    pub index: usize,
    /// The title of the part it opens, when it opens one.
    pub part: String,
    /// What is said.
    pub text: String,
    /// It has been said.
    pub said: bool,
}

/// What the end of the script leaves behind.
pub enum Finished {
    /// The project's file has the voice, and its pictures follow it: it has
    /// to be opened again.
    Fitted,
    /// One file for each part, with its title, in the order of the script.
    Parts(Vec<(String, PathBuf)>),
}

#[derive(serde::Serialize, serde::Deserialize, Default)]
struct PlanFile {
    #[serde(default)]
    nom: String,
    #[serde(default)]
    plan: Plan,
}

/// The prompter.
pub struct Prompter {
    folder: PathBuf,
    source: String,
    name: String,
    plan: Plan,
    /// The script as cards.
    pub script: Script,
    /// What has been said.
    pub shelf: Shelf,
    ear: Ear,
    /// What it is doing.
    pub state: State,
    /// The card on the screen.
    pub here: usize,
    back: Option<usize>,
    last: Option<String>,
    stage: (f64, f64),
    /// The sentence on the screen, laid out.
    pub layout: Layout,
    expected: Expected,
    /// Moves on with anything the card shows.
    pub version: u64,
    alive: Option<Instant>,
    since: Instant,
    /// What went wrong with a file.
    pub trouble: Option<String>,
}

impl Prompter {
    /// The script a project carries, as typed.
    pub fn text_of(folder: &Path) -> String {
        std::fs::read_to_string(folder.join(SCRIPT))
            .map(|text| text.trim_start_matches('\u{feff}').replace("\r\n", "\n"))
            .unwrap_or_default()
    }

    /// Keeps the script with the project.
    pub fn keep_text(folder: &Path, text: &str) -> Result<(), String> {
        takes::write(&folder.join(SCRIPT), text.as_bytes())
    }

    /// The prompter for the script of the project in `folder`, listening to
    /// a microphone of `rate` samples a second. None when there is nothing
    /// to read.
    pub fn open(folder: &Path, rate: u32) -> Option<Prompter> {
        let source = Self::text_of(folder);
        let file: PlanFile = std::fs::read(folder.join(PLAN))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let script = Script::read(&source, &file.plan);
        if script.sentences == 0 {
            return None;
        }
        let mut prompter = Prompter {
            shelf: Shelf::open(folder.join("audio").join("prompteur")),
            folder: folder.to_owned(),
            source,
            name: file.nom,
            plan: file.plan,
            script,
            ear: Ear::new(rate),
            state: State::Welcome,
            here: 0,
            back: None,
            last: None,
            stage: (1200.0, 420.0),
            layout: Layout::default(),
            expected: Expected::default(),
            version: 1,
            alive: None,
            since: Instant::now(),
            trouble: None,
        };
        prompter.here = prompter.first_unsaid();
        if prompter.end() {
            prompter.here = prompter.script.cards.len().saturating_sub(1);
        }
        prompter.lay();
        Some(prompter)
    }

    /// With nothing left to say, this is the end of it. Whether it is.
    pub fn end(&mut self) -> bool {
        let over = self.said() == self.script.sentences;
        if over {
            self.ear.fresh();
            self.state = State::Done;
            self.version += 1;
        }
        over
    }

    /// Another microphone: its rate is its own.
    pub fn listen_at(&mut self, rate: u32) {
        self.ear = Ear::new(rate);
        self.alive = None;
        self.since = Instant::now();
        if self.state == State::Lost {
            self.state = State::Listening;
        }
        self.version += 1;
    }

    /// The microphone went away.
    pub fn lose(&mut self) {
        self.ear.fresh();
        self.state = State::Lost;
        self.version += 1;
    }

    /// The card to begin on: the first sentence not said yet, or the title
    /// before it.
    fn first_unsaid(&self) -> usize {
        let first = self
            .script
            .cards
            .iter()
            .position(|card| matches!(card, Card::Sentence(s) if !self.shelf.has(&s.key)))
            .unwrap_or(0);
        if first > 0 && matches!(self.script.cards[first - 1], Card::Part(_)) {
            first - 1
        } else {
            first
        }
    }

    /// The sentence on the screen.
    pub fn sentence(&self) -> Option<&Sentence> {
        self.script.sentence(self.here)
    }

    /// How many sentences have been said.
    pub fn said(&self) -> usize {
        self.script
            .iter()
            .filter(|sentence| self.shelf.has(&sentence.key))
            .count()
    }

    /// The room the sentence has, in pixels.
    pub fn stage(&mut self, width: f64, height: f64) {
        if (self.stage.0 - width).abs() < 1.0 && (self.stage.1 - height).abs() < 1.0 {
            return;
        }
        self.stage = (width.max(200.0), height.max(80.0));
        self.lay();
        self.version += 1;
    }

    /// The size letters have when there is room for them.
    pub fn size(&self) -> f64 {
        (self.stage.0 / 24.0)
            .min(self.stage.1 / 6.2)
            .clamp(22.0, 84.0)
    }

    fn lay(&mut self) {
        let size = self.size();
        let Some(sentence) = self.script.sentence(self.here) else {
            self.layout = Layout::default();
            self.expected = Expected::default();
            return;
        };
        self.layout = Layout::of(sentence, self.stage.0, self.stage.1, size);
        self.expected = Expected {
            syllables: sentence.syllables,
            groups: self.layout.groups.clone(),
            slow: sentence.slow,
            paused: sentence.words.iter().any(|word| word.pause),
        };
    }

    fn listening(&self) -> Listening {
        match self.state {
            State::Welcome => Listening::Test,
            State::Listening if self.sentence().is_some() => Listening::Sentence,
            _ => Listening::Not,
        }
    }

    /// Hears the microphone. A sentence that ends in it is kept, and the
    /// next one is on the screen before this returns.
    pub fn hear(&mut self, block: &[f32]) {
        if block.iter().any(|x| x.abs() > 3e-5) {
            self.alive = Some(Instant::now());
        }
        let frames = self.ear.hear(block, self.listening());
        for frame in frames {
            let listening = self.listening();
            if self.ear.weigh(frame, listening, &self.expected) {
                self.keep();
            }
        }
    }

    fn keep(&mut self) {
        let rate = self.ear.rate() as u32;
        let told = self.ear.told(&self.expected);
        if let Some(key) = self.sentence().map(|sentence| sentence.key.clone())
            && let Some(said) = self.ear.cut(&self.expected)
        {
            log::info!(
                "prompter: sentence {} of {} kept · {:.1} s · {told}",
                self.sentence().map_or(0, |sentence| sentence.index + 1),
                self.script.sentences,
                said.seconds
            );
            if let Err(error) = self.shelf.put(&key, &said.samples, said.seconds, rate) {
                log::warn!("prompter: a sentence was not written: {error}");
                self.trouble = Some(error);
            }
            self.last = Some(key);
        }
        self.follow();
    }

    /// On to the next sentence that has not been said, or to the end.
    fn follow(&mut self) {
        let mut next = self.back.take().unwrap_or(self.here + 1);
        while let Some(sentence) = self.script.sentence(next)
            && self.shelf.has(&sentence.key)
        {
            next += 1;
        }
        if next >= self.script.cards.len() {
            if self.end() {
                return;
            }
            next = self.first_unsaid();
        }
        self.go(next);
    }

    /// Shows a card, and listens for it.
    pub fn go(&mut self, card: usize) {
        self.here = card.min(self.script.cards.len().saturating_sub(1));
        self.ear.fresh();
        self.since = Instant::now();
        if self.state != State::Lost {
            self.state = State::Listening;
        }
        self.lay();
        self.version += 1;
    }

    /// A key was pressed, and may be heard.
    pub fn touched(&mut self) {
        self.ear.deafen();
    }

    /// Off the welcome, to the first sentence not said yet.
    pub fn begin(&mut self) {
        let first = self.first_unsaid();
        self.go(first);
    }

    /// Space: on with it. The sentence ends here, or the next card comes.
    pub fn on(&mut self) {
        match self.state {
            State::Welcome => return self.begin(),
            State::Paused | State::Playing => {
                let paused = self.state == State::Paused;
                self.state = State::Listening;
                self.ear.fresh();
                self.version += 1;
                if paused {
                    return;
                }
            }
            State::Listening => {}
            State::Done | State::Lost => return,
        }
        if self.sentence().is_some() && self.ear.speaking() {
            let expected = self.expected.clone();
            self.ear.settle(&expected);
            return self.keep();
        }
        self.back = None;
        if self.here + 1 < self.script.cards.len() {
            self.go(self.here + 1);
        } else {
            self.follow();
        }
    }

    /// The next card, whatever was said of this one.
    pub fn forward(&mut self) {
        self.back = None;
        if self.here + 1 < self.script.cards.len() {
            self.go(self.here + 1);
        }
    }

    /// The card before.
    pub fn backward(&mut self) {
        self.back = None;
        self.go(self.here.saturating_sub(1));
    }

    /// Says the sentence again: this one when it has been begun, the one
    /// before when it has not.
    pub fn again(&mut self) {
        if self.sentence().is_some() && self.ear.speaking() {
            return self.go(self.here);
        }
        if let Some(before) = (0..self.here)
            .rev()
            .find(|card| self.script.sentence(*card).is_some())
        {
            self.back = None;
            self.go(before);
        }
    }

    /// Says one sentence of the list again, then comes back.
    pub fn say(&mut self, index: usize) {
        if let Some(card) = self.script.card_of(index) {
            let unsaid = self
                .script
                .cards
                .iter()
                .position(|card| matches!(card, Card::Sentence(s) if !self.shelf.has(&s.key)));
            self.state = State::Listening;
            self.go(card);
            self.back = unsaid.filter(|unsaid| *unsaid != card);
        }
    }

    /// Holds, or goes on.
    pub fn hold(&mut self) {
        self.state = match self.state {
            State::Paused => State::Listening,
            State::Listening | State::Playing => State::Paused,
            other => other,
        };
        self.ear.fresh();
        self.since = Instant::now();
        self.version += 1;
    }

    /// The take that can be played back now: this sentence's, or the last.
    pub fn heard_back(&self) -> Option<String> {
        self.sentence()
            .map(|sentence| sentence.key.clone())
            .filter(|key| self.shelf.has(key))
            .or_else(|| self.last.clone().filter(|key| self.shelf.has(key)))
    }

    /// Plays a take back: its sound, for the speakers. The microphone is
    /// not listened to until [`Prompter::played`].
    pub fn play(&mut self) -> Option<(Vec<f32>, u32)> {
        let key = self.heard_back()?;
        let sound = self.shelf.listen(&key)?;
        self.ear.fresh();
        self.state = State::Playing;
        self.version += 1;
        Some(sound)
    }

    /// The take was played, or stopped.
    pub fn played(&mut self) {
        if self.state == State::Playing {
            self.state = State::Listening;
            self.ear.fresh();
            self.since = Instant::now();
            self.version += 1;
        }
    }

    /// Rewrites the sentence on the screen, in the script's file too.
    pub fn rewrite(&mut self, text: &str) {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let Some((line, raw)) = self
            .sentence()
            .map(|sentence| (sentence.line, sentence.raw.clone()))
        else {
            return;
        };
        if text.is_empty() || text == raw {
            return;
        }
        let mut lines: Vec<String> = self.source.split('\n').map(str::to_owned).collect();
        if let Some(line) = lines.get_mut(line) {
            *line = line.replacen(&raw, &text, 1);
        }
        self.source = lines.join("\n");
        if let Err(error) = Self::keep_text(&self.folder, &self.source) {
            self.trouble = Some(error);
        }
        self.script = Script::read(&self.source, &self.plan);
        self.go(self.here);
    }

    /// Every sentence, for the list.
    pub fn rows(&self) -> Vec<Row> {
        let mut part = None;
        self.script
            .iter()
            .map(|sentence| {
                let opens = sentence.part != part;
                part = sentence.part;
                Row {
                    index: sentence.index,
                    part: sentence
                        .part
                        .filter(|_| opens)
                        .map(|part| self.script.parts[part].title.clone())
                        .unwrap_or_default(),
                    text: sentence.text(),
                    said: self.shelf.has(&sentence.key),
                }
            })
            .collect()
    }

    /// What is going on, for the line under the sentence.
    pub fn live(&self) -> Live {
        let mut live = Live::default();
        let mut closing = 0.0;
        let mut say = |words: &str, mood| {
            words.clone_into(&mut live.words);
            live.mood = mood;
        };
        let silent = self.since.elapsed() > Duration::from_secs(3)
            && self
                .alive
                .is_none_or(|alive| alive.elapsed() > Duration::from_secs(3));
        match self.state {
            State::Welcome | State::Done => {}
            State::Lost => say("Ton micro s'est débranché", Mood::Still),
            State::Playing => say("Tu réécoutes", Mood::Still),
            State::Paused => say("En pause. Espace pour reprendre.", Mood::Still),
            State::Listening if self.sentence().is_none() => {
                say("Respire un coup. Espace quand tu es prêt.", Mood::Still);
            }
            State::Listening if self.ear.speaking() => {
                let now = &self.ear.now;
                if now.closing > 0.0 {
                    say("Phrase finie", Mood::Closing);
                } else if now.silence > 2.6 {
                    say("Continue, ou reprends la phrase du début.", Mood::Voice);
                } else {
                    say("Je t'enregistre", Mood::Voice);
                }
                closing = now.closing as f32;
            }
            State::Listening if silent => {
                say("Je ne t'entends pas. Vérifie ton micro.", Mood::Idle);
            }
            State::Listening => say(
                if self
                    .sentence()
                    .is_some_and(|sentence| self.shelf.has(&sentence.key))
                {
                    "Déjà enregistrée. Parle pour la refaire, ou Espace."
                } else {
                    "À toi. Parle quand tu veux."
                },
                Mood::Idle,
            ),
        }
        live.closing = closing;
        if let (State::Welcome, Some(heard), Some(floor)) =
            (self.state, self.ear.tested, self.ear.floor)
        {
            live.test_good = heard - floor > 22.0;
            live.test = if live.test_good {
                "Je t'entends bien."
            } else {
                "Je t'entends, mais de loin. Rapproche le micro de ta bouche."
            }
            .to_owned();
        }
        live
    }

    /// The name the voice is kept under.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Where the pictures of a sentence are, in the middle of it, so the
    /// monitor can show them.
    pub fn picture(&self) -> Option<f64> {
        let sentence = match self.script.cards.get(self.here)? {
            Card::Sentence(sentence) => sentence,
            Card::Part(_) => self.script.sentence(self.here + 1)?,
        };
        let (from, to) = sentence.planned?;
        Some(if self.sentence().is_some() {
            (from + to) / 2.0
        } else {
            from + 0.2
        })
    }

    /// Makes the voice. With a plan, the project's own file gets it and its
    /// pictures follow; without one, each part is a file to lay down.
    pub fn finish(&mut self, stamp: u128) -> Result<Finished, String> {
        if self.script.planned {
            self.fit(stamp)?;
            return Ok(Finished::Fitted);
        }
        let mut parts = Vec::new();
        let count = self.script.parts.len();
        for part in std::iter::once(None).chain((0..count).map(Some)) {
            let mut end = 0.1;
            let mut places: Vec<(String, f64)> = Vec::new();
            for sentence in self.script.iter().filter(|sentence| sentence.part == part) {
                let Some(take) = self.shelf.get(&sentence.key) else {
                    continue;
                };
                let start = if places.is_empty() {
                    end + ear::LEAD
                } else {
                    end + 0.55 + sentence.silence
                };
                places.push((sentence.key.clone(), start));
                end = start + take.seconds;
            }
            let laid: Vec<(&str, f64)> =
                places.iter().map(|(key, at)| (key.as_str(), *at)).collect();
            let Some((rate, voice)) = self.shelf.mix(&laid) else {
                continue;
            };
            let title = part.map_or(String::new(), |part| self.script.parts[part].title.clone());
            let safe: String = title
                .chars()
                .take(60)
                .map(|c| {
                    if c.is_alphanumeric() || " ,.-'".contains(c) {
                        c
                    } else {
                        ' '
                    }
                })
                .collect();
            let name = format!("Voix {} {} {stamp}.wav", parts.len() + 1, safe.trim());
            let path = self.folder.join("audio").join(name.replace("  ", " "));
            takes::write(&path, &takes::wav(rate, &voice))?;
            parts.push((title, path));
        }
        if parts.is_empty() {
            return Err("rien n'a encore été enregistré".to_owned());
        }
        Ok(Finished::Parts(parts))
    }

    fn fit(&mut self, stamp: u128) -> Result<(), String> {
        let spoken: Vec<fit::Spoken> = self
            .script
            .iter()
            .map(|sentence| fit::Spoken {
                planned: sentence.planned,
                seconds: self.shelf.get(&sentence.key).map(|take| take.seconds),
            })
            .collect();
        let curve = fit::Curve::of(&spoken);
        let keys: Vec<String> = self
            .script
            .iter()
            .map(|sentence| sentence.key.clone())
            .collect();
        let places: Vec<(&str, f64)> = keys
            .iter()
            .zip(&curve.places)
            .map(|(key, place)| (key.as_str(), place.0))
            .collect();
        let (rate, voice) = self
            .shelf
            .mix(&places)
            .ok_or("rien n'a encore été enregistré")?;
        let sound = self
            .folder
            .join("audio")
            .join(format!("Ma voix {stamp}.wav"));
        takes::write(&sound, &takes::wav(rate, &voice))?;

        let file = self.folder.join("project.concat");
        let bytes = std::fs::read(&file).map_err(|error| format!("{}: {error}", file.display()))?;
        let mut project: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|error| format!("project.concat: {error}"))?;
        fit::fit(
            &mut project,
            &curve,
            &fit::Voice {
                path: &sound.to_string_lossy(),
                samples: voice.len(),
                rate,
            },
        )?;
        // The cut as it was, once: what every fit can be undone to.
        let before = self.folder.join("project (avant la voix).concat");
        if !before.exists() {
            takes::write(&before, &bytes)?;
        }
        let fitted = serde_json::to_vec(&project).map_err(|error| error.to_string())?;
        takes::write(&file, &fitted)?;
        // From here on the sentences are where they were laid.
        self.plan = keys
            .iter()
            .zip(&curve.places)
            .map(|(key, (start, length))| (key.clone(), *start, start + length))
            .collect();
        let plan = serde_json::to_vec(&PlanFile {
            nom: self.name.clone(),
            plan: self.plan.clone(),
        })
        .map_err(|error| error.to_string())?;
        takes::write(&self.folder.join(PLAN), &plan)?;
        self.script = Script::read(&self.source, &self.plan);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
