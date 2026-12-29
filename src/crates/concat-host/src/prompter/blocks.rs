// SPDX-License-Identifier: AGPL-3.0-or-later
//! The blocks of a timeline the parts of a script go with, in a project
//! whose pictures are not planned sentence by sentence. Each block is made
//! as long as the voice over it, and what comes after it moves along.

use std::cmp::Reverse;

/// Ticks in a second, as a document counts them.
const SECOND: i64 = 705_600_000;
/// What a block lasts past the voice.
const AIR: i64 = SECOND / 2;
/// The shortest a block is made.
const LEAST: i64 = 3 * SECOND;
/// A sound shorter than this is an effect, which goes with its moment. Any
/// other is music, which goes with the block.
const EFFECT: i64 = 3 * SECOND;

/// What a clip is, as far as this goes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// A still picture: it lasts as long as it is told to.
    Still,
    /// Any other picture: footage, a title, a shape, a layer.
    Picture,
    /// Sound alone.
    Sound,
    /// A transition between two clips.
    Passage,
}

/// One clip of the timeline, in ticks.
#[derive(Clone, Debug)]
pub struct Clip {
    /// Its lane, counted from the bottom.
    pub lane: usize,
    /// What it is.
    pub kind: Kind,
    /// Where it starts.
    pub start: i64,
    /// Where it ends.
    pub end: i64,
    /// What the lane calls it.
    pub name: String,
}

impl Clip {
    fn seen(&self) -> bool {
        matches!(self.kind, Kind::Still | Kind::Picture)
    }
}

/// A name as two hands would both write it: no capitals, no accents, no
/// article in front, and nothing past a colon.
pub fn plain(name: &str) -> String {
    let name = name.split(':').next().unwrap_or(name).to_lowercase();
    let letters: String = name
        .chars()
        .map(|c| match c {
            'à' | 'â' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' => 'i',
            'ô' | 'ö' => 'o',
            'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            c if c.is_alphanumeric() => c,
            _ => ' ',
        })
        .collect();
    let mut words: Vec<&str> = letters.split_whitespace().collect();
    if words.len() > 1 && matches!(words[0], "l" | "la" | "le" | "les") {
        words.remove(0);
    }
    words.join(" ")
}

/// The shot the part called `title` goes with: the one at the bottom of the
/// stack where a clip has the part's name. "NIVEAU 1 : ..." is for "Niveau
/// 1, la rumeur".
pub fn block_of(title: &str, clips: &[Clip]) -> Option<usize> {
    let wanted = plain(title);
    if wanted.is_empty() {
        return None;
    }
    let under = |at: i64| {
        clips
            .iter()
            .enumerate()
            .filter(|(_, clip)| clip.seen() && clip.start <= at && at < clip.end)
            .min_by_key(|(_, clip)| clip.lane)
            .map(|(index, _)| index)
    };
    let named = |long: &str, short: &str| long == short || long.starts_with(&format!("{short} "));
    let mut own = Vec::new();
    let mut near = Vec::new();
    for clip in clips.iter().filter(|clip| clip.seen()) {
        let name = plain(&clip.name);
        if name.len() < 3 {
            continue;
        }
        if named(&wanted, &name) {
            own.extend(under(clip.start));
        } else if named(&name, &wanted) {
            near.extend(under(clip.start));
        }
    }
    // Several shots can have the name: a card that says it, then the block
    // to talk over, which is a still and the longest.
    own.into_iter()
        .max_by_key(|index| {
            let clip = &clips[*index];
            (
                clip.kind == Kind::Still,
                clip.end - clip.start,
                Reverse(clip.start),
            )
        })
        .or_else(|| near.into_iter().min_by_key(|index| clips[*index].start))
}

