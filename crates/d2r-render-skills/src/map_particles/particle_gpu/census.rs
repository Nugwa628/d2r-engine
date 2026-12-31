//! hitch census (diagnostic only; never called by the runtime): which shared particle images the
//! play scene's `MapParticlesGpu` would make resident, per effect record, without a device.
//!
//! Each texture binding of a record is resolved exactly as [`super::record_gpu`] resolves it:
//! - the same binding filter (shader-resource textures, not t38, not the lit inputs t34+ of a lit pair);
//! - the same material slot ([`super::material_texture_slot`]);
//! - the same three sources: a `.texture` native material, the sorccold stored levels, else the single-mip PNG;
//! - the same shared-cache identity key, so two records that share one GPU image here share one key.
//!
//! GPU bytes: the PNG path uploads one RGBA8 mip of the decoded extent (width x height x 4). The stored levels
//! upload every level as RGBA8. A native material uploads its installed block data.
//! Records withheld at preparation (no pair) get no GPU record and no image, as in `prepare_core_scoped`.
use super::*;

/// One shared image as the GPU cache would hold it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CensusImage {
    /// The `SharedResources::images` key (identity of the shared GPU image).
    pub key: String,
    /// Bytes of the uploaded texture (every mip).
    pub bytes: u64,
    /// The label of the creating site (`887 shared original single-mip PNG`, stored levels, native material).
    pub site: &'static str,
}

/// Every record's images: `(effect key, record) -> image keys`, plus the image table.
#[derive(Clone, Debug, Default)]
pub struct Census {
    pub images: BTreeMap<String, CensusImage>,
    pub records: BTreeMap<(String, usize), BTreeSet<String>>,
    /// Effects the play start builds on the deferred cast thread ([`super::deferred_cast`]).
    pub deferred: BTreeSet<String>,
    /// Records skipped because the pair preparation withheld them (904), and per-record resolve errors
    /// (the runtime would refuse those records at preparation as well).
    pub withheld: usize,
    pub errors: Vec<String>,
    /// Effects whose own preparation refused (key, reason), when the whole catalogue could not be prepared.
    pub refused_effects: Vec<(String, String)>,
}

pub const SITE_PNG: &str = "887 shared original single-mip PNG";
pub const SITE_LEVELS: &str = "887 sorccold stored source levels";
pub const SITE_NATIVE: &str = "native mesh material";

/// PNG extent from its header (the decode_texture_pixels output extent; the GPU texture is RGBA8 of that extent).
fn png_extent(bytes: &[u8]) -> Result<(u32, u32)> {
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let reader = decoder.read_info().map_err(bad)?;
    let info = reader.info();
    Ok((info.width, info.height))
}

/// The image one texture binding resolves to (same branches and keys as `record_gpu`).
fn image_of(rec: &ParticleRecord, path: &Path, slot: usize) -> Result<CensusImage> {
    use super::super::default_mesh as dm;
    if path.extension().is_some_and(|ext| ext == "texture") {
        let source = d2r_assets::texture::read_texture(&crate::map_particles::pack::read_image(path)?)?;
        let bytes = source.mips.iter().map(|m| m.bytes.len() as u64).sum();
        return Ok(CensusImage { key: format!("native-material:{}", path.display()), bytes, site: SITE_NATIVE });
    }
    if let Some(sidecar) = rec.files.get(dm::LEVELS_SIDECAR).filter(|_| dm::orb_on()) {
        let slots = dm::decode_levels(sidecar).map_err(bad)?;
        if let Some((tag, levels)) = slots.into_iter().nth(slot).filter(|(_, l)| !l.is_empty()) {
            let bytes = levels.iter().map(|l| l.rgba.len() as u64).sum();
            return Ok(CensusImage { key: format!("levels:{tag}:{}", hash(&levels[0].rgba)), bytes, site: SITE_LEVELS });
        }
    }
    let file = crate::map_particles::pack::read_image(path)?;
    let (w, h) = png_extent(&file)?;
    Ok(CensusImage { key: hash(&file), bytes: u64::from(w) * u64::from(h) * 4, site: SITE_PNG })
}

