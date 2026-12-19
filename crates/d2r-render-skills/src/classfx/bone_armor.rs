//! Skill 68 installs a physical absorb pool at the source action marker.
use super::battle_cry::text;
use super::ring_presentation::{self, Presentation, Row};
use super::transformed_melee::ManaCost;
use super::{CasterPlan, Read, cast, int, named_overlay};
use crate::map_avatar::AvatarId;
use crate::map_particles::buff::avatar_root;
use crate::map_particles::cast::MissilePlan;
use crate::map_particles::castapi::{EffectMotion, EffectUnit, diabclip::clip_plan, state::Follow};
use crate::map_particles::diablo::CLASSIC_HZ;
use crate::map_player_hit::{bone_armor, cast_bone_armor, clear_bone_armor};
use std::sync::{Arc, Mutex};

pub const ID: u32 = 68;
const SKILL: &str = "Bone Armor";
const FRONT: &str = "bonearmor_front";
const CALC: &str = "(ln12 + (skill('Bone Wall'.blvl) + skill('Bone Prison'.blvl)) * par8)*256";

struct Source {
    capacity: [i32; 2],
    mana: ManaCost,
    overlay: Option<CasterPlan>,
}

impl Source {
    fn capacity256(&self, rank: i32) -> Option<i32> {
        // The practice player has no learned hard ranks for either synergy.
        let [base, increment] = self.capacity;
        increment.checked_mul(rank.checked_sub(1)?)?.checked_add(base)?.checked_mul(256)
    }
}

struct Pending {
    clip: String,
    due: f64,
}

static SOURCE: Mutex<Option<Arc<Source>>> = Mutex::new(None);
static PENDING: Mutex<Option<Pending>> = Mutex::new(None);

fn read_source(skill: &Row, states: &[Row]) -> Result<Source, String> {
    let expected = [
        ("skill", SKILL), ("charclass", "nec"), ("anim", "SC"), ("srvdofunc", "18"),
        ("aurastate", "bonearmor"), ("auralencalc", ""), ("aurastat1", "bonearmor"),
        ("aurastat2", "bonearmormax"), ("aurastatcalc1", CALC), ("aurastatcalc2", CALC),
        ("auraevent1", "absorbdamage"), ("auraeventfunc1", "22"),
    ];
    if int(skill, "*Id") != Some(ID as i32) || expected.into_iter().any(|(key, value)| text(skill, key) != value) {
        return Err("unsupported Bone Armor absorb row".into());
    }
    let state = states.iter().find(|row| int(row, "*ID") == Some(14) && text(row, "state") == "bonearmor")
        .ok_or("Bone Armor state 14 missing")?;
    if [("nooverlays", "1"), ("setfunc", "6"), ("remfunc", "3"), ("overlay1", FRONT)]
        .into_iter().any(|(key, value)| text(state, key) != value)
    {
        return Err("unsupported Bone Armor state binding".into());
    }
    let coefficient = |key| int(skill, key).filter(|v| *v > 0).ok_or_else(|| format!("Bone Armor {key} missing"));
    Ok(Source { capacity: [coefficient("Param1")?, coefficient("Param2")?], mana: ManaCost::parse(skill)?, overlay: None })
}

pub(super) fn load(read: Read, skill: &Row, states: &[Row], overlays: &[Row], install: bool) -> Result<MissilePlan, String> {
    let mut source = read_source(skill, states)?;
    let mut plan = clip_plan(ID, SKILL, "", 0.);
    let visual = named_overlay(read, FRONT, overlays).and_then(|overlay| {
        let frames = overlays.iter().find(|row| int(row, "*ID") == Some(141) && text(row, "overlay") == FRONT)
            .and_then(|row| int(row, "*Frames")).filter(|frames| *frames > 0).ok_or("Bone Armor front overlay row missing")?;
        Ok((overlay, frames))
    });
    match visual {
        Ok((overlay, frames)) => {
            plan = clip_plan(ID, SKILL, &overlay.program, frames as f32 / CLASSIC_HZ);
            plan.entity = overlay.definition.clone();
            plan.offset = overlay.offset;
            source.overlay = Some(overlay);
        }
        Err(error) if install => println!("906 classes Bone Armor front overlay WITHHELD ({error})"),
        Err(_) => {}
    }
    if install {
        *SOURCE.lock().map_err(|_| "Bone Armor source lock poisoned")? = Some(Arc::new(source));
    }
    Ok(plan)
}

