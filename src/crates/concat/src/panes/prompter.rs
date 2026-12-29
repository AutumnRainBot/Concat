// SPDX-License-Identifier: AGPL-3.0-or-later

//! The prompter in the window: the voiceover panel's microphone, listened
//! to one sentence at a time, over the panes above the timeline.
//!
//! What to read, when it has been read and what is kept of it are
//! `concat_host::prompter`'s. This is the part that has a window: it hands
//! the microphone's sound over on a thread of its own, shows the card and
//! what is heard thirty times a second, moves the playhead to the picture
//! the sentence goes with, and lays the voice on the timeline at the end.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::time::Duration;

use concat_doc::commands::{Command, ItemPatch};
use concat_doc::model::{ItemId, LaneId, MediaId, Model};
use concat_host::media;
use concat_host::prompter::script::{Card, leading, space};
use concat_host::prompter::{Finished, Mood, Prompter, State};
use concat_host::speaker::Speaker;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::doc_view;
use crate::host::Shell;
use crate::panes::Msg;
use crate::studio::Studio;
use crate::ui::{
    App, Prompter as Shown, PrompterLine, PrompterRow, PrompterSheet, PrompterSpan, PrompterWord,
};

/// Everything that can happen to the prompter.
#[derive(Debug)]
pub enum PrompterMsg {
    /// Reads the project's script, listening to the panel's microphone.
    Open,
    /// Puts it away. What was said is kept.
    Close,
    /// A key.
    Key(String),
    /// A button, by its verb.
    Action(String),
    /// The sentence on the screen, rewritten.
    Rewrite(String),
    /// Says one sentence of the list again.
    Say(usize),
    /// Plays one sentence of the list.
    Hear(usize),
    /// The room the sentence has.
    Stage(f32, f32),
    /// Lays the voice on the timeline, the window having said so.
    Lay,
}

/// Where the voice effect of the episodes lives, when the project has it.
const VOICE_EFFECT: &str = "icebug.voix";

/// The prompter, while it is up.
struct Run {
    prompter: Arc<Mutex<Prompter>>,
    /// Shows what is heard. Dropped with the run.
    _beat: slint::Timer,
    speaker: Option<Speaker>,
    /// The card last shown.
    seen: u64,
    /// The tone last shown, to be told when it changes.
    tone: String,
    /// The end was said already.
    ended: bool,
    /// The row of the list being played.
    heard: Option<usize>,
}

/// The pane.
#[derive(Default)]
pub struct PrompterPane {
    run: Option<Run>,
    sheet: PrompterSheet,
    finishing: bool,
}

fn lock(prompter: &Mutex<Prompter>) -> MutexGuard<'_, Prompter> {
    prompter
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn colour(red: u8, green: u8, blue: u8) -> slint::Color {
    slint::Color::from_rgb_u8(red, green, blue)
}

/// One colour a tone, always the same.
fn tint(tone: &str) -> slint::Color {
    let tone = tone.to_lowercase();
    let has = |stems: &[&str]| stems.iter().any(|stem| tone.contains(stem));
    if has(&["bas", "secret", "chuchot"]) {
        colour(0xbd, 0xa8, 0xff)
    } else if has(&["sérieux", "serieux", "grave", "inqui"]) {
        colour(0xff, 0x8f, 0x86)
    } else if has(&["doux", "tendre", "calme"]) {
        colour(0x7e, 0xd7, 0xc5)
    } else if has(&["amus", "sourire", "drôle", "drole", "moque"]) {
        colour(0xff, 0xb1, 0x64)
    } else if has(&["étonn", "etonn", "surpris"]) {
        colour(0xff, 0x9f, 0xd0)
    } else if has(&["intrigu", "curieux", "myst"]) {
        colour(0x8c, 0xc8, 0xff)
    } else if has(&["expliqu", "posé", "pose", "tranquille"]) {
        colour(0xa3, 0xd6, 0x7c)
    } else {
        colour(0xf0, 0xf2, 0xf6)
    }
}