/// Where every clip is once each of `voices`, a block and how long the voice
/// over it is, has the room it takes.
pub fn stretch(clips: &[Clip], voices: &[(usize, i64)], frame: i64) -> Vec<(i64, i64)> {
    let mut now: Vec<(i64, i64)> = clips.iter().map(|clip| (clip.start, clip.end)).collect();
    // The last first: what a block pushes has been seen to already.
    let mut voices = voices.to_vec();
    voices.sort_by_key(|(block, _)| Reverse(clips[*block].start));
    for (block, voice) in voices {
        let (start, end) = now[block];
        let long = end - start;
        let wanted = (voice + AIR + frame - 1) / frame * frame;
        // Room is always made. It is only taken from a still with nothing
        // over it, which is a block waiting for its pictures.
        let bare = clips[block].kind == Kind::Still
            && !clips.iter().zip(&now).any(|(clip, (from, to))| {
                clip.seen() && clip.lane > clips[block].lane && *from < end && *to > start
            });
        let by = if wanted > long || bare {
            wanted.max(LEAST) - long
        } else {
            0
        };
        if by == 0 {
            continue;
        }
        let last = end - 2 * frame;
        for (index, clip) in clips.iter().enumerate() {
            let (from, to) = now[index];
            let middle = (from + to) / 2;
            let along = if clip.kind == Kind::Passage {
                middle
            } else {
                from
            } >= last;
            // What is there when the block ends lasts as long as it does.
            // Music can leave a little before.
            let with_it = match clip.kind {
                Kind::Still | Kind::Picture => to >= last,
                Kind::Sound => to >= end - SECOND / 2 && to - from >= EFFECT,
                Kind::Passage => false,
            };
            if index == block || (with_it && !along) {
                now[index].1 = (to + by).max(from + frame);
            } else if along {
                now[index] = (from + by, to + by);
            }
        }
    }
    now
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: i64 = SECOND / 30;

    fn clip(lane: usize, kind: Kind, start: f64, end: f64, name: &str) -> Clip {
        let ticks = |at: f64| (at * 30.0).round() as i64 * FRAME;
        Clip {
            lane,
            kind,
            start: ticks(start),
            end: ticks(end),
            name: name.to_owned(),
        }
    }

    fn template() -> Vec<Clip> {
        vec![
            clip(0, Kind::Picture, 0.0, 2.0, "DEBUT"),
            clip(0, Kind::Still, 2.0, 22.0, "ACCROCHE : pose tes captures"),
            clip(0, Kind::Still, 22.0, 28.5, "la table"),
            clip(3, Kind::Picture, 22.5, 28.5, "la carte, de face"),
            clip(0, Kind::Picture, 28.5, 34.5, "NIVEAU 1 : change son nom"),
            clip(0, Kind::Still, 34.5, 54.5, "NIVEAU 1 : pose tes captures"),
            clip(5, Kind::Sound, 1.9, 22.1, "Musique"),
            clip(4, Kind::Sound, 21.8, 22.4, "Un bruit"),
            clip(4, Kind::Sound, 22.5, 23.0, "Carte qui glisse"),
            clip(5, Kind::Sound, 34.6, 54.4, "Autre musique"),
        ]
    }

    fn found(title: &str) -> Option<usize> {
        block_of(title, &template())
    }

    #[test]
    fn a_part_finds_the_block_with_its_name() {
        assert_eq!(found("L'accroche"), Some(1));
        assert_eq!(found("Niveau 1, la rumeur"), Some(5));
        assert_eq!(found("La carte"), Some(2));
        assert_eq!(found("Niveau 10"), None);
        assert_eq!(found("La fin"), None);
        assert_eq!(found(""), None);
    }

    #[test]
    fn a_longer_voice_pushes_what_follows() {
        let clips = template();
        let now = stretch(&clips, &[(1, 30 * SECOND), (5, 40 * SECOND)], FRAME);
        let long = |index: usize| (now[index].1 - now[index].0) as f64 / SECOND as f64;
        assert_eq!(long(1), 30.5);
        assert_eq!(long(5), 40.5);
        // Edge to edge still, and the scene after is as long as it was.
        assert_eq!(now[1].1, now[2].0);
        assert_eq!(long(2), 6.5);
        assert_eq!(now[3].0 - now[2].0, clips[3].start - clips[2].start);
        assert_eq!(now[4].1, now[5].0);
        // The music goes on under the voice; an effect does not.
        assert_eq!(now[6].1 - now[1].1, clips[6].end - clips[1].end);
        assert_eq!(now[7], (clips[7].start, clips[7].end));
        assert_eq!(now[8].0 - now[2].0, clips[8].start - clips[2].start);
    }

    #[test]
    fn a_shorter_voice_takes_room_from_a_bare_block_alone() {
        let clips = template();
        let now = stretch(&clips, &[(1, 10 * SECOND), (2, 4 * SECOND)], FRAME);
        assert_eq!(now[1].1 - now[1].0, 21 * SECOND / 2);
        assert_eq!(now[2].1 - now[2].0, clips[2].end - clips[2].start);
        assert_eq!(now[1].1, now[2].0);
        assert_eq!(now[5].1 - now[5].0, 20 * SECOND);
        // Music that leaves a moment before the block still goes with it.
        let now = stretch(&clips, &[(5, 10 * SECOND)], FRAME);
        assert_eq!(now[5].1 - now[9].1, clips[5].end - clips[9].end);
    }
}
