//! equip seam of [`super::Others`]: a skill action on a drawn unit (the local hero drawn through the other
//! player path, `client::equip`), and the unit's state for the host's busy / ready answers.

impl super::Others {
    /// A retained actor can draw while its replacement loads. Only the matching
    /// hands and full action set can start a new local weapon action.
    pub fn local_action_hands_ready(&self, id: u32, class: u8, worn: &[(String, String)]) -> bool {
        let Some(unit) = self.units.get(&id) else { return false };
        if !unit.ready || unit.generation != 0 || unit.corpse_of.is_some() {
            return false;
        }
        let request = super::request_key(class, worn);
        unit.actor.as_ref().is_some_and(|(look, _)| look.actions_ready)
            && super::requested_hands(&unit.request).eq(super::requested_hands(&request))
    }

    /// Plays skill `skill` (skills.txt row) on the drawn unit `id`, facing `target` (plan HD; None keeps the
    /// facing): the look's clip of the skill in its weapon family (`equip::Actions::for_skill`). One line.
    pub fn action(&mut self, id: u32, skill: u32, target: Option<[f32; 3]>) -> Result<String, String> {
        self.action_timed(id, skill, target, None)
    }

    /// ord26 addendum: plays skill `skill` on the drawn unit `id` with optional AnimData SC FCR `timing`
    /// (`ClassicSpellPose` when an HD release marker exists, else uniform rate scaling to `timing.cycle_s`).
    pub fn action_timed(
        &mut self,
        id: u32,
        skill: u32,
        target: Option<[f32; 3]>,
        timing: Option<&crate::attack::SpellTiming>,
    ) -> Result<String, String> {
        let unit = self.units.get_mut(&id).ok_or_else(|| format!("unit {id} is not drawn"))?;
        let (look, actor) = unit.actor.as_mut().ok_or_else(|| format!("unit {id}: its look is still loading"))?;
        let (state, clip) = look.actions_now().for_skill(skill).cloned().ok_or_else(|| format!("skill {skill}: no clip of it in the {} family of look {} (WITHHELD)", look.family, look.key))?;
        if let Some(t) = target {
            actor.face(t);
        }
        unit.spin.retire_action(actor);
        unit.leap_land = None;
        unit.leap_arc = None;
        if let Some((line, land, takeoff, distance)) = leap_sequence(look.actions_now(), actor, skill, target, &look.family)? {
            unit.leap_land = actor.action_serial().map(|serial| (skill, serial, land));
            // The lift (`map_actor::leap_arc`) from the take-off, at the leap path velocity.
            let arc = crate::map_actor::leap_arc::on()
                .then(|| crate::map_actor::leap_arc::LeapArc::new(distance / crate::map_units::HD_PER_SUBTILE, LEAP_PATH_VELOCITY))
                .flatten();
            unit.leap_arc = arc.zip(actor.action_serial()).map(|(arc, serial)| (serial, takeoff, arc));
            let lift = arc.map_or(String::new(), |a| format!(", lift arc {:.2} frames peak {:.1} HD", a.frames(), (0..60).map(|k| a.height_hd(k as f32 / 50.)).fold(0., f32::max)));
            return Ok(format!("{line}{lift}"));
        }
        if let Some(line) = dragon_flight_sequence(look.actions_now(), actor, skill, &look.family)? {
            return Ok(line);
        }
        let d = actor.play_action_as(&clip, Some(&state)).map_err(|e| format!("skill {skill} clip {clip}: {e}"))?;
        let fcr_note = apply_timing(actor, skill, &clip, d, timing);
        Ok(format!("skill {skill}: {state} {clip} ({} family, {d:.3} s{fcr_note})", look.family))
    }

    /// Whether the drawn unit `id` plays an action (a cast or attack clip).
    pub fn acting(&self, id: u32) -> bool {
        self.units.get(&id).is_some_and(|unit|
            unit.actor.as_ref().is_some_and(|(_, actor)| unit.spin.busy(actor)))
    }

    /// Item units staged in the last frame (a skinned item: `equip::skin_key`) and the skinned items with
    /// their CPU rigs.
    pub fn items_staged(&self) -> (Vec<&str>, Vec<&str>) {
        (self.staged_items.iter().map(String::as_str).collect(), self.item_rigs.keys().map(String::as_str).collect())
    }

    /// the worn colour inputs of the units (d2r-client, unit id -> (body location, colour inputs)).
    pub fn set_worn_colours(&mut self, colours: std::sync::Arc<std::collections::BTreeMap<u32, Vec<(String, crate::equip::colour::ColourItem)>>>) {
        self.tint.set_colours(colours);
    }

