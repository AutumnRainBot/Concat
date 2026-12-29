// SPDX-License-Identifier: AGPL-3.0-or-later
//! The script: what was typed, made into cards of one whole sentence each,
//! and each card broken into lines where a reader breathes.
//!
//! The text is plain. `# Titre (humeur)` starts a part. `(tout bas,
//! lentement : comme un secret)` before a sentence sets its tone, which
//! holds until the next one, and the thought behind it, which does not.
//! `*mot*` is stressed, `…` inside a sentence is a pause, `/` ends a line,
//! `↗` at the end keeps the voice up, and `(3)` alone on a line is three
//! seconds of silence.

use std::collections::HashMap;

use super::widths::ems;

/// A word as it is shown, with what the reader does after it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Word {
    /// The word, its punctuation with it.
    pub text: String,
    /// Said louder than the rest.
    pub strong: bool,
    /// A comma or its like ends it.
    pub comma: bool,
    /// A pause follows it.
    pub pause: bool,
    /// The line was asked to end here.
    pub ends_line: bool,
}

/// One sentence, whole.
#[derive(Clone, Debug, Default)]
pub struct Sentence {
    /// Its place among the sentences.
    pub index: usize,
    /// The part it belongs to.
    pub part: Option<usize>,
    /// The tone to take, as written.
    pub tone: String,
    /// The thought behind it.
    pub idea: String,
    /// What is said.
    pub words: Vec<Word>,
    /// The words alone, lower case: what a take is kept under.
    pub key: String,
    /// How long it is to say.
    pub syllables: f64,
    /// The voice stays up at the end: the next sentence answers.
    pub up: bool,
    /// Silence asked for before it, in seconds.
    pub silence: f64,
    /// The line of the source it was read from, and the words as typed.
    pub line: usize,
    /// The sentence as typed, its tone left out.
    pub raw: String,
    /// To be read slowly.
    pub slow: bool,
    /// Where the cut expects it, in seconds, when a plan came with the
    /// project.
    pub planned: Option<(f64, f64)>,
}

