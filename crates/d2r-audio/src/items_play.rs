//! items playback: start resolved item cues ([`super::ItemCue`]) on the original mixer ([`crate::mix`])
//! from the installed sounds.txt rows and sample files. Device-free: the host gives the mixer (a device output, a
//! capture or none at all); without a mixer every cue still resolves and reports, and nothing starts.
//!
//! SOURCE: sounds.txt row selection ([`Selector`]: group member, pitch, volume), the voice gain (row volume / 255 x the
//! soundchannels.json channel chain), the channel bus with its `compressor` nodes and the 2D / 3D voice caps of
//! soundsettings.json, exactly as the map viewer's audio voices use them.
//! AUTHORED: the selector seed ([`SELECTOR_SEED`], as the viewer's). NOT REPRODUCED (centred): the 3D position
//! and attenuation of the item-unit cues (the cue keeps `at: Item`; no listener model in this host yet).
//! HYPOTHESIS: the delay clock ([`super::DROP_TICK_HZ`]).
use super::{CueAt, ItemCue, ItemCueGate, ItemSoundEvent, ItemSounds, ItemTables, Quality, DROP_TICK_HZ};
use crate::mix::{Clip, CompressorParams, Shared, Source, Stream, VoiceSpec};
use crate::tables::{Bank, Selector, SoundRow};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

/// The HD sound settings (voice caps).
pub const SOUNDSETTINGS_HD: &str = "data/hd/global/excel/soundsettings.json";
/// AUTHORED selector seed (the viewer's; the game's own initial state is unknown).
pub const SELECTOR_SEED: (u32, u32) = (1141, 0);

/// Installed-file reader owned by the player (e.g. the client's `GameFiles`).
pub type Reader = Box<dyn Fn(&str) -> Result<Vec<u8>, String> + Send>;

/// What one cue did.
#[derive(Clone, Debug, PartialEq)]
pub enum Played {
    /// The voice started: mixer voice id, requested row, selected member row, the file.
    Started { voice: u64, sound: String, member: String, path: String, at: CueAt },
    /// Waiting for its delay (sound ticks at [`DROP_TICK_HZ`]).
    Delayed { sound: String, ticks: u32 },
    /// Nothing starts: the reason (no output, refused by the voice cap, no row, no file, ...).
    Silent { sound: String, why: String },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DelayOwner {
    Item(u32),
    LocalAction,
}

/// Item sound player: item tables, the sounds bank and the cue gate, playing into an optional mixer.
pub struct ItemPlayer {
    pub tables: ItemTables,
    pub bank: Bank,
    pub gate: ItemCueGate,
    read: Reader,
    /// Settings and failures belong to this reader. Playback retains a handle across mutable borrows.
    falloffs: OnceLock<Result<Arc<crate::tables::Falloffs>, String>>,
    mixer: Option<Shared>,
    sel: Selector,
    /// Decoded clips by file path: shared between voices (one copy per sample).
    clips: HashMap<String, Arc<Clip>>,
    buses: HashMap<String, Option<usize>>,
    /// Due time, cue and optional cancellation scope.
    queue: Vec<(f64, ItemCue, Option<DelayOwner>)>,
    queue_3d: Vec<(f64, String, [f32; 3], [f32; 3])>,
    clock: f64,
}

impl ItemPlayer {
    /// Load the item tables and the bank through `read`; `mixer` None = resolve and report only.
    pub fn load(read: Reader, mixer: Option<Shared>) -> Result<Self, String> {
        let tables = ItemTables::load(&*read)?;
        let bank = Bank::load(&*read)?;
        Ok(Self::from_parts(tables, bank, read, mixer))
    }

    pub fn from_parts(tables: ItemTables, bank: Bank, read: Reader, mixer: Option<Shared>) -> Self {
        ItemPlayer {
            tables,
            bank,
            gate: ItemCueGate::new(),
            read,
            falloffs: OnceLock::new(),
            mixer,
            sel: Selector::new(SELECTOR_SEED.0, SELECTOR_SEED.1),
            clips: HashMap::new(),
            buses: HashMap::new(),
            queue: Vec::new(),
            queue_3d: Vec::new(),
            clock: 0.0,
        }
    }

