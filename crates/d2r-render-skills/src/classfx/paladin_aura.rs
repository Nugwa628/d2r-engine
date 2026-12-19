//! Camera and ground support for root-mounted player Paladin overlays.

use crate::map_particles::{ParticleFrame, M4};
use d2r_particles::pvm::runtime::ViewInput;
pub mod caster_depth;

const MIGHT_OVERLAY: &str =
    "data/hd/vfx/particles/overlays/paladin/aura_might_back/FX_Might_Overlay.particles";
const REDEMPTION: &str =
    "data/hd/vfx/particles/overlays/paladin/redemptionback/FX_Redemption_Overlay.particles";

const RESIST_FIRE: &str =
    "data/hd/vfx/particles/overlays/paladin/aura_resistfire/FX_resistfire_overlay.particles";
const RESIST_COLD: &str =
    "data/hd/vfx/particles/overlays/paladin/aura_resistcold/FX_resistcold_overlay.particles";
const RESIST_LIGHTNING: &str =
    "data/hd/vfx/particles/overlays/paladin/aura_resistlight/FX_resistlight.particles";

const VIGOR: &str =
    "data/hd/vfx/particles/overlays/paladin/staminafront/FX_Stamina_Overlay.particles";

const CONCENTRATION: &str =
    "data/hd/vfx/particles/overlays/paladin/concentrationback/FX_Concentration_Overlay.particles";

const SALVATION: &str =
    "data/hd/vfx/particles/overlays/paladin/aura_resistall_front/FX_ResistAll_Overlay.particles";

const SANCTUARY: &str =
    "data/hd/vfx/particles/overlays/paladin/sanctuaryback/FX_Sanctuary_Overlay.particles";

const HOLY_FIRE: &str =
    "data/hd/vfx/particles/overlays/paladin/aura_holyfire_front/FX_Holyfire_Overlay.particles";

pub(crate) const MEDITATION: &str =
    "data/hd/vfx/particles/overlays/paladin/meditationfront/FX_Meditation_Overlay.particles";

const THORNS: &str =
    "data/hd/vfx/particles/overlays/paladin/aura_thorns_front/FX_thorns_overlay.particles";
const BLESSED_AIM: &str =
    "data/hd/vfx/particles/overlays/paladin/blessedaimback/FX_BlessedAimOverlay.particles";
const CLEANSING: &str =
    "data/hd/vfx/particles/overlays/paladin/cleansingback/FX_cleansing_overlay.particles";
const FANATICISM: &str =
    "data/hd/vfx/particles/overlays/paladin/fanaticismfront/FX_fanatacism_overlay.particles";
const CONVICTION: &str =
    "data/hd/vfx/particles/overlays/paladin/convictionfront/FX_Conviction_Overlay.particles";

/// Layers whose installed Position update carries every live particle with the owner
/// translation. Meditation's blue stream and the separate Sanctuary gleams remain
/// in their authored simulation space.
pub(crate) fn owner_attached_layers(skill: u32, program: &str) -> &'static [usize] {
    if !crate::skill_identity::retail(skill) {
        return &[];
    }
    let (source, layers): (&str, &[usize]) = match skill {
        98 => (MIGHT_OVERLAY, &[5]),
        99 => ("data/hd/vfx/particles/overlays/paladin/aura_prayer_back/FX_Prayer.particles", &[2]),
        100 => (RESIST_FIRE, &[6, 8]),
        102 => (HOLY_FIRE, &[4, 5, 11, 13]),
        103 => (THORNS, &[7]),
        104 => ("data/hd/vfx/particles/overlays/paladin/aura_defiance_front/FX_Defiance_Overlay.particles", &[3]),
        105 => (RESIST_COLD, &[1, 8, 10]),
        108 => (BLESSED_AIM, &[13]),
        109 => (CLEANSING, &[3, 6, 9]),
        110 => (RESIST_LIGHTNING, &[1, 6]),
        113 => (CONCENTRATION, &[5]),
        114 => (HOLY_FREEZE, &[1, 2, 3, 5, 7]),
        115 => (VIGOR, &[4]),
        118 => (HOLY_SHOCK, &[6, 10]),
        119 => (SANCTUARY, &[6, 7, 11]),
        120 => (MEDITATION, &[8]),
        122 => (FANATICISM, &[5, 6]),
        123 => (CONVICTION, &[10]),
        124 => (REDEMPTION, &[2]),
        125 => (SALVATION, &[5, 8, 10]),
        _ => return &[],
    };
    if program.eq_ignore_ascii_case(source) {
        layers
    } else {
        &[]
    }
}

