use super::*;
use crate::map_avatar::CastOutcome;
use crate::map_particles::castapi::{self, MissileEventKind};
use crate::map_player_hit as player;
use crate::map_units::{D2Seed, UnitEventKind, UnitKind, UnitRegistry, with_units};
use crate::prepared::packaging;
use d2r_assets::prepared::{Cache, InstalledGame, Inputs, Mode, Outputs, Preparer};
use d2r_game::missile_collision::mask::MISSILE_BARRIER;
use d2r_game::walkability::CollisionGrid;

const ID: u32 = 112;
const CONCENTRATION: u32 = 113;
const MIGHT: u32 = 98;
const MISSILE: &str = "blessedhammer";
const DT: f32 = 1. / 60.;
const RANK: i32 = 4;
const COST256: i32 = 23 * 64;

struct HammerPack(MissilePlan);

impl Preparer for HammerPack {
    fn kind(&self) -> String { format!("hammer-test-{}", self.0.skill) }
    fn label(&self) -> String { self.0.skill_name.clone() }
    fn version(&self) -> u32 { 2 }
    fn params(&self) -> Vec<u8> { self.0.program.as_bytes().to_vec() }

    fn prepare(&self, input: &Inputs, out: &mut Outputs) -> d2r_assets::Result<()> {
        let session = packaging::Session::new(input, "hammer-test")?;
        let options = packaging::PackOptions {
            soft_all_records: true, painted_meshes: true, axial_quads: true,
            default_mesh_adapter: true, variant_seeds: variant_seeds(), ..Default::default()
        };
        let spec = missile_pack_spec(&self.0);
        // This isolated cast pack is outside the installed core catalogue. Publish the
        // actual files that the cast loader opens, including small aura bundles.
        let mut files = Outputs::default();
        packaging::pack_with(&session, &spec, &missile_pack_options(&spec, &self.0, options), &mut files)?;
        for (name, data) in files.into_files() {
            out.put_streamed(&name, data)?;
        }
        Ok(())
    }
}

