// SPDX-License-Identifier: AGPL-3.0-or-later

//! A voice laid on a timeline whose pictures are not planned sentence by
//! sentence: one file for each part of the script. A part goes over the
//! block of the timeline that has its name, which is made as long as it is;
//! the others go one after the other from the playhead.

use std::path::{Path, PathBuf};

use concat_doc::commands::{ClipMove, Command, Edge, ItemPatch};
use concat_doc::model::{ItemId, LaneId, Media, MediaId, Model, SequenceId};
use concat_doc::{Tick, TickDur};
use concat_host::media;
use concat_host::prompter::blocks::{self, Clip};

use crate::doc_view::{self, Kind};
use crate::studio::Studio;

/// Where the voice effect of the episodes lives, when the project has it.
const EFFECT: &str = "icebug.voix";

/// One part of the script, said.
struct Part {
    title: String,
    path: String,
    /// How long it is, in ticks.
    long: i64,
    /// The clip at the bottom of its block.
    block: Option<ItemId>,
}

/// What `blocks` needs to know of a sequence's clips, and whose they are.
fn clips(doc: &Model, sequence: SequenceId) -> (Vec<ItemId>, Vec<Clip>) {
    let lanes = doc_view::lanes_of(doc, sequence);
    doc_view::items_of(doc, sequence)
        .into_iter()
        .map(|(id, item)| {
            let clip = Clip {
                lane: lanes
                    .iter()
                    .position(|lane| *lane == item.lane)
                    .unwrap_or_default(),
                kind: match doc_view::kind(doc, item) {
                    Kind::Image => blocks::Kind::Still,
                    Kind::Audio | Kind::SoundLayer => blocks::Kind::Sound,
                    Kind::Transition => blocks::Kind::Passage,
                    _ => blocks::Kind::Picture,
                },
                start: item.start.get(),
                end: doc_view::end(item).get(),
                name: item.name.to_string(),
            };
            (id, clip)
        })
        .unzip()
}

/// Makes each part's block as long as its voice, as one edit.
fn make_room(studio: &mut Studio, parts: &[Part]) {
    let doc = studio.committed();
    let Some(sequence) = doc_view::showing(doc) else {
        return;
    };
    let rate = doc_view::frame_rate(doc);
    let frame = concat_doc::TICKS_PER_SECOND * i64::from(rate.den()) / i64::from(rate.num());
    let (ids, clips) = clips(doc, sequence);
    let voices: Vec<(usize, i64)> = parts
        .iter()
        .filter_map(|part| {
            let block = part.block?;
            Some((ids.iter().position(|id| *id == block)?, part.long))
        })
        .collect();
    let now = blocks::stretch(&clips, &voices, frame.max(1));
    let trims = |longer: bool| {
        ids.iter()
            .zip(&clips)
            .zip(&now)
            .filter_map(move |((item, clip), (from, to))| {
                let by = (to - from) - (clip.end - clip.start);
                (by != 0 && (by > 0) == longer).then(|| Command::TrimClip {
                    item: *item,
                    edge: Edge::Tail,
                    delta: TickDur::new(by),
                    ripple: false,
                })
            })
            .collect::<Vec<_>>()
    };
    let moves: Vec<ClipMove> = ids
        .iter()
        .zip(&clips)
        .zip(&now)
        .filter(|((_, clip), (from, _))| *from != clip.start)
        .map(|((item, _), (from, _))| ClipMove {
            item: *item,
            start: Tick::new(*from),
            lane: None,
        })
        .collect();
    // Shorter first, longer last: nothing is ever over its neighbour.
    let mut commands = trims(false);
    if !moves.is_empty() {
        commands.push(Command::MoveClips { moves });
    }
    commands.extend(trims(true));
    if !commands.is_empty() {
        studio.apply(Command::Batch { commands });
    }
}

/// The lowest lane without a picture on it that is free for all of
/// `spans`.
fn voice_lane(doc: &Model, spans: &[(Tick, Tick)]) -> Option<LaneId> {
    doc_view::lanes(doc).into_iter().find(|lane| {
        doc_view::on_lane(doc, *lane).all(|(_, item)| {
            matches!(doc_view::kind(doc, item), Kind::Audio)
                && spans
                    .iter()
                    .all(|(from, to)| doc_view::end(item) <= *from || item.start >= *to)
        })
    })
}