impl Sentence {
    /// The sentence as one line of text.
    pub fn text(&self) -> String {
        self.words
            .iter()
            .map(|word| word.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// What the prompter shows at once.
#[derive(Clone, Debug)]
pub enum Card {
    /// The start of a part.
    Part(usize),
    /// A sentence to read.
    Sentence(Sentence),
}

/// A part of the script.
#[derive(Clone, Debug, Default)]
pub struct Part {
    /// Its title.
    pub title: String,
    /// The mood it is read in.
    pub mood: String,
}

/// The whole script.
#[derive(Clone, Debug, Default)]
pub struct Script {
    /// Every card, in order.
    pub cards: Vec<Card>,
    /// The parts, in order.
    pub parts: Vec<Part>,
    /// How many of the cards are sentences.
    pub sentences: usize,
    /// The plan that came with the project is this script's.
    pub planned: bool,
}

/// Where the cut expects each sentence, by its key.
pub type Plan = Vec<(String, f64, f64)>;

const VOWELS: &str = "aeiouyàâäéèêëîïôöùûüœ";
const LETTERS: &str = "abcdefghijklmnopqrstuvwxyz0123456789àâäçéèêëîïôöùûüœ";

/// The words alone, lower case and a space between them.
pub fn key_of(text: &str) -> String {
    let mut out = String::new();
    let mut gap = false;
    for c in text.to_lowercase().chars() {
        if LETTERS.contains(c) {
            if gap && !out.is_empty() {
                out.push(' ');
            }
            gap = false;
            out.push(c);
        } else {
            gap = true;
        }
    }
    out
}

/// How many syllables a word has, near enough.
pub fn syllables(word: &str) -> f64 {
    let word: String = word
        .to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_digit() || LETTERS.contains(*c))
        .collect();
    if word.is_empty() {
        return 0.0;
    }
    if word.chars().all(|c| c.is_ascii_digit()) {
        return (1 + word.len()).min(6) as f64;
    }
    let mut count = 0;
    let mut inside = false;
    for c in word.chars() {
        let vowel = VOWELS.contains(c);
        if vowel && !inside {
            count += 1;
        }
        inside = vowel;
    }
    let mut count = count.max(1);
    if count > 1 {
        for end in ["ent", "es", "e"] {
            if let Some(stem) = word.strip_suffix(end)
                && stem.chars().last().is_some_and(|c| !VOWELS.contains(c))
            {
                count -= 1;
                break;
            }
        }
    }
    f64::from(count)
}

fn capital(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// Whether a word in brackets reads as a tone rather than as an aside.
fn is_tone(text: &str) -> bool {
    const STEMS: &[&str] = &[
        "bas",
        "lent",
        "secret",
        "chuchot",
        "sérieu",
        "serieu",
        "grave",
        "inqui",
        "doux",
        "tendre",
        "calme",
        "amus",
        "sourire",
        "drôle",
        "drole",
        "moque",
        "étonn",
        "etonn",
        "surpris",
        "intrigu",
        "curieu",
        "myst",
        "expliqu",
        "posé",
        "pose",
        "tranquille",
        "normal",
        "fort",
        "vite",
        "rapide",
        "énerv",
        "enerv",
        "triste",
        "content",
        "joyeu",
        "peur",
        "excit",
        "accueil",
    ];
    let text = text.to_lowercase();
    STEMS.iter().any(|stem| text.contains(stem))
}

/// The bracketed start of `text`, and what follows it.
fn bracketed(text: &str) -> Option<(&str, &str)> {
    let inner = text.strip_prefix('(')?;
    let end = inner.find(['(', ')'])?;
    inner[end..]
        .strip_prefix(')')
        .map(|rest| (&inner[..end], rest.trim_start()))
}

/// A line that is only a silence, in seconds.
fn silence_line(line: &str) -> Option<f64> {
    let inner = line
        .strip_prefix(['(', '['])?
        .strip_suffix([')', ']'])?
        .trim()
        .to_lowercase();
    let (named, rest) = match inner
        .strip_prefix("silence")
        .or_else(|| inner.strip_prefix("pause"))
    {
        Some(rest) => (true, rest.trim()),
        None => (false, inner.as_str()),
    };
    let number = rest.strip_suffix('s').unwrap_or(rest).trim();
    if number.is_empty() {
        return named.then_some(2.0);
    }
    if !number
        .chars()
        .all(|c| c.is_ascii_digit() || c == ',' || c == '.')
    {
        return None;
    }
    number.replace(',', ".").parse().ok()
}

fn starts_upper(text: &str) -> bool {
    text.trim_start_matches(|c: char| c.is_whitespace() || "«\"“(*–—-".contains(c))
        .chars()
        .next()
        .is_some_and(|c| c.is_uppercase() || c.is_ascii_digit())
}

/// The last word of `text` with its full stop, brackets and quotes before
/// it left out.
fn last_word(text: &str) -> &str {
    text.rsplit(|c: char| c.is_whitespace() || "«\"(".contains(c))
        .next()
        .unwrap_or("")
}

fn count_words(text: &str) -> usize {
    text.split_whitespace().count()
}

/// A line cut into whole sentences. "M. Fuji", "etc. et" and "Et là...
/// Rien" are not ends; a tone in the middle of a line is one.
fn sentences(line: &str) -> Vec<String> {
    let chars: Vec<char> = line.chars().collect();
    let text = |a: usize, b: usize| chars[a..b].iter().collect::<String>();
    let mut out = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < chars.len() {
        // The mark that may end a sentence.
        let dots = chars[i..].iter().take_while(|c| **c == '.').count();
        let mark = if dots >= 3 {
            dots
        } else if chars[i] == '…' {
            1
        } else {
            chars[i..]
                .iter()
                .take_while(|c| ".!?".contains(**c))
                .count()
        };
        if mark == 0 {
            i += 1;
            continue;
        }
        let ellipsis = dots >= 3 || chars[i] == '…';
        let ended = i + mark;
        // Closing quotes, brackets and the arrow belong to it.
        let mut at = ended;
        let mut closed = false;
        loop {
            let mut next = at;
            while next < chars.len() && chars[next].is_whitespace() {
                next += 1;
            }
            if next < chars.len() && chars[next] == '»' {
                at = next + 1;
                closed = true;
            } else if at < chars.len() && "\"”)*".contains(chars[at]) {
                closed |= chars[at] != '*';
                at += 1;
            } else {
                break;
            }
        }
        let mut arrow = at;
        while arrow < chars.len() && chars[arrow].is_whitespace() {
            arrow += 1;
        }
        if arrow < chars.len() && "↗↘".contains(chars[arrow]) {
            at = arrow + 1;
        }
        let mut next = at;
        while next < chars.len() && chars[next].is_whitespace() {
            next += 1;
        }
        i = ended;
        if next == at || next >= chars.len() || "»↗↘".contains(chars[next]) {
            continue;
        }
        let before = text(start, ended);
        let before = before.trim();
        let after = text(next, chars.len());
        let toned = bracketed(&after).is_some_and(|(tone, rest)| {
            (2..=80).contains(&tone.chars().count()) && !rest.is_empty() && is_tone(tone)
        });
        if !toned {
            let upper = starts_upper(&after);
            let coming = after
                .split(['.', '!', '?', '…'])
                .next()
                .map_or(0, count_words);
            let last = last_word(before);
            if ellipsis && (!upper || count_words(before) < 6 || coming < 6)
                || matches!(
                    last,
                    "M." | "MM."
                        | "Mr."
                        | "Mrs."
                        | "Dr."
                        | "Pr."
                        | "St."
                        | "Ste."
                        | "Lt."
                        | "Mme."
                        | "Mlle."
                )
                || before.ends_with('.')
                    && before.len() > 1
                    && before[..before.len() - 1]
                        .chars()
                        .all(|c| c.is_ascii_digit())
            {
                continue;
            }
            let short = last.to_lowercase();
            if !upper
                && (closed
                    || matches!(
                        short.as_str(),
                        "etc."
                            | "cf."
                            | "vs."
                            | "ex."
                            | "env."
                            | "no."
                            | "vol."
                            | "chap."
                            | "missingno."
                    )
                    || short.len() == 2 && short.as_bytes()[0].is_ascii_lowercase())
            {
                continue;
            }
        }
        let piece = text(start, next);
        if !piece.trim().is_empty() {
            out.push(piece.trim().to_owned());
        }
        start = next;
        i = next;
    }
    let piece = text(start, chars.len());
    if !piece.trim().is_empty() {
        out.push(piece.trim().to_owned());
    }
    out
}

/// "Pourquoi il existe ?" goes down at the end; "Tu te rappelles ?" goes up.
fn asks_what(text: &str) -> bool {
    let lower = text.to_lowercase();
    let mut rest = lower.trim_start_matches(|c: char| c.is_whitespace() || "«\"“(*".contains(c));
    'more: loop {
        for word in [
            "et", "mais", "ou", "alors", "donc", "bon", "sauf que", "du coup",
        ] {
            if let Some(after) = rest.strip_prefix(word)
                && after.starts_with([' ', ',', '…'])
            {
                rest = after.trim_start_matches([' ', ',', '…']);
                continue 'more;
            }
        }
        break;
    }
    let asked = |rest: &str| {
        [
            "pourquoi",
            "comment",
            "quoi",
            "qui",
            "que",
            "qu'",
            "quand",
            "où",
            "combien",
            "quel",
            "quelle",
            "quels",
            "quelles",
            "c'est quoi",
            "c'est qui",
        ]
        .iter()
        .any(|word| {
            rest.strip_prefix(word)
                .is_some_and(|after| !after.chars().next().is_some_and(char::is_alphabetic))
        })
    };
    if asked(rest) {
        return true;
    }
    [
        "à", "de", "d'", "avec", "pour", "dans", "sur", "par", "en", "depuis", "jusqu'à", "jusqu'",
    ]
    .iter()
    .any(|word| {
        rest.strip_prefix(word)
            .is_some_and(|after| asked(after.trim_start()))
    })
}

/// A sentence as its words.
fn words(text: &str) -> Vec<Word> {
    // The stressed ones are marked one by one.
    let mut marked = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('*') {
        let Some(close) = rest[open + 1..].find('*').filter(|len| *len > 0) else {
            break;
        };
        marked.push_str(&rest[..open]);
        let inner = &rest[open + 1..open + 1 + close];
        let inner: Vec<String> = inner
            .split_whitespace()
            .map(|word| format!("\u{1}{word}"))
            .collect();
        marked.push_str(&inner.join(" "));
        rest = &rest[open + 1 + close + 1..];
    }
    marked.push_str(rest);
    // French punctuation holds on to the word before it.
    let mut spaced = String::new();
    let chars: Vec<char> = marked.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_whitespace() {
            let mut next = i;
            while next < chars.len() && chars[next].is_whitespace() {
                next += 1;
            }
            let glued =
                next < chars.len() && "?!:;»".contains(chars[next]) || spaced.ends_with('«');
            spaced.push(if glued { '\u{a0}' } else { ' ' });
            i = next;
        } else {
            spaced.push(chars[i]);
            i += 1;
        }
    }
    let mut out: Vec<Word> = Vec::new();
    for word in spaced.split(' ').filter(|word| !word.is_empty()) {
        if word == "/" {
            if let Some(last) = out.last_mut() {
                last.ends_line = true;
            }
            continue;
        }
        let strong = word.contains('\u{1}');
        let mut word = word.replace('\u{1}', "");
        let bare = word.trim_end_matches(['»', '"']);
        let comma =
            bare.ends_with([',', ';', ':']) && word.chars().count() - bare.chars().count() < 2;
        let mut pause = false;
        if let Some(cut) = word
            .strip_suffix('…')
            .or_else(|| word.strip_suffix("..."))
            .map(str::to_owned)
        {
            pause = true;
            word = cut;
            if word.is_empty() {
                if let Some(last) = out.last_mut() {
                    last.pause = true;
                }
                continue;
            }
        }
        out.push(Word {
            text: word,
            strong,
            comma,
            pause,
            ends_line: false,
        });
    }
    out
}

impl Script {
    /// Reads a script, and lays the project's plan over it when most of the
    /// plan is still in it.
    pub fn read(source: &str, plan: &Plan) -> Script {
        let mut script = Script::default();
        let mut part = None;
        let mut tone = String::new();
        let mut idea = String::new();
        let mut silence = 0.0;
        let mut seen: HashMap<String, usize> = HashMap::new();
        for (number, line) in source.split('\n').enumerate() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('#') {
                let title = line.trim_start_matches('#').trim();
                let (title, mood) = match title
                    .strip_suffix(')')
                    .and_then(|open| open.rsplit_once('('))
                    .filter(|(_, mood)| !mood.contains(')'))
                {
                    Some((title, mood)) => (title.trim(), capital(mood.trim())),
                    None => (title, String::new()),
                };
                script.parts.push(Part {
                    title: title.to_owned(),
                    mood,
                });
                part = Some(script.parts.len() - 1);
                script.cards.push(Card::Part(script.parts.len() - 1));
                tone.clear();
                idea.clear();
                continue;
            }
            if let Some(seconds) = silence_line(line) {
                silence += seconds;
                continue;
            }
            for (at, piece) in sentences(line).into_iter().enumerate() {
                let mut piece = piece.as_str();
                for dash in ["- ", "– ", "— ", "• "] {
                    if let Some(rest) = piece.strip_prefix(dash) {
                        piece = rest.trim_start();
                        break;
                    }
                }
                if let Some((words, rest)) = bracketed(piece)
                    && (at == 0 || is_tone(words))
                {
                    let (first, second) = words.split_once(':').unwrap_or((words, ""));
                    tone = capital(first.trim());
                    idea = capital(second.trim());
                    piece = rest;
                }
                let raw = piece.trim();
                if raw.is_empty() {
                    continue;
                }
                let closing = |c: char| c.is_whitespace() || "»\")".contains(c);
                let (said, up) = if let Some(said) = raw.strip_suffix('↗') {
                    (said.trim_end(), true)
                } else if let Some(said) = raw.strip_suffix('↘') {
                    (said.trim_end(), false)
                } else {
                    let end = raw.trim_end_matches(closing);
                    (
                        raw,
                        end.ends_with('…')
                            || end.ends_with("...")
                            || end.ends_with('?') && !asks_what(raw),
                    )
                };
                let mut said_words = words(said);
                let Some(last) = said_words.last_mut() else {
                    continue;
                };
                last.pause = false;
                let mut sentence = Sentence {
                    words: said_words,
                    ..Sentence::default()
                };
                sentence.key = key_of(&sentence.text());
                if sentence.key.is_empty() {
                    continue;
                }
                let times = seen.entry(sentence.key.clone()).or_default();
                *times += 1;
                if *times > 1 {
                    sentence.key = format!("{}#{times}", sentence.key);
                }
                sentence.syllables = sentence
                    .words
                    .iter()
                    .map(|word| syllables(&word.text))
                    .sum::<f64>()
                    .max(1.0);
                let lower = tone.to_lowercase();
                let end = said.trim_end_matches(closing);
                sentence.idea = if !idea.is_empty() {
                    std::mem::take(&mut idea)
                } else if end.ends_with('?') && up {
                    "Ta voix monte à la fin".to_owned()
                } else if end.ends_with('!')
                    && !["bas", "secret", "chuchot", "doux", "calme", "lent"]
                        .iter()
                        .any(|stem| lower.contains(stem))
                {
                    "Plus fort".to_owned()
                } else {
                    String::new()
                };
                sentence.index = script.sentences;
                sentence.part = part;
                sentence.slow = lower.contains("lent");
                sentence.tone.clone_from(&tone);
                sentence.up = up;
                sentence.silence = std::mem::take(&mut silence);
                sentence.line = number;
                sentence.raw = raw.to_owned();
                script.sentences += 1;
                script.cards.push(Card::Sentence(sentence));
            }
        }
        script.lay(plan);
        script
    }

