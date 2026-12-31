//! equip round 3: worn item colours on the GPU.
//!
//! - **Programs.** `ps_models_p` key 112 (held items and the helm: samples MaskTexture t13.xy, `max(mask, CB2[20].z)`)
//!   and key 104 (the body's armor parts: t13.xyz) read the three colour transforms in CB2[0..17] like the cold key 8
//!   (`map_cold`). Both pair with `vs_models_v` key 0 (the same PS inputs v0, v2..v6) under the structural rule
//!   `map_variant_body` (typed NULLs only in the Standard source-null set). Keys 104 / 112 also declare t20..t24,
//!   read only inside `if_nz CB2[27].x`; the host binds the group's albedo there (HOST POLICY, never read: the colour
//!   root16 writes CB2[27].x = 0, [`apply_tint_root16`]).
//! - **Rows.** SOURCE: the item packet
//!   replaces only the first 288 bytes of PS CB2 (the 96-byte `itemtransforms.json` block three times) and keeps
//!   MaskTexture t13 and the other constants; the item mask floor CB2[20].z stays 0. HOST POLICY: CB2[27].x = 0 (the
//!   t20..t24 branch off; the donor bank's value there is a Standard-program constant keys 104 / 112 do not share).
//! - **Selectors.** Each worn item's (class, color) is `colour::ColourTables::selector` (classic
//!   `ITEMS_GetColor`); the composit slots it fills (`gfx::Items::worn_components`) take it. The body armor
//!   colours all six armor parts (UnitPart `torso`, `legs`, `rarm`, `larm`, `special1`, `special2`; D2MOO
//!   `INVENTORY_GetItemSaveGfxInfo` writes the body armor's colour into TR, LG, RA, LA, S1, S2).
//!
//! Off switch: `D2R_CLIENT_TINT=0` (every item draws with the Standard key-0 program, no colour).

use std::collections::BTreeMap;
use std::sync::mpsc;

use serde_json::{Value, json};

use crate::equip::colour::{ColourItem, ColourTables, ITEM_TRANSFORMS_JSON, item_block, item_cb2};
use crate::frontend_hero::gfx::Items;
use crate::map_standard::{StandardPipeline, StandardProgram};

pub const ENV: &str = "D2R_CLIENT_TINT";

/// Whether worn items draw with their colours (default on).
pub fn on() -> bool {
    std::env::var(ENV).map_or(true, |v| v.trim() != "0")
}

/// `ps_models_p` permutation of the coloured held items and the helm.
pub const ITEM_KEY: u32 = 112;
/// `ps_models_p` permutation of the coloured body armor parts.
pub const BODY_KEY: u32 = 104;
/// Composit slot -> UnitPart name of the armor parts the body armor colours.
pub const ARMOR_PARTS: [(u32, &str); 6] = [(1, "torso"), (2, "legs"), (3, "rarm"), (4, "larm"), (8, "special1"), (9, "special2")];
/// Body armor composit (TR): its selector is the parts' colour.
pub const TORSO: u32 = 1;
/// Images the host binds for keys 104 / 112: t10..t12 maps, t13 MaskTexture, t20..t24 (HOST POLICY: albedo,
/// unread), t34 / t37 donor.
pub const PHYSICAL_IMAGES: [u32; 11] = [10, 11, 12, 13, 20, 21, 22, 23, 24, 34, 37];
/// Root16 (PS CB2) in the whole28 bank.
const ROOT16_AT: usize = 16 * 1536;
/// The item packet's bytes of CB2 (three 96-byte transforms).
pub const COLOUR_ROWS_BYTES: usize = 0x120;
/// CB2[20].z: the mask floor.
pub const MASK_FLOOR_AT: usize = 0x148;
/// CB2[27].x: the Fresnel branch switch (`0x1B0`), followed by CB2[27].y (`0x1B4`) outline gate.
pub const BRANCH_AT: usize = 0x1B0;

/// Writes item colour directly into a 1,536-byte root16 (PS CB2) slice without cloning
/// the full 43 KiB whole28 bank (`apply_tint_root16` delegates here for byte-for-byte parity).
pub fn apply_tint_root16_slice(root16: &mut [u8], cb2: &[u8]) -> Result<(), String> {
    if root16.len() != 1536 || cb2.len() != 0x150 {
        return Err(format!("root16 ({} B) / item CB2 ({} B)", root16.len(), cb2.len()));
    }
    root16[..COLOUR_ROWS_BYTES].copy_from_slice(&cb2[..COLOUR_ROWS_BYTES]);
    root16[MASK_FLOOR_AT..MASK_FLOOR_AT + 4].copy_from_slice(&cb2[MASK_FLOOR_AT..MASK_FLOOR_AT + 4]);
    root16[BRANCH_AT..BRANCH_AT + 4].copy_from_slice(&0f32.to_le_bytes());
    root16[BRANCH_AT + 4..BRANCH_AT + 8].copy_from_slice(&0f32.to_le_bytes());
    Ok(())
}

/// Writes Warlock Fresnel and outline constants into a 1,536-byte root16 (PS CB2) slice.
pub fn apply_warlock_model_effects_root16_slice(
    root16: &mut [u8],
    def: Option<&d2r_assets::warlock_effects::ModelEffects>,
    role: d2r_assets::warlock_effects::ModelRole,
    state: Option<&d2r_assets::warlock_effects::RuntimeState>,
) -> Result<(), String> {
    d2r_assets::warlock_effects::write_cb2_slice(root16, def, role, state)
}

/// Writes the item colour into a whole28 bank's root16: CB2 0x000..0x11F and the mask floor from `cb2`
/// (`colour::item_cb2`, 0x150 bytes), and CB2[27].x = 0 (HOST POLICY). The rest of the bank is kept.
pub fn apply_tint_root16(bank: &mut [u8], cb2: &[u8]) -> Result<(), String> {
    let r = ROOT16_AT;
    if bank.len() < r + 1536 || cb2.len() != 0x150 {
        return Err(format!("whole28 bank ({} B) / item CB2 ({} B)", bank.len(), cb2.len()));
    }
    apply_tint_root16_slice(&mut bank[r..r + 1536], cb2)
}

