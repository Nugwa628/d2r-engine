//! Small prepared effects share an archive. Their bundle folders are virtual,
//! including record sidecars and the textures referenced by the records.
use super::{Files, rel};
use crate::prepared::{DIABLO, ORBS, PARTICLES, PARTICLES_LIT};
use d2r_assets::prepared::{self, Entry};
use std::io::{self, ErrorKind};
use std::path::Path;
use std::sync::{Arc, OnceLock};

pub(super) struct Compact<'a>(&'a Entry);

fn core_entries<'a>(get: impl Fn(&str) -> Option<&'a Entry>) -> Vec<&'a Entry> {
    [PARTICLES, PARTICLES_LIT, DIABLO, ORBS]
        .into_iter()
        .filter_map(get)
        .filter(|e| e.is_bundled())
        .collect()
}

/// Only installed core effects can own these paths. Cast packs and legacy
/// folders continue through the existing pack and filesystem readers.
pub(super) fn lookup(path: &Path) -> Option<Compact<'static>> {
    // A failed conversion is omitted individually. Never infer the status
    // of another entry from the presence of the unlit particle package.
    static ACTIVE: OnceLock<Vec<&'static Entry>> = OnceLock::new();
    if !prepared::installed() {
        return None;
    }
    let active = ACTIVE.get_or_init(|| core_entries(prepared::get));
    active
        .iter()
        .copied()
        .find(|e| path.starts_with(&e.dir))
        .map(Compact)
}

impl Compact<'_> {
    fn name(&self, path: &Path) -> io::Result<String> {
        rel(&self.0.dir, path)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "outside particle entry"))
    }

    pub(super) fn bytes(&self, path: &Path) -> io::Result<Vec<u8>> {
        let name = self.name(path)?;
        let (size, digest) = self.0.files.get(&name).ok_or_else(|| {
            io::Error::new(
                ErrorKind::NotFound,
                format!("unlisted particle file {name}"),
            )
        })?;
        if *size > d2r_assets::prepared_bundle::MAX_BUNDLE_ENTRY_BYTES {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "oversize compact particle file",
            ));
        }
        let bytes = self.0.read(&name).map_err(io::Error::other)?;
        if bytes.len() as u64 != *size || &prepared::sha256_hex(&bytes) != digest {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                format!("particle manifest mismatch for {name}"),
            ));
        }
        Ok(bytes)
    }
}

impl Files for Compact<'_> {
    fn read(&self, path: &Path) -> io::Result<Arc<[u8]>> {
        self.bytes(path).map(Arc::from)
    }

    fn list(&self, dir: &Path) -> io::Result<Vec<String>> {
        // Only direct children, as in Disk::list. Use the sorted manifest to
        // limit the scan to this record without cloning other file payloads.
        let prefix = format!("{}/", self.name(dir)?);
        let mut names = Vec::new();
        for (path, _) in self.0.files.range(prefix.clone()..) {
            let Some(name) = path.strip_prefix(&prefix) else {
                break;
            };
            if !name.is_empty() && !name.contains(['/', '\\', ':']) && !matches!(name, "." | "..") {
                names.push(name.to_owned());
            }
        }
        if names.is_empty() {
            return Err(io::Error::new(
                ErrorKind::NotFound,
                format!("no particle files in {prefix}"),
            ));
        }
        Ok(names)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prepared::entry_bundle;
    use d2r_assets::prepared::{Cache, ExtractedRoots, Inputs, Mode, Outputs, Preparer};
    use d2r_assets::prepared_bundle::set_thread_override_for_test;

    struct Fixture;
    impl Preparer for Fixture {
        fn kind(&self) -> String {
            PARTICLES_LIT.into()
        }
        fn version(&self) -> u32 {
            1
        }
        fn prepare(&self, _: &Inputs, out: &mut Outputs) -> d2r_assets::Result<()> {
            for name in [
                "bundles/fx-fog/effect.d12",
                "bundles/fx-fog/0/mesh-preview.d12",
                "bundles/fx-fog/0/textures.d12",
                "bundles/fx-fog/0/other/child.d12",
                "bundles/fx-fog/01/sibling.d12",
                "textures/fog.png",
            ] {
                out.put(name, name.as_bytes().to_vec())?;
            }
            Ok(())
        }
    }

    #[test]
    fn compact_particle_bundle_reads_manifest_on_cold_and_warm_loads() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                set_thread_override_for_test(None);
            }
        }
        let _reset = Reset;
        set_thread_override_for_test(Some(true));
        let root = super::super::tests::tmp("compact-particles");
        let load = || {
            Cache::open(&root, Mode::On)
                .unwrap()
                .ensure(&Fixture, &ExtractedRoots(vec![]))
                .unwrap()
        };
        for cold in [true, false] {
            let mut entry = load();
            assert_eq!(entry.converted, cold);
            assert!(entry.is_bundled());
            let lit_only = core_entries(|key| (key == PARTICLES_LIT).then_some(&entry));
            assert_eq!(lit_only.len(), 1);
            assert_eq!(lit_only[0].dir, entry.dir);
            assert!(core_entries(|_| None).is_empty());
            let (folder, dir) = entry_bundle(&entry, "fx-fog").unwrap();
            assert!(!folder.is_dir());
            assert!(entry_bundle(&entry, "fx-absent").is_none());
            assert!(entry_bundle(&entry, "../fx-fog").is_none());
            let files = Compact(&entry);
            assert_eq!(
                files.read(&folder.join("effect.d12")).unwrap().as_ref(),
                b"bundles/fx-fog/effect.d12"
            );
            let record = folder.join("0");
            assert_eq!(
                files.list(&record).unwrap(),
                ["mesh-preview.d12", "textures.d12"]
            );
            assert_eq!(
                files.bytes(&dir.join("textures/fog.png")).unwrap(),
                b"textures/fog.png"
            );
            assert_eq!(
                files.bytes(&dir.join("ENTRY.json")).unwrap_err().kind(),
                ErrorKind::NotFound
            );
            assert!(files.list(&folder.join("missing")).is_err());
            assert!(files.bytes(&record.join("../effect.d12")).is_err());
            assert!(files.bytes(&root.join("other")).is_err());
            let file = record.join("textures.d12");
            entry
                .files
                .get_mut("bundles/fx-fog/0/textures.d12")
                .unwrap()
                .1
                .clear();
            assert_eq!(
                Compact(&entry).bytes(&file).unwrap_err().kind(),
                ErrorKind::InvalidData
            );
            for invalid in [0, u64::MAX] {
                entry
                    .files
                    .get_mut("bundles/fx-fog/0/textures.d12")
                    .unwrap()
                    .0 = invalid;
                assert_eq!(
                    Compact(&entry).bytes(&file).unwrap_err().kind(),
                    ErrorKind::InvalidData
                );
            }
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