    /// whether every ready look has its action clips (they load after the look).
    pub fn actions_settled(&mut self) -> bool {
        self.adopt();
        self.looks.values().all(|s| match s {
            super::LookState::Ready(l) => l.actions_settled(),
            super::LookState::Loading => false,
            super::LookState::Withheld => true,
        })
    }

    /// Round 3 batch evidence: the colour programs, the units' coloured composits, the body colour draws, and the
    /// staged copies with the geometry they share with their template ((meshes, vertex buffers, index buffers)).
    pub fn tint_report(&self) -> serde_json::Value {
        let copies: std::collections::BTreeMap<&str, serde_json::Value> = self.copies.iter().map(|(k, (m, ..))| {
            let template = crate::equip::tint::template_of(k);
            let shared = self.items.get(template).map(|t| m.shares_geometry(&t.0));
            (k.as_str(), serde_json::json!({"template": template, "sharedWithTemplate": shared, "staged": self.staged_items.contains(k)}))
        }).collect();
        let pairs: Vec<serde_json::Value> = self.copies.iter().flat_map(|(a, (ma, ..))| self.copies.iter().filter(move |(b, _)| a < *b).map(move |(b, (mb, ..))| (a, ma, b, mb)))
            .map(|(a, ma, b, mb)| serde_json::json!({"a": a, "b": b, "shared": ma.shares_geometry(mb)})).collect();
        let body: std::collections::BTreeMap<String, serde_json::Value> = self.body.iter()
            .map(|(id, t)| (id.to_string(), serde_json::json!({"groupsTintedThisFrame": t.tinted_now(), "groups": t.receipt()}))).collect();
        let avatar = self.avatar.map(|id| serde_json::json!({"id": id, "groupsTintedThisFrame": self.avatar_body.tinted_now(), "groups": self.avatar_body.receipt()}));
        serde_json::json!({"tint": self.tint.report(), "copies": copies, "copyPairs": pairs, "body": body, "avatar": avatar})
    }

    /// the local hero drawn by the scene's avatar actor is unit `id` of the colour inputs (None: no avatar).
    pub fn set_avatar(&mut self, id: Option<u32>) {
        if self.avatar != id {
            self.avatar_body = Default::default();
        }
        self.avatar = id;
    }

    /// stages the avatar's armor part colours over `actor` (the scene's avatar), after its stage of this
    /// frame (`staged`: that stage succeeded). `ring` and `bank`: the avatar's own.
    pub fn stage_avatar(&mut self, actor: &crate::map_actor::PlayerActor, staged: bool, device: &wgpu::Device, queue: &wgpu::Queue,
        ring: &crate::map_terrain::BankRing, bank: &dyn Fn(&[u8]) -> crate::Result<Vec<u8>>) -> Result<(), String> {
        let Some(id) = self.avatar else { return Ok(()) };
        if crate::map_actor::equip_actor::actor_tint_weapon_fast_on() {
            if !self.tint.is_ready() {
                if self.avatar_body.is_empty() {
                    return Ok(());
                }
                let empty = Default::default();
                return self.avatar_body.stage(id, actor, staged, device, queue, &mut self.tint, ring, bank, &empty);
            }
            if self.tint.selectors(id).is_empty()
                && self.avatar_body.is_empty()
                && self.tint.unit_state_cb2(id).is_none()
                && self.tint.player_state_shift(id).is_none()
            {
                return Ok(());
            }
        }
        let sel = if self.tint.is_ready() { self.tint.selectors(id).clone() } else { Default::default() };
        self.avatar_body.stage(id, actor, staged, device, queue, &mut self.tint, ring, bank, &sel)
    }

    /// draws the avatar with its armor part colours (the plain record without an avatar id).
    pub fn record_avatar(&self, actor: &crate::map_actor::PlayerActor, pass: &mut wgpu::RenderPass<'_>) {
        match self.avatar {
            Some(_) => self.avatar_body.record(actor, pass),
            None => actor.record(pass),
        }
    }

    /// unit `id`'s held item and helm colours for a holder outside the tracker (the avatar's held items):
    /// the key-112 pipeline and item code -> (selector, item CB2). Empty until the programs are ready.
    pub fn held_colours(&mut self, id: u32) -> crate::weaponcast::HeldColours {
        if !self.tint.is_ready() {
            return (None, Default::default());
        }
        let sel = self.tint.selectors(id).clone();
        let held = crate::equip::tint::held_selectors(&sel);
        let map = held.into_iter().filter_map(|(code, c)| self.tint.cb2(c).cloned().map(|cb2| (code, (c, cb2)))).collect();
        (self.tint.item_pipeline_arc(), map)
    }

