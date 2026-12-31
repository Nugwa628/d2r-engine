//! Deterministic immutable preparation artifacts, never old compiler identities.
use crate::{ADAPTER_REVISION, Error, Result, SourceIdentity, sha256};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Weak,
        atomic::{AtomicU64, Ordering},
    },
};

const MAX_CACHE_BYTES: u64 = 32 * 1024 * 1024;
static TEMP_ID: AtomicU64 = AtomicU64::new(0);

/// Sort every object recursively, independent of serde_json's map feature set.
/// Array order and numeric representations remain unchanged.
fn canonical_bytes(value: &impl Serialize) -> Result<Vec<u8>> {
    fn sorted(v: Value) -> Value {
        match v {
            Value::Object(map) => Value::Object(
                map.into_iter()
                    .map(|(k, v)| (k, sorted(v)))
                    .collect::<BTreeMap<_, _>>()
                    .into_iter()
                    .collect(),
            ),
            Value::Array(a) => Value::Array(a.into_iter().map(sorted).collect()),
            v => v,
        }
    }
    Ok(serde_json::to_vec(&sorted(serde_json::to_value(value)?))?)
}
/// Canonical metadata digest used by preparation receipts and external audits.
pub fn canonical_metadata_sha256(value: &impl Serialize) -> Result<String> {
    Ok(sha256(&canonical_bytes(value)?))
}

/// Complete converter/caller identity. Equality is necessary before replay.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CacheIdentity {
    pub schema: String,
    pub source: SourceIdentity,
    pub adapter_revision: String,
    pub dependency_lock_sha256: String,
    pub build_identity_qualification: String,
    pub consumed_build_identity_sha256: String,
    pub iridia_version: String,
    pub decoder_version: String,
    pub iridia_naga_version: String,
    pub stock_naga_version: String,
    pub program_version: u32,
    pub lifter_version: u32,
    pub precision_receipt_revision: u32,
    pub precision_policy_revision: u32,
    pub passes: BTreeMap<String, u32>,
    pub caller_contract_sha256: String,
    pub linked_interface_sha256: String,
    pub target_capabilities_sha256: String,
    pub manifest_sha256: String,
    pub payload_kind: String,
    pub payload_sha256: String,
    pub payload_bytes_sha256: String,
}
impl CacheIdentity {
    /// Construct after source authentication and explicit caller/link validation.
    pub(crate) fn current(
        source: SourceIdentity,
        contract: &Value,
        linkage: &Value,
        target: &Value,
        manifest: &Value,
        passes: BTreeMap<String, u32>,
    ) -> Result<Self> {
        Ok(Self {
            schema: "d2r-iridia104-cache-v7".into(),
            source,
            adapter_revision: ADAPTER_REVISION.into(),
            dependency_lock_sha256: sha256(include_bytes!("../Cargo.lock")),
            build_identity_qualification: crate::build_identity::identity().0.into(),
            consumed_build_identity_sha256: crate::build_identity::identity().1.into(),
            iridia_version: "0.5.0".into(),
            decoder_version: "0.5.0+d2r-wrist648-lifter22".into(),
            iridia_naga_version: "30.0.1".into(),
            stock_naga_version: "31.0.0".into(),
            precision_receipt_revision: iridia::precision::RECEIPT_REVISION,
            precision_policy_revision: iridia::precision::POLICY_REVISION,
            program_version: iridia::PROGRAM_VERSION,
            lifter_version: iridia_dxbc::LIFTER_VERSION,
            passes,
            caller_contract_sha256: sha256(&canonical_bytes(contract)?),
            linked_interface_sha256: sha256(&canonical_bytes(linkage)?),
            target_capabilities_sha256: sha256(&canonical_bytes(target)?),
            manifest_sha256: sha256(&canonical_bytes(manifest)?),
            payload_kind: String::new(),
            payload_sha256: String::new(),
            payload_bytes_sha256: String::new(),
        })
    }
    pub fn key(&self) -> Result<String> {
        Ok(sha256(&canonical_bytes(self)?))
    }
    fn validate_current(&self) -> Result<()> {
        self.source.validate()?;
        if self.schema != "d2r-iridia104-cache-v7"
            || self.adapter_revision != ADAPTER_REVISION
            || self.dependency_lock_sha256 != sha256(include_bytes!("../Cargo.lock"))
            || self.build_identity_qualification != crate::build_identity::identity().0
            || self.consumed_build_identity_sha256 != crate::build_identity::identity().1
            || self.iridia_version != "0.5.0"
            || self.decoder_version != "0.5.0+d2r-wrist648-lifter22"
            || self.iridia_naga_version != "30.0.1"
            || self.stock_naga_version != "31.0.0"
            || self.precision_receipt_revision != iridia::precision::RECEIPT_REVISION
            || self.precision_policy_revision != iridia::precision::POLICY_REVISION
            || self.program_version != iridia::PROGRAM_VERSION
            || self.lifter_version != iridia_dxbc::LIFTER_VERSION
        {
            return Err(Error::Identity("stale Iridia converter identity".into()));
        }
        Ok(())
    }
}