impl PrompterPane {
    /// Whether it is over the panes.
    pub fn is_open(&self) -> bool {
        self.run.is_some()
    }

    /// Applies one message.
    pub fn update(&mut self, msg: PrompterMsg, studio: &mut Studio) {
        match msg {
            PrompterMsg::Open => self.open(studio),
            PrompterMsg::Close => self.close(studio),
            PrompterMsg::Key(key) => self.key(&key, studio),
            PrompterMsg::Action(verb) => self.act(&verb, studio),
            PrompterMsg::Rewrite(text) => {
                if let Some(run) = self.run.as_ref() {
                    let mut prompter = lock(&run.prompter);
                    prompter.rewrite(&text);
                    prompter.touched();
                }
                self.back();
            }
            PrompterMsg::Say(index) => {
                self.hush();
                if let Some(run) = self.run.as_mut() {
                    run.ended = false;
                    let mut prompter = lock(&run.prompter);
                    prompter.say(index);
                    prompter.touched();
                }
                self.sheet = PrompterSheet::None;
            }
            PrompterMsg::Hear(index) => self.hear(index),
            PrompterMsg::Stage(width, height) => {
                if let Some(run) = self.run.as_ref() {
                    lock(&run.prompter).stage(f64::from(width), f64::from(height));
                }
            }
            PrompterMsg::Lay => self.lay(studio),
        }
    }

