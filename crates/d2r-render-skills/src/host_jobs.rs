pub use d2r_render_scene::host_jobs::*;
#[cfg(feature = "map-viewer")]
use crate::map_particles::particle_gpu::imageshare::AppImages;
#[cfg(feature = "map-viewer")]
use crate::world_host::object_state::{Definitions, Inputs, WorldObjects};
#[cfg(feature = "map-viewer")]
use std::sync::Arc;

#[cfg(feature = "map-viewer")]
pub fn bind_app_images(images: Arc<AppImages>) -> Result<(), String> {
    bind_app_images_any(images)
}
#[cfg(feature = "map-viewer")]
pub(crate) fn app_images() -> Option<Arc<AppImages>> {
    app_images_any()?.downcast().ok()
}
#[cfg(feature = "map-viewer")]
pub fn bind_world_objects(inputs: Arc<Inputs>, definitions: Arc<Definitions>) -> Result<(), String> {
    bind_world_objects_with(|| {
        let world: Arc<dyn WorldObjectsSlot> = Arc::new(WorldObjects::new(inputs, definitions)?);
        Ok(world)
    })
}
#[cfg(feature = "map-viewer")]
pub fn world_objects() -> Option<Arc<WorldObjects>> {
    let world: Arc<dyn std::any::Any + Send + Sync> = world_objects_any()?;
    world.downcast().ok()
}
#[cfg(feature = "map-viewer")]
impl WorldObjectsSlot for WorldObjects {
    fn retire(&self) -> Result<(), String> {
        WorldObjects::retire(self)
    }
}

#[cfg(all(test, feature = "map-viewer"))]
mod tests {
    use super::*;
    use crate::object_pick::actors::door_anim;
    use crate::world_host::object_state::Supplied;
    use std::path::Path;
    use std::sync::{Barrier, mpsc};