fn add_position(bytes: &mut [u8], displacement: [f32; 3]) {
    for (word, delta) in bytes.chunks_exact_mut(4).zip(displacement) {
        let previous = f32::from_le_bytes(word.try_into().unwrap());
        word.copy_from_slice(&(previous + delta).to_le_bytes());
    }
}

/// Byte offsets of the four effect-space vertex positions in a ribbon node side entry
/// (`enchant::NODES`: two raw node samples, then four (xyz, uv) vertices).
const RIBBON_VERTICES: [usize; 4] = [512, 532, 552, 572];
const RIBBON_NODE_BYTES: usize = 512 + 4 * 20 + 16;

/// Rebase the converted Position for the draw. Material lanes, size, orientation
/// and all simulation data keep the source tick's values.
///
/// A ribbon segment drawn through the original ribbon pair (Vigor 115 layer 4,
/// CorrectDeformation) takes its geometry from the four vertex positions of the node side
/// entry, not from the sample Position. They are rebased by the same owner difference; the
/// node samples (material lanes) and the CustomU coefficients stay as ticked.
pub(crate) fn translate_draw_position(frame: &mut ParticleFrame, displacement: [f32; 3]) {
    add_position(&mut frame.sample[..12], displacement);
    if let Some(nodes) = frame.side.get_mut(crate::map_particles::enchant::NODES) {
        if nodes.len() == RIBBON_NODE_BYTES {
            let mut moved = nodes.to_vec();
            for at in RIBBON_VERTICES {
                add_position(&mut moved[at..at + 12], displacement);
            }
            *nodes = moved.into();
        }
    }
}

/// paladin diagnostic (`D2R_AURA_TRACE=1`, default off): the GPU per-frame
/// offset check. Rebased layers move with the presented root on every render frame;
/// a layer still drawn from the tick placement stands still between ticks.
pub(crate) fn trace_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_AURA_TRACE").is_ok_and(|v| v == "1"))
}

fn position_of(bytes: &[u8]) -> [f32; 3] {
    std::array::from_fn(|axis| f32::from_le_bytes(bytes[axis * 4..axis * 4 + 4].try_into().unwrap()))
}

/// One trace line: per layer `[count, x, y, z, attached]`, the drawn centroid (world)
/// relative to the presented root; ribbon node layers use their four vertices.
pub(crate) fn trace_line<'a>(
    skill: u32,
    tick: u64,
    anchor: [f32; 3],
    root: [f32; 3],
    light: Option<[f32; 3]>,
    attached: &[usize],
    drawn: impl Iterator<Item = (usize, &'a ParticleFrame)>,
) -> String {
    let mut sums: std::collections::BTreeMap<usize, (u32, [f64; 3])> = Default::default();
    for (layer, frame) in drawn {
        let nodes = frame.side.get(crate::map_particles::enchant::NODES).filter(|n| n.len() == RIBBON_NODE_BYTES);
        let points: Vec<[f32; 3]> = match nodes {
            Some(nodes) => RIBBON_VERTICES.iter().map(|&at| position_of(&nodes[at..at + 12])).collect(),
            None => vec![position_of(&frame.sample[..12])],
        };
        let entry = sums.entry(layer).or_default();
        for p in points {
            entry.0 += 1;
            for axis in 0..3 {
                entry.1[axis] += (anchor[axis] + p[axis] - root[axis]) as f64;
            }
        }
    }
    let layers: Vec<String> = sums
        .iter()
        .map(|(layer, (n, s))| {
            let m = s.map(|v| v / *n as f64);
            format!("\"{layer}\":[{n},{:.5},{:.5},{:.5},{}]", m[0], m[1], m[2], u8::from(attached.contains(layer)))
        })
        .collect();
    let light = light.map_or("null".to_string(), |l| format!("[{:.5},{:.5},{:.5}]", l[0] - root[0], l[1] - root[1], l[2] - root[2]));
    format!(
        "906 aura-trace {{\"skill\":{skill},\"tick\":{tick},\"root\":[{:.5},{:.5},{:.5}],\"light\":{light},\"layers\":{{{}}}}}",
        root[0], root[1], root[2], layers.join(",")
    )
}