    fn open(&mut self, studio: &mut Studio) {
        if self.run.is_some() {
            return;
        }
        let Some(folder) = studio
            .session
            .as_ref()
            .map(|session| PathBuf::from(session.path()))
        else {
            return;
        };
        let Some(rate) = studio.voiceover.rate() else {
            studio.notify("Le micro n'est pas ouvert.", true);
            return;
        };
        let Some(prompter) = Prompter::open(&folder, rate) else {
            studio.notify("Colle d'abord ton texte dans le prompteur.", true);
            return;
        };
        if studio.playing {
            studio.pause();
        }
        let prompter = Arc::new(Mutex::new(prompter));
        self.listen(&prompter, studio);
        let beat = slint::Timer::default();
        beat.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(33),
            || Shell::with(|shell, app| beat_once(shell, &app)),
        );
        let over = {
            let prompter = lock(&prompter);
            log::info!("prompter: opened, {} sentences", prompter.script.sentences);
            prompter.state == State::Done
        };
        self.run = Some(Run {
            prompter,
            _beat: beat,
            speaker: None,
            seen: 0,
            tone: String::new(),
            ended: over,
            heard: None,
        });
        self.finishing = false;
        self.sheet = if over {
            PrompterSheet::Done
        } else {
            PrompterSheet::Welcome
        };
    }

    /// Gives the prompter the microphone's sound, on a thread that ends
    /// when the microphone is let go or given to another.
    fn listen(&self, prompter: &Arc<Mutex<Prompter>>, studio: &Studio) {
        let (sound, heard) = mpsc::channel::<Vec<f32>>();
        let ear = Arc::clone(prompter);
        let thread = std::thread::Builder::new()
            .name("prompter-ear".into())
            .spawn(move || {
                for block in heard {
                    lock(&ear).hear(&block);
                }
            });
        if thread.is_ok() {
            studio.voiceover.tap(Some(sound));
        }
    }

    fn close(&mut self, studio: &mut Studio) {
        studio.voiceover.tap(None);
        if self.run.take().is_some() {
            log::info!("prompter: closed");
        }
        self.sheet = PrompterSheet::None;
        self.finishing = false;
    }

    /// Whatever is being played stops.
    fn hush(&mut self) {
        if let Some(run) = self.run.as_mut() {
            run.speaker = None;
            run.heard = None;
            lock(&run.prompter).played();
        }
    }

    /// Off a sheet, to where it was opened from.
    fn back(&mut self) {
        self.hush();
        let Some(run) = self.run.as_ref() else {
            return;
        };
        let mut prompter = lock(&run.prompter);
        self.sheet = match prompter.state {
            State::Welcome => PrompterSheet::Welcome,
            State::Done => PrompterSheet::Done,
            State::Paused => {
                prompter.hold();
                PrompterSheet::None
            }
            _ => PrompterSheet::None,
        };
    }

    /// Holds the listening while a sheet is up.
    fn hold(&self) {
        if let Some(run) = self.run.as_ref() {
            let mut prompter = lock(&run.prompter);
            if matches!(prompter.state, State::Listening | State::Playing) {
                prompter.hold();
            }
        }
    }

    fn key(&mut self, key: &str, studio: &mut Studio) {
        let special = |wanted: slint::platform::Key| key == SharedString::from(wanted).as_str();
        let go = key == " " || special(slint::platform::Key::Return);
        let out = special(slint::platform::Key::Escape);
        let mut over = false;
        if let Some(run) = self.run.as_ref() {
            let mut prompter = lock(&run.prompter);
            prompter.touched();
            over = prompter.state == State::Done;
        }
        let verb = match self.sheet {
            PrompterSheet::Welcome if go => "begin",
            PrompterSheet::Welcome if out => "close",
            PrompterSheet::Done if go => "answer",
            PrompterSheet::Done if out && over => "close",
            PrompterSheet::Done | PrompterSheet::Rows if out => "back",
            PrompterSheet::Rows if go => "back",
            PrompterSheet::Lost if go => "retry",
            PrompterSheet::Lost if out => "close",
            PrompterSheet::None => {
                if go {
                    "on"
                } else if out {
                    "close"
                } else if special(slint::platform::Key::RightArrow) {
                    "forward"
                } else if special(slint::platform::Key::LeftArrow) {
                    "backward"
                } else {
                    match key.to_lowercase().as_str() {
                        "r" => "again",
                        "e" => "hear",
                        "c" => "rewrite",
                        "p" => "hold",
                        _ => return,
                    }
                }
            }
            _ => return,
        };
        self.act(verb, studio);
    }

    fn act(&mut self, verb: &str, studio: &mut Studio) {
        let Some(run) = self.run.as_mut() else {
            return;
        };
        let prompter = Arc::clone(&run.prompter);
        match verb {
            "begin" => {
                self.sheet = PrompterSheet::None;
                lock(&prompter).begin();
            }
            "on" => {
                run.speaker = None;
                lock(&prompter).on();
            }
            "forward" | "backward" | "again" | "hold" => {
                run.speaker = None;
                let mut prompter = lock(&prompter);
                prompter.played();
                match verb {
                    "forward" => prompter.forward(),
                    "backward" => prompter.backward(),
                    "again" => prompter.again(),
                    _ => prompter.hold(),
                }
            }
            "hear" => {
                if run.speaker.is_some() {
                    self.hush();
                } else if let Some((sound, rate)) = lock(&prompter).play() {
                    run.speaker = Some(Speaker::play(sound, rate));
                }
            }
            "rewrite" => {
                if lock(&prompter).sentence().is_some() {
                    self.hush();
                    self.hold();
                    self.sheet = PrompterSheet::Rewrite;
                }
            }
            "rows" => {
                self.hush();
                self.hold();
                self.sheet = PrompterSheet::Rows;
            }
            "finish" => {
                self.hush();
                if !lock(&prompter).end() {
                    self.hold();
                }
                self.sheet = PrompterSheet::Done;
            }
            // Space on the last sheet does what its first button says.
            "answer" => {
                let missing = {
                    let prompter = lock(&prompter);
                    prompter.said() < prompter.script.sentences
                };
                self.act(if missing { "missing" } else { "lay" }, studio);
            }
            "missing" => {
                run.ended = false;
                self.sheet = PrompterSheet::None;
                lock(&prompter).begin();
            }
            "lay" => {
                if !self.finishing {
                    self.finishing = true;
                    // On the next turn, so the window says so first.
                    slint::Timer::single_shot(Duration::from_millis(60), || {
                        crate::host::on_ui(|studio, _, _| {
                            studio.handle(Msg::Prompter(PrompterMsg::Lay));
                        });
                    });
                }
            }
            "back" => self.back(),
            "retry" => {
                studio.handle(Msg::Voiceover(super::voiceover::VoiceoverMsg::Retry));
            }
            "close" => self.close(studio),
            other => log::warn!("prompter: no action called {other:?}"),
        }
    }

    fn hear(&mut self, index: usize) {
        let Some(run) = self.run.as_mut() else {
            return;
        };
        let same = run.heard == Some(index);
        run.speaker = None;
        run.heard = None;
        if same {
            return;
        }
        let sound = {
            let mut prompter = lock(&run.prompter);
            let key = prompter
                .script
                .iter()
                .find(|sentence| sentence.index == index)
                .map(|sentence| sentence.key.clone());
            key.and_then(|key| prompter.shelf.listen(&key))
        };
        if let Some((sound, rate)) = sound {
            run.speaker = Some(Speaker::play(sound, rate));
            run.heard = Some(index);
        }
    }

    /// The microphone opened again: the prompter goes on with it.
    pub fn microphone_back(&mut self, studio: &Studio) {
        let (Some(run), Some(rate)) = (self.run.as_ref(), studio.voiceover.rate()) else {
            return;
        };
        lock(&run.prompter).listen_at(rate);
        let prompter = Arc::clone(&run.prompter);
        self.listen(&prompter, studio);
        if self.sheet == PrompterSheet::Lost {
            self.sheet = PrompterSheet::None;
        }
    }

    // ----- What the window shows -----

    /// One beat: the card when it changed, and what is heard now. Whether
    /// the rest of the window has something to show too, and whether the
    /// keys are to come back from a sheet.
    fn beat(&mut self, studio: &mut Studio, app: &App) -> (bool, bool) {
        let lost = studio.voiceover.lost();
        let Some(run) = self.run.as_mut() else {
            return (false, false);
        };
        let mut turned = false;
        let shown = app.global::<Shown>();
        let shared = Arc::clone(&run.prompter);
        let mut prompter = lock(&shared);
        if lost && prompter.state != State::Lost {
            prompter.lose();
            self.sheet = PrompterSheet::Lost;
        }
        if run.speaker.as_ref().is_some_and(Speaker::over) {
            run.speaker = None;
            run.heard = None;
            prompter.played();
        }
        if prompter.state == State::Done && !run.ended {
            run.ended = true;
            self.sheet = PrompterSheet::Done;
        }
        if let Some(trouble) = prompter.trouble.take() {
            studio.notify(
                &format!("Une phrase n'a pas pu être écrite : {trouble}"),
                true,
            );
        }
        let live = prompter.live();
        shown.set_words(live.words.into());
        shown.set_mood(match live.mood {
            Mood::Idle => 0,
            Mood::Voice => 1,
            Mood::Closing => 2,
            Mood::Still => 3,
        });
        shown.set_closing(live.closing);
        shown.set_test(live.test.into());
        shown.set_test_good(live.test_good);
        shown.set_playing(run.speaker.is_some() && run.heard.is_none());
        shown.set_heard(run.heard.map_or(-1, |heard| heard as i32));
        if shown.get_sheet() != self.sheet {
            if self.sheet == PrompterSheet::Rows {
                shown.set_rows(rows(&prompter));
            }
            shown.set_raw(
                prompter
                    .sentence()
                    .map(|sentence| sentence.raw.as_str().into())
                    .unwrap_or_default(),
            );
            shown.set_sheet(self.sheet);
            turned = true;
        }
        shown.set_finishing(self.finishing);
        if prompter.version == run.seen {
            return (false, turned);
        }
        run.seen = prompter.version;
        show(&prompter, run, &shown);
        let picture = prompter.picture();
        drop(prompter);
        if let Some(at) = picture
            && (studio.playhead - at as f32).abs() > 0.02
        {
            studio.seek(at as f32);
        }
        (true, turned)
    }

    /// Lays the voice on the timeline: the end of it all.
    fn lay(&mut self, studio: &mut Studio) {
        self.finishing = false;
        let Some(folder) = studio
            .session
            .as_ref()
            .map(|session| session.path().to_owned())
        else {
            return;
        };
        let Some(run) = self.run.take() else {
            return;
        };
        studio.voiceover.tap(None);
        self.sheet = PrompterSheet::None;
        // What there is to see now is the timeline, not the microphone.
        studio.handle(Msg::Voiceover(super::voiceover::VoiceoverMsg::Close));
        let mut prompter = lock(&run.prompter);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|since| since.as_secs().into())
            .unwrap_or_default();
        if !prompter.script.planned {
            match prompter.finish(stamp) {
                Ok(Finished::Parts(parts)) => lay_parts(studio, parts),
                Ok(Finished::Fitted) => {}
                Err(error) => studio.notify(&error, true),
            }
            return;
        }
        // The pictures move in the project's file: it is saved and let go,
        // changed, and opened again.
        if studio.close_project().is_err() {
            return;
        }
        let laid = prompter.finish(stamp);
        drop(prompter);
        if let Err(error) = studio.open_project_at(&folder) {
            studio.notify(&error, true);
        }
        match laid {
            Ok(_) => studio.notify("Ta voix est posée. Les images la suivent.", false),
            Err(error) => studio.notify(&error, true),
        }
    }
}