    pub fn avatar_ethereal(&self) -> Option<(&crate::equip::ethereal::Ethereal, u32)> {
        Some((&self.tint.ethereal, self.avatar?))
    }

    pub fn ethereal_seen(&self, held: Option<&crate::weaponcast::Held>) -> bool {
        self.staged_items.iter().any(|unit| crate::equip::ethereal::split_ethereal(unit).1.is_some())
            || held.is_some_and(|h| h.ethereal_draws().next().is_some())
    }

    /// the fade rows of the staged ethereal weapon and shield copies (`#e<alpha>`) and the original resolve into
    /// `hdr` (after the player's hair weighted pass; the scene's equip HOOK). Returns the draws.
    #[cfg(feature = "map-particles")]
    pub fn encode_ethereal(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, hdr: &wgpu::Texture, hdr_view: &wgpu::TextureView,
        depth: &wgpu::TextureView, held: Option<&crate::weaponcast::Held>) -> Result<usize, String>
    {
        let mut draws = vec![];
        for unit in &self.staged_items {
            if crate::equip::ethereal::split_ethereal(unit).1.is_none() {
                continue;
            }
            let coloured = crate::equip::tint::key_colour(unit).is_some();
            if let Some(models) = self.items.get(unit).map(|m| &m.0).or_else(|| self.copies.get(unit).map(|c| &c.0)) {
                draws.push((unit.as_str(), models, coloured));
            }
        }
        if let Some(held) = held {
            draws.extend(held.ethereal_draws());
        }
        if draws.is_empty() {
            self.tint.ethereal.drawn_last_frame = 0;
            return Ok(0);
        }
        self.tint.ethereal.encode(device, queue, encoder, hdr, hdr_view, depth, &draws)
    }

    /// Batch diagnosis only (`bin/client-equip` case 12): see `Ethereal::diag`.
    pub fn ethereal_diag(&mut self, diag: u8) {
        self.tint.ethereal.diag(diag);
    }

    /// Whether the item colour programs are ready.
    pub fn tint_ready(&self) -> bool {
        self.tint.is_ready()
    }

    /// The look of the drawn unit `id`: (key, weapon family, held item units).
    pub fn look(&self, id: u32) -> Option<(&str, &str, Vec<&str>)> {
        let (look, _) = self.units.get(&id)?.actor.as_ref()?;
        Some((look.key.as_str(), look.family.as_str(), look.items.iter().map(|i| i.unit.as_str()).collect()))
    }
}

/// Batch (`equip` installed test): the looks of `players` (class, worn) through the loader on the CPU, one line
/// each with the family, the held items (the helm in slot 0), the action clips and the notes.
pub fn prepare_equip(root: &std::path::Path, players: &[(u8, Vec<(String, String)>)]) -> Result<Vec<String>, String> {
    let mut l = super::Loader::open(root)?;
    let mut out = Vec::new();
    for (class, worn) in players {
        let (look, models) = l.load(*class, worn);
        let look = match look {
            Ok(look) => look,
            Err(e) => {
                out.push(format!("class {class} {worn:?} WITHHELD ({e})"));
                continue;
            }
        };
        let withheld: Vec<String> = models.iter().filter_map(|(u, m, _)| m.as_ref().err().map(|e| format!("{u}: {e}"))).collect();
        let rigs: Vec<String> = std::mem::take(&mut l.item_rigs).iter().map(|(u, r)| format!("{u}: {}", r.iter().map(|x| x.state_machine.as_str()).collect::<Vec<_>>().join(", "))).collect();
        let items: Vec<String> = look.items.iter().map(|i| format!("slot {} {} at {} ({})", i.slot, i.unit, i.socket, i.placement)).collect();
        let modes: Vec<String> = look.actions_now().modes.iter().map(|(m, (_, c))| format!("{m} {c}")).collect();
        out.push(format!("{} family {} loco {:?} items {items:?} modes {modes:?} skill clips {} models withheld {withheld:?} rigs {rigs:?} notes {:?} {:?}",
            look.key, look.family, look.clips.loco.iter().map(|r| r.2.as_str()).collect::<Vec<_>>(), look.actions_now().skills.len(), look.clips.notes, look.actions_now().notes));
    }
    Ok(out)
}