    /// Gives each sentence its place in the cut, when this is the script
    /// the cut was made to.
    fn lay(&mut self, plan: &Plan) {
        let places: HashMap<&str, usize> = plan
            .iter()
            .enumerate()
            .map(|(at, entry)| (entry.0.as_str(), at))
            .collect();
        let known = self
            .iter()
            .filter(|sentence| places.contains_key(sentence.key.as_str()))
            .count();
        self.planned = !plan.is_empty() && known as f64 >= 0.6 * plan.len() as f64;
        if !self.planned {
            return;
        }
        let same = self.sentences == plan.len();
        for card in &mut self.cards {
            if let Card::Sentence(sentence) = card {
                let at = places
                    .get(sentence.key.as_str())
                    .copied()
                    .or_else(|| same.then_some(sentence.index));
                sentence.planned = at.map(|at| (plan[at].1, plan[at].2));
            }
        }
    }

    /// The sentences, in order.
    pub fn iter(&self) -> impl Iterator<Item = &Sentence> {
        self.cards.iter().filter_map(|card| match card {
            Card::Sentence(sentence) => Some(sentence),
            Card::Part(_) => None,
        })
    }

    /// The sentence on a card, when it holds one.
    pub fn sentence(&self, card: usize) -> Option<&Sentence> {
        match self.cards.get(card)? {
            Card::Sentence(sentence) => Some(sentence),
            Card::Part(_) => None,
        }
    }