    const OBJECT_DEF_JSON: &[u8] = br#"{
        "entities": [
            {
                "name": "entity_vfx",
                "components": [
                    { "type": "TransformDefinitionComponent", "position": { "x": 1.0, "y": 2.0, "z": 3.0 } },
                    { "type": "VfxDefinitionComponent", "filename": "data/hd/vfx/particles/objects/test_glow.particles" }
                ]
            }
        ]
    }"#;

    #[test]
    fn retire_and_rebind_reused_server_object_ids_without_stale_leakage() {
        const KEY_DOOR: u64 = 101;
        const KEY_SHRINE: u64 = 102;
        const KEY_PORTAL: u64 = 103;
        const PRESET_A: usize = 4;
        const PRESET_B: usize = 9;

        let definitions = Arc::new(Definitions::default());
        let parsed_first = definitions
            .resolve(Path::new("world"), "shrine.json", OBJECT_DEF_JSON.to_vec())
            .expect("valid object definition should parse");
        assert_eq!(parsed_first.1.len(), 1);

        let inputs_first = Arc::new(Inputs::default());
        inputs_first.set_mode(KEY_DOOR, 2);
        inputs_first.set_mode(KEY_DOOR, 2);
        inputs_first.set_shrine(KEY_SHRINE, 7);
        inputs_first.set_chronicle_portal(KEY_PORTAL, true);
        inputs_first.set_chronicle_footsteps([11, 22].into_iter());
        inputs_first.hover(KEY_DOOR, 10.0);

        let gen_first = TestScope::begin();
        bind_world_objects(inputs_first.clone(), definitions.clone()).unwrap();
        let world_first = world_objects().expect("first world objects should be bound");
        world_first.visit(|s| {
            s.supplied.insert(
                KEY_DOOR,
                Supplied {
                    definition: "door_first.json".into(),
                    ground_hd: [1.0, 2.0],
                },
            );
            s.modes.insert(KEY_DOOR, 2);
            s.shrines.insert(KEY_SHRINE, 7);
            s.spawned_chronicle_portals.insert(KEY_PORTAL);
            s.icons.insert(KEY_SHRINE, ("shrine_first".into(), vec![500]));
            s.live_icons.insert(KEY_SHRINE, ("shrine_first".into(), 600));
        });
        door_anim::set_bound(&[(KEY_DOOR, PRESET_A), (KEY_SHRINE, PRESET_B)]);

        assert_eq!(door_anim::door_mode(KEY_DOOR), Some(2));
        assert_eq!(door_anim::fed(KEY_DOOR), 2);
        assert_eq!(door_anim::bound_key(PRESET_A), Some(KEY_DOOR));
        assert_eq!(door_anim::bound_key(PRESET_B), Some(KEY_SHRINE));

        inputs_first.end();
        assert_eq!(gen_first.scope().finish(), Ok(()));

        // Retired world state and preset bindings are cleared and ignore late mutations.
        assert!(!world_first.visit(|_| true));
        assert_eq!(world_first.bound_key(PRESET_A), None);
        assert_eq!(world_first.bound_key(PRESET_B), None);
        inputs_first.set_mode(KEY_DOOR, 5);
        inputs_first.set_shrine(KEY_SHRINE, 9);
        inputs_first.set_chronicle_portal(KEY_PORTAL, true);
        inputs_first.set_chronicle_footsteps([33].into_iter());
        inputs_first.hover(KEY_DOOR, 11.0);
        assert!(!inputs_first.live());
        assert_eq!(inputs_first.mode(KEY_DOOR), None);
        assert_eq!(inputs_first.shrine(KEY_SHRINE), None);
        assert!(!inputs_first.chronicle_portal(KEY_PORTAL));
        assert!(inputs_first.chronicle_footsteps().is_empty());
        world_first.set_bound(&[(KEY_DOOR, PRESET_A)]);
        assert_eq!(world_first.bound_key(PRESET_A), None);

        drop(gen_first);
        assert!(world_objects().is_none());

        // Rebind a fresh world reusing the exact same server object IDs and preset slots.
        let inputs_second = Arc::new(Inputs::default());
        let gen_second = TestScope::begin();
        bind_world_objects(inputs_second.clone(), definitions.clone()).unwrap();
        let world_second = world_objects().expect("second world objects should be bound");
        assert!(!Arc::ptr_eq(&world_first, &world_second));

        // No stale state or preset bindings leak from the retired world.
        assert_eq!(door_anim::door_mode(KEY_DOOR), None);
        assert_eq!(door_anim::fed(KEY_DOOR), 0);
        assert_eq!(door_anim::bound_key(PRESET_A), None);
        assert_eq!(door_anim::bound_key(PRESET_B), None);
        assert_eq!(inputs_second.shrine(KEY_SHRINE), None);
        assert!(!inputs_second.chronicle_portal(KEY_PORTAL));
        assert!(world_second.visit(|s| {
            s.supplied.is_empty()
                && s.modes.is_empty()
                && s.shrines.is_empty()
                && s.icons.is_empty()
                && s.live_icons.is_empty()
                && s.spawned_chronicle_portals.is_empty()
        }));

        // Populate the reused object IDs and preset indices with fresh values.
        inputs_second.set_mode(KEY_DOOR, 1);
        inputs_second.set_shrine(KEY_SHRINE, 12);
        door_anim::set_bound(&[(KEY_PORTAL, PRESET_A)]);
        world_second.visit(|s| {
            s.modes.insert(KEY_DOOR, 1);
        });

        assert_eq!(inputs_second.mode(KEY_DOOR), Some((1, 1)));
        assert_eq!(door_anim::door_mode(KEY_DOOR), Some(1));
        assert_eq!(door_anim::fed(KEY_DOOR), 1);
        assert_eq!(inputs_second.shrine(KEY_SHRINE), Some(12));
        assert!(!inputs_second.chronicle_portal(KEY_PORTAL));
        assert_eq!(door_anim::bound_key(PRESET_A), Some(KEY_PORTAL));
        assert_eq!(door_anim::bound_key(PRESET_B), None);

        // Operating on a retained handle from the retired world does not panic or disturb the new world.
        world_first.forget(KEY_DOOR);
        world_first.set_bound(&[(KEY_DOOR, PRESET_A)]);
        assert_eq!(world_first.retire(), Ok(()));
        assert_eq!(door_anim::door_mode(KEY_DOOR), Some(1));
        assert_eq!(door_anim::bound_key(PRESET_A), Some(KEY_PORTAL));

        // Shared app-retained definitions remain reusable across generations.
        let parsed_second = definitions
            .resolve(Path::new("world"), "shrine.json", OBJECT_DEF_JSON.to_vec())
            .expect("retained definition cache should stay valid");
        assert!(Arc::ptr_eq(&parsed_first, &parsed_second));

        assert_eq!(gen_second.scope().finish(), Ok(()));
        drop(gen_second);
        assert!(world_objects().is_none());
    }

    #[test]
    fn bind_world_objects_rejects_missing_scope_ended_inputs_and_duplicate_bind() {
        let definitions = Arc::new(Definitions::default());
        let missing_err = bind_world_objects(Arc::new(Inputs::default()), definitions.clone()).unwrap_err();
        assert!(missing_err.contains("missing object FX host generation"), "{missing_err}");

        let generation = TestScope::begin();

        let ended = Arc::new(Inputs::default());
        ended.end();
        let ended_err = bind_world_objects(ended, definitions.clone()).unwrap_err();
        assert!(ended_err.contains("object input generation ended"), "{ended_err}");
        assert!(world_objects().is_none(), "failed bind must leave slot empty");

        let live = Arc::new(Inputs::default());
        bind_world_objects(live.clone(), definitions.clone()).unwrap();
        assert!(world_objects().is_some());

        let dup_err = bind_world_objects(Arc::new(Inputs::default()), definitions).unwrap_err();
        assert!(dup_err.contains("duplicate object FX owner"), "{dup_err}");

        assert_eq!(generation.scope().finish(), Ok(()));
    }

    #[test]
    fn world_objects_retire_reports_poisoned_state_and_allows_fresh_rebind() {
        const REUSED_KEY: u64 = 77;
        const REUSED_PRESET: usize = 3;

        let definitions = Arc::new(Definitions::default());
        let gen_first = TestScope::begin();
        let inputs_first = Arc::new(Inputs::default());
        bind_world_objects(inputs_first, definitions.clone()).unwrap();
        let world_first = world_objects().unwrap();
        world_first.set_bound(&[(REUSED_KEY, REUSED_PRESET)]);
        assert_eq!(world_first.bound_key(REUSED_PRESET), Some(REUSED_KEY));

        let poison_target = world_first.clone();
        let _ = std::thread::spawn(move || {
            let _guard = poison_target.state.lock().unwrap();
            panic!("synthetic state poison");
        })
        .join();

        let err = gen_first.scope().finish().unwrap_err();
        assert!(err.contains("poisoned state mutex"), "{err}");
        assert_eq!(world_first.bound_key(REUSED_PRESET), None, "bound map must still be cleared on poison");
        drop(gen_first);

        let gen_second = TestScope::begin();
        let inputs_second = Arc::new(Inputs::default());
        inputs_second.set_mode(REUSED_KEY, 3);
        bind_world_objects(inputs_second.clone(), definitions).unwrap();
        let world_second = world_objects().unwrap();
        world_second.set_bound(&[(REUSED_KEY, REUSED_PRESET)]);
        assert_eq!(door_anim::door_mode(REUSED_KEY), Some(3));
        assert_eq!(door_anim::bound_key(REUSED_PRESET), Some(REUSED_KEY));
        assert_eq!(gen_second.scope().finish(), Ok(()));
    }

    #[test]
    fn spawned_generation_workers_see_only_their_bound_world_objects() {
        const SHARED_KEY: u64 = 555;

        let definitions = Arc::new(Definitions::default());

        let gen_first = TestScope::begin();
        let inputs_first = Arc::new(Inputs::default());
        inputs_first.set_mode(SHARED_KEY, 4);
        bind_world_objects(inputs_first, definitions.clone()).unwrap();

        let entered = Arc::new(Barrier::new(2));
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let entered_worker = entered.clone();
        let worker_first = Builder::new()
            .name("world objects reader".into())
            .spawn(move || {
                let observed = world_objects().and_then(|w| w.inputs.mode(SHARED_KEY));
                entered_worker.wait();
                let _ = release_rx.recv();
                (observed, closing(), uploads().closed())
            })
            .unwrap();

        entered.wait();
        gen_first.scope().seal();
        release_tx.send(()).unwrap();
        let (observed_first, saw_closing, saw_uploads_closed) = worker_first.join().unwrap();
        assert_eq!(observed_first, Some((4, 1)));
        assert!(saw_closing);
        assert!(saw_uploads_closed);
        assert_eq!(gen_first.scope().finish(), Ok(()));
        drop(gen_first);

        let gen_second = TestScope::begin();
        let inputs_second = Arc::new(Inputs::default());
        inputs_second.set_mode(SHARED_KEY, 0);
        bind_world_objects(inputs_second, definitions).unwrap();

        let worker_second = Builder::new()
            .name("fresh world objects reader".into())
            .spawn(move || world_objects().and_then(|w| w.inputs.mode(SHARED_KEY)))
            .unwrap();
        assert_eq!(worker_second.join().unwrap(), Some((0, 1)));
        assert_eq!(gen_second.scope().finish(), Ok(()));
    }
}
