//! equip round 4: the avatar's held item and helm colours (child module of `weaponcast`: private fields).
//!
//! The scene's Sorceress avatar draws its worn hands and helm through [`Held`] (one instance per item code). A
//! coloured code draws with `ps_models_p` key 112 and the colour rows in its bank's root16, as the other player
//! units' coloured copies (`others`): the code's models become a fresh copy (`ModelInstances::copy`,
//! shared geometry; a skinned item its own vertex buffers) bound with the key-112 pipeline, and a fresh copy again
//! when the colour goes away. The colours come from the other player tracker's `Tint`
//! (`Others::held_colours`, set by `client::equip` each frame).
use super::*;
use crate::equip::ethereal::{self, Ethereal};

/// The key-112 pipeline and item code -> (selector, item CB2) of one unit's held items and helm.
pub type HeldColours = (Option<Arc<StandardPipeline>>, BTreeMap<String, ((u32, u32), Vec<u8>)>);

#[derive(Default)]
pub(super) struct HeldTint {
    colours: HeldColours,
    bound: BTreeMap<String, Bound>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Bound {
    colour: Option<(u32, u32)>,
    mode: Option<u8>,
}

pub(super) struct HeldBinding<'a> {
    pub pipeline: &'a StandardPipeline,
    pub tint: Option<&'a [u8]>,
    pub mode: Option<u8>,
}

pub(super) fn write_bank(bank: &mut [u8], tint: Option<&[u8]>, mode: Option<u8>) -> Result<()> {
    if let Some(cb2) = tint {
        crate::equip::tint::apply_tint_root16(bank, cb2).map_err(Error::Invalid)?;
    }
    if let Some(mode) = mode {
        ethereal::apply_visibility(bank, ethereal::visibility(mode)).map_err(Error::Invalid)?;
    }
    Ok(())
}