    /// The card a sentence is on.
    pub fn card_of(&self, index: usize) -> Option<usize> {
        self.cards
            .iter()
            .position(|card| matches!(card, Card::Sentence(sentence) if sentence.index == index))
    }

    /// Every word there is to say.
    pub fn words(&self) -> usize {
        self.iter().map(|sentence| sentence.words.len()).sum()
    }
}

// ----- The lines: one is what is said in a breath -----

/// Words a line does not end on.
const SMALL: &[&str] = &[
    "le", "la", "les", "l'", "un", "une", "des", "de", "du", "d'", "à", "au", "aux", "et", "ou",
    "que", "qu'", "qui", "en", "je", "j'", "tu", "t'", "il", "elle", "on", "dans", "sur", "pour",
    "par", "sans", "ce", "c'", "cet", "cette", "ces", "mon", "ma", "mes", "ton", "ta", "tes",
    "son", "sa", "ses", "pas", "plus", "très", "si", "te", "me", "se", "s'", "y", "ne", "n'", "où",
    "avec", "comme", "mais", "donc", "chaque", "quand", "t'as", "t'es", "est", "sont", "notre",
    "leur", "même", "d'un", "d'une",
];
/// Words a line starts well on.
const LINKS: &[&str] = &[
    "comment", "pourquoi", "et", "ou", "mais", "donc", "car", "que", "qui", "où", "parce", "pour",
    "quand", "si", "comme", "alors", "sans", "puis", "sauf", "celui", "celle", "dont", "lorsque",
    "puisque",
];
/// Words a line starts on when it must.
const PREPOSITIONS: &[&str] = &[
    "dans", "avec", "à", "au", "aux", "de", "du", "des", "sur", "sous", "par", "chez", "vers",
    "devant", "depuis", "en", "entre",
];