/// The particle lights of an aura follow the presented root like its drawn
/// layers when every point-light layer of the program is owner-attached
/// ([`owner_attached_layers`]); otherwise the lights keep the tick placement.
pub(crate) fn lights_follow_owner(skill: u32, program: &str, light_layers: &[usize]) -> bool {
    let attached = owner_attached_layers(skill, program);
    !light_layers.is_empty() && light_layers.iter().all(|layer| attached.contains(layer))
}

/// These installed renderers set EnableAuraStencil. Sanctuary's alternate
/// star renderers and Salvation's moving lights leave it off.
pub(crate) fn behind_caster(skill: Option<u32>, program: &str, layer: usize) -> bool {
    let skill = skill.filter(|&id| crate::skill_identity::retail(id));
    match (skill, layer) {
        // Might (5, 9), Holy Freeze (1, 3, 5)
        // and Redemption (2) set EnableAuraStencil on their installed renderers.
        (Some(100), 1 | 8) => program.eq_ignore_ascii_case(RESIST_FIRE),
        // Holy Fire's glow mesh (4) and target thorns/glow (11, 13); the ground-flat glow (5) is not stencilled.
        (Some(102), 4 | 11 | 13) => program.eq_ignore_ascii_case(HOLY_FIRE),
        // The stencilled layers of Thorns, Blessed Aim, Fanaticism and Conviction
        // (`paladin_aura_centre_form_census`). Cleansing sets no EnableAuraStencil.
        (Some(103), 7) => program.eq_ignore_ascii_case(THORNS),
        (Some(108), 13) => program.eq_ignore_ascii_case(BLESSED_AIM),
        (Some(122), 5 | 6) => program.eq_ignore_ascii_case(FANATICISM),
        // Conviction layer 1 sets the flag too; it did not spawn in the census.
        (Some(123), 1 | 6 | 10) => program.eq_ignore_ascii_case(CONVICTION),
        (Some(105), 1 | 8) => program.eq_ignore_ascii_case(RESIST_COLD),
        (Some(110), 1 | 6) => program.eq_ignore_ascii_case(RESIST_LIGHTNING),
        (Some(113), 5) => program.eq_ignore_ascii_case(CONCENTRATION),
        (Some(115), 4) => program.eq_ignore_ascii_case(VIGOR),
        (Some(119), 6 | 7 | 11) => program.eq_ignore_ascii_case(SANCTUARY),
        // Redemption's owner-attached spiral (layer 2) sets the flag on both renderers (census); without the
        // route it drew over the Paladin's feet (user check of d2res-v0.0.140, 2026-12-04).
        (Some(124), 2) => redemption_stencil() && program.eq_ignore_ascii_case(REDEMPTION),
        (Some(125), 5 | 8) => program.eq_ignore_ascii_case(SALVATION),
        // Might's ground layers (5 owner-attached, 9 world) and Holy Freeze's
        // (1, 3 both renderers, 5) set the flag too (renderer census `stencil87`, all 20 installed aura programs);
        // they drew over the feet. `D2R_AURA_STENCIL_ALL=0`: former draw.
        (Some(98), 5 | 9) => stencil_all() && program.eq_ignore_ascii_case(MIGHT_OVERLAY),
        (Some(114), 1 | 3 | 5) => stencil_all() && program.eq_ignore_ascii_case(HOLY_FREEZE),
        _ => false,
    }
}