/// Leap (132) / Leap Attack (143) play their installed steps as one action: the take-off once, the air
/// clip played ONCE and stretched over the flight (move: SKILL_LEAP_AIR `bodyLoopCount` 1; it looped before,
/// the user's ZIP 6 report; `D2R_LEAP_STRETCH=0` loops it again) for the flight to `target` (the presented landing point), the landing once (Leap Attack: the landing
/// with a target, step 2; the no-target landing, step 3, is not chosen: whether a target was hit is the server's,
/// UNRESOLVED here). Flight = horizontal distance / the leap ground speed (D2MOO `SKILLS_SetVelocityForLeap`:
/// charstats RunSpeed 9 << 8 path velocity = 14.0625 subtiles/s, legacy code reconstruction; the same speed draws the
/// hero's flight in d2r-client), at least skills.txt Param5 "Minimum Airborn Frames" 8 (25 Hz). None: not a leap or
/// the look has no leap steps. `D2R_LEAP=0` plays the take-off clip only (the earlier presentation).
/// The line and the sequence time (s) at which the land step begins.
/// The Leap air step plays once stretched over the flight unless `D2R_LEAP_STRETCH=0|off`.
fn leap_stretch() -> bool {
    !matches!(std::env::var("D2R_LEAP_STRETCH").map(|v| v.trim().to_ascii_lowercase()).as_deref(), Ok("0" | "off"))
}

/// The leap path velocity (D2MOO `SKILLS_SetVelocityForLeap`: charstats RunSpeed 9 << 8; legacy code reconstruction).
const LEAP_PATH_VELOCITY: f32 = 2304.;

/// The windup step length (s). Default ON: 200 ms (the classic Leap sequence's first event, frame 5 at
/// 25 Hz; d2r-client takes off at the same time). `D2R_LEAP_TAKEOFF_MS=0|off`: None, the installed windup clip
/// plays once (0.267 s); 1..=2000 sets the time.
fn leap_takeoff_s() -> Option<f32> {
    match std::env::var("D2R_LEAP_TAKEOFF_MS").map(|v| v.trim().to_ascii_lowercase()) {
        Ok(v) if v == "0" || v == "off" => None,
        Ok(v) => Some(v.parse::<u32>().ok().filter(|ms| (1..=2000).contains(ms)).unwrap_or(200) as f32 / 1000.),
        Err(_) => Some(0.2),
    }
}

/// Returns (line, land step start s, take-off s = windup length, flight distance HD).
fn leap_sequence(actions: &crate::equip::Actions, actor: &mut crate::map_actor::PlayerActor, skill: u32, target: Option<[f32; 3]>, family: &str) -> Result<Option<(String, f32, f32, f32)>, String> {
    use crate::map_actor::{ActionStep, StepLength};
    const LEAP_HD_PER_SECOND: f32 = LEAP_PATH_VELOCITY / 4096. * 25. * crate::map_units::HD_PER_SUBTILE;
    const MIN_AIR_S: f32 = 8. / 25.;
    if !crate::skill_identity::retail(skill) || !matches!(skill, 132 | 143) || std::env::var("D2R_LEAP").is_ok_and(|v| v.trim() == "0") {
        return Ok(None);
    }
    let Some(steps) = actions.steps.get(&skill).filter(|s| s.len() >= 3) else { return Ok(None) };
    let at = actor.at();
    let distance = target.map_or(0., |t| (t[0] - at[0]).hypot(t[2] - at[2]));
    let flight = (distance / LEAP_HD_PER_SECOND).max(MIN_AIR_S);
    let step = |i: usize, length| ActionStep { clip: steps[i].1.clone(), length, state: Some(steps[i].0.clone()) };
    let air = if leap_stretch() { StepLength::Stretched(flight) } else { StepLength::Seconds(flight) };
    let takeoff = leap_takeoff_s();
    let seq = [step(0, takeoff.map_or(StepLength::Plays(1), StepLength::Stretched)), step(1, air), step(2, StepLength::Plays(1))];
    let name = format!("leap:{skill}:{family}");
    let total = actor.define_sequence(&name, &seq).map_err(|e| format!("skill {skill} leap steps: {e}"))?;
    actor.play_action_as(&name, None).map_err(|e| format!("skill {skill} leap: {e}"))?;
    let windup = match takeoff {
        Some(t) => t,
        None => actor.set().duration(&steps[0].1).map_err(|e| format!("skill {skill} leap windup: {e}"))?,
    };
    Ok(Some((format!("skill {skill}: leap {} (take-off {windup:.3} s) -> {} ({flight:.3} s air over {distance:.1} HD) -> {} ({family} family, {total:.3} s)", steps[0].1, steps[1].1, steps[2].1), windup + flight, windup, distance)))
}