    /// The soundsettings.json 2D / 3D voice caps for [`crate::mix::Mixer::new`].
    pub fn voice_caps(read: &dyn Fn(&str) -> Result<Vec<u8>, String>) -> Result<[usize; 2], String> {
        let settings: serde_json::Value = serde_json::from_slice(&read(SOUNDSETTINGS_HD)?).map_err(|e| format!("{SOUNDSETTINGS_HD}: {e}"))?;
        let cap = |k: &str| settings["system"][k].as_u64().map(|v| v as usize).ok_or(format!("{SOUNDSETTINGS_HD}: no system.{k}"));
        Ok([cap("2d-voice-count")?, cap("3d-voice-count")?])
    }

    pub fn has_output(&self) -> bool {
        self.mixer.is_some()
    }

    /// A confirmed server event of `item` (through the gate: snapshot and repeated updates stay silent).
    pub fn server_event(&mut self, item: u32, code: &str, quality: Quality, ev: ItemSoundEvent) -> Vec<Played> {
        match self.tables.sounds(code, quality) {
            Ok(s) => {
                let cues = self.gate.server_event(item, &s, ev);
                self.schedule_for(Some(DelayOwner::Item(item)), cues)
            }
            Err(e) => vec![Played::Silent { sound: format!("item {code}"), why: e }],
        }
    }

    /// A confirmed local event (placement, use): no gate.
    pub fn local_event(&mut self, code: &str, quality: Quality, ev: ItemSoundEvent) -> Vec<Played> {
        match self.tables.sounds(code, quality) {
            Ok(s) => {
                let cues = self.gate.local_event(&s, ev);
                self.schedule(cues)
            }
            Err(e) => vec![Played::Silent { sound: format!("item {code}"), why: e }],
        }
    }

    /// The sounds of one item (for a host that resolves itself).
    pub fn sounds(&self, code: &str, quality: Quality) -> Result<ItemSounds, String> {
        self.tables.sounds(code, quality)
    }

    /// Start (delay 0) or queue cues.
    pub fn schedule(&mut self, cues: Vec<ItemCue>) -> Vec<Played> {
        self.schedule_for(None, cues)
    }

    /// Queue a cue that belongs to the local player's current life.
    pub fn schedule_local_action(&mut self, cue: ItemCue) -> Vec<Played> {
        self.schedule_for(Some(DelayOwner::LocalAction), vec![cue])
    }

    /// Retire pending actions without touching released voices or independent cues.
    pub fn retire_local_actions(&mut self) {
        self.queue.retain(|(_, _, owner)| *owner != Some(DelayOwner::LocalAction));
    }

    fn schedule_for(&mut self, owner: Option<DelayOwner>, cues: Vec<ItemCue>) -> Vec<Played> {
        cues.into_iter()
            .map(|c| {
                if c.delay_ticks == 0 {
                    self.play(&c.sound, c.at)
                } else {
                    let due = self.clock + c.delay_ticks as f64 / DROP_TICK_HZ;
                    let p = Played::Delayed { sound: c.sound.clone(), ticks: c.delay_ticks };
                    self.queue.push((due, c, owner));
                    p
                }
            })
            .collect()
    }

    /// Advance the delay clock by `dt` seconds and start the cues that became due.
    pub fn advance(&mut self, dt: f64) -> Vec<Played> {
        self.clock += dt.max(0.0);
        let now = self.clock;
        let (due, wait): (Vec<_>, Vec<_>) = std::mem::take(&mut self.queue).into_iter().partition(|(t, _, _)| *t <= now + 1e-9);
        self.queue = wait;
        let (due_3d, wait_3d): (Vec<_>, Vec<_>) = std::mem::take(&mut self.queue_3d).into_iter().partition(|(t, _, _, _)| *t <= now + 1e-9);
        self.queue_3d = wait_3d;
        let mut out: Vec<Played> = due.into_iter().map(|(_, c, _)| self.play_immediate(&c.sound, c.at)).collect();
        out.extend(due_3d.into_iter().map(|(_, sound, e, l)| self.play_at_immediate(&sound, e, l)));
        out
    }