/// Owned renderer boundary. No forked Naga type or platform compiler module.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PreparedShader {
    identity: CacheIdentity,
    caller_contract: Value,
    linked_interface: Value,
    target_capabilities: Value,
    manifest: Value,
    payload: crate::shader_payload::ShaderPayload,
}
impl PreparedShader {
    pub fn identity(&self) -> &CacheIdentity {
        &self.identity
    }
    pub fn payload(&self) -> &crate::shader_payload::ShaderPayload { &self.payload }
    pub fn wgsl(&self) -> Result<&str> { self.payload.wgsl() }
    pub fn wgsl_sha256(&self) -> Result<String> { Ok(sha256(self.wgsl()?.as_bytes())) }
    pub fn manifest(&self) -> &Value {
        &self.manifest
    }
    pub fn caller_contract(&self) -> &Value {
        &self.caller_contract
    }
    pub fn linked_interface(&self) -> &Value {
        &self.linked_interface
    }
    pub fn target_capabilities(&self) -> &Value {
        &self.target_capabilities
    }
    pub fn stage(&self) -> crate::Stage {
        self.identity.source.stage
    }
    pub fn entry_point(&self) -> Result<&str> {
        self.manifest["entry_point"]
            .as_str()
            .ok_or_else(|| Error::Invalid("prepared entry point".into()))
    }
    pub fn binding_layout(&self) -> Result<crate::resource_contract::BindingManifest> {
        Ok(serde_json::from_value(self.manifest["bindings"].clone())?)
    }
    pub fn resource_contract(&self) -> Result<crate::resource_contract::CallerContract> {
        Ok(serde_json::from_value(
            self.caller_contract["resources"].clone(),
        )?)
    }
    pub fn draw_transport(&self) -> Result<Option<crate::stage_link::DrawManifest>> {
        Ok(serde_json::from_value(self.manifest["draw"].clone())?)
    }
    pub fn target_contract(&self) -> Result<crate::TargetContract> {
        Ok(serde_json::from_value(self.target_capabilities.clone())?)
    }
    /// Revalidate a decoded prepared artifact; this does not attest actual GPU
    /// resource presence or execution.
    pub fn validate_artifact(&self) -> Result<()> {
        self.validate()
    }
    pub(crate) fn checked(
        identity: CacheIdentity,
        caller_contract: Value,
        linked_interface: Value,
        target_capabilities: Value,
        manifest: Value,
        wgsl: String,
    ) -> Result<Self> {
        Self::checked_payload(identity, caller_contract, linked_interface, target_capabilities, manifest, crate::shader_payload::ShaderPayload::Wgsl { text: wgsl.into() })
    }
    pub(crate) fn checked_payload(mut identity: CacheIdentity, caller_contract: Value, linked_interface: Value, target_capabilities: Value, manifest: Value, payload: crate::shader_payload::ShaderPayload) -> Result<Self> {
        identity.payload_kind = payload.kind().into();
        identity.payload_sha256 = payload.digest();
        identity.payload_bytes_sha256 = payload.bytes_sha256();
        let s = Self {
            identity,
            caller_contract,
            linked_interface,
            target_capabilities,
            manifest,
            payload,
        };
        s.validate()?;
        Ok(s)
    }
    fn validate(&self) -> Result<()> {
        self.identity.validate_current()?;
        if matches!(self.payload,crate::shader_payload::ShaderPayload::AuthoredSpirv{..}) {return Err(Error::Unsupported("authored fixture is not source preparation".into()))}
        if self.identity.payload_sha256 != self.payload.digest()
            || self.identity.payload_kind != self.payload.kind()
            || self.identity.payload_bytes_sha256 != self.payload.bytes_sha256()
            || self.identity.caller_contract_sha256
                != sha256(&canonical_bytes(&self.caller_contract)?)
            || self.identity.linked_interface_sha256
                != sha256(&canonical_bytes(&self.linked_interface)?)
            || self.identity.target_capabilities_sha256
                != sha256(&canonical_bytes(&self.target_capabilities)?)
            || self.identity.manifest_sha256 != sha256(&canonical_bytes(&self.manifest)?)
        {
            return Err(Error::Identity("prepared payload/contract checksum".into()));
        }
        self.payload.validate()?;
        if matches!(self.payload,crate::shader_payload::ShaderPayload::ControlledSpirv{..}) && self.payload.source_sha256()!=Some(self.identity.source.dxbc_sha256.as_str()) {return Err(Error::Identity("precision receipt source differs".into()))}
        crate::validation::validate_prepared(self)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    schema: String,
    payload_sha256: String,
    payload: PreparedShader,
}

fn cache_path(root: &Path, id: &CacheIdentity) -> Result<PathBuf> {
    if !matches!(id.payload_kind.as_str(),"wgsl"|"controlled-spirv104") || id.payload_sha256.len()!=64 || !id.payload_sha256.bytes().all(|b|b.is_ascii_hexdigit()){return Err(Error::Identity("cache payload kind/digest".into()))}
    Ok(root.join(format!("{}.iridia50.json", id.key()?)))
}

/// Publish one checksummed payload/metadata artifact atomically, without replacing
/// existing evidence. Filesystems lacking hard-link publication fail explicitly.
pub fn store_cache(root: &Path, prepared: &PreparedShader) -> Result<PathBuf> {
    prepared.validate()?;
    fs::create_dir_all(root)?;
    let destination = cache_path(root, &prepared.identity)?;
    if destination.exists() {
        let old = load_cache(root, &prepared.identity)?;
        if &old != prepared {
            return Err(Error::Identity(
                "same identity has different immutable payload".into(),
            ));
        }
        return Ok(destination);
    }
    let e = Envelope {
        schema: "d2r-iridia104-envelope-v3".into(),
        payload_sha256: sha256(&canonical_bytes(prepared)?),
        payload: prepared.clone(),
    };
    let bytes = canonical_bytes(&e)?;
    if bytes.len() as u64 > MAX_CACHE_BYTES {
        return Err(Error::Invalid("cache publication extent".into()));
    }
    let n = TEMP_ID.fetch_add(1, Ordering::Relaxed);
    let temp = root.join(format!(".iridia50-{}-{n}.tmp", std::process::id()));
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        match fs::hard_link(&temp, &destination) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if load_cache(root, &prepared.identity)? != *prepared {
                    return Err(Error::Identity(
                        "concurrent immutable publication differs".into(),
                    ));
                }
                Ok(())
            }
            Err(e) => Err(Error::Io(format!(
                "atomic hard-link cache publication: {e}"
            ))),
        }
    })();
    // Only the uniquely owned temporary file is removed, never a cache artifact.
    let _ = fs::remove_file(&temp);
    result?;
    Ok(destination)
}