/// A coloured composit: (class, color, the rule step that chose it, item code).
pub type Selector = (u32, u32, &'static str, String);

/// pure `states.txt` `colorpri`-ordered player body tint selector (freeze/cold/holywindcold/blue 108 >
/// poison 104 > Warlock sigils 103/106/107 > shadowwarrior/fade 73 > red 100).
pub fn player_state_shift_for_states(states: &[u32]) -> Option<u32> {
    if states.iter().any(|s| matches!(*s, 1 | 11 | 44 | 90)) {
        Some(108)
    } else if states.iter().any(|s| *s == 2) {
        Some(104)
    } else if states.iter().any(|s| *s == 192) {
        Some(103)
    } else if states.iter().any(|s| *s == 193) {
        Some(106)
    } else if states.iter().any(|s| *s == 194) {
        Some(107)
    } else if states.iter().any(|s| matches!(*s, 119 | 159)) {
        Some(73)
    } else if states.iter().any(|s| *s == 91) {
        Some(100)
    } else {
        None
    }
}

/// The colour of every composit slot a unit's worn items fill (`worn`: body location, colour inputs).
pub fn unit_selectors(items: &Items, tables: &ColourTables, worn: &[(String, ColourItem)]) -> BTreeMap<u32, Selector> {
    let mut out = BTreeMap::new();
    let dual_wield = ["rarm", "larm"].into_iter().all(|target_loc| {
        worn.iter().any(|(l, it)| {
            l == target_loc && items.row(&it.code).is_ok_and(|r| items.types.is(&r.type_code, "weap"))
        })
    });
    for (loc, item) in worn {
        let Some((class, color, step)) = tables.selector(item) else { continue };
        // Preserve dual-wield left-hand placement when checking this item's composit slot so a lone `larm` weapon
        // (paired with a `rarm` shield) colours slot 5 (`RIGHT_HAND`) while dual-wield `larm` colours slot 6 (`LEFT_HAND`).
        let probe: Vec<(String, String)> = if dual_wield && loc == "larm" {
            let mut v = vec![(item.code.clone(), loc.clone())];
            if let Some((_, rw)) = worn.iter().find(|(l, it)| l == "rarm" && items.row(&it.code).is_ok_and(|r| items.types.is(&r.type_code, "weap"))) {
                v.push((rw.code.clone(), "rarm".to_owned()));
            }
            v
        } else {
            vec![(item.code.clone(), loc.clone())]
        };
        let Ok(comps) = items.worn_components(&probe) else { continue };
        for (slot, c) in comps.iter().enumerate() {
            if *c == 0xFF {
                continue;
            }
            if dual_wield && loc == "larm" && slot == crate::frontend_hero::gfx::RIGHT_HAND {
                continue;
            }
            out.insert(slot as u32, (class, color, step, item.code.clone()));
        }
    }
    out
}

/// The armor parts grouped by the colour of the item that fills each part (round 4: every part keeps its own
/// item's selector; one body draw per colour, in part order). A part without a coloured item stays uncoloured.
pub fn body_groups(selectors: &BTreeMap<u32, Selector>) -> Vec<((u32, u32), Vec<&'static str>)> {
    let mut out: Vec<((u32, u32), Vec<&'static str>)> = Vec::new();
    for (slot, part) in ARMOR_PARTS {
        let Some((class, color, ..)) = selectors.get(&slot) else { continue };
        match out.iter_mut().find(|(c, _)| *c == (*class, *color)) {
            Some((_, parts)) => parts.push(part),
            None => out.push(((*class, *color), vec![part])),
        }
    }
    out
}

/// The held items' and the helm's colours of one unit: item code -> selector (the composit slots outside the armor
/// HD, RH, LH, SH).
pub fn held_selectors(selectors: &BTreeMap<u32, Selector>) -> BTreeMap<String, (u32, u32)> {
    selectors.iter().filter(|(slot, _)| !ARMOR_PARTS.iter().any(|(s, _)| s == *slot)).map(|(_, (c, k, _, code))| (code.clone(), (*c, *k))).collect()
}

/// The draw key of a held item unit: the template (`unit`), a unit's own copy of a skinned item (`#u<id>`), and the
/// colour (`#c<class>.<color>`).
pub fn draw_key(unit: &str, own: Option<u32>, colour: Option<(u32, u32)>) -> String {
    let mut k = unit.to_string();
    if let Some(id) = own {
        k += &format!("#u{id}");
    }
    if let Some((c, k2)) = colour {
        k += &format!("#c{c}.{k2}");
    }
    k
}

/// The colour of a draw key (None: the Standard program).
pub fn key_colour(key: &str) -> Option<(u32, u32)> {
    let (key, _) = crate::equip::ethereal::split_ethereal(key); // an ethereal copy's `#e` suffix
    let (_, c) = key.rsplit_once("#c")?;
    let (a, b) = c.split_once('.')?;
    Some((a.parse().ok()?, b.parse().ok()?))
}

/// The template unit of a draw key (without the `#u` / `#c` suffixes of [`draw_key`]).
pub fn template_of(key: &str) -> &str {
    let mut k = crate::equip::ethereal::split_ethereal(key).0; // round 6
    if key_colour(k).is_some() {
        k = k.rsplit_once("#c").map_or(k, |(a, _)| a);
    }
    if let Some((a, b)) = k.rsplit_once("#u") {
        if b.parse::<u32>().is_ok() {
            k = a;
        }
    }
    k
}

#[cfg(feature = "map-shadow")]
pub use gpu::*;
#[cfg(feature = "map-shadow")]
mod gpu {
    use super::*;
    use d2r_shader_iridia::{self as compiler, Stage};

    pub const VS_BIN: &str = "data/hd/shaders/vs_models_v.bin";
    pub const PS_BIN: &str = "data/hd/shaders/ps_models_p.bin";

    /// PS caller of keys 104 / 112 (as `map_cold`'s key-8 caller): the Standard map caller with the declared
    /// images, physical slots bound, every other declared slot a typed NULL.
    fn fragment_contract(declared: &[u32]) -> compiler::resource_contract::CallerContract {
        use compiler::resource_contract::{RegisterClass as C, ResourceContractKind as K};
        let mut c = crate::standard_translate::fragment_contract();
        c.resources.retain(|r| r.class != C::ShaderResource || !matches!(r.resource, K::Texture { .. }));
        for &s in declared {
            let dimension = match s { 33 | 34 => "cube", 45..=48 => "d3", _ => "d2" };
            c.resources.push(compiler::resource_contract::ResourceContract { class: C::ShaderResource, register: s, space: 0, count: 1, group: 1, binding: 32 + s,
                resource: K::Texture { dimension: dimension.into(), arrayed: matches!(s, 39 | 40), multisampled: false, sample: "float".into() } });
        }
        c
    }
    fn words(p: &compiler::PreparedShader) -> Result<Vec<u8>, String> {
        match p.payload() {
            compiler::shader_payload::ShaderPayload::ControlledSpirv { words, .. } => Ok(words.iter().flat_map(|w| w.to_le_bytes()).collect()),
            other => Err(format!("controlled SPIR-V payload expected, got {}", other.kind())),
        }
    }

    /// Translates `vs_models_v` key 0 + `ps_models_p` key `key` (104 or 112) from the installed containers (pure).
    pub fn tint_program(vs_container: &[u8], ps_container: &[u8], key: u32) -> Result<(StandardProgram, Value), String> {
        program(vs_container, ps_container, key, &[10, 11, 12, 13, 34, 37])
    }

    /// [`tint_program`] for any `ps_models_p` request whose PS declares the physical images `required` (round 6: the
    /// ethereal weighted requests). The receipt carries `key`.
    pub fn program(vs_container: &[u8], ps_container: &[u8], key: u32, required: &[u32]) -> Result<(StandardProgram, Value), String> {
        use crate::alpha_threshold::{contract, source};
        let t0 = std::time::Instant::now();
        let vs = source(VS_BIN, vs_container, 0, Stage::Vertex)?;
        let ps = source(PS_BIN, ps_container, key, Stage::Fragment)?;
        let physical = contract(&ps, 1)?;
        let declared: Vec<u32> = physical.resources.iter().filter(|r| matches!(r.resource, compiler::resource_contract::ResourceContractKind::Texture { .. })).map(|r| r.register).collect();
        // t35 (environment image, declared by the plain item requests 0 / 24 and not by 104 / 112) is bound by the
        // host like the items' own key-0 Standard program (donor 34 / 35 / 37), not a typed NULL.
        let nulls: Vec<u32> = declared.iter().copied().filter(|s| !PHYSICAL_IMAGES.contains(s) && *s != 35).collect();
        let missing: Vec<u32> = required.iter().copied().filter(|s| !declared.contains(s)).collect();
        if !missing.is_empty() {
            return Err(format!("ps_models_p#{key} does not declare the physical images {missing:?}"));
        }
        let cap = compiler::caller_projection::map_variant_body::MapVariantBodyCapability::seal(&vs, &ps, &nulls).map_err(|e| format!("{e} (ps_models_p#{key}: declared {declared:?}, NULL {nulls:?})"))?;
        let fc = fragment_contract(&declared);
        let projected = compiler::projected_caller_contract(&ps, &fc, cap.projection()).map_err(|e| format!("ps_models_p#{key} projection: {e}"))?;
        let draw = compiler::stage_link::DrawContract { revision: compiler::stage_link::DRAW_REVISION.into(), topology: "triangle-list".into(), base_group: 0, base_binding: 127 };
        let target = compiler::TargetContract { revision: "d2r-iridia50-target-v1".into(), backend: "vulkan".into(), max_bind_groups: 4, max_bindings_per_bind_group: 128, max_uniform_buffer_binding_size: 65536, max_storage_buffer_binding_size: 268_435_456, compute: None };
        let pair = compiler::prepare_controlled_graphics(compiler::caller_projection::map_variant_body::PROFILE, &vs, &ps, &crate::standard_translate::vertex_contract(), &projected, &draw, &target, Some(cap.projection()))
            .map_err(|e| format!("ps_models_p#{key} pair: {e}"))?;
        let (v, f) = (words(&pair.vertex)?, words(&pair.fragment)?);
        let (vs_sha, ps_sha) = (compiler::sha256(&v), compiler::sha256(&f));
        use crate::map_standard as sm;
        let vertex = sm::reflect_stage(&v, &vs_sha, v.len() as u64, naga::ShaderStage::Vertex).map_err(|e| format!("ps_models_p#{key} VS: {e}"))?;
        let fragment = sm::reflect_stage(&f, &ps_sha, f.len() as u64, naga::ShaderStage::Fragment).map_err(|e| format!("ps_models_p#{key} PS: {e}"))?;
        let receipt = json!({"key": key, "pair": format!("vs_models_v#0 + ps_models_p#{key}"), "authority": cap.receipt(), "declaredImages": declared, "nullImages": nulls,
            "hostPolicyImages": [20, 21, 22, 23, 24], "vertexDxbc": vs.identity().dxbc_sha256, "pixelDxbc": ps.identity().dxbc_sha256, "payloadSha256": {"vertex": vs_sha, "pixel": ps_sha},
            "pixelBindings": fragment.bindings.iter().map(|r| format!("{}/{} {:?}", r.group, r.binding, r.kind)).collect::<Vec<_>>(), "translateMs": t0.elapsed().as_secs_f64() * 1e3});
        Ok((StandardProgram { vertex, fragment, receipt: receipt.clone() }, receipt))
    }

    /// Builds full-body unit-state colour blocks (`freeze`, `cold`, `holywindcold`, `blue`, `poison`) from installed `states.txt`
    /// and `transforms.json` (`map_cold`), sorted by descending `colorpri`. Each entry is
    /// `(state_id, colorpri, colorshift, cb2_0x150)` with `mask_floor = 1.0` at `+0x148`.
    fn load_state_cb2(read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>) -> Vec<(u32, i32, u32, Vec<u8>)> {
        let Ok(states_bytes) = read(crate::map_cold::STATES_TXT) else { return Vec::new() };
        let Ok(transforms_bytes) = read(crate::map_cold::TRANSFORMS_JSON) else { return Vec::new() };
        let states_txt = String::from_utf8_lossy(&states_bytes);
        let mut lines = states_txt.lines();
        let Some(head) = lines.next() else { return Vec::new() };
        let cols: Vec<&str> = head.split('\t').map(str::trim).collect();
        let col = |name: &str| cols.iter().position(|c| c.eq_ignore_ascii_case(name));
        let (Some(i_state), Some(i_id), Some(i_pri), Some(i_shift)) = (col("state"), col("*ID"), col("colorpri"), col("colorshift")) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for line in lines {
            let f: Vec<&str> = line.split('\t').collect();
            let name = f.get(i_state).map(|s| s.trim()).unwrap_or("");
            if !matches!(name, "freeze" | "cold" | "holywindcold" | "blue" | "poison") {
                continue;
            }
            let (Some(id), Some(pri), Some(shift)) = (
                f.get(i_id).and_then(|s| s.trim().parse::<u32>().ok()),
                f.get(i_pri).and_then(|s| s.trim().parse::<i32>().ok()),
                f.get(i_shift).and_then(|s| s.trim().parse::<u32>().ok()),
            ) else {
                continue;
            };
            let Ok((block, _)) = crate::map_cold::state_transform_block(&transforms_bytes, shift) else { continue };
            let Ok(composed) = crate::map_cold::composed(&block) else { continue };
            let mut cb2 = vec![0u8; 0x150];
            cb2[..COLOUR_ROWS_BYTES].copy_from_slice(&composed[..COLOUR_ROWS_BYTES]);
            cb2[MASK_FLOOR_AT..MASK_FLOOR_AT + 4].copy_from_slice(&1.0f32.to_le_bytes());
            out.push((id, pri, shift, cb2));
        }
        out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        out
    }

    #[test]
    fn installed_whole_body_cold_priority_matches_the_player_selector() {
        let files = d2r_assets::gamefiles::require();
        let rows = load_state_cb2(&mut |path| files.read(path).map_err(|e| e.0));
        assert!(rows.iter().any(|row| (row.0, row.1, row.2) == (2, 95, 104)), "missing installed poison control");
        let mut mismatches = Vec::new();
        for cold in [1, 11, 44, 90] {
            let active = [2, cold];
            let expected = super::player_state_shift_for_states(&active);
            assert_eq!(expected, Some(108));
            // The first active full-body block wins before the fallback selector runs.
            let selected = rows.iter().find(|(state, ..)| active.contains(state));
            let actual = selected.map(|row| (row.0, row.1, row.2));
            if actual != expected.map(|shift| (cold, 100, shift)) {
                mismatches.push((cold, actual));
            }
        }
        assert!(mismatches.is_empty(), "cold state and selected (state, priority, shift): {mismatches:?}");
    }

    #[test]
    fn whole_body_chill_and_freeze_tint_applies_without_worn_equipment_and_clears() {
        let mut cb2 = vec![0u8; 0x150];
        cb2[0..4].copy_from_slice(&0.5f32.to_le_bytes());
        cb2[MASK_FLOOR_AT..MASK_FLOOR_AT + 4].copy_from_slice(&1.0f32.to_le_bytes());
        let tint = Tint {
            stage: StageState::Withheld,
            items: None,
            tables: None,
            transforms: vec![],
            state_transforms: vec![],
            unit_state_cb2_list: vec![
                (1, 100, 108, cb2.clone()),
                (11, 100, 108, cb2.clone()),
            ],
            pipelines: None,
            cb2: BTreeMap::new(),
            state_cb2: BTreeMap::new(),
            colours: Default::default(),
            selectors: BTreeMap::new(),
            note: String::new(),
            receipt: json!({}),
            ethereal: crate::equip::ethereal::Ethereal::new(std::path::PathBuf::new(), ITEM_KEY),
        };
        const HERO_ID: u32 = 9901;
        // Cold and freeze states must produce full-body mask_floor=1.0 tint even when no gear is worn.
        for state in [11u16, 1] {
            crate::shapeshift::set_player_states(&[((0, HERO_ID), vec![state])]);
            let (shift, block) = tint.unit_state_cb2(HERO_ID).expect("whole-body cold/freeze tint");
            assert_eq!(shift, 108);
            assert_eq!(&block[MASK_FLOOR_AT..MASK_FLOOR_AT + 4], &1.0f32.to_le_bytes());
        }
        // Clearing states immediately clears the whole-body tint.
        crate::shapeshift::set_player_states(&[]);
        assert!(tint.unit_state_cb2(HERO_ID).is_none());
    }

    #[test]
    #[ignore = "requires a GPU and installed Sorceress assets (D2R_GAME_FILES)"]
    fn equipment_colours_return_unchanged_after_whole_unit_states() {
        use crate::map_actor::PlayerActor;
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = if cfg!(windows) { wgpu::Backends::DX12 } else { wgpu::Backends::VULKAN };
        #[cfg(windows)]
        {
            desc.backend_options.dx12 = crate::precise_stage::dx12::compiler_options();
        }
        let adapter = crate::block_on(wgpu::Instance::new(desc).request_adapter(&Default::default())).unwrap();
        let (device, queue) = crate::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: adapter.features() - wgpu::Features::all_experimental_mask(),
            required_limits: adapter.limits(),
            ..Default::default()
        })).unwrap();
        let mut src = d2r_assets::source::ExtractedFolder::new(d2r_assets::gamefiles::require().mirror()).unwrap();
        let actor = PlayerActor::sorceress(&mut src).unwrap();
        let pipeline = std::sync::Arc::new(StandardPipeline::new(&device, &crate::standard_translate::map_program().unwrap()).unwrap());
        let ring = crate::map_terrain::BankRing::new(&device, 2, 1).unwrap();
        let cb2 = vec![0u8; 0x150];
        const HERO_ID: u32 = 9902;
        let mut tint = Tint {
            stage: StageState::Ready,
            items: None,
            tables: None,
            transforms: vec![],
            state_transforms: vec![1],
            unit_state_cb2_list: vec![(11, 100, 108, cb2.clone())],
            pipelines: Some([pipeline.clone(), pipeline]),
            cb2: [(1, 2), (3, 4)].map(|c| (c, Some(cb2.clone()))).into(),
            state_cb2: [(73, Some(cb2.clone()))].into(),
            colours: Default::default(),
            selectors: BTreeMap::new(),
            note: String::new(),
            receipt: json!({}),
            ethereal: crate::equip::ethereal::Ethereal::new(std::path::PathBuf::new(), ITEM_KEY),
        };
        let worn = |colour: (u32, u32)| BTreeMap::from([(ARMOR_PARTS[0].0, (colour.0, colour.1, "test", "cap".to_owned()))]);
        let mut body = BodyTints::default();
        let mut colours = |live: Option<u16>, fade: bool, staged: bool, selectors: &BTreeMap<u32, Selector>| {
            crate::shapeshift::set_player_states(&live.map(|s| ((0, HERO_ID), vec![s])).into_iter().collect::<Vec<_>>());
            let item = ColourItem { unit_states: if fade { vec![159] } else { vec![] }, ..Default::default() };
            tint.colours = std::sync::Arc::new([(HERO_ID, vec![("tors".to_owned(), item)])].into());
            body.stage(HERO_ID, &actor, staged, &device, &queue, &mut tint, &ring, &|_| panic!("the actor is not bound"), selectors).unwrap();
            let rows = body.receipt();
            (rows.as_array().unwrap().iter().map(|r| r["colour"][1].as_u64().unwrap()).collect::<Vec<_>>(), body.is_empty())
        };
        let (a, b, bare) = (worn((1, 2)), worn((3, 4)), BTreeMap::new());
        for (step, (live, fade, staged, selectors, expected)) in [
            (None, false, true, &a, vec![2]),
            (Some(11), false, true, &a, vec![108, 2]),
            (Some(11), true, true, &a, vec![108, 2]),
            (None, true, true, &a, vec![73, 2]),
            (None, true, false, &a, vec![73, 2]),
            (None, false, true, &a, vec![2]),
            (Some(11), false, true, &b, vec![108, 2]),
            (None, false, true, &b, vec![4]),
            (None, true, true, &bare, vec![73, 4]),
            (None, false, true, &bare, vec![]),
        ].into_iter().enumerate() {
            let empty = expected.is_empty();
            assert_eq!(colours(live, fade, staged, selectors), (expected, empty), "step {step}");
        }
        crate::shapeshift::set_player_states(&[]);
    }

    /// What the tint thread reads and translates.
    struct Tables {
        items: Items,
        tables: ColourTables,
        transforms: Vec<u8>,
        state_transforms: Vec<u8>,
        unit_state_cb2_list: Vec<(u32, i32, u32, Vec<u8>)>,
        programs: [(StandardProgram, Value); 2],
    }

    enum StageState {
        Translating(mpsc::Receiver<Result<Tables, String>>),
        Compiling(mpsc::Receiver<Result<[StandardPipeline; 2], String>>, Box<(Items, ColourTables, Vec<u8>, Vec<u8>, Vec<(u32, i32, u32, Vec<u8>)>)>, Value),
        Ready,
        Withheld,
    }

    /// The worn colours of the drawn units: the key-112 (items) and key-104 (body) pipelines, the colour tables and
    /// the per-unit selectors. Translation and pipeline compiles run on threads (the frame never waits).
    pub struct Tint {
        stage: StageState,
        items: Option<Items>,
        tables: Option<ColourTables>,
        transforms: Vec<u8>,
        /// `data/hd/global/palette/transforms.json` for player state body tint (cold/freeze 108, poison 104, shadow/fade 73).
        state_transforms: Vec<u8>,
        /// Precomputed `(state_id, pri, shift, cb2)` list for whole-unit hero chill/freeze/poison skin tint.
        unit_state_cb2_list: Vec<(u32, i32, u32, Vec<u8>)>,
        /// [item key 112, body key 104] (lights and samplers of the Standard pipeline).
        pipelines: Option<[std::sync::Arc<StandardPipeline>; 2]>,
        cb2: BTreeMap<(u32, u32), Option<Vec<u8>>>,
        state_cb2: BTreeMap<u32, Option<Vec<u8>>>,
        colours: std::sync::Arc<BTreeMap<u32, Vec<(String, ColourItem)>>>,
        selectors: BTreeMap<u32, BTreeMap<u32, Selector>>,
        pub note: String,
        pub receipt: Value,
        /// the worn ethereal weapons and shields (own programs and switch, `D2R_CLIENT_ETHEREAL`).
        pub ethereal: crate::equip::ethereal::Ethereal,
    }

    impl Tint {
        /// Starts reading the colour tables and translating keys 112 / 104 from the installed data of `root`.
        pub fn new(root: std::path::PathBuf) -> Self {
            let ethereal = crate::equip::ethereal::Ethereal::new(root.clone(), ITEM_KEY);
            let mut s = Self { stage: StageState::Withheld, items: None, tables: None, transforms: vec![], state_transforms: vec![], unit_state_cb2_list: vec![], pipelines: None, cb2: BTreeMap::new(), state_cb2: BTreeMap::new(),
                colours: Default::default(), selectors: BTreeMap::new(), note: String::new(), receipt: json!({}), ethereal };
            if !on() {
                s.note = format!("{ENV}=0: item colours off");
                return s;
            }
            let (tx, rx) = mpsc::channel();
            let spawned = crate::host_jobs::Builder::new().name("equip tint".into()).spawn(move || {
                let r = (|| -> Result<Tables, String> {
                    use d2r_assets::source::AssetSource;
                    let mut source = d2r_assets::source::ExtractedFolder::new(root.join(".local/extracted")).map_err(|e| e.to_string())?;
                    let items = Items::load(&mut source)?;
                    let tables = ColourTables::load(&mut source)?;
                    let mut read = |p: &str| source.read(p).map(|f| f.bytes().to_vec()).map_err(|e| format!("{p}: {e}"));
                    let transforms = read(ITEM_TRANSFORMS_JSON)?;
                    let state_transforms = read(crate::map_cold::TRANSFORMS_JSON).unwrap_or_default();
                    let unit_state_cb2_list = load_state_cb2(&mut read);
                    let (vs, ps) = (read(VS_BIN)?, read(PS_BIN)?);
                    let programs = [tint_program(&vs, &ps, ITEM_KEY)?, tint_program(&vs, &ps, BODY_KEY)?];
                    Ok(Tables { items, tables, transforms, state_transforms, unit_state_cb2_list, programs })
                })();
                let _ = tx.send(r);
            });
            match spawned {
                Ok(_) => s.stage = StageState::Translating(rx),
                Err(e) => s.note = format!("WITHHELD (tint thread: {e})"),
            }
            s
        }

        /// Advances the thread stages (non-blocking): the translated programs compile on a thread with a clone of
        /// `device`, then share the lights and samplers of `main`.
        pub fn ready(&mut self, device: &wgpu::Device, main: &StandardPipeline) {
            self.ethereal.ready(device, main); // round 6
            match &self.stage {
                StageState::Translating(rx) => {
                    let got = match rx.try_recv() {
                        Ok(r) => r,
                        Err(mpsc::TryRecvError::Empty) => return,
                        Err(e) => Err(format!("tint thread: {e}")),
                    };
                    match got {
                        Ok(t) => {
                            let [(item, ri), (body, rb)] = t.programs;
                            let receipt = json!({"item": ri, "body": rb});
                            let (tx, rx) = mpsc::channel();
                            let device = device.clone();
                            let spawned = crate::host_jobs::Builder::new().name("equip tint compile".into()).spawn(move || {
                                let c = |p: &StandardProgram| StandardPipeline::new(&device, p).map_err(|e| format!("{e:?}"));
                                let _ = tx.send(c(&item).and_then(|i| Ok([i, c(&body)?])));
                            });
                            match spawned {
                                Ok(_) => self.stage = StageState::Compiling(rx, Box::new((t.items, t.tables, t.transforms, t.state_transforms, t.unit_state_cb2_list)), receipt),
                                Err(e) => self.withhold(format!("compile thread: {e}")),
                            }
                        }
                        Err(e) => self.withhold(e),
                    }
                }
                StageState::Compiling(rx, ..) => {
                    let got = match rx.try_recv() {
                        Ok(r) => r,
                        Err(mpsc::TryRecvError::Empty) => return,
                        Err(e) => Err(format!("compile thread: {e}")),
                    };
                    let StageState::Compiling(_, data, receipt) = std::mem::replace(&mut self.stage, StageState::Ready) else { return };
                    match got {
                        Ok(p) => {
                            let (items, tables, transforms, state_transforms, unit_state_cb2_list) = *data;
                            self.pipelines = Some(p.map(|x| std::sync::Arc::new(crate::map_cold::variant_body_shared(x, main))));
                            (self.items, self.tables, self.transforms, self.state_transforms, self.unit_state_cb2_list) = (Some(items), Some(tables), transforms, state_transforms, unit_state_cb2_list);
                            self.selectors.clear();
                            println!("world equip item colours: keys {ITEM_KEY} / {BODY_KEY} ready {receipt}");
                            self.receipt = receipt;
                        }
                        Err(e) => self.withhold(e),
                    }
                }
                StageState::Ready | StageState::Withheld => {}
            }
        }

        fn withhold(&mut self, e: String) {
            self.note = format!("WITHHELD ({e})");
            println!("world equip item colours {}", self.note);
            self.stage = StageState::Withheld;
        }

        /// The worn colour inputs of the units (d2r-client, per unit id).
        pub fn set_colours(&mut self, colours: std::sync::Arc<BTreeMap<u32, Vec<(String, ColourItem)>>>) {
            self.ethereal.set_colours(colours.clone()); // round 6
            if !std::sync::Arc::ptr_eq(&self.colours, &colours) && *self.colours != *colours {
                self.selectors.clear();
            }
            self.colours = colours;
        }

        pub fn is_ready(&self) -> bool {
            self.pipelines.is_some()
        }

        /// Unit `id`'s coloured composits (empty until the programs are ready or without colour inputs).
        pub fn selectors(&mut self, id: u32) -> &BTreeMap<u32, Selector> {
            if !self.selectors.contains_key(&id) {
                let s = match (&self.items, &self.tables, self.colours.get(&id)) {
                    (Some(i), Some(t), Some(w)) => unit_selectors(i, t, w),
                    _ => BTreeMap::new(),
                };
                self.selectors.insert(id, s);
            }
            &self.selectors[&id]
        }

        /// The item CB2 of (class, color) (cached; None: the block is missing).
        pub fn cb2(&mut self, colour: (u32, u32)) -> Option<&Vec<u8>> {
            let transforms = &self.transforms;
            self.cb2.entry(colour).or_insert_with(|| {
                let r = item_block(transforms, colour.0, colour.1).and_then(|(b, _)| item_cb2(&b));
                r.map_err(|e| println!("world equip item colour {colour:?} WITHHELD ({e})")).ok()
            }).as_ref()
        }

        /// move / ord34: highest-priority `states.txt` body colour shift for player/clone `id` from its confirmed
        /// states (`freeze` 1 / `cold` 11 / `holywindcold` 44 / `blue` 90 -> 108 colorpri 100; `poison` 2 -> 104
        /// colorpri 95; Warlock sigils 192/193/194 -> 103/106/107 colorpri 90; `shadowwarrior` 119 / `fade` 159 -> 73
        /// `ColorTransform_072` dark ghostly shadow tint; `red` 91 -> 100 colorpri 70).
        pub fn player_state_shift(&self, id: u32) -> Option<u32> {
            let items = self.colours.get(&id)?;
            let states = items.first().map(|(_, item)| item.unit_states.as_slice())?;
            player_state_shift_for_states(states)
        }

        /// Full-body state colour CB2 (0x150 bytes: `transforms.json` entry `shift - 1` copied 3x
        /// with mask floor 1.0 at +0x148 so `ps_models_p#104` tints the entire player body).
        pub fn state_cb2(&mut self, shift: u32) -> Option<&Vec<u8>> {
            let transforms = &self.state_transforms;
            if transforms.is_empty() {
                return None;
            }
            self.state_cb2.entry(shift).or_insert_with(|| {
                let r = crate::map_cold::state_transform_block(transforms, shift)
                    .and_then(|(b, _)| crate::map_cold::composed(&b))
                    .map(|composed| {
                        let mut cb2 = vec![0u8; 0x150];
                        cb2[..COLOUR_ROWS_BYTES].copy_from_slice(&composed);
                        cb2[MASK_FLOOR_AT..MASK_FLOOR_AT + 4].copy_from_slice(&1.0f32.to_le_bytes());
                        cb2
                    });
                r.map_err(|e| println!("world equip player state colour {shift} WITHHELD ({e})")).ok()
            }).as_ref()
        }

        pub fn item_pipeline(&self) -> Option<&StandardPipeline> {
            self.pipelines.as_ref().map(|p| &*p[0])
        }

        /// The key-112 pipeline for a holder outside the tracker (the avatar's held items).
        pub fn item_pipeline_arc(&self) -> Option<std::sync::Arc<StandardPipeline>> {
            self.pipelines.as_ref().map(|p| p[0].clone())
        }

        pub fn body_pipeline(&self) -> Option<&StandardPipeline> {
            self.pipelines.as_ref().map(|p| &*p[1])
        }

        /// Batch 16A: highest-priority active
        /// whole-unit colour state (`freeze`, `cold`, `holywindcold`, `blue`, `poison` from `states.txt` + `transforms.json`)
        /// for player `id`, applying `mask_floor = 1.0` across ALL hero meshes including skin.
        /// Off: `D2R_HERO_STATE_SKIN_TINT=0`.
        pub fn unit_state_cb2(&self, id: u32) -> Option<(u32, Vec<u8>)> {
            if self.unit_state_cb2_list.is_empty()
                || std::env::var("D2R_HERO_STATE_SKIN_TINT").is_ok_and(|v| v.trim() == "0")
            {
                return None;
            }
            let live_states = crate::shapeshift::player_states();
            let player_live = live_states.get(&id);
            let item_states = self.colours.get(&id);
            for (state_id, _pri, shift, cb2) in &self.unit_state_cb2_list {
                let has_live = player_live.is_some_and(|s| u16::try_from(*state_id).is_ok_and(|b| s.contains(&b)));
                let has_item = item_states.is_some_and(|list| list.iter().any(|(_, it)| it.unit_states.contains(state_id)));
                if has_live || has_item {
                    return Some((*shift, cb2.clone()));
                }
            }
            None
        }

        pub fn report(&self) -> Value {
            json!({"ready": self.is_ready(), "note": self.note, "programs": self.receipt, "ethereal": self.ethereal.report(), "units": self.selectors.iter()
                .map(|(id, s)| (id.to_string(), s.iter().map(|(k, (c, k2, step, code))| format!("{k}: {code} ({c}, {k2}) {step}")).collect::<Vec<_>>())).collect::<BTreeMap<_, _>>()})
        }
    }
}

