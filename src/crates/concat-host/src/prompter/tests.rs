// SPDX-License-Identifier: AGPL-3.0-or-later

use super::ear::{Ear, Expected, Listening};
use super::fit::{Curve, Spoken};
use super::script::{Layout, Script};
use super::takes::Shelf;

fn texts(source: &str) -> Vec<String> {
    Script::read(source, &Vec::new())
        .iter()
        .map(super::script::Sentence::text)
        .collect()
}

#[test]
fn a_card_is_a_whole_sentence() {
    assert_eq!(
        texts("Bonsoir. Le pire, c'est que M. Fuji est au courant. Et là... Rien."),
        [
            "Bonsoir.",
            "Le pire, c'est que M. Fuji est au courant.",
            "Et là Rien.",
        ]
    );
    assert_eq!(
        texts(
            "La version 1.5 ? (sérieux) Elle a jamais été corrigée. MissingNo. est un bug, etc. et voilà."
        ),
        [
            "La version 1.5\u{a0}?",
            "Elle a jamais été corrigée.",
            "MissingNo. est un bug, etc. et voilà.",
        ]
    );
    assert_eq!(
        texts("« Attention ! » dit le prof. « Attention ! » C'est écrit."),
        [
            "«\u{a0}Attention\u{a0}!\u{a0}» dit le prof.",
            "«\u{a0}Attention\u{a0}!\u{a0}»",
            "C'est écrit.",
        ]
    );
}

#[test]
fn a_tone_holds_until_the_next_and_a_thought_does_not() {
    let script = Script::read(
        "# Accroche (posé)\n(tout bas, lentement : un secret) Un. Deux.\n(3)\n(normal) Trois ?\n# Fin\nQuatre !",
        &Vec::new(),
    );
    let all: Vec<_> = script.iter().collect();
    assert_eq!(script.parts[0].mood, "Posé");
    assert_eq!(
        (all[0].tone.as_str(), all[0].idea.as_str()),
        ("Tout bas, lentement", "Un secret")
    );
    assert_eq!(
        (all[1].tone.as_str(), all[1].idea.as_str()),
        ("Tout bas, lentement", "")
    );
    assert!(all[1].slow && !all[2].slow);
    assert!((all[2].silence - 3.0).abs() < 1e-9);
    assert!(all[2].up);
    // A part starts with no tone.
    assert_eq!(
        (all[3].tone.as_str(), all[3].idea.as_str()),
        ("", "Plus fort")
    );
}

#[test]
fn a_question_that_asks_what_goes_down() {
    let ups: Vec<bool> = Script::read(
        "Tu te rappelles ? Pourquoi il existe ? Et comment tu fais ? À quoi ça sert ? Et toi, tu l'as vu ?",
        &Vec::new(),
    )
    .iter()
    .map(|sentence| sentence.up)
    .collect();
    assert_eq!(ups, [true, false, false, false, true]);
}