/// The census of `catalogue` as the play start prepares it (`gameplay` pairs, every record with a pair).
/// When the whole catalogue's preparation refuses (one pair the runtime would refuse at the start as well),
/// every effect is prepared alone: refused effects are listed in `refused_effects` and the rest is counted.
pub fn image_census(catalogue: &Catalogue, repo: &Path) -> Result<Census> {
    let mut out = Census {
        deferred: catalogue.effects.iter().filter(|(k, e)| deferred_cast(k, e)).map(|(k, _)| k.clone()).collect(),
        ..Default::default()
    };
    match prepare_pairs_scoped(catalogue, repo, true) {
        Ok((pairs, of_record, _)) => census_part(catalogue, &pairs, &of_record, &mut out)?,
        Err(whole) => {
            out.errors.push(format!("whole catalogue preparation refused ({whole}); prepared per effect"));
            for (key, effect) in &catalogue.effects {
                let one = Catalogue { effects: [(key.clone(), effect.clone())].into_iter().collect() };
                match prepare_pairs_scoped(&one, repo, true) {
                    Ok((pairs, of_record, _)) => census_part(&one, &pairs, &of_record, &mut out)?,
                    Err(e) => out.refused_effects.push((key.clone(), e.to_string().chars().take(300).collect())),
                }
            }
        }
    }
    Ok(out)
}

fn census_part(catalogue: &Catalogue, pairs: &[ShaderPair], of_record: &BTreeMap<(String, usize), usize>, out: &mut Census) -> Result<()> {
    let mut bindings: BTreeMap<usize, [Vec<BindingManifestEntry>; 2]> = BTreeMap::new();
    for (key, effect) in &catalogue.effects {
        for r in 0..effect.records.len() {
            let Some(&pair) = of_record.get(&(key.clone(), r)) else {
                out.withheld += 1;
                continue;
            };
            let p = &pairs[pair];
            if let std::collections::btree_map::Entry::Vacant(v) = bindings.entry(pair) {
                v.insert(pair_bindings(&p.prepared)?.0);
            }
            let rec = &effect.records[r];
            let mut keys = BTreeSet::new();
            let resolved = (|| -> Result<()> {
                for (stage, rows) in bindings[&pair].iter().enumerate() {
                    for b in rows {
                        if !(matches!(b.class, RegisterClass::ShaderResource) && matches!(b.resource, K::Texture { .. }) && b.register != 38 && !(p.lit && b.register >= 34)) {
                            continue;
                        }
                        let slot = material_texture_slot(rec, stage, b.register)?;
                        let path = effect.textures[r].get(slot).ok_or_else(|| bad(format!("record {r}: texture slot {slot} absent")))?;
                        let image = image_of(rec, path, slot)?;
                        keys.insert(image.key.clone());
                        out.images.entry(image.key.clone()).or_insert(image);
                    }
                }
                Ok(())
            })();
            match resolved {
                Ok(()) => {
                    out.records.insert((key.clone(), r), keys);
                }
                Err(e) => out.errors.push(format!("{key} record {r}: {e}")),
            }
        }
    }
    Ok(())
}

impl Census {
    /// Image keys used by any record of the effects `keep` selects.
    pub fn images_of(&self, keep: impl Fn(&str) -> bool) -> BTreeSet<&str> {
        self.records.iter().filter(|((k, _), _)| keep(k)).flat_map(|(_, ks)| ks.iter().map(String::as_str)).collect()
    }
    /// Count and bytes of a set of image keys.
    pub fn total(&self, keys: &BTreeSet<&str>) -> (usize, u64) {
        (keys.len(), keys.iter().map(|k| self.images.get(*k).map_or(0, |i| i.bytes)).sum())
    }
}