pub(super) fn ready() -> bool {
    SOURCE.lock().is_ok_and(|source| source.is_some())
}

pub fn begin(clip: &str, duration: f32) {
    let release = super::timelines(ID).and_then(|table| cast::clip_release(&table, clip).ok());
    if !ready() {
        println!("906 classes Bone Armor gameplay WITHHELD (installed source unavailable)");
        return;
    }
    let Some(release) = release.filter(|r| (0.0..=duration).contains(&r.time)) else {
        println!("906 classes Bone Armor gameplay WITHHELD (missing action marker for {clip})");
        return;
    };
    let due = cast::clock(0.) + f64::from(release.time);
    if let Ok(mut pending) = PENDING.lock() {
        *pending = Some(Pending { clip: clip.into(), due });
    }
}

pub(super) fn cancel() {
    if let Ok(mut pending) = PENDING.lock() {
        *pending = None;
    }
}

pub(super) fn clear() {
    cancel();
    clear_bone_armor();
}

fn take_release(now: f64, action: Option<&str>) -> bool {
    let Ok(mut pending) = PENDING.lock() else { return false };
    if pending.as_ref().is_some_and(|cast| action != Some(cast.clip.as_str())) {
        *pending = None;
    }
    pending.take_if(|cast| now + 1e-6 >= cast.due).is_some()
}

pub(super) fn tick(caster: Option<[f32; 3]>, action: Option<&str>) {
    let now = cast::clock(0.);
    let Some(at) = caster.filter(|_| take_release(now, action)) else {
        if caster.is_none() {
            clear();
        }
        return;
    };
    let result = (|| {
        let source = SOURCE.lock().ok().and_then(|source| source.clone()).ok_or("installed source unavailable")?;
        let rank = super::necro_curse::active_rank().filter(|rank| *rank > 0).ok_or("active rank unavailable")?;
        let capacity = source.capacity256(rank).ok_or("invalid armor capacity")?;
        let armor = cast_bone_armor(capacity, source.mana.cost256(rank))?;
        println!("906 classes Bone Armor released rank {rank}, capacity {} Q8", armor.maximum256);
        if let Some(overlay) = &source.overlay {
            present(overlay, armor.generation, at, now);
        }
        Ok::<(), &'static str>(())
    })();
    if let Err(reason) = result {
        println!("906 classes Bone Armor release WITHHELD ({reason})");
    }
}

struct FollowArmor {
    follow: Follow,
    generation: u64,
    lifetime: Mutex<(f32, bool)>,
}

impl EffectMotion for FollowArmor {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        let mut lifetime = self.lifetime.lock().unwrap_or_else(|error| error.into_inner());
        if !lifetime.1 {
            lifetime.0 = lifetime.0.max(t);
        }
        drop(lifetime);
        self.follow.path(t)
    }

    fn speed_at(&self, t: f32) -> f32 {
        self.follow.speed_at(t)
    }

    fn rotation_at(&self, t: f32) -> Option<[f32; 4]> {
        self.follow.rotation_at(t)
    }

    fn warps_with_player(&self) -> bool {
        true
    }

    fn live_range_s(&self) -> Option<f32> {
        let live = bone_armor().is_some_and(|armor| armor.generation == self.generation);
        let mut lifetime = self.lifetime.lock().unwrap_or_else(|error| error.into_inner());
        lifetime.1 |= !live;
        Some(if lifetime.1 { lifetime.0 } else { f32::INFINITY })
    }
}

