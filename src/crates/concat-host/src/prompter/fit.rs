// SPDX-License-Identifier: AGPL-3.0-or-later
//! The cut fitted to the voice: every shot, sound, title and piece of music
//! follows the reader's own pace, sentence by sentence.
//!
//! The project's file is changed, not the open document: the pictures of a
//! whole episode move at once, and the project is opened again after. The
//! plan is given back with the places the sentences have now, so the voice
//! can be recorded again in part and fitted again from there.

use serde_json::{Map, Value, json};

/// Ticks in a second, as project files count them.
const SECOND: i64 = 705_600_000;
/// And in a frame of the thirty a second this is cut at.
const FRAME: i64 = SECOND / 30;

/// A sentence, for the fit.
#[derive(Clone, Copy, Debug)]
pub struct Spoken {
    /// Where the cut has it now.
    pub planned: Option<(f64, f64)>,
    /// How long it takes the reader; what the cut gives it when it has not
    /// been said yet.
    pub seconds: Option<f64>,
}

/// Planned time to spoken time.
#[derive(Clone, Debug, Default)]
pub struct Curve {
    from: Vec<f64>,
    to: Vec<f64>,
    /// Where each sentence starts now, and how long it is.
    pub places: Vec<(f64, f64)>,
}

/// To the nearest whole, a half to the even one, as the first version of
/// this did it.
fn round(x: f64) -> i64 {
    x.round_ties_even() as i64
}

fn seconds(ticks: i64) -> f64 {
    ticks as f64 / SECOND as f64
}

fn on_frame(at: f64) -> i64 {
    round(at * 30.0) * FRAME
}

impl Curve {
    /// The curve through every sentence.
    pub fn of(spoken: &[Spoken]) -> Curve {
        let mut curve = Curve {
            from: vec![0.0],
            to: vec![0.0],
            places: Vec::new(),
        };
        let (mut planned_end, mut spoken_end) = (0.0, 0.0);
        for sentence in spoken {
            match sentence.planned {
                Some((from, to)) if from >= planned_end - 0.01 => {
                    let length = sentence.seconds.unwrap_or(to - from);
                    let start = spoken_end + (from - planned_end);
                    curve.places.push((start, length));
                    curve.from.extend([from, to]);
                    curve.to.extend([start, start + length]);
                    planned_end = to;
                    spoken_end = start + length;
                }
                _ => {
                    // A sentence added since: the shot on screen lasts longer.
                    let length = sentence.seconds.unwrap_or(0.0);
                    let start = spoken_end + if length > 0.0 { 0.5 } else { 0.0 };
                    curve.places.push((start, length));
                    spoken_end = start + length;
                    curve.from.push(planned_end);
                    curve.to.push(spoken_end);
                }
            }
        }
        curve
    }

    /// Where planned time `at` is now.
    pub fn at(&self, at: f64) -> f64 {
        let last = self.from.len() - 1;
        if at >= self.from[last] {
            return self.to[last] + at - self.from[last];
        }
        let next = self.from.partition_point(|from| *from <= at);
        let i = next.saturating_sub(1);
        let (x0, y0) = (self.from[i], self.to[i]);
        let (x1, y1) = (self.from[i + 1], self.to[i + 1]);
        if x1 > x0 {
            y0 + (at - x0) * (y1 - y0) / (x1 - x0)
        } else {
            y0
        }
    }
}

/// The voice, as the project will know it.
pub struct Voice<'a> {
    /// Its file.
    pub path: &'a str,
    /// Its length in samples, and how many a second.
    pub samples: usize,
    /// Samples a second.
    pub rate: u32,
}

/// What the voice is called in the project, and what is replaced by the
/// next one.
pub const VOICE: &str = "Ma voix";

fn number(item: &Value, key: &str) -> i64 {
    item.get(key).and_then(Value::as_i64).unwrap_or(0)
}

fn media_of(item: &Value) -> Option<String> {
    item.pointer("/content/media/media")?
        .as_str()
        .map(str::to_owned)
}

fn speed_of(item: &Value) -> f64 {
    let speed = item.pointer("/content/media/time/linear/speed");
    match speed {
        Some(speed) => number(speed, "num") as f64 / number(speed, "den").max(1) as f64,
        None => 1.0,
    }
}

fn divisor(a: i64, b: i64) -> i64 {
    if b == 0 { a } else { divisor(b, a % b) }
}

/// Sets a clip's speed, never faster than asked: a clip read past the end
/// of its file is not drawn. A speed next to its own is left at that, unless
/// it has to be `exact`. Gives back the speed it has.
fn set_speed(item: &mut Value, speed: f64, exact: bool) -> f64 {
    let Some(media) = item
        .pointer_mut("/content/media")
        .and_then(Value::as_object_mut)
    else {
        return 1.0;
    };
    if !exact && (speed - 1.0).abs() < 0.004 {
        media.remove("time");
        return 1.0;
    }
    let num = ((speed * 2000.0 + 1e-6) as i64).max(1);
    let by = divisor(num, 2000);
    let (num, den) = (num / by, 2000 / by);
    media.insert(
        "time".to_owned(),
        json!({"linear": {"speed": {"num": num, "den": den}}}),
    );
    num as f64 / den as f64
}