fn beat_once(shell: &Shell, app: &App) {
    let changed = {
        // A native dialog can run this under a handler that holds the
        // studio: the beat is skipped, and the next one shows the same.
        let Ok(mut studio) = shell.studio.try_borrow_mut() else {
            return;
        };
        let mut pane = std::mem::take(&mut studio.prompter);
        let now = pane.beat(&mut studio, app);
        studio.prompter = pane;
        now
    };
    let (changed, turned) = changed;
    if turned {
        app.invoke_blur();
    }
    if changed && let Ok(studio) = shell.studio.try_borrow() {
        studio.publish(app, &shell.models);
    }
}

fn rows(prompter: &Prompter) -> ModelRc<PrompterRow> {
    ModelRc::new(VecModel::from(
        prompter
            .rows()
            .into_iter()
            .map(|row| PrompterRow {
                index: row.index as i32,
                part: row.part.into(),
                text: row.text.into(),
                said: row.said,
            })
            .collect::<Vec<_>>(),
    ))
}

/// Puts a card on the screen.
fn show(prompter: &Prompter, run: &mut Run, shown: &Shown<'_>) {
    let total = prompter.script.sentences;
    let said = prompter.said();
    let line = |words: Vec<PrompterWord>, last| PrompterLine {
        words: ModelRc::new(VecModel::from(words)),
        last,
    };
    let part_of = |part: Option<usize>| -> SharedString {
        part.and_then(|part| prompter.script.parts.get(part))
            .map(|part| part.title.as_str().into())
            .unwrap_or_default()
    };
    let mut tone = String::new();
    match prompter.script.cards.get(prompter.here) {
        Some(Card::Sentence(sentence)) => {
            let count = prompter.layout.lines.len();
            let lines: Vec<PrompterLine> = prompter
                .layout
                .lines
                .iter()
                .enumerate()
                .map(|(at, words)| {
                    line(
                        words
                            .iter()
                            .map(|word| PrompterWord {
                                text: word.text.as_str().into(),
                                strong: word.strong,
                                pause: word.pause,
                            })
                            .collect(),
                        at + 1 == count,
                    )
                })
                .collect();
            shown.set_title(false);
            shown.set_lines(ModelRc::new(VecModel::from(lines)));
            shown.set_size(prompter.layout.size as f32);
            shown.set_gap(space(sentence.slow) as f32);
            shown.set_leading(leading(sentence.slow) as f32);
            shown.set_tone(sentence.tone.as_str().into());
            shown.set_tint(tint(&sentence.tone));
            shown.set_idea(sentence.idea.as_str().into());
            shown.set_up(sentence.up);
            shown.set_part(part_of(sentence.part));
            shown.set_count(format!("Phrase {} sur {total}", sentence.index + 1).into());
            shown.set_here(sentence.index as f32 / total.max(1) as f32);
            tone.clone_from(&sentence.tone);
        }
        Some(Card::Part(part)) => {
            let title = prompter.script.parts[*part].title.as_str();
            let word = PrompterWord {
                text: title.into(),
                strong: false,
                pause: false,
            };
            let size = prompter.size();
            shown.set_title(true);
            shown.set_lines(ModelRc::new(VecModel::from(vec![line(vec![word], true)])));
            shown.set_size(size as f32);
            shown.set_gap(0.25);
            shown.set_leading(1.36);
            shown.set_tone(
                format!("Partie {} sur {}", part + 1, prompter.script.parts.len()).into(),
            );
            shown.set_tint(colour(0x8c, 0xc8, 0xff));
            shown.set_idea(prompter.script.parts[*part].mood.as_str().into());
            shown.set_part(SharedString::default());
            shown.set_count(SharedString::default());
            let next = prompter
                .script
                .sentence(prompter.here + 1)
                .map_or(total, |sentence| sentence.index);
            shown.set_here(next as f32 / total.max(1) as f32);
        }
        None => {}
    }
    // A tone that changes is read before the sentence it is for.
    if !tone.is_empty() && !run.tone.is_empty() && tone != run.tone {
        shown.set_held_back(true);
        slint::Timer::single_shot(Duration::from_millis(650), || {
            Shell::with(|_, app| app.global::<Shown>().set_held_back(false));
        });
    } else {
        shown.set_held_back(false);
    }
    if !tone.is_empty() {
        run.tone.clone_from(&tone);
    }
    let next = prompter
        .script
        .cards
        .iter()
        .skip(prompter.here + 1)
        .find_map(|card| match card {
            Card::Sentence(sentence) => Some(sentence),
            Card::Part(_) => None,
        });
    shown.set_next(next.map(|next| next.text().into()).unwrap_or_default());
    let changes = next.filter(|next| next.tone != tone);
    shown.set_next_tone(
        changes
            .map(|next| next.tone.as_str().into())
            .unwrap_or_default(),
    );
    shown.set_next_tint(tint(changes.map_or("", |next| next.tone.as_str())));
    let mut spans: Vec<PrompterSpan> = Vec::new();
    for sentence in prompter.script.iter() {
        if !prompter.shelf.has(&sentence.key) {
            continue;
        }
        let from = sentence.index as f32 / total.max(1) as f32;
        let to = (sentence.index + 1) as f32 / total.max(1) as f32;
        match spans.last_mut() {
            Some(last) if (last.to - from).abs() < 1e-4 => last.to = to,
            _ => spans.push(PrompterSpan { from, to }),
        }
    }
    shown.set_spans(ModelRc::new(VecModel::from(spans)));
    shown.set_tally(format!("{said} sur {total}").into());
    shown.set_said(said as i32);
    shown.set_total(total as i32);
    shown.set_can_again(prompter.here > 0);
    shown.set_can_hear(prompter.heard_back().is_some());
    shown.set_paused(prompter.state == State::Paused);
    shown.set_can_finish(said > 0);
    shown.set_pictured(prompter.script.planned);
    if shown.get_sheet() == PrompterSheet::Rows {
        shown.set_rows(rows(prompter));
    }
}