fn present(overlay: &CasterPlan, generation: u64, at: [f32; 3], now: f64) {
    let root = avatar_root().filter(|root| root.avatar == AvatarId::Sorceress);
    let motion = FollowArmor { follow: Follow::new(at, 0., root), generation, lifetime: Mutex::new((0., false)) };
    let unit = EffectUnit {
        missile: None,
        program: overlay.program.clone(), anchor: at, delay_s: 0., life_s: f32::INFINITY,
        offset: overlay.offset, track: None, missile_frames: None, motion: Arc::new(motion),
        running_for_life: true, hide_at_end: overlay.hard_kill_on_destroy, light: false,
        label: SKILL.into(), host_ints: Vec::new(), seed: None, policies: Vec::new(), model_missile: false,
    };
    ring_presentation::enqueue(Presentation {
        skill: ID, name: SKILL, missile: None, event: "bone armor state", clock: (now * f64::from(CLASSIC_HZ)) as u64,
        target: None, units: vec![unit],
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_particles::{ParticleEffect, buff::set_avatar_root, native_particles::NativeEffect};
    use crate::map_player_hit as player;
    use crate::prepared::packaging;
    use d2r_assets::prepared::{Cache, Inputs, InstalledGame, Mode, Outputs, Preparer};
    use d2r_particles::pvm::{EffectInstance, InstanceConfig, SeedPolicy, SlotRule};

    struct ArmorPack(MissilePlan);

    impl Preparer for ArmorPack {
        fn kind(&self) -> String { "bone-armor-test".into() }
        fn label(&self) -> String { "Bone Armor front".into() }
        fn version(&self) -> u32 { 1 }
        fn params(&self) -> Vec<u8> { format!("{}{}", self.0.program, crate::prepared::packaging::pack_rev_tag()).into_bytes() } // Native vector field / soft ribbon pair (empty when both are off)

        fn prepare(&self, input: &Inputs, out: &mut Outputs) -> d2r_assets::Result<()> {
            let session = packaging::Session::new(input, "bonearmor")?;
            let spec = cast::missile_pack_spec(&self.0);
            let options = packaging::PackOptions {
                soft_all_records: true, painted_meshes: true, axial_quads: true, default_mesh_adapter: true,
                variant_seeds: cast::variant_seeds(), ..Default::default()
            };
            let options = cast::missile_pack_options(&spec, &self.0, options);
            packaging::pack_with(&session, &spec, &options, out)?;
            Ok(())
        }
    }

    #[test]
    #[ignore = "requires installed assets and offline shader translator"]
    fn installed_bone_armor_releases_tracks_and_animates_from_live_pool() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        let plan = super::super::class_plans(&read, true).into_iter()
            .find(|(id, _)| *id == ID).unwrap().1.unwrap();
        let source = SOURCE.lock().unwrap().clone().unwrap();
        assert_eq!((source.capacity256(1), source.capacity256(20)), (Some(20 * 256), Some(305 * 256)));
        assert_eq!((source.mana.cost256(1), source.mana.cost256(20)), (11 * 256, 30 * 256));
        assert!(super::super::uses_delayed_release(ID));
        let timelines = super::super::timelines(ID).unwrap();
        assert!((cast::clip_release(&timelines, "hth_cast").unwrap().time - 0.3).abs() < 1e-6);

        let (skills, missiles) = (read(cast::SKILLS_TXT).unwrap(), read(cast::MISSILES_TXT).unwrap());
        let damage = crate::map_monsters::damage_tables(
            &String::from_utf8_lossy(&skills), &String::from_utf8_lossy(&missiles), None, 1).unwrap();
        crate::map_units::with_units(|registry| registry.set_damage_tables(Some(damage),
            crate::map_units::D2Seed::for_unit(17, 0)));
        player::note_tables_from(&read);
        player::select_player_mana_class("Necromancer");
        player::with_player(17, |_| ()).unwrap();
        player::set_unlimited_cast_mana(false);
        let start = player::current_player_mana().unwrap();
        assert_eq!(start.current256, 25 * 256);
        let at = [12., 1., 16.];
        set_avatar_root(AvatarId::Sorceress, at, 0.);
        clear();
        ring_presentation::take();
        begin("hth_cast", 0.8);
        cast::advance_clock(0.15);
        tick(Some(at), Some("hth_cast"));
        assert!(bone_armor().is_none());
        tick(Some(at), Some("hit"));
        cast::advance_clock(0.3);
        tick(Some(at), Some("hth_cast"));
        assert!(bone_armor().is_none());
        assert_eq!(player::current_player_mana(), Some(start));
        assert!(ring_presentation::take().is_empty());

        let release = || {
            begin("hth_cast", 0.8);
            cast::advance_clock(0.301);
            tick(Some(at), Some("hth_cast"));
        };
        release();
        let first = bone_armor().unwrap();
        assert_eq!(first.remaining256, 20 * 256);
        assert_eq!(player::current_player_mana().unwrap().current256, 14 * 256);
        let [event]: [_; 1] = ring_presentation::take().try_into().ok().unwrap();
        let [unit]: [_; 1] = event.units.try_into().ok().unwrap();
        assert_eq!(unit.program, plan.program);
        assert_eq!(unit.motion.live_range_s(), Some(f32::INFINITY));
        set_avatar_root(AvatarId::Sorceress, [15., 2., 20.], 1.);
        assert_eq!(unit.motion.path(0.7).0, [3., 1., 4.]);
        let hit = player::with_player(17, |p| p.missile_end(3, "quillrat1", "spike1", 1, 2 * 256, Vec::new())).flatten().unwrap();
        assert_eq!(hit.damage256, 0);
        assert!(bone_armor().unwrap().remaining256 < first.remaining256);

        release();
        let refreshed = bone_armor().unwrap();
        assert_ne!(refreshed.generation, first.generation);
        assert_eq!(refreshed.remaining256, first.maximum256);
        assert_eq!(unit.motion.live_range_s(), Some(0.7));
        assert_eq!(player::current_player_mana().unwrap().current256, 3 * 256);
        let [event]: [_; 1] = ring_presentation::take().try_into().ok().unwrap();
        assert_eq!(event.units[0].motion.live_range_s(), Some(f32::INFINITY));
        release();
        assert_eq!(bone_armor(), Some(refreshed));
        assert!(ring_presentation::take().is_empty());
        assert!(player::spend_player_mana(3 * 256).unwrap().2);
        player::set_unlimited_cast_mana(true);
        release();
        assert_eq!(player::current_player_mana().unwrap().current256, 0);
        assert_ne!(bone_armor(), Some(refreshed));
        let [event]: [_; 1] = ring_presentation::take().try_into().ok().unwrap();
        let hit = player::with_player(17, |p| p.missile_end(3, "quillrat1", "spike1", 1, 21 * 256, Vec::new())).flatten().unwrap();
        assert!(hit.damage256 >= 256);
        assert!(bone_armor().is_none());
        assert_eq!(event.units[0].motion.live_range_s(), Some(0.));
        release();
        let [event]: [_; 1] = ring_presentation::take().try_into().ok().unwrap();
        super::super::clear_transformed_melee();
        assert!(bone_armor().is_none());
        assert_eq!(event.units[0].motion.live_range_s(), Some(0.));
        player::set_unlimited_cast_mana(false);

        // ParticleEffect::load reads loose prepared bundle files from disk.
        d2r_assets::prepared_bundle::set_thread_override_for_test(Some(false));
        struct BundleGuard;
        impl Drop for BundleGuard {
            fn drop(&mut self) {
                d2r_assets::prepared_bundle::set_thread_override_for_test(None);
            }
        }
        let _bundle_guard = BundleGuard;
        let dir = std::env::temp_dir().join(format!("bone-armor-pack-{}", std::process::id()));
        let cache = Cache::open(&dir, Mode::On).unwrap();
        let entry = cache.ensure(&ArmorPack(plan.clone()), &InstalledGame).unwrap();
        let bundle = entry.path(&format!("bundles/fx-{}", plan.bundle_key()));
        let effect = NativeEffect::load(game.mirror(), ParticleEffect::load(&plan.program, &bundle, &entry.path("")).unwrap()).unwrap();
        let program = Arc::new(d2r_particles::pvm::EffectProgram::bind(&read(&plan.program).unwrap()).unwrap());
        let mut vm = EffectInstance::new(program, InstanceConfig {
            native_axes: true, slot_rule: SlotRule::Native, seed: SeedPolicy::Native { root_word: 17 }, ..Default::default()
        }).unwrap();
        let mut mesh_frames = Vec::new();
        for frame in 0..180 {
            vm.tick_frame(1. / 60.).unwrap();
            let frames = effect.frames(&vm).unwrap();
            if [15, 30, 120].contains(&frame) {
                let animated = frames.iter().filter_map(|f| f.side.get("objfx-vb.d12")).collect::<Vec<_>>();
                assert_eq!(animated.len(), 1, "frame {frame}");
                mesh_frames.push(animated[0].clone());
            }
        }
        assert_ne!(mesh_frames[0], mesh_frames[1]);
        assert_ne!(mesh_frames[1], mesh_frames[2]);
        vm.stop_effect();
        vm.tick_frame(1. / 60.).unwrap();
        assert!(effect.frames(&vm).unwrap().iter().all(|f| f.sample[304..308] == [0; 4]));
        println!("Bone Armor installed front: 180 frames, spawn totals {:?}, three different mesh poses", vm.spawned_totals);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