    /// Drop the delayed cues of server `item` that have not started; returns their sounds.
    /// SOURCE (module note): a delayed drop sound is the item unit's drop-animation frame (`dropsfxframe`); an item
    /// taken off the ground before that frame (Auto-Gold picks a pile up as it lands) never reaches it. The classic
    /// client's handling of a removed unit's pending frame sound was not read: HYPOTHESIS.
    pub fn cancel_delayed(&mut self, item: u32) -> Vec<String> {
        let (gone, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.queue).into_iter().partition(|(_, _, i)| *i == Some(DelayOwner::Item(item)));
        self.queue = keep;
        gone.into_iter().map(|(_, c, _)| c.sound).collect()
    }

    /// Cues waiting for their delay.
    pub fn queued(&self) -> usize {
        self.queue.len() + self.queue_3d.len()
    }

    /// Start one sounds.txt row now (or queue it when the resolved row carries a non-zero `Delay` in ticks).
    pub fn play(&mut self, sound: &str, at: CueAt) -> Played {
        if let Ok(resolved) = self.bank.resolve(sound) {
            let delay = self.bank.rows[resolved.base].delay;
            if delay > 0 && !self.bank.rows[resolved.base].looped {
                let ticks = delay as u32;
                let due = self.clock + f64::from(ticks) / DROP_TICK_HZ;
                self.queue.push((due, ItemCue { sound: sound.to_owned(), at, delay_ticks: ticks }, None));
                return Played::Delayed { sound: sound.to_owned(), ticks };
            }
        }
        self.play_immediate(sound, at)
    }

    fn play_immediate(&mut self, sound: &str, at: CueAt) -> Played {
        let silent = |why: String| Played::Silent { sound: sound.to_owned(), why };
        let c = match self.sel.select(&self.bank, sound) {
            Ok(c) => c,
            Err(e) => return silent(e),
        };
        let Some(row) = self.bank.row_named(&c.sound).cloned() else { return silent(format!("selected member {:?} has no row", c.sound)) };
        let gain = match self.bank.channel_gain(&row.channel) {
            Ok((g, _)) => g * c.volume as f64 / 255.0,
            Err(e) => return silent(format!("{} channel {}: {e}", row.sound, row.channel)),
        };
        if self.mixer.is_none() {
            return silent(format!("no audio output ({} resolved)", row.sound));
        }
        let (mut c, mut row) = (c, row);
        let (path, src) = match self.source(&row) {
            Ok(v) => v,
            Err(first_err) => {
                // if a multi-member CASC group contains a missing file (e.g. `event_town_2_night_hd_hd8` ->
                // `event_camelcall_hd3.flac` absent in storage), fall back to an installed sibling in the same group.
                let mut found = None;
                if let Ok(res) = self.bank.resolve(sound)
                    && res.count > 1
                {
                    let sibs: Vec<SoundRow> = self.bank.rows[res.base..res.base + res.count].to_vec();
                    for sib in sibs {
                        if sib.sound.eq_ignore_ascii_case(&row.sound) {
                            continue;
                        }
                        if let Ok(v) = self.source(&sib) {
                            c = self.sel.select_member(&sib);
                            row = sib;
                            found = Some(v);
                            break;
                        }
                    }
                }
                match found {
                    Some(v) => v,
                    None => return silent(first_err),
                }
            }
        };
        let gain = match self.bank.channel_gain(&row.channel) {
            Ok((g, _)) => g * c.volume as f64 / 255.0,
            Err(e) => return silent(format!("{} channel {}: {e}", row.sound, row.channel)),
        };
        let spec = VoiceSpec {
            gain: gain as f32,
            pitch_percent: c.pitch_percent,
            fade_in_ticks: row.fade_in,
            fade_out_ticks: row.fade_out,
            looped: row.looped,
            loop_start: 0,
            is_2d: at == CueAt::Ui || row.is_2d,
            bus: self.bus_for(&row.channel),
        };
        let priority = if at == CueAt::Hero { row.priority + crate::mix::LOCAL_PLAYER_PRIORITY_BONUS } else { row.priority };
        let Some(mixer) = &self.mixer else { return silent("no audio output".into()) };
        let started = match mixer.lock() {
            Ok(mut m) => m.start_at_prio(src, spec, None, priority).inspect(|&v| {
                m.set_duration(v, row.duration); // duration: the row's `Duration` ends the voice
            }),
            Err(_) => return silent("mixer poisoned".into()),
        };
        match started {
            Some(voice) => Played::Started { voice, sound: sound.to_owned(), member: row.sound.clone(), path, at },
            None => silent(format!("{}: refused by the voice cap", row.sound)),
        }
    }