/// A block of the template a part is for: "NIVEAU 1" for "Niveau 1, la
/// rumeur".
fn plain(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .filter_map(|c| match c {
            'à' | 'â' | 'ä' => Some('a'),
            'é' | 'è' | 'ê' | 'ë' => Some('e'),
            'î' | 'ï' => Some('i'),
            'ô' | 'ö' => Some('o'),
            'ù' | 'û' | 'ü' => Some('u'),
            'ç' => Some('c'),
            '\'' | '’' => Some(' '),
            c if c.is_alphanumeric() || c == ' ' => Some(c),
            _ => None,
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The lane a voice goes on: the lowest without a picture on it that is
/// free from `start` to `end`.
fn voice_lane(doc: &Model, start: f64, end: f64) -> Option<LaneId> {
    doc_view::lanes(doc).into_iter().find(|lane| {
        doc_view::on_lane(doc, *lane).all(|(_, item)| {
            !doc_view::kind(doc, item).is_visual()
                && (doc_view::end_s(item) <= start || doc_view::start_s(item) >= end)
        })
    })
}

/// Lays each part of a voice down: under the block of the timeline that has
/// its name, or one after the other from the playhead.
fn lay_parts(studio: &mut Studio, parts: Vec<(String, PathBuf)>) {
    let name = |number: usize| format!("Voix {} ", number + 1);
    // The voice of the time before is taken off first; its files stay, and
    // undo brings it back.
    let before: Vec<MediaId> = doc_view::bin(studio.committed())
        .filter(|(_, media)| {
            parts.iter().enumerate().any(|(number, (_, path))| {
                media.name.starts_with(&name(number))
                    && Path::new(&media.path).parent() == path.parent()
            })
        })
        .map(|(id, _)| id)
        .collect();
    for media in before {
        studio.apply(Command::RemoveMedia { media });
    }
    let mut next = f64::from(studio.playhead.max(0.0));
    let mut laid = 0;
    for (number, (title, path)) in parts.iter().enumerate() {
        let summary = match media::probe(&path.to_string_lossy()) {
            Ok(summary) => summary,
            Err(error) => {
                studio.notify(&error, true);
                continue;
            }
        };
        let wanted = plain(title);
        let block = doc_view::items(studio.committed())
            .into_iter()
            .filter(|(_, item)| {
                let name = plain(&item.name);
                name.len() > 2 && (wanted == name || wanted.starts_with(&format!("{name} ")))
            })
            .map(|(_, item)| doc_view::start_s(item))
            .fold(None, |first: Option<f64>, start| {
                Some(first.map_or(start, |first| first.min(start)))
            });
        let created = studio.apply(Command::AddMedia {
            media: concat_doc::model::Media {
                name: format!("{}{title}", name(number)).trim_end().to_owned(),
                ..summary.to_new_media()
            },
        });
        let Some(media) = created.and_then(|id| id.typed::<MediaId>()).or_else(|| {
            doc_view::media_at_path(studio.committed(), &summary.path).map(|(id, _)| id)
        }) else {
            continue;
        };
        let start = block.unwrap_or(next);
        let end = start + summary.duration.unwrap_or(0.0);
        let at = doc_view::tick(start);
        let clip = studio
            .apply(match voice_lane(studio.committed(), start, end) {
                Some(lane) => Command::AddClip {
                    media,
                    lane,
                    start: at,
                    ripple: false,
                },
                None => Command::AddClipAtFirstFree { media, start: at },
            })
            .and_then(|id| id.typed::<ItemId>());
        if let Some(item) = clip
            && concat_effects::Catalogue::builtin()
                .get(VOICE_EFFECT)
                .is_some()
        {
            studio.apply(Command::UpdateClip {
                item,
                patch: ItemPatch {
                    filters: Some(vec![doc_view::new_effect(VOICE_EFFECT)]),
                    ..ItemPatch::default()
                },
            });
        }
        next = end + 1.0;
        laid += 1;
    }
    if laid > 0 {
        studio.notify("Ta voix est sur la timeline.", false);
    }
}