#[test]
#[ignore = "requires the installed game and offline shader translator"]
fn installed_blessed_hammer_ordinary_release_spiral_contacts_and_retires() {
    assert!(!crate::classfx::skill_test());
    let root = PathBuf::from(std::env::var_os("D2R_ROOT").unwrap());
    let extracted = root.join(EXTRACTED);
    let game = d2r_assets::gamefiles::require();
    let read = |path: &str| game.read(path).map_err(|e| e.to_string());
    let plans: BTreeMap<_, _> = crate::classfx::class_plans(&read, true).into_iter()
        .filter(|&(id, _)| matches!(id, ID | CONCENTRATION | MIGHT)).collect();
    let plan = plans[&ID].as_ref().unwrap();
    assert_eq!((&*plan.missile, plan.vel, plan.range_frames), (MISSILE, 18, 120.));
    assert!(plan.caster.is_none());
    let cache = Cache::open(&std::env::temp_dir().join(format!("hammer-pack-{}", std::process::id())), Mode::On).unwrap();
    let mut catalogue = Catalogue { effects: BTreeMap::new() };
    let mut native = BTreeMap::new();
    for plan in plans.values() {
        let plan = plan.as_ref().unwrap();
        let entry = cache.ensure(&HammerPack(plan.clone()), &InstalledGame).unwrap();
        let key = plan.program.clone();
        let effect = ParticleEffect::load(&key, &entry.path(&format!("bundles/fx-{}", plan.bundle_key())), &entry.path("")).unwrap();
        if plan.skill == ID {
            #[cfg(feature = "map-viewer")]
            assert_eq!(effect.records.iter().map(|r| r.part).collect::<Vec<_>>(), [0, 2]);
            let shell = effect.records.iter().find(|r| r.part == 2).unwrap();
            assert_eq!(shell.vs.2, "beed093f3251f1b617f98caafa35ea6b1c41c63ee94d5897354d046bc6f49dbc");
            assert_eq!(shell.ps.2, "34605c9bea1b8aa01b36f1ec33019f5c8383e9b53958d1e412e92571cee1f828");
            let colors: Vec<[f32; 4]> = (0..shell.frames).filter_map(|i| {
                let sample = shell.store.frame(i).unwrap().sample;
                (sample[304..308] != [0; 4]).then(|| floats(&sample, 48 + 64).unwrap())
            }).collect();
            assert!(colors.iter().any(|c| c[0] > c[1] && c[1] > c[2] && c[3] > 0.));
            assert!(colors.windows(2).any(|pair| pair[0][3] != pair[1][3]));
            let hammer = Catalogue { effects: BTreeMap::from([(key.clone(), effect.clone())]) };
            let (_, bindings, _) = crate::map_particles::particle_gpu::prepare_pairs(&hammer, &root).unwrap();
            assert_eq!(bindings.len(), effect.records.len());
        }
        native.insert(key.clone(), Arc::new(NativeEffect::load(&extracted, effect.clone()).unwrap()));
        catalogue.effects.insert(key, effect);
    }
    let catalogue = Arc::new(catalogue);
    let (skills, missiles) = (read(SKILLS_TXT).unwrap(), read(MISSILES_TXT).unwrap());
    let (monsters, sizes) = (read("data/global/excel/monstats.txt").unwrap(), read("data/global/excel/monstats2.txt").unwrap());
    let damage = crate::map_monsters::damage_tables(&String::from_utf8_lossy(&skills),
        &String::from_utf8_lossy(&missiles), None, RANK).unwrap();
    install_cast_state(State {
        plans, timelines: Some(json_of(&read, SORC_TIMELINES).unwrap()),
        effects: native, announced: BTreeSet::new(),
        missiles: Some(Arc::new(d2r_game::skills::Tsv::parse(&missiles))),
        lazy: None,
    });
    let mut assets = d2r_assets::source::ExtractedFolder::new(extracted).unwrap();
    #[cfg(feature = "map-viewer")]
    {
        use crate::classfx::blessed_hammer::BODY_LOD0;
        let mut models = crate::map_actor::ModelInstances::load(&mut assets, &[BODY_LOD0]).unwrap();
        assert!(models.apply_material_blocks(&mut assets).unwrap().is_empty());
        let [mesh] = models.drawable_meshes(models.index(BODY_LOD0).unwrap()) else { panic!("one installed body mesh") };
        assert_eq!((mesh.raw20.len(), mesh.indices.len()), (370 * 20, 1011));
        let [group] = mesh.groups.as_slice() else { panic!("one installed Standard material") };
        for (usage, suffix, tag) in [("AlbedoTexture", "_ALB.texture", 62), ("NormalTexture", "_NRM.texture", 61), ("ORMTexture", "_ORM.texture", 61)] {
            let path = &group.maps[usage];
            assert!(path.ends_with(suffix));
            let tex = d2r_assets::texture::read_texture(&read(path).unwrap()).unwrap();
            assert_eq!(tex.source_format, tag);
            if usage == "AlbedoTexture" {
                let rgb = tex.rgba8(0).unwrap();
                assert!(rgb.chunks_exact(4).all(|p| p[3] == 255));
                assert!(rgb.chunks_exact(4).any(|p| p[0] > p[1] && p[1] > p[2]));
            }
        }
    }
    let mut avatars = Avatars::load(&mut assets).unwrap();
    let class = crate::classes::hero_classes(&mut assets).unwrap().into_iter().find(|class| class.code == "pal").unwrap();
    let mut hero = crate::classes::load_hero(&mut assets, &class).unwrap();
    let gear = &hero.equipment[&ID];
    assert_eq!(gear.items, crate::classes::paladin_starter(&hero.equipment).unwrap().items);
    assert_eq!(gear.items.main_hand.as_deref(), Some("ssd"));
    assert_eq!(gear.items.off_hand.as_deref(), Some("buc"));
    hero.actor.set_locomotion_clips(&gear.idle, &gear.run).unwrap();
    avatars.swap_hero(&mut hero);
    let entry = avatars.skills(avatars.active()).iter().find(|e| e.id == ID).unwrap();
    let icon = entry.icon.as_ref().unwrap();
    assert_eq!((&*entry.class, &*entry.mode, icon.frame), ("pal", "SC", 32));
    assert_eq!(icon.sprite, class.icon_sheet());
    assert_eq!(entry.clip.as_ref().unwrap().1, "1hs_cast");
    let aura = avatars.skills(avatars.active()).iter().find(|e| e.id == CONCENTRATION).unwrap();
    let aura_icon = aura.icon.as_ref().unwrap();
    assert_eq!((&*aura.class, &*aura.mode, aura_icon.frame), ("pal", "", 34));
    assert_eq!(aura_icon.sprite, class.icon_sheet());
    assert!(aura.clip.is_none());
    assert_eq!(crate::classfx::paladin_aura_sound(CONCENTRATION).as_deref(), Some("paladin_aura_concentration"));
    apply(&mut avatars);
    assert!(plan_ready(ID));
    assert!(avatars.withheld(avatars.active(), ID).is_none());
    let action = crate::classfx::state_action(ID, "1hs_cast",
        avatars.active_actor().set().duration("1hs_cast").unwrap()).unwrap();
    println!("Blessed Hammer ordinary icon {} cell 32, {:?}", class.icon_sheet(), action);
    player::note_tables_from(&read);
    player::select_player_mana_class("Paladin");
    player::with_player(112, |_| ()).unwrap();
    let old_grid = castapi::collision();
    let old_registry = with_units(|reg| std::mem::replace(reg, UnitRegistry::new()));
    let origin = [129., 0., 129.];
    let view = glam::Mat4::IDENTITY.to_cols_array();
    let projection = glam::Mat4::from_scale(glam::Vec3::splat(1. / 256.)).to_cols_array();
    advance_clock(0.);

    for (name, mana, unlimited, wall, interrupt, swap, aura_before, aura_switch) in [
        ("paid", 10, false, false, false, false, None, None),
        ("wall", 10, false, true, false, false, None, None),
        ("unpaid", 0, false, false, false, false, None, None),
        ("interrupted", 10, false, false, true, false, None, None),
        ("unlimited", 0, true, false, false, false, None, None),
        ("clear", 0, true, false, false, true, None, None),
        ("concentration", 10, false, false, false, false, Some(CONCENTRATION), None),
        ("aura disabled before launch", 10, false, false, false, false, Some(CONCENTRATION), Some((8, ID))),
        ("aura swapped after launch", 10, false, false, false, false, Some(CONCENTRATION), Some((23, MIGHT))),
        ("aura enabled after launch", 10, false, false, false, false, None, Some((23, CONCENTRATION))),
        ("might only", 10, false, false, false, false, Some(MIGHT), None),
    ] {
        let mut flags = vec![0; 128 * 128];
        if wall {
            flags[65 * 128 + 64] = MISSILE_BARRIER;
        }
        castapi::set_collision(Some(Arc::new(CollisionGrid {
            width: 128, height: 128, flags, known: vec![1; 128 * 128], sha256: String::new(),
        })));
        let units = with_units(|reg| {
            *reg = UnitRegistry::new();
            reg.set_damage_tables(Some(damage.clone()), D2Seed::for_unit(112, 0));
            [
                ("quillrat1", [129., 0., 131.], 0),
                ("zombie1", [125., 0., 127.], 0),
                ("fallen1", [129., 0., 121.], 50),
                ("quillrat1", [139., 0., 131.], 100),
            ].map(|(kind, pos, resist)| {
                let (mut kind, _) = crate::map_monsters::kind_from_tables(UnitKind::blank(kind, kind),
                    &String::from_utf8_lossy(&monsters), &String::from_utf8_lossy(&sizes));
                assert!(kind.corpse.hostile);
                kind.hp_range = [1000, 1000];
                kind.damage_regen = 0;
                let delta = resist - kind.resist[1];
                let kind = reg.add_kind(kind);
                let id = reg.spawn(kind, pos, 0.);
                reg.unit_mut(id).unwrap().resist_add[1] = delta;
                id
            })
        });
        let mut streamer = ParticleStreamer::new(catalogue.clone(), BTreeMap::new()).unwrap();
        super::teeth_tests::set_mana(mana * 256, unlimited);
        avatars.set_player(origin, false, 0.);
        let select_aura = |av: &mut Avatars, streamer: &mut ParticleStreamer, skill: u32| {
            if let Some(active) = crate::classfx::select_aura(Some(skill)) {
                av.start_aura(active);
                let [cast]: [_; 1] = av.take_casts().try_into().ok().unwrap();
                assert_eq!(cast.skill, skill);
                attach(streamer, &root, av, &cast);
            }
            assert!(crate::classfx::select_aura(Some(skill)).is_none());
            assert!(av.take_casts().is_empty());
        };
        if let Some(aura) = aura_before {
            select_aura(&mut avatars, &mut streamer, aura);
        }
        assert!(matches!(avatars.cast(ID, origin, [171., 0., 129.]),
            CastOutcome::Started { clip: Some(ref clip) } if clip == "1hs_cast"));
        let [cast]: [_; 1] = avatars.take_casts().try_into().ok().unwrap();
        let start = clock(0.);
        attach(&mut streamer, &root, &avatars, &cast);
        assert!(streamer.casts.iter().all(|fx| fx.report.class_skill != Some(ID)), "Hammer must wait for its installed action");
        assert_eq!(player::current_player_mana().unwrap().current256, mana * 256);
        let (mut spawn, mut end, mut alive) = (Vec::new(), Vec::new(), Vec::new());
        let (mut travel, mut hits, mut mesh, mut records) = (0, 0, 0, BTreeSet::new());
        let mut aura_draws = 0;
        #[cfg(feature = "map-viewer")]
        let mut body_frames = 0;
        for frame in 0..366 {
            advance_clock(DT);
            let walk = !spawn.is_empty() && !swap;
            let actor = if walk { [170., 0., 164.] } else { origin };
            avatars.set_player(actor, walk, DT);
            if interrupt && frame == 4 {
                avatars.active_actor_mut().play_action("1hs_run").unwrap();
            }
            if let Some((at, skill)) = aura_switch.filter(|switch| switch.0 == frame) {
                assert_eq!(spawn.len(), usize::from(at > 20));
                select_aura(&mut avatars, &mut streamer, skill);
            }
            if swap && frame == 57 {
                assert!(class_casts_live(&streamer) > 0);
                crate::classfx::select_aura(None);
                avatars.switch(AvatarId::Diablo);
                clear_class_casts(&mut streamer);
            }
            if frame == 315 {
                crate::classfx::select_aura(None);
            }
            release_due(&mut streamer, &root, &avatars);
            let now = clock(0.);
            for draw in streamer.select(now, &view, &projection, &mut ParticleFrameStats::default()) {
                if let Some(fx) = streamer.casts.iter().find(|fx| fx.serial == draw.instance) {
                    if fx.report.aura == Some(CONCENTRATION) {
                        aura_draws += 1;
                    }
                    if fx.report.class_skill != Some(ID) {
                        continue;
                    }
                    assert!(fx.unit_flight.is_none(), "Hammer contacts have one owner");
                    if fx.effect.configs.get(draw.record).is_some_and(|cfg| cfg.mesh || cfg.default_mesh) {
                        mesh += 1;
                        records.insert(draw.record);
                        #[cfg(feature = "map-viewer")]
                        {
                            let (_, body) = fx.hammer_body112().expect("live shell has its separately staged body");
                            let sample = &draw.data.as_ref().unwrap().sample;
                            let p = floats::<3>(sample, 0).unwrap();
                            let s = floats::<3>(sample, 16).unwrap();
                            let q = floats::<4>(sample, 32).unwrap();
                            let local = mat(&mat(&scale(s), &rotation(q)), &translate(p));
                            assert_eq!(body, mat(&local, &translate(fx.anchor)));
                            body_frames += 1;
                        }
                    }
                }
            }
            for m in castapi::live_missiles().into_iter().filter(|m| m.missile == MISSILE) {
                alive.push(m.world);
            }
            for event in castapi::take_missile_events().into_iter().filter(|event| event.missile == MISSILE) {
                match event.kind {
                    MissileEventKind::Spawn => spawn.push((event.world, now - start)),
                    MissileEventKind::End => end.push((event.world, now - start)),
                }
            }
            travel += castapi::take_life_events().iter().filter(|e| e.skill == ID && e.missile == MISSILE && e.live_end).count();
            hits += castapi::take_hit_events().iter().filter(|e| e.missile == MISSILE
                && e.hit_sound.as_deref() == Some("paladin_holybolt_impact_1") && !e.wall).count();
        }
        let (loss, contacts) = with_units(|reg| (
            units.map(|id| 256_000 - reg.unit(id).unwrap().hp256),
            units.map(|id| reg.events_since(&mut 0).into_iter().filter(|event| event.id == id
                && matches!(&event.kind, UnitEventKind::Hit { skill, missile: Some(missile) }
                    if skill == "Blessed Hammer" && missile == MISSILE)).count()),
        ));
        let radius = alive.iter().map(|pos| (pos[0] - origin[0]).hypot(pos[2] - origin[2])).fold(0., f32::max);
        println!("Blessed Hammer {name}: launch={spawn:?} end={end:?} moving={} radius={radius:.3} HD mesh={mesh} records={records:?} HP256 loss={loss:?} contacts={contacts:?} voices={travel}/{hits} Concentration draws={aura_draws}", alive.len());
        let launched = !interrupt && (unlimited || mana * 256 >= COST256);
        assert_eq!(travel, usize::from(launched));
        assert_eq!(spawn.len(), usize::from(launched));
        assert_eq!(end.len(), spawn.len());
        if launched {
            assert!((spawn[0].1 - f64::from(action.0.time)).abs() < 0.035);
            assert_eq!(spawn[0].0, origin);
        }
        if launched && !wall && !swap {
            assert!(mesh > 40, "original Hammer mesh must draw");
            #[cfg(feature = "map-viewer")]
            {
                assert_eq!((records.len(), body_frames), (1, mesh));
                println!("Blessed Hammer {name} Standard body poses matched shell on all {body_frames} frames");
            }
            #[cfg(not(feature = "map-viewer"))]
            assert_eq!(records.len(), 2);
            assert!((end[0].1 - spawn[0].1 - 4.8).abs() <= 0.025);
            assert!((26. ..=27.).contains(&radius));
            assert!([0, 2].into_iter().all(|axis| alive.iter().any(|pos| pos[axis] < origin[axis] - 4.)
                && alive.iter().any(|pos| pos[axis] > origin[axis] + 4.)));
            let boosted = matches!(name, "concentration" | "aura swapped after launch");
            let [lo, hi] = if boosted { [14008, 15564] } else { [9216, 10240] };
            assert!((lo..=hi).contains(&loss[0]));
            assert!((lo * 3 / 2..=hi * 3 / 2).contains(&loss[1]));
            assert!((lo * 3 / 4..=hi * 3 / 4).contains(&loss[2]));
            assert_eq!((loss[3], contacts[0], contacts[1], contacts[2]), (0, 1, 1, 1));
            assert!(hits >= 3);
            if name == "concentration" {
                assert!(aura_draws > 0, "original Concentration must remain visible during the ordinary cast");
            }
        } else if wall || !launched {
            assert_eq!((loss, hits), ([0; 4], 0));
            if wall {
                assert!(end[0].1 - spawn[0].1 < 0.4 && end[0].0[2] < 130.);
            }
        }
        assert_eq!(player::current_player_mana().unwrap().current256,
            mana * 256 - if launched && !unlimited { COST256 } else { 0 });
        assert!(streamer.casts.iter().all(|fx| fx.report.class_skill != Some(ID)));
        if swap {
            avatars.switch(AvatarId::Sorceress);
        }
    }
    castapi::set_collision(old_grid);
    with_units(|reg| *reg = old_registry);
    player::set_unlimited_cast_mana(false);
}