    // A row on a world unit, 3D relative to the listener, with the map viewer's
    // spatial voice matrix (`tables::voice_matrix_hd`: the row's `Falloff` class and `Spread`, the installed
    // soundsettings.json falloffs). HD units (x, up, z); a subtile is 2 HD units on each ground axis.
    fn falloffs(&self) -> &Result<Arc<crate::tables::Falloffs>, String> {
        self.falloffs.get_or_init(|| {
            let bytes = (self.read)(crate::tables::SOUNDSETTINGS_HD)?;
            let v: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
            crate::tables::Falloffs::from_settings(&v).map(Arc::new)
        })
    }

    /// Whether `sound` at `emitter_hd` is within its sounds.txt `Falloff` 3.5x rejection distance from
    /// `listener_hd` (`Is2D` rows are always in range; no `maxaudibledistance` cap, `Falloffs::reject_distance`).
    pub fn in_range(&self, sound: &str, emitter_hd: [f32; 3], listener_hd: [f32; 3]) -> bool {
        let Ok(resolved) = self.bank.resolve(sound) else { return false };
        let row = &self.bank.rows[resolved.base];
        if row.is_2d {
            return true;
        }
        let Ok(falloffs) = self.falloffs() else { return true };
        crate::tables::within_audible_distance_hd(emitter_hd, listener_hd, falloffs, row.falloff).unwrap_or(false)
    }

    /// Whether `sound`'s resolved sounds.txt row has `Loop == 1`.
    pub fn is_looped(&self, sound: &str) -> bool {
        self.bank.resolve(sound).is_ok_and(|r| self.bank.rows[r.base].looped)
    }

    /// Whether `sound`'s resolved sounds.txt row has `Compound < 0` (all active instances share one voice).
    pub fn is_compound_negative(&self, sound: &str) -> bool {
        self.bank.resolve(sound).is_ok_and(|r| self.bank.rows[r.base].compound < 0)
    }

    /// recompute a playing voice's 3D gains for a moved emitter or listener (the row `member` that
    /// started it, from file `path`; a stream counts as one channel, as at its start). Stops the voice with its
    /// `Fade Out` and returns `false` when the emitter moves outside its 3.5x falloff radius.
    pub fn place(&mut self, voice: u64, member: &str, path: &str, emitter_hd: [f32; 3], listener_hd: [f32; 3]) -> bool {
        let Ok(falloffs) = self.falloffs() else { return false };
        let Some(row) = self.bank.row_named(member) else { return false };
        if row.is_2d {
            return true;
        }
        if !crate::tables::within_audible_distance_hd(emitter_hd, listener_hd, falloffs, row.falloff).unwrap_or(false) {
            if let Some(mut m) = self.mixer.as_ref().and_then(|x| x.lock().ok()) {
                m.stop(voice);
            }
            return false;
        }
        let channels = self.clips.get(path).map_or(1, |c| c.source_channels.clamp(1, 2));
        let Ok((m, rel, _)) = crate::tables::voice_matrix_hd(emitter_hd, listener_hd, falloffs, row.falloff, row.spread, channels) else { return false };
        let dist2 = rel[0] * rel[0] + rel[1] * rel[1] + rel[2] * rel[2];
        self.mixer.as_ref().and_then(|x| x.lock().ok()).is_some_and(|mut x| {
            let ok = x.set_matrix(voice, Some(m));
            if ok {
                x.set_distance(voice, dist2);
            }
            ok
        })
    }