/// Has the ear hear eleven syllables of a voice at 120 Hz, from the third
/// second on for 2.2 seconds, in a room with `other` sounds in it. When the
/// sentence ended, and how long it was.
fn heard(other: impl Fn(f64, f64) -> f64) -> (f64, f64) {
    let script = Script::read("Cette ville n'est sur aucune carte.", &Vec::new());
    let sentence = script.iter().next().expect("a sentence");
    let layout = Layout::of(sentence, 1200.0, 300.0, 60.0);
    let expected = Expected {
        syllables: sentence.syllables,
        groups: layout.groups,
        slow: false,
        paused: false,
    };
    let rate = 48_000u32;
    let mut ear = Ear::new(rate);
    let mut noise = 7u32;
    let mut hiss = move || {
        noise = noise.wrapping_mul(1_103_515_245).wrapping_add(12_345) & 0x7fff_ffff;
        f64::from(noise) / 1_073_741_824.0 - 1.0
    };
    let wave = |hertz: f64, at: f64| (2.0 * std::f64::consts::PI * hertz * at).sin();
    let mut ended = None;
    for block in 0..900 {
        let sound: Vec<f32> = (0..480)
            .map(|i| {
                let at = f64::from(block * 480 + i) / f64::from(rate);
                let room = hiss() * 0.0003 + other(at, hiss());
                if (3.0..5.2).contains(&at) {
                    let beat = ((at - 3.0) * 5.0).fract();
                    let shape = (std::f64::consts::PI * beat).sin().max(0.0).powf(0.6);
                    let voice: f64 = (1..18).map(|n| wave(120.0 * f64::from(n), at)).sum();
                    (room + voice * shape * 0.01) as f32
                } else {
                    room as f32
                }
            })
            .collect();
        for frame in ear.hear(&sound, Listening::Sentence) {
            if ear.weigh(frame, Listening::Sentence, &expected) && ended.is_none() {
                let said = ear.cut(&expected).expect("the sentence");
                ended = Some((frame.at as f64 / f64::from(rate), said.seconds));
                ear.fresh();
            }
        }
    }
    ended.expect("it ended")
}

#[test]
fn a_sentence_said_ends_and_a_breath_does_not_start_one() {
    let (ended, seconds) = heard(|at, hiss| {
        if (2.2..2.35).contains(&at) {
            hiss * 0.0008
        } else {
            0.0
        }
    });
    assert!((seconds - 2.2).abs() < 0.5, "{seconds}");
    assert!((5.6..8.2).contains(&ended), "{ended}");
}

#[test]
fn air_blown_on_the_microphone_is_not_a_voice() {
    // As loud as the voice, before it and after it.
    let (ended, seconds) = heard(|at, _| {
        if (1.0..1.8).contains(&at) || (5.35..6.6).contains(&at) {
            (0..12)
                .map(|n| {
                    let hertz = 31.0 + 6.7 * f64::from(n);
                    (2.0 * std::f64::consts::PI * hertz * at + f64::from(n * n)).sin()
                })
                .sum::<f64>()
                * 0.02
        } else {
            0.0
        }
    });
    assert!((seconds - 2.2).abs() < 0.5, "{seconds}");
    assert!((5.6..8.2).contains(&ended), "{ended}");
}

#[test]
fn the_cut_follows_the_voice() {
    let curve = Curve::of(&[
        Spoken {
            planned: Some((1.0, 3.0)),
            seconds: Some(4.0),
        },
        Spoken {
            planned: Some((3.5, 5.0)),
            seconds: None,
        },
        Spoken {
            planned: None,
            seconds: Some(2.0),
        },
    ]);
    assert!((curve.places[0].0 - 1.0).abs() < 1e-9);
    assert!((curve.places[1].0 - 5.5).abs() < 1e-9);
    // Halfway through the first sentence is halfway through what was said.
    assert!((curve.at(2.0) - 3.0).abs() < 1e-9);
    // The sentence nobody planned makes the end later.
    assert!((curve.at(6.0) - 10.5).abs() < 1e-9);
}

#[test]
fn takes_are_there_the_next_day() {
    let folder = std::env::temp_dir().join(format!("concat-prompter-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let mut shelf = Shelf::open(folder.clone());
    let sound: Vec<f32> = (0..48_000).map(|i| (i as f32 * 0.05).sin() * 0.2).collect();
    shelf.put("une phrase", &sound, 0.48, 48_000).expect("kept");
    let mut again = Shelf::open(folder.clone());
    assert!(again.has("une phrase") && !again.has("une autre"));
    let (rate, voice) = again.mix(&[("une phrase", 1.0)]).expect("a voice");
    assert_eq!(rate, 48_000);
    assert!(voice[..38_000].iter().all(|x| *x == 0) && voice[60_000].unsigned_abs() > 0);
    std::fs::remove_dir_all(&folder).expect("removed");
}