fn starts_line(word: &str) -> f64 {
    let word = word.to_lowercase();
    if LINKS.contains(&word.as_str())
        || ["qu'", "jusqu'"].iter().any(|start| {
            word.strip_prefix(start)
                .is_some_and(|rest| !rest.is_empty())
        })
    {
        1.0
    } else if PREPOSITIONS.contains(&word.as_str())
        || word.strip_prefix("d'").is_some_and(|rest| !rest.is_empty())
    {
        1.9
    } else {
        4.0
    }
}

/// The space between two words, in ems: wider when read slowly.
pub fn space(slow: bool) -> f64 {
    if slow { 0.42 } else { 0.25 }
}

fn width(word: &Word, slow: bool) -> f64 {
    ems(&word.text, word.strong) * if slow { 1.02 } else { 1.0 }
}

/// The room the "pause" mark takes in a line, in ems.
pub const PAUSE_MARK: f64 = 1.9;

/// Where the lines of `words` end, for lines at most `most` ems wide and
/// `soft` letters long when they can be.
fn breaks(words: &[Word], most: f64, soft: f64, slow: bool) -> Vec<usize> {
    let count = words.len();
    let gap = space(slow);
    // Asked for longer lines, a comma is no longer worth one of its own.
    let ease = (33.0 / soft).powi(4);
    let wide: Vec<f64> = words.iter().map(|word| width(word, slow)).collect();
    let mut best = vec![(0.0f64, 0usize); count + 1];
    for end in 1..=count {
        best[end] = (1e9, end - 1);
        let mut w = -gap;
        let mut chars = -1.0f64;
        for start in (0..end).rev() {
            w += wide[start]
                + gap
                + if words[start].pause && start < end - 1 {
                    PAUSE_MARK
                } else {
                    0.0
                };
            chars += words[start].text.chars().count() as f64 + 1.0;
            if w > most && end - start > 1 || start < end - 1 && words[start].ends_line {
                break;
            }
            let mut cost = 0.55 * soft / 33.0
                + if chars > soft {
                    ((chars - soft) / 6.0).powi(2)
                } else {
                    0.0
                };
            let last = &words[end - 1];
            if end < count {
                if !(last.comma || last.ends_line || last.pause) {
                    cost += starts_line(&words[end].text);
                    // "Vol / ou Téléport," is one breath, not two.
                    if ["et", "ou", "ni"].contains(&words[end].text.to_lowercase().as_str()) {
                        let mut pair = 0;
                        for word in &words[end..] {
                            pair += word.text.chars().count() + 1;
                            if word.comma || word.pause {
                                break;
                            }
                        }
                        if pair <= 16 {
                            cost += 2.4;
                        }
                    }
                    if SMALL.contains(&last.text.to_lowercase().as_str()) {
                        cost += 4.0;
                    }
                }
                if last.pause {
                    cost += 2.4;
                }
            }
            if chars < 11.0
                && !(last.comma && end < count)
                && !(end == count && start == 0)
                && !(end == count && start > 0 && words[start - 1].comma)
            {
                cost += 1.3;
            }
            let mut run = 0.0;
            for word in &words[start..end - 1] {
                run += word.text.chars().count() as f64 + 1.0;
                if word.comma {
                    cost += ease * if run <= 13.0 { 0.2 } else { 1.15 };
                    run = 0.0;
                }
            }
            if best[start].0 + cost < best[end].0 {
                best[end] = (best[start].0 + cost, start);
            }
        }
    }
    let mut out = Vec::new();
    let mut end = count;
    while end > 0 {
        out.push(end);
        end = best[end].1;
    }
    out.reverse();
    out
}