/// Redemption's stencilled spiral routed behind the caster; `D2R_REDEMPTION_STENCIL=0` restores the former
/// draw over the feet (before / after frames).
fn redemption_stencil() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !matches!(std::env::var("D2R_REDEMPTION_STENCIL").as_deref().map(str::trim), Ok("0" | "off")))
}

/// Might's and Holy Freeze's stencilled layers routed behind the caster (with Redemption, every installed
/// Paladin aura layer that sets EnableAuraStencil is routed); `D2R_AURA_STENCIL_ALL=0` restores their former draw.
fn stencil_all() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !matches!(std::env::var("D2R_AURA_STENCIL_ALL").as_deref().map(str::trim), Ok("0" | "off")))
}

/// Program-only version of [`behind_caster`] covering all 15
/// `EnableAuraStencil` ground aura programs on ANY actor (local hero, mercenaries, party members, summons/companions,
/// monsters) regardless of whether the effect was spawned with `class_skill == Some(id)` or via `overlay_effects` (`None`).
pub(crate) fn behind_any_actor(program: &str, layer: usize) -> bool {
    match layer {
        1 => program.eq_ignore_ascii_case(RESIST_FIRE)
            || program.eq_ignore_ascii_case(RESIST_COLD)
            || program.eq_ignore_ascii_case(RESIST_LIGHTNING)
            || program.eq_ignore_ascii_case(HOLY_FREEZE)
            || program.eq_ignore_ascii_case(CONVICTION),
        2 => program.eq_ignore_ascii_case(REDEMPTION),
        3 => program.eq_ignore_ascii_case(HOLY_FREEZE),
        4 => program.eq_ignore_ascii_case(HOLY_FIRE) || program.eq_ignore_ascii_case(VIGOR),
        5 => program.eq_ignore_ascii_case(MIGHT_OVERLAY)
            || program.eq_ignore_ascii_case(CONCENTRATION)
            || program.eq_ignore_ascii_case(HOLY_FREEZE)
            || program.eq_ignore_ascii_case(FANATICISM)
            || program.eq_ignore_ascii_case(SALVATION),
        6 => program.eq_ignore_ascii_case(RESIST_LIGHTNING)
            || program.eq_ignore_ascii_case(SANCTUARY)
            || program.eq_ignore_ascii_case(FANATICISM)
            || program.eq_ignore_ascii_case(CONVICTION),
        7 => program.eq_ignore_ascii_case(THORNS) || program.eq_ignore_ascii_case(SANCTUARY),
        8 => program.eq_ignore_ascii_case(RESIST_FIRE)
            || program.eq_ignore_ascii_case(RESIST_COLD)
            || program.eq_ignore_ascii_case(SALVATION),
        9 => program.eq_ignore_ascii_case(MIGHT_OVERLAY),
        10 => program.eq_ignore_ascii_case(CONVICTION),
        11 => program.eq_ignore_ascii_case(HOLY_FIRE) || program.eq_ignore_ascii_case(SANCTUARY),
        13 => program.eq_ignore_ascii_case(HOLY_FIRE) || program.eq_ignore_ascii_case(BLESSED_AIM),
        _ => false,
    }
}

pub(crate) fn ground_program(program: &str) -> bool {
    [RESIST_FIRE, HOLY_FIRE, THORNS, RESIST_COLD, BLESSED_AIM, RESIST_LIGHTNING, CONCENTRATION, VIGOR, SANCTUARY, FANATICISM, CONVICTION, SALVATION, REDEMPTION].iter().any(|path| program.eq_ignore_ascii_case(path))
        || (stencil_all() && [MIGHT_OVERLAY, HOLY_FREEZE].iter().any(|path| program.eq_ignore_ascii_case(path)))
}

pub fn uses_caster_depth(skill: u32) -> bool {
    crate::skill_identity::retail(skill)
        && (matches!(skill, 100 | 102 | 103 | 105 | 108 | 110 | 113 | 115 | 119 | 122 | 123 | 125)
            || (skill == 124 && redemption_stencil())
            || (matches!(skill, 98 | 114) && stencil_all()))
}