/// Lays each part of a voice down, in place of the one laid before.
pub(super) fn lay(studio: &mut Studio, files: Vec<(String, PathBuf)>) {
    // The files, into the bin; the ones of the time before, out of it.
    // Those stay on disk, and undo brings them back.
    let mut commands: Vec<Command> = doc_view::bin(studio.committed())
        .filter(|(_, media)| {
            files.iter().enumerate().any(|(number, (_, path))| {
                media.name.starts_with(&format!("Voix {} ", number + 1))
                    && Path::new(&media.path).parent() == path.parent()
            })
        })
        .map(|(media, _)| Command::RemoveMedia { media })
        .collect();
    let mut parts = Vec::new();
    for (number, (title, path)) in files.into_iter().enumerate() {
        let summary = match media::probe(&path.to_string_lossy()) {
            Ok(summary) => summary,
            Err(error) => {
                studio.notify(&error, true);
                continue;
            }
        };
        parts.push(Part {
            path: summary.path.clone(),
            long: doc_view::dur(summary.duration.unwrap_or(0.0)).get(),
            block: None,
            title: title.clone(),
        });
        commands.push(Command::AddMedia {
            media: Media {
                name: format!("Voix {} {title}", number + 1).trim_end().to_owned(),
                ..summary.to_new_media()
            },
        });
    }
    if parts.is_empty() {
        return;
    }
    studio.apply(Command::Batch { commands });

    // The timeline with the parts' blocks: the one showing, if it has any.
    let doc = studio.committed();
    let shown = doc_view::showing(doc);
    let found = shown
        .into_iter()
        .chain(doc.sequences.ids())
        .find_map(|sequence| {
            let (ids, clips) = clips(doc, sequence);
            let blocks: Vec<Option<ItemId>> = parts
                .iter()
                .map(|part| blocks::block_of(&part.title, &clips).map(|block| ids[block]))
                .collect();
            blocks
                .iter()
                .any(Option::is_some)
                .then_some((sequence, blocks))
        });
    let fitted = found.is_some();
    if let Some((sequence, blocks)) = found {
        if Some(sequence) != shown {
            studio.apply(Command::SelectTimeline { sequence });
        }
        for (part, block) in parts.iter_mut().zip(blocks) {
            part.block = block;
        }
        make_room(studio, &parts);
    }

    // The voice, all of it on one lane if one is free.
    let doc = studio.committed();
    let mut next = doc_view::tick(f64::from(studio.playhead.max(0.0)));
    let spans: Vec<(Tick, Tick)> = parts
        .iter()
        .map(|part| {
            let from = part
                .block
                .and_then(|block| doc_view::item(doc, block))
                .map_or(next, |item| item.start);
            let to = from + TickDur::new(part.long);
            next = to + doc_view::dur(1.0);
            (from, to)
        })
        .collect();
    let files: Vec<Option<MediaId>> = parts
        .iter()
        .map(|part| doc_view::media_at_path(doc, &part.path).map(|(id, _)| id))
        .collect();
    let one = voice_lane(doc, &spans);
    let commands: Vec<Command> = files
        .iter()
        .zip(&spans)
        .filter_map(|(media, span)| {
            let media = (*media)?;
            Some(match one.or_else(|| voice_lane(doc, &[*span])) {
                Some(lane) => Command::AddClip {
                    media,
                    lane,
                    start: span.0,
                    ripple: false,
                },
                None => Command::AddClipAtFirstFree {
                    media,
                    start: span.0,
                },
            })
        })
        .collect();
    studio.apply(Command::Batch { commands });

    if concat_effects::Catalogue::builtin().get(EFFECT).is_some() {
        let doc = studio.committed();
        let commands: Vec<Command> = doc_view::items(doc)
            .into_iter()
            .filter(|(_, item)| {
                files.contains(&doc_view::media_id(item)) && item.filters.is_empty()
            })
            .map(|(item, _)| Command::UpdateClip {
                item,
                patch: ItemPatch {
                    filters: Some(vec![doc_view::new_effect(EFFECT)]),
                    ..ItemPatch::default()
                },
            })
            .collect();
        if !commands.is_empty() {
            studio.apply(Command::Batch { commands });
        }
    }
    studio.notify(
        if fitted {
            "Ta voix est posée. Chaque bloc a pris sa longueur."
        } else {
            "Ta voix est sur la timeline."
        },
        false,
    );
}