    pub fn play_at(&mut self, sound: &str, emitter_hd: [f32; 3], listener_hd: [f32; 3]) -> Played {
        if let Ok(resolved) = self.bank.resolve(sound) {
            let row = &self.bank.rows[resolved.base];
            if !row.is_2d
                && let Ok(falloffs) = self.falloffs()
                && !crate::tables::within_audible_distance_hd(emitter_hd, listener_hd, falloffs, row.falloff).unwrap_or(false)
            {
                return Played::Silent { sound: sound.to_owned(), why: format!("{}: beyond 3.5x falloff distance", row.sound) };
            }
            if row.delay > 0 && !row.looped {
                let ticks = row.delay as u32;
                let due = self.clock + f64::from(ticks) / DROP_TICK_HZ;
                self.queue_3d.push((due, sound.to_owned(), emitter_hd, listener_hd));
                return Played::Delayed { sound: sound.to_owned(), ticks };
            }
        }
        self.play_at_immediate(sound, emitter_hd, listener_hd)
    }

    fn play_at_immediate(&mut self, sound: &str, emitter_hd: [f32; 3], listener_hd: [f32; 3]) -> Played {
        let silent = |why: String| Played::Silent { sound: sound.to_owned(), why };
        let falloffs = match self.falloffs() {
            Ok(f) => Arc::clone(f),
            Err(e) => return silent(format!("3D falloffs unavailable: {e}")),
        };
        let c = match self.sel.select(&self.bank, sound) {
            Ok(c) => c,
            Err(e) => return silent(e),
        };
        let Some(row) = self.bank.row_named(&c.sound).cloned() else { return silent(format!("selected member {:?} has no row", c.sound)) };
        if !row.is_2d && !crate::tables::within_audible_distance_hd(emitter_hd, listener_hd, &falloffs, row.falloff).unwrap_or(false) {
            return silent(format!("{}: beyond 3.5x falloff distance", row.sound));
        }
        let gain = match self.bank.channel_gain(&row.channel) {
            Ok((g, _)) => g * c.volume as f64 / 255.0,
            Err(e) => return silent(format!("{} channel {}: {e}", row.sound, row.channel)),
        };
        if self.mixer.is_none() {
            return silent(format!("no audio output ({} resolved)", row.sound));
        }
        let (mut c, mut row) = (c, row);
        let (path, src) = match self.source(&row) {
            Ok(v) => v,
            Err(first_err) => {
                // if a multi-member CASC group contains a missing file (e.g. `event_town_2_night_hd_hd8` ->
                // `event_camelcall_hd3.flac` absent in storage), fall back to an installed sibling in the same group.
                let mut found = None;
                if let Ok(res) = self.bank.resolve(sound)
                    && res.count > 1
                {
                    let sibs: Vec<SoundRow> = self.bank.rows[res.base..res.base + res.count].to_vec();
                    for sib in sibs {
                        if sib.sound.eq_ignore_ascii_case(&row.sound) {
                            continue;
                        }
                        if let Ok(v) = self.source(&sib) {
                            c = self.sel.select_member(&sib);
                            row = sib;
                            found = Some(v);
                            break;
                        }
                    }
                }
                match found {
                    Some(v) => v,
                    None => return silent(first_err),
                }
            }
        };
        let gain = match self.bank.channel_gain(&row.channel) {
            Ok((g, _)) => g * c.volume as f64 / 255.0,
            Err(e) => return silent(format!("{} channel {}: {e}", row.sound, row.channel)),
        };
        let channels = match &src {
            Source::Clip(c) => c.source_channels.clamp(1, 2),
            Source::Stream(s) => s.source_channels.clamp(1, 2),
            Source::Pending => 1,
        };
        let (matrix, dist2) = if row.is_2d {
            (None, 0.0)
        } else {
            match crate::tables::voice_matrix_hd(emitter_hd, listener_hd, &falloffs, row.falloff, row.spread, channels) {
                Ok((m, rel, _)) => (Some(m), rel[0] * rel[0] + rel[1] * rel[1] + rel[2] * rel[2]),
                Err(e) => return silent(format!("{}: 3D matrix {e}", row.sound)),
            }
        };
        let spec = VoiceSpec {
            gain: gain as f32,
            pitch_percent: c.pitch_percent,
            fade_in_ticks: row.fade_in,
            fade_out_ticks: row.fade_out,
            looped: row.looped,
            loop_start: 0,
            is_2d: row.is_2d,
            bus: self.bus_for(&row.channel),
        };
        let Some(mixer) = &self.mixer else { return silent("no audio output".into()) };
        let started = match mixer.lock() {
            Ok(mut m) => m.start_at_prio(src, spec, matrix, row.priority).inspect(|&v| {
                m.set_duration(v, row.duration); // duration: the row's `Duration` ends the voice
                if dist2 > 0.0 {
                    m.set_distance(v, dist2);
                }
            }),
            Err(_) => return silent("mixer poisoned".into()),
        };
        match started {
            Some(voice) => Played::Started { voice, sound: sound.to_owned(), member: row.sound.clone(), path, at: CueAt::Item },
            None => silent(format!("{}: refused by the voice cap", row.sound)),
        }
    }

