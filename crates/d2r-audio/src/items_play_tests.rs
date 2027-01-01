//! items playback group tests: synthetic bank (authored WAVE fixture, not game data) for start / delay / silent /
//! clip sharing, then one check on the installed game.
use super::*;
use crate::mix::Mixer;
use crate::tables::Tsv;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

fn tsv(text: &str) -> Tsv {
    Tsv::parse(text.replace("|", "\t").as_bytes())
}

// Small authored PCM WAVE fixture (stereo 16-bit 44.1 kHz), not bundled original game data.
fn wave(frames: usize) -> Vec<u8> {
    let bytes = (frames * 4) as u32;
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + bytes).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    for v in [16u32.to_le_bytes().to_vec(), 1u16.to_le_bytes().to_vec(), 2u16.to_le_bytes().to_vec(), 44100u32.to_le_bytes().to_vec(), 176400u32.to_le_bytes().to_vec(), 4u16.to_le_bytes().to_vec(), 16u16.to_le_bytes().to_vec()] {
        out.extend_from_slice(&v);
    }
    out.extend_from_slice(b"data");
    out.extend_from_slice(&bytes.to_le_bytes());
    for i in 0..frames {
        let s = ((i % 64) as i16 - 32) * 512;
        out.extend_from_slice(&s.to_le_bytes());
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

fn player(mixer: Option<Shared>, reads: Arc<AtomicUsize>) -> ItemPlayer {
    let read: Reader = Box::new(move |p: &str| {
        reads.fetch_add(1, Ordering::SeqCst);
        if p.starts_with("data/hd/global/sfx/item/") && !p.ends_with("missing.wav") {
            Ok(wave(2000))
        } else {
            Err(format!("{p} not installed"))
        }
    });
    player_with_reader(mixer, read)
}

fn player_with_reader(mixer: Option<Shared>, read: Reader) -> ItemPlayer {
    let m = tsv("name|code|dropsound|dropsfxframe|usesound|useable\nHealing Potion|hp1|item_potion|14|item_potion_drink|1\nOdd|odd|item_nofile|0||0");
    let empty = tsv("name|code|dropsound|dropsfxframe|usesound|useable");
    let u = tsv("index|*ID|code|dropsound|dropsfxframe|usesound");
    let tables = ItemTables::from_tables(&empty, &empty, &m, &u, &u).unwrap();
    let head = "Sound|*Index|Redirect|Channel|FileName|IsMusic|Volume Min|Volume Max|Pitch Min|Pitch Max|Group Size|Group Weight|Loop|Fade In|Fade Out|Stream|Is2D|Priority";
    let rows = [
        "item_flippy|0||sfx/ui|item\\flippy.wav|0|255|255|0|0|0|0|0|0|0|0|0|10",
        "item_pickup|1||sfx/ui|item\\pickup.wav|0|255|255|0|0|0|0|0|0|0|0|1|10",
        "item_potion|2||sfx/ui|item\\potionui.wav|0|128|128|0|0|0|0|0|0|0|0|0|10",
        "item_potion_drink|3||sfx/ui|item\\drink.wav|0|255|255|0|0|0|0|0|0|0|0|1|10",
        "item_nofile|4||sfx/ui|item\\missing.wav|0|255|255|0|0|0|0|0|0|0|0|1|10",
    ];
    let t = tsv(&format!("{head}\n{}", rows.join("\n")));
    let channels = serde_json::json!({"channels": [
        {"id": "sfx", "volume": 1.0, "parentid": ""},
        {"id": "sfx/ui", "volume": 0.5, "parentid": "sfx", "nodes": [{"type": "compressor", "parameters": {"threshold": -10.0}}]}
    ]});
    let bank = Bank::from_tables(&t, &channels).unwrap();
    ItemPlayer::from_parts(tables, bank, read, mixer)
}

fn settings_player(settings: Vec<u8>) -> (ItemPlayer, Arc<AtomicUsize>) {
    let reads = Arc::new(AtomicUsize::new(0));
    let count = reads.clone();
    let player = player_with_reader(None, Box::new(move |path| {
        assert_eq!(path, SOUNDSETTINGS_HD);
        count.fetch_add(1, Ordering::SeqCst);
        Ok(settings.clone())
    }));
    assert!(player.in_range("item_pickup", [0.0; 3], [0.0; 3]));
    assert_eq!(reads.load(Ordering::SeqCst), 0);
    (player, reads)
}

fn settings(minimum: u32) -> Vec<u8> {
    serde_json::json!({
        "falloffdimensions": [{"mindistance": minimum}],
        "factors": {"audiorolloff": 1.0},
        "listener": {"position": {"x": 0, "y": 0, "z": 0}}
    }).to_string().into_bytes()
}

fn check_falloffs_order(invalid_first: bool) {
    let (mut invalid, bad_reads) = settings_player(wave(1));
    let (valid, good_reads) = settings_player(settings(100));
    let error = serde_json::from_slice::<serde_json::Value>(&wave(1)).unwrap_err().to_string();
    let mut check_invalid = || {
        assert_eq!(invalid.play_at("item_flippy", [0.0; 3], [0.0; 3]), Played::Silent {
            sound: "item_flippy".to_owned(),
            why: format!("3D falloffs unavailable: {error}"),
        });
    };
    let check_valid = || assert_eq!(valid.falloffs().as_ref().unwrap().min_for(0), Some(100.0));
    for _ in 0..2 {
        if invalid_first {
            check_invalid();
            check_valid();
        } else {
            check_valid();
            check_invalid();
        }
    }
    assert_eq!(bad_reads.load(Ordering::SeqCst), 1);
    assert_eq!(good_reads.load(Ordering::SeqCst), 1);
}

#[test]
fn falloffs_invalid_then_valid() {
    check_falloffs_order(true);
}

#[test]
fn falloffs_valid_then_invalid() {
    check_falloffs_order(false);
}

#[test]
fn falloffs_distinct_valid_readers() {
    let (a, a_reads) = settings_player(settings(100));
    let (b, b_reads) = settings_player(settings(200));
    for _ in 0..2 {
        assert_eq!(a.falloffs().as_ref().unwrap().min_for(0), Some(100.0));
        assert_eq!(b.falloffs().as_ref().unwrap().min_for(0), Some(200.0));
    }
    assert_eq!(a_reads.load(Ordering::SeqCst), 1);
    assert_eq!(b_reads.load(Ordering::SeqCst), 1);
}

fn names(v: &[Played]) -> Vec<String> {
    v.iter()
        .map(|p| match p {
            Played::Started { member, .. } => format!("start {member}"),
            Played::Delayed { sound, ticks } => format!("delay {sound} {ticks}"),
            Played::Silent { sound, why } => format!("silent {sound}: {why}"),
        })
        .collect()
}

#[test]
fn items_play_start_delay_silent_and_shared_clips() {
    use ItemSoundEvent as E;
    use crate::items::ItemSoundMode as M;
    // no output: resolves, reports, starts nothing, reads no file
    let reads = Arc::new(AtomicUsize::new(0));
    let mut p = player(None, reads.clone());
    p.gate.go_live();
    let v = p.server_event(1, "hp1", Quality::Other, E::Mode { mode: M::Dropping, fresh_drop: false });
    assert!(names(&v)[0].starts_with("silent item_flippy: no audio output"), "{v:?}");
    assert_eq!(names(&v)[1], "delay item_potion 14");
    assert!(!p.has_output() && reads.load(Ordering::SeqCst) == 0);

    let mixer: Shared = Arc::new(Mutex::new(Mixer::new(48000, [8, 8])));
    let reads = Arc::new(AtomicUsize::new(0));
    let mut p = player(Some(mixer.clone()), reads.clone());
    // the join snapshot is silent
    assert!(p.server_event(1, "hp1", Quality::Other, E::Mode { mode: M::Cursor, fresh_drop: false }).is_empty());
    p.gate.go_live();
    // drop: flippy now, the landing sound after 14 ticks (0.56 s at 25 Hz)
    let v = p.server_event(2, "hp1", Quality::Other, E::Mode { mode: M::Dropping, fresh_drop: false });
    assert_eq!(names(&v), vec!["start item_flippy", "delay item_potion 14"]);
    assert!(p.advance(0.5).is_empty() && p.queued() == 1);
    assert_eq!(names(&p.advance(0.1)), vec!["start item_potion"]);
    assert_eq!(mixer.lock().unwrap().active(), 2);
    // the repeated update stays silent; placement and use play 2D
    assert!(p.server_event(2, "hp1", Quality::Other, E::Mode { mode: M::Dropping, fresh_drop: false }).is_empty());
    let v = p.local_event("hp1", Quality::Other, E::PanelPlaced);
    assert!(matches!(&v[..], [Played::Started { at: CueAt::Ui, .. }]), "{v:?}");
    assert_eq!(names(&p.local_event("hp1", Quality::Other, E::Used)), vec!["start item_potion_drink"]);
    // the potion clip decoded once and shared: flippy, potionui, drink = 3 reads
    assert_eq!(reads.load(Ordering::SeqCst), 3);
    // missing file, unknown item and silent use stay silent with their reason
    let v = p.server_event(3, "odd", Quality::Other, E::Mode { mode: M::Dropping, fresh_drop: false });
    assert_eq!(names(&v)[1], "delay item_nofile 12");
    let v = p.advance(1.0);
    assert!(names(&v)[0].starts_with("silent item_nofile: item_nofile: no installed file"), "{v:?}");
    assert!(names(&p.local_event("zzz", Quality::Other, E::Used))[0].starts_with("silent item zzz"));
    assert!(p.local_event("odd", Quality::Other, E::Used).is_empty());
    // the voices render
    let pcm = mixer.lock().unwrap().pull(256).unwrap();
    assert!(pcm.iter().any(|s| s.abs() > 1e-4));
}

/// An item picked up before its landing frame drops its delayed landing sound only.
#[test]
fn cancel_delayed_drops_only_that_items_landing_sound() {
    use ItemSoundEvent as E;
    use crate::items::ItemSoundMode as M;
    let mut p = player(None, Arc::new(AtomicUsize::new(0)));
    p.gate.go_live();
    p.server_event(7, "hp1", Quality::Other, E::Mode { mode: M::Dropping, fresh_drop: false });
    p.server_event(8, "hp1", Quality::Other, E::Mode { mode: M::Dropping, fresh_drop: false });
    assert_eq!(p.queued(), 2);
    assert_eq!(p.cancel_delayed(7), vec!["item_potion".to_owned()]);
    assert!(p.cancel_delayed(7).is_empty() && p.queued() == 1, "the other item's landing stays");
    assert_eq!(names(&p.advance(1.0)).len(), 1);
}

/// Installed 3.3 tables and samples: voice caps, a potion drop / placement / use and the pickup cue start on a
/// device-free mixer and render non-silent samples.
#[test]
fn items_play_installed() {
    use ItemSoundEvent as E;
    use crate::items::ItemSoundMode as M;
    let c = d2r_assets::casc::CascSource::locate().unwrap_or_else(|e| panic!("the installed game: {}", e.0));
    let c = Arc::new(Mutex::new(c));
    let rc = c.clone();
    let read: Reader = Box::new(move |rel: &str| rc.lock().unwrap().read_raw(rel).map_err(|e| e.0));
    let caps = ItemPlayer::voice_caps(&*read).unwrap();
    assert!(caps[0] > 0 && caps[1] > 0, "{caps:?}");
    let mixer: Shared = Arc::new(Mutex::new(Mixer::new(48000, caps)));
    let mut p = ItemPlayer::load(read, Some(mixer.clone())).unwrap();
    p.gate.go_live();
    let mut all = p.server_event(7, "hp1", Quality::Other, E::Mode { mode: M::Dropping, fresh_drop: false });
    all.extend(p.advance(1.0));
    all.extend(p.server_event(7, "hp1", Quality::Other, E::Mode { mode: M::Cursor, fresh_drop: false }));
    all.extend(p.local_event("hp1", Quality::Other, E::PanelPlaced));
    all.extend(p.local_event("hp1", Quality::Other, E::Used));
    let started: Vec<String> = all.iter().filter_map(|x| if let Played::Started { sound, .. } = x { Some(sound.clone()) } else { None }).collect();
    assert_eq!(started, vec!["item_flippy", "item_potion", "item_pickup", "item_potion", "item_potion_drink"], "{all:?}");
    let pcm = mixer.lock().unwrap().pull(4800).unwrap();
    assert!(pcm.iter().any(|s| s.abs() > 1e-4), "installed item voices render silence");
}

/// A local-hero 3D row (`Is2D = 0`, e.g. bow release, hero death, weapon swing) played via
/// [`CueAt::Hero`] uses the 3D voice cap with `Priority + LOCAL_PLAYER_PRIORITY_BONUS` and plays
/// centred (`matrix == None`), so a full 4-slot 2D UI cap cannot refuse or steal it and it beats
/// equal-priority monster voices in a full 3D cap.
#[test]
fn hero_cue_uses_row_voice_cap_and_beats_full_3d_monster_cap() {
    let head = "Sound|*Index|Redirect|Channel|FileName|IsMusic|Volume Min|Volume Max|Pitch Min|Pitch Max|Group Size|Group Weight|Loop|Fade In|Fade Out|Stream|Is2D|Priority";
    let rows = [
        "ui_click|0||sfx/ui|item\\click.wav|0|255|255|0|0|0|0|0|0|0|0|1|255",
        "monster_swing|1||sfx/combat|item\\mswing.wav|0|255|255|0|0|0|0|0|0|0|0|0|80",
        "hero_action|2||sfx/combat|item\\haction.wav|0|255|255|0|0|0|0|0|0|0|0|0|80",
        "hero_levelup|3||sfx/ui|item\\lvlup.wav|0|255|255|0|0|0|0|0|0|0|0|1|100",
    ];
    let t = tsv(&format!("{head}\n{}", rows.join("\n")));
    let channels = serde_json::json!({"channels": [
        {"id": "sfx", "volume": 1.0, "parentid": ""},
        {"id": "sfx/ui", "volume": 0.5, "parentid": "sfx", "nodes": []},
        {"id": "sfx/combat", "volume": 0.5, "parentid": "sfx", "nodes": []}
    ]});
    let bank = Bank::from_tables(&t, &channels).unwrap();
    let empty = tsv("name|code|dropsound|dropsfxframe|usesound|useable");
    let u = tsv("index|*ID|code|dropsound|dropsfxframe|usesound");
    let tables = ItemTables::from_tables(&empty, &empty, &empty, &u, &u).unwrap();
    let read: Reader = Box::new(|_| Ok(wave(2000)));
    let mut raw = Mixer::new(48_000, [4, 4]);
    raw.steal = true;
    let mixer: Shared = Arc::new(Mutex::new(raw));
    let mut p = ItemPlayer::from_parts(tables, bank, read, Some(mixer.clone()));

    // Fill the entire 4-slot 2D UI cap with priority-255 clicks.
    let mut ui_voices = Vec::new();
    for _ in 0..4 {
        let Played::Started { voice, .. } = p.play("ui_click", CueAt::Ui) else {
            panic!("UI click should start");
        };
        ui_voices.push(voice);
    }
    // Fill the entire 4-slot 3D cap with priority-80 monster voices.
    let mut mon_voices = Vec::new();
    for _ in 0..4 {
        let Played::Started { voice, .. } = p.play("monster_swing", CueAt::Item) else {
            panic!("monster swing should start");
        };
        mon_voices.push(voice);
    }

    // Local hero 3D cue (Priority 80 + 0x50 = 160) must NOT be blocked by the full prio-255 2D UI cap;
    // it enters the 3D cap, steals one prio-80 monster voice, plays centred, and preserves all UI voices.
    let Played::Started { voice: hero_v, at, .. } = p.play("hero_action", CueAt::Hero) else {
        panic!("local hero 3D cue must start even when 2D UI cap is saturated with prio-255 voices");
    };
    assert_eq!(at, CueAt::Hero);
    {
        let m = mixer.lock().unwrap();
        assert!(m.playing(hero_v), "hero voice must be playing");
        assert!(m.matrix_of(hero_v).flatten().is_none(), "hero voice stays centred (no 3D matrix)");
        assert!(ui_voices.iter().all(|&v| m.playing(v)), "UI voices must remain intact");
        assert_eq!(mon_voices.iter().filter(|&&v| m.playing(v)).count(), 3, "one prio-80 monster voice stolen");
        assert_eq!(m.stats.stolen, 1);
    }
    let pcm = mixer.lock().unwrap().pull(256).unwrap();
    assert!(pcm.iter().any(|s| s.abs() > 1e-4), "hero cue renders non-zero PCM");
}