/// The aura shown on the connected local hero
/// (`world_host::client::confirmed_auras`, one at a time by the aura turn); 0 = none.
static CONNECTED_AURA: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// `D2R_CONFIRMED_AURA_DEPTH=0`: the connected hero's aura keeps no caster-depth routing (zip 17 drawing).
pub fn connected_depth_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_CONFIRMED_AURA_DEPTH").map_or(true, |v| v.trim() != "0"))
}

/// Publish the aura shown on the connected local hero this frame (0 = none).
pub fn set_connected_aura(skill: u32) {
    let gated = if connected_depth_on() && skill != 0 && crate::skill_identity::retail(skill) { skill } else { 0 };
    CONNECTED_AURA.store(gated, std::sync::atomic::Ordering::Relaxed);
}

/// The aura whose stencilled ground layers draw through the caster-depth path ([`uses_caster_depth`],
/// [`behind_caster`]): the viewer's selected aura, else the aura shown on the connected local hero.
/// The installed programs centre these rings 2.5 units toward the eye (`particle_view`); without the caster-depth
/// path the ring's far half drew over the hero's legs, so the ring read as lifted to the knees in the connected
/// client. SOURCE: the renderers' `EnableAuraStencil` flag (census `paladin_aura_centre_form_census`), the same
/// routing the viewer uses for its selected aura.
pub fn caster_depth_aura() -> u32 {
    match crate::classfx::selected_aura() {
        0 => CONNECTED_AURA.load(std::sync::atomic::Ordering::Relaxed),
        selected => selected,
    }
}

const HOLY_FREEZE: &str =
    "data/hd/vfx/particles/overlays/paladin/holyfreeze/FX_holyfreeze_overlay.particles";

const HOLY_SHOCK: &str =
    "data/hd/vfx/particles/overlays/paladin/holyshockfront/HolyShock_FrontOverlay.particles";

/// The map looks along +Z in view space. The particle camera reads forward from -Z.
/// Reflect the optical depth column including the translated anchor so the eye stays put.
pub fn particle_view(skill: Option<u32>, program: &str, mut view: M4) -> ViewInput {
    let uses_optical_forward = match skill.filter(|&id| crate::skill_identity::retail(id)) {
        Some(98) => program.eq_ignore_ascii_case(MIGHT_OVERLAY),
        Some(100) => program.eq_ignore_ascii_case(RESIST_FIRE),
        Some(102) => program.eq_ignore_ascii_case(HOLY_FIRE),
        // Centre −2.5·d (Thorns, Blessed Aim, Conviction), (0, 0.1, 0) − 2.5·d
        // (Fanaticism), −2.25·d (Cleansing): the Resist Cold form (`paladin_aura_centre_form_census`).
        Some(103) => program.eq_ignore_ascii_case(THORNS),
        Some(108) => program.eq_ignore_ascii_case(BLESSED_AIM),
        Some(109) => program.eq_ignore_ascii_case(CLEANSING),
        Some(122) => program.eq_ignore_ascii_case(FANATICISM),
        Some(123) => program.eq_ignore_ascii_case(CONVICTION),
        Some(105) => program.eq_ignore_ascii_case(RESIST_COLD),
        Some(110) => program.eq_ignore_ascii_case(RESIST_LIGHTNING),
        Some(113) => program.eq_ignore_ascii_case(CONCENTRATION),
        Some(114 | 365) => program.eq_ignore_ascii_case(HOLY_FREEZE),
        Some(115) => program.eq_ignore_ascii_case(VIGOR),
        Some(118) => program.eq_ignore_ascii_case(HOLY_SHOCK),
        Some(120) => program.eq_ignore_ascii_case(MEDITATION),
        Some(125) => program.eq_ignore_ascii_case(SALVATION),
        _ => false,
    };
    if uses_optical_forward {
        for row in view.chunks_exact_mut(4) {
            row[2] = -row[2];
        }
    }
    ViewInput { view }
}