    fn source(&mut self, row: &SoundRow) -> Result<(String, Source), String> {
        if !row.stream {
            if let Some((p, c)) = row.paths().into_iter().find_map(|p| self.clips.get(&p).map(|c| (p, c.clone()))) {
                return Ok((p, Source::Clip(c)));
            }
        }
        let mut errors = Vec::new();
        for p in row.paths() {
            match (self.read)(&p) {
                Ok(bytes) if row.stream => return Stream::open(&p, bytes, row.looped).map(|s| (p.clone(), Source::Stream(Box::new(s)))).map_err(|e| format!("{p}: {e}")),
                Ok(bytes) => {
                    let clip = Clip::decode(&p, bytes).map_err(|e| format!("{p}: {e}"))?;
                    self.clips.insert(p.clone(), clip.clone());
                    return Ok((p, Source::Clip(clip)));
                }
                Err(e) => errors.push(format!("{p}: {e}")),
            }
        }
        Err(format!("{}: no installed file ({})", row.sound, errors.join("; ")))
    }

    /// Resolve a prepared cue's installed channel on this player's mixer.
    pub fn bus_for(&mut self, channel: &str) -> Option<usize> {
        if let Some(b) = self.buses.get(channel) {
            return *b;
        }
        let bus = self.bank.channel_path(channel).ok().and_then(|path| {
            let spec: Vec<(String, Vec<CompressorParams>)> = path
                .iter()
                .map(|(id, nodes)| (id.clone(), nodes.iter().filter(|n| n.kind == "compressor").map(|n| CompressorParams::from_node(|k| n.param(k)).0).collect()))
                .collect();
            if spec.is_empty() {
                return None;
            }
            self.mixer.as_ref()?.lock().ok().map(|mut m| m.bus(&spec))
        });
        self.buses.insert(channel.to_owned(), bus);
        bus
    }
}

#[cfg(test)]
#[path = "items_play_tests.rs"]
mod tests;