pub fn load_cache(root: &Path, expected: &CacheIdentity) -> Result<PreparedShader> {
    expected.validate_current()?;
    let p = cache_path(root, expected)?;
    let file = fs::File::open(&p)?;
    if file.metadata()?.len() > MAX_CACHE_BYTES {
        return Err(Error::Invalid("cache load extent".into()));
    }
    use std::io::Read;
    let mut bytes = Vec::new();
    file.take(MAX_CACHE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_CACHE_BYTES {
        return Err(Error::Invalid("cache changed extent".into()));
    }
    let e: Envelope = serde_json::from_slice(&bytes)?;
    if e.schema != "d2r-iridia104-envelope-v3"
        || &e.payload.identity != expected
        || e.payload_sha256 != sha256(&canonical_bytes(&e.payload)?)
    {
        return Err(Error::Identity(
            "cache envelope/source/converter identity".into(),
        ));
    }
    e.payload.validate()?;
    Ok(e.payload)
}

/// Weak interning: immutable WGSL/metadata allocations are shared by every live
/// instance and disappear when the final owner releases them. No per-draw hash.
pub struct SharedPreparedCache {
    entries: BTreeMap<String, Weak<PreparedShader>>,
    max_entries: usize,
    max_live_bytes: usize,
}
impl SharedPreparedCache {
    pub fn new(max_entries: usize, max_live_bytes: usize) -> Result<Self> {
        if max_entries == 0 || max_entries > 65536 || max_live_bytes == 0 {
            return Err(Error::Invalid("prepared cache budget".into()));
        }
        Ok(Self {
            entries: BTreeMap::new(),
            max_entries,
            max_live_bytes,
        })
    }
    pub fn intern(&mut self, p: PreparedShader) -> Result<Arc<PreparedShader>> {
        p.validate()?;
        let key = p.identity.key()?;
        if let Some(existing) = self.entries.get(&key).and_then(Weak::upgrade) {
            if *existing != p {
                return Err(Error::Identity(
                    "same preparation key has different live payload".into(),
                ));
            }
            return Ok(existing);
        }
        self.entries.retain(|_, v| v.strong_count() != 0);
        let live = self
            .entries
            .values()
            .filter_map(Weak::upgrade)
            .try_fold(0usize, |n, p| {
                n.checked_add(serde_json::to_vec(&*p).ok()?.len())
            })
            .ok_or_else(|| Error::Invalid("prepared cache byte accounting overflow".into()))?;
        let size = serde_json::to_vec(&p)?.len();
        if self.entries.len() >= self.max_entries
            || live
                .checked_add(size)
                .is_none_or(|b| b > self.max_live_bytes)
        {
            return Err(Error::Invalid("prepared cache budget exhausted".into()));
        }
        let shared = Arc::new(p);
        self.entries.insert(key, Arc::downgrade(&shared));
        Ok(shared)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn prepared() -> PreparedShader {
        let source = SourceIdentity {
            path: "data/test.bin".into(),
            resource_sha256: "1".repeat(64),
            resource_bytes: 32,
            offset: 0,
            byte_count: 32,
            dxbc_sha256: "2".repeat(64),
            stage: crate::Stage::Compute,
        };
        let contract = serde_json::json!({"profile":"authored test only","resources":{"revision":crate::resource_contract::RESOURCE_REVISION,"resources":[]},"draw":null});
        let link = serde_json::Value::Null;
        let target = serde_json::json!({"revision":"d2r-iridia50-target-v1","backend":"dx12","max_bind_groups":4,"max_bindings_per_bind_group":1000,"max_uniform_buffer_binding_size":65536,"max_storage_buffer_binding_size":134217728,"compute":{"max_invocations_per_workgroup":256,"max_workgroup_size":[256,256,64],"max_workgroup_storage_size":16384}});
        let manifest = serde_json::json!({"stage":"compute","entry_point":"main","gpu_verified":false,"stock_naga_validated":true,"outstanding_notes":[],"source_declarations":[],"bindings":{"revision":crate::resource_contract::RESOURCE_REVISION,"resources":[],"standalone_exact_view_rebase_required":true,"host_resource_presence_proved":false,"resolved_notes":[],"storage_formats":[]},"draw":null,"storage_buffer_transport":[],"compute_contract":{"workgroup_size":[1,1,1],"invocations":1,"workgroup_memory_bytes":0,"required_limits_checked":true,"actual_device_attested":false}});
        let id = CacheIdentity::current(
            source,
            &contract,
            &link,
            &target,
            &manifest,
            BTreeMap::new(),
        )
        .unwrap();
        PreparedShader::checked(
            id,
            contract,
            link,
            target,
            manifest,
            "@compute @workgroup_size(1) fn main() {}".into(),
        )
        .unwrap()
    }
    pub(super) fn temp() -> PathBuf {
        std::env::temp_dir().join(format!(
            "d2r-iridia50-cache-{}-{}",
            std::process::id(),
            TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ))
    }
    #[test]
    fn deterministic_atomic_replay_and_no_overwrite() {
        let root = temp();
        let p = prepared();
        let path = store_cache(&root, &p).unwrap();
        let before = fs::read(&path).unwrap();
        assert_eq!(load_cache(&root, p.identity()).unwrap(), p);
        store_cache(&root, &p).unwrap();
        assert_eq!(fs::read(path).unwrap(), before);
        let _ = fs::remove_dir_all(root);
    }
    #[test]
    fn corrupt_or_stale_cache_fails_without_republication() {
        let root = temp();
        let p = prepared();
        let path = store_cache(&root, &p).unwrap();
        let mut v: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        v["payload"]["payload"]["text"] = Value::String("garbage".into());
        fs::write(&path, serde_json::to_vec(&v).unwrap()).unwrap();
        assert!(load_cache(&root, p.identity()).is_err());
        assert!(store_cache(&root, &p).is_err());
        let mut stale = p.identity().clone();
        stale.adapter_revision = "old-vkd3d".into();
        assert!(load_cache(&root, &stale).is_err());
        let _ = fs::remove_dir_all(root);
    }
    #[test]
    fn share_live_allocations_and_reclaim_budget() {
        let p = prepared();
        let size = serde_json::to_vec(&p).unwrap().len();
        let mut c = SharedPreparedCache::new(1, size).unwrap();
        let a = c.intern(p.clone()).unwrap();
        let b = c.intern(p.clone()).unwrap();
        assert!(Arc::ptr_eq(&a, &b));
        let mut other = p.clone();
        other.identity.source.path = "data/next.bin".into();
        assert!(c.intern(other.clone()).is_err());
        drop(a);
        drop(b);
        assert!(c.intern(other).is_ok());
    }
    #[test]
    fn cache_identity_covers_contract_link_target_and_pass() {
        let p = prepared();
        let original = p.identity.key().unwrap();
        for field in ["contract", "link", "target", "pass", "source"] {
            let mut id = p.identity.clone();
            match field {
                "contract" => id.caller_contract_sha256 = "3".repeat(64),
                "link" => id.linked_interface_sha256 = "4".repeat(64),
                "target" => id.target_capabilities_sha256 = "5".repeat(64),
                "pass" => {
                    id.passes.insert("test".into(), 1);
                }
                _ => id.source.dxbc_sha256 = "6".repeat(64),
            }
            assert_ne!(id.key().unwrap(), original);
        }
    }
}

#[cfg(test)]
mod precision_contract_tests {
    use super::*;
    #[test]
    fn precision_mandatory_cache_versions() {
        let source = SourceIdentity {
            path: "authored/cpu.dxbc".into(),
            resource_sha256: "a".repeat(64),
            resource_bytes: 64,
            offset: 0,
            byte_count: 64,
            dxbc_sha256: "b".repeat(64),
            stage: crate::Stage::Compute,
        };
        let c = CacheIdentity::current(
            source,
            &Value::Null,
            &Value::Null,
            &Value::Null,
            &Value::Null,
            BTreeMap::new(),
        )
        .unwrap();
        c.validate_current().unwrap();
        assert_eq!(c.iridia_naga_version, "30.0.1");
        assert_eq!(c.stock_naga_version, "31.0.0");
        let mut stale = c.clone();
        stale.stock_naga_version = c.iridia_naga_version.clone();
        assert_ne!(stale.key().unwrap(), c.key().unwrap());
        assert!(stale.validate_current().is_err());
        let mut swapped = c.clone();
        swapped.iridia_naga_version = c.stock_naga_version.clone();
        assert!(swapped.validate_current().is_err());
        assert_eq!(
            (
                c.program_version,
                c.lifter_version,
                c.precision_receipt_revision,
                c.precision_policy_revision
            ),
            (7, 32, 17, 1)
        );
        assert_eq!(c.schema, "d2r-iridia104-cache-v7");
        assert_eq!(c.adapter_revision, "d2r-iridia865d-r3r4-v1-precision32");
        // These explicit predecessor values must not be relabelled as648.
        for old_lifter in [20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31] {
            let mut old = c.clone();
            old.lifter_version = old_lifter;
            assert_ne!(old.key().unwrap(), c.key().unwrap());
            assert!(old.validate_current().is_err());
        }
        let mut receipt6 = c.clone();
        receipt6.precision_receipt_revision = 16;
        assert_ne!(receipt6.key().unwrap(), c.key().unwrap());
        assert!(receipt6.validate_current().is_err());
        // Pre-repair payloads used Vulkan's Y/depth transformations internally.
        // Their otherwise-current cache identity must not be reused.
        let mut before_transport_fix = c.clone();
        before_transport_fix.adapter_revision = "d2r-iridia83-source-exp-v1-precision16".into();
        assert_ne!(before_transport_fix.key().unwrap(), c.key().unwrap());
        assert!(matches!(before_transport_fix.validate_current(),
            Err(Error::Identity(ref message)) if message == "stale Iridia converter identity"));
        for revision in ["d2r-iridia865c-tolerance-v1-precision31", "d2r-iridia865c-r2-carrier-v1-precision30", "d2r-iridia865e-max-warp-v1-precision30", "d2r-iridia865d-frc-warp-v1-precision29", "d2r-iridia865c-temp-copy-v1-precision28", "d2r-iridia865b-conditional-move-v1-precision27", "d2r-iridia865-less-compare-v1-precision26", "d2r-iridia849c-exact-bits-v1-precision25", "d2r-iridia849b-source-modifier-v1-precision24", "d2r-iridia849-round-ni-floor-v1-precision23", "d2r-iridia648-wrist-sample-v1-precision22", "d2r-iridia127-runtime-array-v1-precision18", "d2r-iridia122-composed-v2-precision18", "d2r-iridia122-composed-v1-precision18", "d2r-iridia113-imported-interface-v1-precision18", "d2r-iridia119-interchange-v1-precision16"] {
            let mut old=c.clone();old.adapter_revision=revision.into();
            assert_ne!(old.key().unwrap(),c.key().unwrap());
            assert!(old.validate_current().is_err());
        }
        // Shape is unchanged, but each old mandatory identity independently refuses.
        for field in ["lifter_version", "adapter_revision", "decoder_version", "all_source71"] {
            let mut old = c.clone();
            if field == "lifter_version" || field == "all_source71" { old.lifter_version = 15; }
            if field == "adapter_revision" || field == "all_source71" {
                old.adapter_revision = "d2r-iridia71-source-exp-v1-precision15".into();
            }
            if field == "decoder_version" || field == "all_source71" {
                old.decoder_version = "0.5.0+d2r-precision48-lifter13".into();
            }
            assert_ne!(old.key().unwrap(), c.key().unwrap());
            assert!(matches!(old.validate_current(), Err(Error::Identity(ref message))
                if message == "stale Iridia converter identity"));
            assert!(matches!(load_cache(Path::new("nonexistent-source71-cache"), &old),
                Err(Error::Identity(ref message)) if message == "stale Iridia converter identity"));
        }

        for field in [
            "program_version",
            "lifter_version",
            "precision_receipt_revision",
            "precision_policy_revision",
        ] {
            let mut v = serde_json::to_value(&c).unwrap();
            v[field] = 0.into();
            let old: CacheIdentity = serde_json::from_value(v).unwrap();
            assert!(old.validate_current().is_err());
            let mut v = serde_json::to_value(&c).unwrap();
            v.as_object_mut().unwrap().remove(field);
            assert!(serde_json::from_value::<CacheIdentity>(v).is_err());
        }
    }
}

#[cfg(test)] mod shader_payload_tests {
use super::*;
fn dst(r: u32, m: u8) -> Vec<u32> {
    vec![2 | ((m as u32) << 4) | (1 << 20), r]
}
fn src(r: u32, s: [u8; 4]) -> Vec<u32> {
    vec![
        6 | s
            .iter()
            .enumerate()
            .map(|(i, x)| (*x as u32) << (4 + 2 * i))
            .sum::<u32>()
            | (1 << 20),
        r,
    ]
}
fn op(code: u32, m: u8, args: Vec<Vec<u32>>) -> Vec<u32> {
    let mut v = vec![code | ((m as u32) << 19)];
    v.extend(args.into_iter().flatten());
    v[0] |= (v.len() as u32) << 24;
    v
}
fn words(body: Vec<Vec<u32>>, flags: Option<u32>, vertex: bool) -> Vec<u32> {
    let mut w = vec![if vertex { 0x10050 } else { 0x50050 }, 0];
    if let Some(f) = flags {
        w.push((1 << 24) | 106 | (f << 11));
    }
    w.extend([0x02000068, 8]);
    if !vertex {
        w.extend([0x0400009b, 1, 1, 1]);
    }
    w.extend(body.into_iter().flatten());
    w.push(0x0100003e);
    w[1] = w.len() as u32;
    w
}
fn bytes(w: &[u32]) -> Vec<u8> {
    w.iter().flat_map(|v| v.to_le_bytes()).collect()
}
fn container(w: &[u32], mut chunks: Vec<([u8; 4], Vec<u8>)>) -> Vec<u8> {
    for tag in [*b"ISGN", *b"OSGN"] {
        if !chunks.iter().any(|(t, _)| *t == tag) {
            chunks.push((tag, bytes(&[0, 8])));
        }
    }
    chunks.push((*b"SHEX", bytes(w)));
    let mut at = 32 + 4 * chunks.len();
    let mut offsets = vec![];
    for (_, c) in &chunks {
        offsets.push(at as u32);
        at += 8 + c.len();
    }
    let mut b = b"DXBC".to_vec();
    b.extend([0; 16]);
    b.extend(bytes(&[1, at as u32, chunks.len() as u32]));
    b.extend(bytes(&offsets));
    for (tag, c) in chunks {
        b.extend(tag);
        b.extend((c.len() as u32).to_le_bytes());
        b.extend(c);
    }
    b
}

#[test] fn controlled_roundtrip_tampering_and_shared_owners() {
 let raw=container(&words(vec![op(54,1,vec![dst(0,1),vec![1|(4<<12),1.0f32.to_bits()]]),op(25,1,vec![dst(0,1),src(0,[0;4])]),op(56,1,vec![dst(1,1),src(0,[0;4]),src(0,[0;4])])],Some(1),false),vec![]);
 let program=iridia_dxbc::lift(&raw).unwrap();
 let carrier=crate::precision_carrier::prepare_spirv(&program,&Default::default()).unwrap();
 let payload=crate::shader_payload::ShaderPayload::controlled(&carrier).unwrap();
 assert!(payload.wgsl().is_err());
 let mut p=super::tests::prepared();
 p.identity.source.dxbc_sha256=crate::sha256(&raw);
 p=PreparedShader::checked_payload(p.identity,p.caller_contract,p.linked_interface,p.target_capabilities,p.manifest,payload).unwrap();

 let source_identity=SourceIdentity{path:"authored/controlled104.dxbc".into(),resource_sha256:crate::sha256(&raw),resource_bytes:raw.len() as u64,offset:0,byte_count:raw.len() as u64,dxbc_sha256:crate::sha256(&raw),stage:crate::Stage::Compute};
 let source=crate::extract_original(&source_identity,|_|Ok(raw.clone())).unwrap();
 let caller=p.resource_contract().unwrap();let target=p.target_contract().unwrap();
 assert!(crate::compute::prepare_compute("authored104",&source,&caller,&target).is_err(),"ordinary preparation guard remains");
 let actual=crate::compute::prepare_controlled_compute("authored104",&source,&caller,&target).unwrap();
 assert_eq!(actual.payload().kind(),"controlled-spirv104");actual.validate_artifact().unwrap();
 let root=super::tests::temp();store_cache(&root,&p).unwrap();
 assert_eq!(load_cache(&root,p.identity()).unwrap(),p);
 let mut cache=SharedPreparedCache::new(2,1<<24).unwrap();
 let a=cache.intern(p.clone()).unwrap();let b=cache.intern(p.clone()).unwrap();assert!(Arc::ptr_eq(&a,&b));
 for key in ["payload_kind","payload_sha256","consumed_build_identity_sha256"] {let mut v=serde_json::to_value(&p).unwrap();v["identity"][key]=Value::String("0".repeat(64));let bad:PreparedShader=serde_json::from_value(v).unwrap();assert!(bad.validate_artifact().is_err(),"{key}");}
 for (key,value) in [("entry_point",serde_json::json!("wrong")),("stage",serde_json::json!("vertex")),("bindings",serde_json::json!({}))] {
  let mut bad=p.clone();bad.manifest[key]=value;bad.identity.manifest_sha256=sha256(&canonical_bytes(&bad.manifest).unwrap());assert!(bad.validate_artifact().is_err(),"{key}");
 }
 let mut v=serde_json::to_value(&p).unwrap();v["payload"]["words"][0]=serde_json::json!(0);let mut bad:PreparedShader=serde_json::from_value(v).unwrap();bad.identity.payload_sha256=bad.payload.digest();bad.identity.payload_bytes_sha256=bad.payload.bytes_sha256();assert!(bad.validate_artifact().is_err());
 let _=fs::remove_dir_all(root);
}
}

#[cfg(test)]
#[path = "readonly_storage_tests.rs"]
mod readonly_storage_tests;