/// Movement already samples support. An idle caster can acquire its first terrain triangle
/// after selection, when the streamed window becomes drawable.
pub fn refresh_idle_ground(
    skill: u32,
    player: &mut [f32; 3],
    floor: &dyn Fn(f32, f32) -> Option<f32>,
) {
    if crate::skill_identity::retail(skill) && matches!(skill, 100 | 105 | 110 | 114 | 115) {
        let [x, _, z] = *player;
        if let Some(y) = floor(x, z).filter(|height| height.is_finite()) {
            player[1] = y;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_particles::{mat, translate};
    use crate::map_viewer::FlyCamera;

    #[test]
    fn paladin_aura_render_rebase_keeps_world_particles_and_material_data() {
        assert_eq!(owner_attached_layers(98, MIGHT_OVERLAY), &[5]);
        assert_eq!(
            owner_attached_layers(99, "data/hd/vfx/particles/overlays/paladin/aura_prayer_back/FX_Prayer.particles"),
            &[2]
        );
        assert_eq!(owner_attached_layers(113, CONCENTRATION), &[5]);
        assert_eq!(owner_attached_layers(119, SANCTUARY), &[6, 7, 11]);
        assert_eq!(owner_attached_layers(120, MEDITATION), &[8]);
        assert!(!owner_attached_layers(120, MEDITATION).contains(&6));
        assert!(owner_attached_layers(119, CONCENTRATION).is_empty());

        let mut target = ParticleFrame {
            sample: std::array::from_fn(|_| 0x2a),
            side: [("screen-aligned.d12", std::sync::Arc::<[u8]>::from([7u8; 4]))].into_iter().collect(),
        };
        let position = |frame: &ParticleFrame| std::array::from_fn::<_, 3, _>(|axis| {
            let at = axis * 4;
            f32::from_le_bytes(frame.sample[at..at + 4].try_into().unwrap())
        });
        for (word, value) in target.sample[..12].chunks_exact_mut(4).zip([1.0f32, 2.0, 3.0]) {
            word.copy_from_slice(&value.to_le_bytes());
        }
        let original = target.clone();
        translate_draw_position(&mut target, [0.25, -0.5, 0.125]);
        assert_eq!(position(&target), [1.25, 1.5, 3.125]);
        assert_eq!(target.sample[12..], original.sample[12..]);
        assert_eq!(target.side, original.side);
    }

    #[test]
    fn paladin_aura_rebase_moves_ribbon_node_vertices_and_lights() {
        let key = crate::map_particles::enchant::NODES;
        let mut nodes = vec![0u8; RIBBON_NODE_BYTES];
        for (i, word) in nodes.chunks_exact_mut(4).enumerate() {
            word.copy_from_slice(&(i as f32).to_le_bytes());
        }
        let mut frame = ParticleFrame { sample: [0; 308], side: [(key, std::sync::Arc::<[u8]>::from(nodes.clone()))].into_iter().collect() };
        let delta = [0.25, -0.5, 0.125];
        translate_draw_position(&mut frame, delta);
        let moved = &frame.side[key];
        let word = |b: &[u8], i: usize| f32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
        for i in 0..RIBBON_NODE_BYTES / 4 {
            let at = i * 4;
            let axis = RIBBON_VERTICES.iter().find(|&&v| at >= v && at < v + 12).map(|&v| (at - v) / 4);
            let expected = word(&nodes, i) + axis.map_or(0.0, |a| delta[a]);
            assert_eq!(word(moved, i), expected, "node word {i}");
        }
        // A side entry of another length is not a node segment and stays as it was.
        let mut other = ParticleFrame { sample: [0; 308], side: [(key, std::sync::Arc::<[u8]>::from([1u8; 64]))].into_iter().collect() };
        translate_draw_position(&mut other, delta);
        assert_eq!(&*other.side[key], &[1u8; 64][..]);

        assert!(lights_follow_owner(102, HOLY_FIRE, &[4]));
        assert!(!lights_follow_owner(102, HOLY_FIRE, &[4, 15]));
        assert!(!lights_follow_owner(102, HOLY_FIRE, &[]));
        assert!(!lights_follow_owner(102, VIGOR, &[4]));
    }

    #[test]
    fn paladin_aura_camera_retains_eye_and_uses_the_shown_forward_axis() {
        let anchor = [92., 4., -60.];
        for yaw_deg in [45., 119., -76.] {
            let camera = FlyCamera {
                eye: [121., 24., -88.],
                yaw_deg,
                pitch_deg: -30.,
            };
            let view = mat(&translate(anchor), &camera.view());
            let (eye, basis) = particle_view(Some(114), HOLY_FREEZE, view).camera();
            for i in 0..3 {
                assert!((eye[i] + anchor[i] - camera.eye[i]).abs() < 0.0001);
                assert!((basis[1][i] - camera.forward()[i]).abs() < 0.00001);
            }
            for skill in [None, Some(100), Some(118), Some(119), Some(124)] {
                assert_eq!(particle_view(skill, HOLY_FREEZE, view).view, view);
            }
            assert_eq!(particle_view(Some(114), "unrelated", view).view, view);
            assert_eq!(
                particle_view(Some(125), SALVATION, view).camera(),
                (eye, basis)
            );
            assert_eq!(particle_view(Some(125), HOLY_FREEZE, view).view, view);
            assert_eq!(particle_view(Some(114), SALVATION, view).view, view);
            assert_eq!(particle_view(None, SALVATION, view).view, view);
            assert_eq!(particle_view(Some(98), MIGHT_OVERLAY, view).camera(), (eye, basis));
            assert_eq!(particle_view(None, MIGHT_OVERLAY, view).view, view);
            assert_eq!(particle_view(Some(98), SALVATION, view).view, view);
            assert_eq!(particle_view(Some(125), MIGHT_OVERLAY, view).view, view);
            assert_eq!(particle_view(Some(118), HOLY_SHOCK, view).camera(), (eye, basis));
            assert_eq!(particle_view(None, HOLY_SHOCK, view).view, view);
            assert_eq!(particle_view(Some(118), SALVATION, view).view, view);
            assert_eq!(particle_view(Some(102), HOLY_FIRE, view).camera(), (eye, basis));
            assert_eq!(particle_view(None, HOLY_FIRE, view).view, view);
            assert_eq!(particle_view(Some(118), HOLY_FIRE, view).view, view);
            assert_eq!(particle_view(Some(102), HOLY_SHOCK, view).view, view);
        }
    }

    #[test]
    fn paladin_aura_support_after_stream_in_and_on_selection_change() {
        for (skill, refresh) in [
            (100, true),
            (105, true),
            (110, true),
            (114, true),
            (115, true),
            (102, false),
            (118, false),
            (119, false),
            (124, false),
            (0, false),
        ] {
            let mut at = [35.0, 0.0, 17.0];
            for sample in [None, Some(2.5), None, Some(f32::NAN), Some(-1.25)] {
                let previous = at;
                refresh_idle_ground(skill, &mut at, &|x, z| {
                    assert!(refresh);
                    assert_eq!([x, z], [35.0, 17.0]);
                    sample
                });
                let expected = sample
                    .filter(|height| refresh && height.is_finite())
                    .unwrap_or(previous[1]);
                assert_eq!(at, [35.0, expected, 17.0]);
            }
        }
    }

    #[test]
    fn merc_and_all_actors_aura_depth_without_skill_id() {
        assert!(behind_any_actor(HOLY_FREEZE, 1));
        assert!(behind_any_actor(HOLY_FREEZE, 3));
        assert!(behind_any_actor(HOLY_FREEZE, 5));
        assert!(!behind_any_actor(HOLY_FREEZE, 2));
        assert!(behind_any_actor(MIGHT_OVERLAY, 5));
        assert!(behind_any_actor(MIGHT_OVERLAY, 9));
        assert!(behind_any_actor(FANATICISM, 5));
        assert!(behind_any_actor(FANATICISM, 6));
        assert!(behind_any_actor(CONVICTION, 6));
        assert!(behind_any_actor(SALVATION, 5));
        assert!(behind_any_actor(REDEMPTION, 2));
        assert!(!behind_any_actor("unrelated.particles", 1));
    }
}

#[cfg(test)]
#[path = "paladin_aura/installed_tests.rs"]
mod installed_tests;