/// Dragon Flight (275) plays its two installed steps as one continuous sequence: the vanish hop
/// (`*_dragonflight_start`) followed by the arrival flying kick (`*_dragonflight_kick`).
/// `D2R_DRAGON_FLIGHT_SEQ=0` plays only the start clip.
fn dragon_flight_sequence(
    actions: &crate::equip::Actions,
    actor: &mut crate::map_actor::PlayerActor,
    skill: u32,
    family: &str,
) -> Result<Option<String>, String> {
    use crate::map_actor::{ActionStep, StepLength};
    if !crate::skill_identity::retail(skill)
        || skill != crate::classfx::assassin::DRAGON_FLIGHT
        || std::env::var("D2R_DRAGON_FLIGHT_SEQ").is_ok_and(|v| v.trim() == "0")
    {
        return Ok(None);
    }
    let Some(steps) = actions.steps.get(&skill).filter(|s| s.len() >= 2) else {
        return Ok(None);
    };
    let seq = [
        ActionStep { clip: steps[0].1.clone(), length: StepLength::Plays(1), state: Some(steps[0].0.clone()) },
        ActionStep { clip: steps[1].1.clone(), length: StepLength::Plays(1), state: Some(steps[1].0.clone()) },
    ];
    let name = format!("dragonflight:{skill}:{family}");
    let total = actor.define_sequence(&name, &seq).map_err(|e| format!("skill {skill} flight steps: {e}"))?;
    actor.play_action_as(&name, None).map_err(|e| format!("skill {skill} flight: {e}"))?;
    Ok(Some(format!(
        "skill {skill}: dragon flight {} -> {} ({family} family, {total:.3} s)",
        steps[0].1, steps[1].1
    )))
}

/// Applies a classic `timing` to the clip `clip` (duration `d` s) that `actor` just started for `skill`: the
/// forwarded HD rate of an FCR timing, else the release-mapped pose, else a uniform rate to the classic cycle. A
/// `_start` clip of a sequence stays unscaled. Returns the log note (empty without a timing). Shared by the local hero
/// drawn by this path ([`super::Others::action_timed`]) and other players' casts.
pub(super) fn apply_timing(actor: &mut super::PlayerActor, skill: u32, clip: &str, d: f32, timing: Option<&crate::attack::SpellTiming>) -> String {
    let mut fcr_note = String::new();
    // A `_start` clip is only the first part of a multi-clip skill
    // (`ht2_dragonflight_start`, 0.400 s: the hop). Its timing covers the whole sequence (23 rows: the cast, then
    // the kick), so scaling the clip to it stretched the hop 2.5x. Which share of the sequence each HD clip spans
    // is UNRESOLVED: the clip plays unscaled. The client's send cadence keeps the classic cycle. SC casts keep FCR.
    let partial = clip.ends_with("_start") && timing.is_some_and(|t| t.source.starts_with("sequence "));
    if partial {
        fcr_note = ", a sequence start clip: unscaled (its share of the classic cycle UNRESOLVED)".into();
    }
    if let Some(timing) = timing.filter(|_| !partial) {
        let release = crate::classfx::timelines(skill)
            .and_then(|t| crate::map_particles::cast::release_time_of(&t, clip));
        // An FCR timing plays the clip at the forwarded HD rate to its end (`spell_pose`).
        if let Some(pose) = crate::attack::ClassicSpellPose::forwarded(timing, d) {
            actor.set_classic_spell_pose(pose);
            fcr_note = format!(
                ", HD rate {:.3} to the clip end ({:.3} s), classic action {:.3} s, cycle {:.3} s ({})",
                pose.rate().unwrap_or(1.0), pose.wall_s(), timing.action_s, timing.cycle_s, timing.source
            );
        } else if let Some(pose) = release.and_then(|r| crate::attack::ClassicSpellPose::new(timing, r, d)) {
            actor.set_classic_spell_pose(pose);
            fcr_note = format!(", FCR pose {:.3} s ({})", timing.cycle_s, timing.source);
        } else if d.is_finite() && d > 0.0 && timing.cycle_s > 0.0 {
            actor.set_action_rate(d / timing.cycle_s);
            fcr_note = format!(", FCR rate {:.2}x -> {:.3} s ({})", d / timing.cycle_s, timing.cycle_s, timing.source);
        }
    }
    fcr_note
}