#[cfg(test)]
mod root16_slice_tests {
    use super::*;

    #[test]
    fn apply_tint_root16_slice_matches_full_bank() {
        let mut full = vec![0xA5u8; 28 * 1536];
        let mut r16 = [0xA5u8; 1536];
        let mut cb2 = vec![0u8; 0x150];
        for (i, b) in cb2.iter_mut().enumerate() {
            *b = ((i * 37 + 11) & 0xFF) as u8;
        }
        apply_tint_root16(&mut full, &cb2).unwrap();
        apply_tint_root16_slice(&mut r16, &cb2).unwrap();
        assert_eq!(&full[ROOT16_AT..ROOT16_AT + 1536], &r16[..]);
        assert!(full[..ROOT16_AT].iter().all(|&b| b == 0xA5));
        assert!(full[ROOT16_AT + 1536..].iter().all(|&b| b == 0xA5));
        assert_eq!(&r16[BRANCH_AT..BRANCH_AT + 4], &0f32.to_le_bytes());
    }
}

/// The colour draws of a unit's armor parts over its actor.
pub use body::*;
mod body {
use crate::map_actor::equip_actor::{actor_tint_weapon_fast_on, BodyTint};
#[cfg(test)]
use crate::map_actor::equip_actor::actor_tint_weapon_fast_for;
use crate::map_actor::PlayerActor;
use crate::map_terrain::BankRing;
use crate::Result;
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// The colour draws of one unit's armor parts: one [`BodyTint`] per colour.
#[derive(Default)]
pub struct BodyTints {
    /// (colour, parts, bound draw, staged this frame).
    groups: Vec<((u32, u32), Vec<&'static str>, Option<BodyTint>, bool)>,
    /// loadperf Report 83: last staged selector snapshot for zero-alloc steady-state staging.
    cached_selectors: Option<BTreeMap<u32, crate::equip::tint::Selector>>,
    /// The whole-unit state colour (shift, bound draw, staged this frame). `groups` stay bound but undrawn under it.
    state: Option<(u32, Option<BodyTint>, bool)>,
}

impl BodyTints {
    pub(crate) fn is_empty(&self) -> bool {
        self.groups.is_empty() && self.state.is_none()
    }