/// Fits a project's file to the voice.
pub fn fit(project: &mut Value, curve: &Curve, voice: &Voice<'_>) -> Result<(), String> {
    let missing = |what: &str| format!("the project has no {what}");
    let orders: Map<String, Value> = project
        .get("lanes")
        .and_then(Value::as_object)
        .ok_or_else(|| missing("lanes"))?
        .iter()
        .map(|(id, lane)| {
            (
                id.clone(),
                lane.get("order").cloned().unwrap_or(Value::Null),
            )
        })
        .collect();
    let order = |item: &Value| -> String {
        item.get("lane")
            .and_then(Value::as_str)
            .and_then(|lane| orders.get(lane))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    let lane = |wanted: &str| -> Option<String> {
        orders
            .iter()
            .find(|(_, order)| order.as_str() == Some(wanted))
            .map(|(id, _)| id.clone())
    };
    let voices = lane("c").ok_or_else(|| missing("voice lane"))?;
    let media = project
        .get("media")
        .and_then(Value::as_object)
        .cloned()
        .ok_or_else(|| missing("media"))?;
    let items = project
        .get_mut("items")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| missing("clips"))?;

    // The voice of the time before goes, and the old prompter's lane.
    let is_voice = |item: &Value| {
        media_of(item)
            .and_then(|id| {
                media
                    .get(&id)?
                    .get("name")?
                    .as_str()
                    .map(|name| name == VOICE)
            })
            .unwrap_or(false)
    };
    items.retain(|_, item| !is_voice(item) && order(item) != "g");

    let length_of = |id: &str| seconds(media.get(id).map_or(0, |media| number(media, "length")));

    // The pictures, edge to edge.
    let mut pictures: Vec<(i64, String)> = items
        .iter()
        .filter(|(_, item)| order(item) == "b")
        .map(|(id, item)| (number(item, "start"), id.clone()))
        .collect();
    pictures.sort();
    // Each picture's old start, new start and change of speed.
    let mut shots: Vec<(f64, f64, f64)> = Vec::new();
    for (_, id) in &pictures {
        let item = items.get_mut(id).ok_or_else(|| missing("clip"))?;
        let start = seconds(number(item, "start"));
        let length = seconds(number(item, "len"));
        // In ticks, so where one shot ends is exactly where the next starts.
        let end = seconds(number(item, "start") + number(item, "len"));
        let from = on_frame(curve.at(start));
        let to = on_frame(curve.at(end)).max(from + FRAME);
        let new_length = seconds(to - from);
        let mut change = length / new_length;
        if let Some(file) = media_of(item) {
            let speed = speed_of(item);
            let source = seconds(number(item, "offset")) * speed;
            let whole = length_of(&file);
            let mut wanted = speed * change;
            let path = media
                .get(&file)
                .and_then(|media| media.get("path")?.as_str())
                .unwrap_or("");
            // A filmed shot runs on for a while; past that it slows down.
            if new_length > length && path.contains("Captures") {
                let gentle = change.max(0.8);
                if new_length * speed * gentle <= whole - source - 0.05 {
                    wanted = speed * gentle;
                }
            }
            let still = media
                .get(&file)
                .and_then(|media| media.get("kind")?.as_str())
                .is_some_and(|kind| kind == "image");
            if still {
                change = 1.0;
            } else {
                let mut now = set_speed(item, wanted, false);
                if source + new_length * now > whole + 1e-3 {
                    now = set_speed(item, (whole - source) / new_length - 0.0005, true);
                }
                change = now / speed;
                let offset = round(source / now * SECOND as f64);
                let fields = item.as_object_mut().ok_or_else(|| missing("clip"))?;
                if offset != 0 {
                    fields.insert("offset".to_owned(), json!(offset));
                } else {
                    fields.remove("offset");
                }
            }
        }
        item["start"] = json!(from);
        item["len"] = json!(to - from);
        for moved in ["offset_x", "offset_y", "scale", "opacity", "rotation"] {
            if let Some(keys) = item
                .pointer_mut(&format!("/picture/{moved}/keys"))
                .and_then(Value::as_array_mut)
            {
                for key in keys {
                    let at = number(key, "at") as f64;
                    key["at"] = json!(round(at * new_length / length));
                }
            }
        }
        shots.push((start, seconds(from), change));
    }
    // A sound or a title goes with the picture it is heard or seen on.
    let with_shot = |at: f64| -> f64 {
        let next = shots.partition_point(|(start, _, _)| *start <= at + 1e-6);
        match shots.get(next.saturating_sub(1)) {
            Some((start, now, change)) => now + (at - start) / change.max(1e-6),
            None => curve.at(at),
        }
    };
    for item in items.values_mut() {
        let place = order(item);
        let start = seconds(number(item, "start"));
        let length = seconds(number(item, "len"));
        let end = seconds(number(item, "start") + number(item, "len"));
        match place.as_str() {
            "b" | "c" => {}
            "e" => {
                let from = on_frame(curve.at(start));
                let mut long = on_frame(curve.at(end)) - from;
                if let Some(file) = media_of(item) {
                    // Music too short is stretched, its pitch kept; much too
                    // short, it ends before.
                    let speed = speed_of(item);
                    let source = seconds(number(item, "offset")) * speed;
                    let left = length_of(&file) - source;
                    if seconds(long) * speed > left + 1e-6 {
                        let slower = left / seconds(long);
                        if slower >= 0.6 && source == 0.0 {
                            set_speed(item, slower - 0.0005, true);
                        } else {
                            long = (left / speed * SECOND as f64) as i64 / FRAME * FRAME;
                        }
                    }
                }
                item["start"] = json!(from);
                item["len"] = json!(long.max(FRAME));
            }
            "f" => {
                let from = on_frame(with_shot(start));
                let long = (on_frame(with_shot(end)) - from).max(FRAME);
                if let Some(file) = media_of(item)
                    && long != number(item, "len")
                {
                    // Filmed to go with the picture: it keeps its step.
                    let speed = speed_of(item);
                    let source = seconds(number(item, "offset")) * speed;
                    let most = (length_of(&file) - source) / seconds(long);
                    let wanted = (length / seconds(long) * speed).min(most) - 0.0003;
                    let now = set_speed(item, wanted, true);
                    if source > 0.0 {
                        item["offset"] = json!(round(source / now * SECOND as f64));
                    }
                }
                item["start"] = json!(from);
                item["len"] = json!(long);
            }
            _ => item["start"] = json!(on_frame(with_shot(start))),
        }
    }
    // Nothing overlaps on a lane.
    for place in ["b", "d", "e", "f"] {
        let mut row: Vec<(i64, String)> = items
            .iter()
            .filter(|(_, item)| order(item) == place)
            .map(|(id, item)| (number(item, "start"), id.clone()))
            .collect();
        row.sort();
        for pair in row.windows(2) {
            let (start, id) = &pair[0];
            let (next, after) = &pair[1];
            let end = number(&items[id], "start") + number(&items[id], "len");
            if end > *next {
                if next - start >= FRAME {
                    items[id]["len"] = json!(next - start);
                } else {
                    items[after]["start"] = json!(end);
                }
            }
        }
    }

    // The voice itself.
    let numbered = items
        .keys()
        .chain(media.keys())
        .filter_map(|id| {
            id.trim_start_matches(|c: char| c.is_alphabetic())
                .parse()
                .ok()
        })
        .max()
        .unwrap_or(0i64);
    let highest = project
        .get("mint")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(Map::values)
        .filter_map(Value::as_i64)
        .fold(numbered, i64::max)
        + 1;
    let length = round(voice.samples as f64 / f64::from(voice.rate) * SECOND as f64);
    let file = format!("m{highest}");
    project["items"][format!("c{}", highest + 1)] = json!({
        "lane": voices, "start": 0, "len": length / FRAME * FRAME,
        "content": {"media": {"media": file}}, "name": VOICE,
        "filters": [{"id": format!("fx{}", highest + 2), "package": "icebug.voix"}],
    });
    project["mint"] = json!({"0": highest + 3});

    let used: Vec<String> = project["items"]
        .as_object()
        .into_iter()
        .flat_map(Map::values)
        .filter_map(media_of)
        .collect();
    if let Some(media) = project.get_mut("media").and_then(Value::as_object_mut) {
        media.retain(|id, media| {
            let name = media.get("name").and_then(Value::as_str).unwrap_or("");
            !(name == VOICE || name.contains("Prompteur")) || used.contains(id)
        });
        media.insert(
            file,
            json!({
                "path": voice.path, "name": VOICE, "kind": "audio", "length": length,
                "has_sound": true, "audio_codec": "pcm_s16le",
                "streams": [{"index": 0, "channels": 1, "sample_rate": voice.rate, "codec": "pcm_s16le"}],
            }),
        );
    }
    if let Some(old) = lane("g")
        && let Some(lanes) = project.get_mut("lanes").and_then(Value::as_object_mut)
    {
        lanes.remove(&old);
    }
    if let Some(sequences) = project.get_mut("sequences").and_then(Value::as_object_mut) {
        for sequence in sequences.values_mut() {
            if let Some(markers) = sequence.get_mut("markers").and_then(Value::as_array_mut) {
                for marker in markers {
                    marker["at"] = json!(on_frame(curve.at(seconds(number(marker, "at")))));
                }
            }
        }
    }
    Ok(())
}