impl HeldTint {
    /// Rebind on colour or visibility changes, sharing the existing immutable geometry and textures.
    pub(super) fn for_item<'a>(
        &'a mut self,
        code: &str,
        item: &mut HeldItem,
        device: &wgpu::Device,
        standard: &'a StandardPipeline,
        fade: Option<(&'a Ethereal, u8)>,
    ) -> HeldBinding<'a> {
        let tint = self.colours.0.as_deref().zip(self.colours.1.get(code))
            .filter(|_| item.models.worn_masks_ready);
        let weighted = fade.and_then(|(ethereal, mode)| Some((ethereal.rows(tint.is_some())?, mode)));
        let want = Bound {
            colour: tint.map(|(_, (selector, _))| *selector),
            mode: weighted.map(|(_, mode)| mode),
        };
        let have = self.bound.get(code).copied().unwrap_or_default();
        if want != have {
            item.models = item.models.copy(device, !item.rigs.is_empty());
            item.has_draws = false;
            println!("906 weaponcast item {code}: appearance {want:?} (was {have:?})");
            self.bound.insert(code.to_string(), want);
        }
        HeldBinding {
            pipeline: weighted.map(|(rows, _)| rows.weighted.as_ref()).or(tint.map(|(pipeline, _)| pipeline)).unwrap_or(standard),
            tint: tint.map(|(_, (_, cb2))| cb2.as_slice()),
            mode: want.mode,
        }
    }

    pub(super) fn is_ethereal(&self, code: &str) -> bool {
        self.bound.get(code).is_some_and(|binding| binding.mode.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorceress_ethereal_bank_preserves_the_tint_and_uses_the_shared_visibility() {
        let cb2 = [0x73; 0x150];
        let untouched = vec![0xA6; 28 * 1536];
        let visibility = ethereal::VISIBILITY_AT;
        for (tint, mode, expected) in [(None, Some(1), 0.5f32), (Some(cb2.as_slice()), Some(2), 0.75)] {
            let mut bank = untouched.clone();
            let mut want = untouched.clone();
            write_bank(&mut bank, tint, mode).unwrap();
            if let Some(tint) = tint {
                crate::equip::tint::apply_tint_root16(&mut want, tint).unwrap();
            }
            want[visibility..visibility + 4].copy_from_slice(&expected.to_le_bytes());
            assert_eq!(bank, want);
        }
        let mut opaque = untouched.clone();
        write_bank(&mut opaque, None, None).unwrap();
        assert_eq!(opaque, untouched);
    }

    #[test]
    #[ignore = "needs the installed game data (D2R_ROOT, D2R_GAME_FILES)"]
    fn installed_sorceress_ethereal_models_use_the_standard_material_images() {
        use crate::equip::colour::ColourItem;
        use crate::frontend_hero::gfx::Items;

        let root = std::path::PathBuf::from(std::env::var_os("D2R_ROOT").expect("D2R_ROOT"));
        d2r_assets::gamefiles::init_from_env().expect("installed game data");
        let mut source = d2r_assets::source::ExtractedFolder::new(root.join(".local/extracted")).unwrap();
        let items = Items::load(&mut source).unwrap();
        let held = Held::load(&root).unwrap();
        let worn = |rows: &[(&str, &str, bool)]| rows.iter()
            .map(|&(loc, code, ethereal)| (loc.to_owned(), ColourItem { code: code.to_owned(), ethereal, ..Default::default() }))
            .collect::<Vec<_>>();
        let cases = [
            (worn(&[("rarm", "scp", true), ("larm", "buc", true), ("head", "cap", true)]), vec![("buc", 2), ("scp", 1)]),
            (worn(&[("larm", "wnd", true), ("rarm", "buc", false)]), vec![("wnd", 1)]),
            (worn(&[("larm", "scp", true), ("rarm", "scp", false)]), vec![]),
            (worn(&[("larm", "scp", false), ("rarm", "scp", true)]), vec![("scp", 1)]),
            (worn(&[("rarm", "scp", true), ("rarm", "scp", false)]), vec![]),
            (worn(&[("rarm", "scp", false), ("larm", "wnd", true)]), vec![]),
            (worn(&[("rarm", "sbw", true)]), vec![("sbw", 1)]),
            (worn(&[("rarm", "scp", false), ("larm", "buc", false), ("head", "cap", true), ("tors", "qui", true)]), vec![]),
        ];
        for (worn, expected) in cases {
            let modes = ethereal::held_modes(&items, &worn);
            assert_eq!(modes.iter().map(|(code, mode)| (code.as_str(), *mode)).collect::<Vec<_>>(), expected);
        }

        for (code, component) in [("scp", 5), ("wnd", 5), ("sbw", 6), ("buc", 7), ("cap", 0)] {
            let item = held.load_item(code).unwrap_or_else(|err| panic!("{code}: {err}"));
            assert_eq!(item.row.unit, items.unit_path(code).unwrap());
            assert_eq!(item.row.component, component);
            let groups: Vec<_> = (0..item.paths.len())
                .flat_map(|index| item.models.drawable_meshes(index))
                .flat_map(|mesh| mesh.groups.iter())
                .collect();
            assert!(!groups.is_empty(), "{code}: no drawable material groups");
            for group in &groups {
                for (register, map) in crate::map_actor::ACTOR_MAPS {
                    assert!(group.maps.contains_key(map), "{code}: material image {map} for t{register}");
                }
            }
            println!("{code} component {component} {}: {} Standard material groups, {} articulated meshes", item.row.unit, groups.len(), item.rigs.len());
        }
    }
}

impl Held {
    /// The avatar's held item and helm colours (`Others::held_colours` of the avatar's unit id).
    pub fn set_colours(&mut self, colours: HeldColours) {
        self.tint.colours = colours;
    }

    #[cfg(feature = "map-particles")]
    pub(crate) fn ethereal_draws(&self) -> impl Iterator<Item = (&str, &ModelInstances, bool)> {
        self.staged.iter().filter_map(|code| {
            let binding = self.tint.bound.get(code)?;
            binding.mode?;
            let item = self.loaded.get(code)?.as_ref().ok()?;
            Some((code.as_str(), &item.models, binding.colour.is_some()))
        })
    }

    /// Batch evidence: the coloured codes and the colour each staged code is bound for.
    pub fn colour_report(&self) -> Value {
        json!({"pipeline": self.tint.colours.0.is_some(), "colours": self.tint.colours.1.iter().map(|(k, (c, _))| (k.clone(), json!(c))).collect::<BTreeMap<_, _>>(),
            "bound": self.tint.bound.iter().map(|(code, binding)| (code, binding.colour)).collect::<BTreeMap<_, _>>(),
            "etherealStaged": self.staged.iter().filter_map(|code| Some((code, self.tint.bound.get(code)?.mode?))).collect::<BTreeMap<_, _>>(),
            "staged": self.staged})
    }
}