    /// Stages every colour group of `selectors` (the unit's coloured composits) over `actor`, after its
    /// `stage_owned_terrain` of this frame (`staged`: that stage succeeded; else nothing draws tinted).
    #[cfg(feature = "map-shadow")]
    #[allow(clippy::too_many_arguments)]
    pub fn stage(
        &mut self,
        unit_id: u32,
        actor: &PlayerActor,
        staged: bool,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        tint: &mut crate::equip::tint::Tint,
        ring: &BankRing,
        bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>,
        selectors: &BTreeMap<u32, crate::equip::tint::Selector>,
    ) -> std::result::Result<(), String> {
        let fast = actor_tint_weapon_fast_on();
        // The confirmed unit state's colour, else the player state fallback (Shadow Warrior / Fade 73, sigils).
        let state = tint.unit_state_cb2(unit_id).or_else(|| {
            let shift = tint.player_state_shift(unit_id)?;
            Some((shift, tint.state_cb2(shift)?.clone()))
        });
        if let (true, Some((shift, cb2)), Some(body)) = (staged, &state, tint.body_pipeline()) {
            return self.stage_state(actor, device, queue, body, ring, bank, *shift, cb2);
        }
        if staged {
            self.state = None;
        } else if let Some((.., now)) = &mut self.state {
            *now = false;
        }
        if fast && selectors.is_empty() && self.groups.is_empty() {
            return Ok(());
        }
        if fast && staged && self.cached_selectors.as_ref() == Some(selectors) && !self.groups.is_empty() {
            let mut errors = Vec::new();
            for (colour, parts, slot, now_flag) in &mut self.groups {
                let colour = *colour;
                // Trigger lazy cb2 cache populate via mutable borrow, then borrow cb2 + body pipeline cleanly.
                let _ = tint.cb2(colour);
                let (Some(cb2), Some(body)) = (tint.cb2(colour).cloned(), tint.body_pipeline()) else {
                    *now_flag = false;
                    continue;
                };
                let apply = |b: &mut [u8]| crate::equip::tint::apply_tint_root16(b, &cb2);
                let apply_r16 = |r16: &mut [u8]| crate::equip::tint::apply_tint_root16_slice(r16, &cb2);
                *now_flag = match actor.stage_body_tint(slot, device, queue, body, ring, bank, &apply, &apply_r16, colour, parts, false) {
                    Ok(t) => t,
                    Err(e) => {
                        errors.push(format!("colour {colour:?} {parts:?}: {e}"));
                        *slot = None;
                        false
                    }
                };
            }
            return if errors.is_empty() { Ok(()) } else { Err(errors.join("; ")) };
        }
        let mut old = std::mem::take(&mut self.groups);
        if !staged {
            self.groups = old.into_iter().map(|(c, p, b, _)| (c, p, b, false)).collect();
            return Ok(());
        }
        let mut errors = Vec::new();
        let mut all_ready = true;
        let split_rarm = actor.set.warlock_effects.is_some();
        let mut grouped: Vec<((u32, u32), Vec<&'static str>)> = Vec::new();
        for (colour, parts) in crate::equip::tint::body_groups(selectors) {
            if split_rarm && parts.len() > 1 && parts.contains(&"rarm") {
                let others: Vec<&'static str> = parts.into_iter().filter(|&p| p != "rarm").collect();
                if !others.is_empty() {
                    grouped.push((colour, others));
                }
                grouped.push((colour, vec!["rarm"]));
            } else {
                grouped.push((colour, parts));
            }
        }
        for (colour, parts) in grouped {
            let mut slot = old.iter().position(|g| g.0 == colour && g.1 == parts).and_then(|i| old.swap_remove(i).2);
            let cb2 = tint.cb2(colour).cloned();
            let (Some(cb2), Some(body)) = (cb2, tint.body_pipeline()) else {
                all_ready = false;
                continue;
            };
            let apply = |b: &mut [u8]| crate::equip::tint::apply_tint_root16(b, &cb2);
            let apply_r16 = |r16: &mut [u8]| crate::equip::tint::apply_tint_root16_slice(r16, &cb2);
            let now = match actor.stage_body_tint(&mut slot, device, queue, body, ring, bank, &apply, &apply_r16, colour, &parts, false) {
                Ok(t) => t,
                Err(e) => {
                    errors.push(format!("colour {colour:?} {parts:?}: {e}"));
                    slot = None;
                    false
                }
            };
            self.groups.push((colour, parts, slot, now));
        }
        if fast && all_ready {
            self.cached_selectors = Some(selectors.clone());
        } else {
            self.cached_selectors = None;
        }
        if errors.is_empty() { Ok(()) } else { Err(errors.join("; ")) }
    }

    /// Stages the whole-unit state colour over all meshes, skin included. The equipment groups and their selectors
    /// stay for the frame the state ends; a group bound over an earlier actor bind is released.
    #[allow(clippy::too_many_arguments)]
    fn stage_state(
        &mut self,
        actor: &PlayerActor,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        body: &crate::map_standard::StandardPipeline,
        ring: &BankRing,
        bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>,
        shift: u32,
        cb2: &[u8],
    ) -> std::result::Result<(), String> {
        for (.., slot, now) in &mut self.groups {
            *now = false;
            if slot.as_ref().is_some_and(|t| !t.bound_over(actor)) {
                *slot = None;
            }
        }
        let mut slot = self.state.take().filter(|s| s.0 == shift).and_then(|s| s.1);
        let apply = |b: &mut [u8]| crate::equip::tint::apply_tint_root16(b, cb2);
        let apply_r16 = |r16: &mut [u8]| crate::equip::tint::apply_tint_root16_slice(r16, cb2);
        let staged = actor.stage_body_tint(&mut slot, device, queue, body, ring, bank, &apply, &apply_r16, (u32::MAX, shift), &[], true);
        if staged.is_err() {
            slot = None;
        }
        self.state = Some((shift, slot, *staged.as_ref().unwrap_or(&false)));
        staged.map(|_| ()).map_err(|e| format!("unit state shift {shift}: {e}"))
    }

    /// Every colour draw with its staged flag, the state colour first.
    fn draws(&self) -> impl Iterator<Item = (&Option<BodyTint>, bool)> {
        self.state.iter().map(|s| (&s.1, s.2)).chain(self.groups.iter().map(|g| (&g.2, g.3)))
    }

    /// Draws `actor` with the groups staged this frame (the plain record without any).
    pub fn record(&self, actor: &PlayerActor, pass: &mut wgpu::RenderPass<'_>) {
        let live: Vec<&BodyTint> = self.draws().filter(|d| d.1).filter_map(|d| d.0.as_ref()).collect();
        actor.record_tinted(pass, &live);
    }

    /// Groups that drew tinted this frame.
    pub fn tinted_now(&self) -> usize {
        self.draws().filter(|(t, now)| *now && t.as_ref().is_some_and(|t| !t.tinted.is_empty())).count()
    }

    pub fn receipt(&self) -> Value {
        let row = |c: (u32, u32), p: &[&str], b: &Option<BodyTint>, now: bool| json!({"colour": c, "parts": p, "tintedThisFrame": now, "receipt": b.as_ref().map(|b| b.receipt.clone())});
        json!(self.state.iter().map(|(shift, b, now)| row((u32::MAX, *shift), &[], b, *now))
            .chain(self.groups.iter().map(|(c, p, b, now)| row(*c, p, b, *now))).collect::<Vec<_>>())
    }
}

#[cfg(test)]
mod tint_weapon_fast_tests {
    use super::*;

    #[test]
    fn actor_tint_weapon_fast_gate_and_empty_body() {
        assert!(actor_tint_weapon_fast_for(None));
        assert!(actor_tint_weapon_fast_for(Some("1")));
        assert!(!actor_tint_weapon_fast_for(Some("0")));
        let body = BodyTints::default();
        assert!(body.is_empty());
        let mut frame = crate::shared_bank::Frame::default();
        frame.units = 5;
        frame.built = 2;
        frame.known = 3;
        frame.clear_keep_cap();
        assert_eq!((frame.units, frame.built, frame.known), (0, 0, 0));
    }
}
}