/// A sentence laid out: its lines, how big, and what is said in a breath.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    /// The size of the letters, in pixels.
    pub size: f64,
    /// The lines.
    pub lines: Vec<Vec<Word>>,
    /// The syllables of each run of words said without stopping, and what
    /// ends it: 0 the end of a line, 1 a comma, 2 a pause.
    pub groups: Vec<(f64, u8)>,
}

/// The height of a line, in ems.
pub fn leading(slow: bool) -> f64 {
    if slow { 1.52 } else { 1.36 }
}

impl Layout {
    /// Lays a sentence out in `room` pixels by `height`, at most `size`
    /// big: smaller until all of it shows. A line is as long as what is said
    /// in a breath; a long sentence in a low room has longer ones, when that
    /// keeps the letters larger.
    pub fn of(sentence: &Sentence, room: f64, height: f64, size: f64) -> Layout {
        let (mut lines, mut best) = Self::filled(sentence, room, height, size, 33.0);
        for soft in [40.0, 48.0, 58.0] {
            if best >= size * 0.93 {
                break;
            }
            let (wider, bigger) = Self::filled(sentence, room, height, size, soft);
            if bigger > best * 1.08 {
                (lines, best) = (wider, bigger);
            }
        }
        let mut groups = Vec::new();
        let mut run = 0.0;
        for line in &lines {
            for (at, word) in line.iter().enumerate() {
                run += syllables(&word.text);
                if word.comma || word.pause || at + 1 == line.len() {
                    let ends = if word.pause { 2 } else { u8::from(word.comma) };
                    groups.push((f64::max(0.5, run), ends));
                    run = 0.0;
                }
            }
        }
        Layout {
            size: best,
            lines,
            groups,
        }
    }

    /// The lines of a sentence and the size they fit at, for lines of about
    /// `soft` letters.
    fn filled(
        sentence: &Sentence,
        room: f64,
        height: f64,
        size: f64,
        soft: f64,
    ) -> (Vec<Vec<Word>>, f64) {
        let most = room.min(size * 19.5 * soft / 33.0);
        let mut size = size;
        let mut lines: Vec<Vec<Word>> = Vec::new();
        for _ in 0..24 {
            lines.clear();
            let mut from = 0;
            for end in breaks(&sentence.words, most / size, soft, sentence.slow) {
                lines.push(sentence.words[from..end].to_vec());
                from = end;
            }
            let widest = lines
                .iter()
                .map(|line| {
                    line.iter()
                        .map(|word| {
                            width(word, sentence.slow) + if word.pause { PAUSE_MARK } else { 0.0 }
                        })
                        .sum::<f64>()
                        + (line.len() as f64 - 1.0) * space(sentence.slow)
                        + 0.9
                })
                .fold(0.0, f64::max);
            if lines.len() as f64 * leading(sentence.slow) * size <= height && widest * size <= room
            {
                break;
            }
            size *= 0.96;
        }
        (lines, size)
    }
}
