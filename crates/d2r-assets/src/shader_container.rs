//! Original D2R shader resource (`data/hd/shaders/<stage>_<family>.bin`) reader.
//!
//! Layout (SHAD / TXT[ / SYM[ / SHMD / PRM[ / BTCD chunk tables; every chunk header is seven
//! u32 words `tag, a, count, b, table_offset, payload_offset, total_bytes`) and the permutation
//! selection follow the original resource callback (STATIC + EMULATED):
//!
//! * key = sum over SYM records in physical order of `ordinal(requested value) * multiplier`,
//!   the multiplier being the product of the value counts of the earlier SYM records;
//! * with P the PRM[ start, `record = P + u32(P+0x14) + u32(P + u32(P+0x10) + 4*key)`;
//! * the BTCD payload is `record + u32(record+0x14) .. record + u32(record+0x18)`: a 56-byte
//!   [`pmDxShaderCode`] prefix (u32 +48 = DXBC length) followed by the complete DXBC container.
//!
//! Only the form measured there is accepted (one SHMD holding one indexed PRM[); every other
//! header form is a format error, not guessed.
use crate::{Error, Result};

const PREFIX: usize = 56;

/// Decoded BTCD payload. Field names follow the shader format. The final
/// `bcRelArray<char>` is resolved to the validated DXBC slice without copying.
/// A bit identifies a register in this stage. Masks alone cannot distinguish
/// permutations, sampler settings or resource dimensions.
#[allow(non_camel_case_types, non_snake_case)]
#[derive(Clone, Copy)]
pub struct pmDxShaderCode<'a> {
    pub version: u32,
    pub rwResourceUseMask: u64,
    /// t0..t63 in word zero, t64..t127 in word one.
    pub resourceUseMask: [u64; 2],
    pub samplerUseMask: u64,
    pub cbUseMask: u64,
    pub code: &'a [u8],
}

impl<'a> pmDxShaderCode<'a> {
    fn decode(prefix: &[u8], code: &'a [u8]) -> Result<Self> {
        let version = u32_at(prefix, 0)?;
        if version != 3 {
            return Err(bad(&format!("unsupported pmDxShaderCode version {version}")));
        }
        // Only the inline layout is known. m_data at +52 points to +56.
        if u32_at(prefix, 52)? != 4 {
            return Err(bad("unsupported pmDxShaderCode relative offset"));
        }
        // The offset check above also proves that the entire prefix is present.
        let word = |at: usize| u64::from_le_bytes(prefix[at..at + 8].try_into().unwrap());
        Ok(Self {
            version,
            rwResourceUseMask: word(8),
            resourceUseMask: [word(16), word(24)],
            samplerUseMask: word(32),
            cbUseMask: word(40),
            code,
        })
    }

    pub fn uses_srv(&self, slot: u32) -> bool {
        slot < 128 && self.resourceUseMask[(slot / 64) as usize] & (1 << (slot % 64)) != 0
    }

    pub fn uses_uav(&self, slot: u32) -> bool {
        slot < 64 && self.rwResourceUseMask & (1 << slot) != 0
    }

    pub fn uses_sampler(&self, slot: u32) -> bool {
        slot < 64 && self.samplerUseMask & (1 << slot) != 0
    }

    pub fn uses_cb(&self, slot: u32) -> bool {
        slot < 64 && self.cbUseMask & (1 << slot) != 0
    }
}

fn bad(s: &str) -> Error {
    Error(format!("shader resource: {s}"))
}

fn u32_at(d: &[u8], at: usize) -> Result<u32> {
    d.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).ok_or_else(|| bad("truncated"))
}

#[derive(Clone, Copy)]
struct Header {
    count: usize,
    a: u32,
    table: usize,
    payload: usize,
    total: usize,
}

fn header(d: &[u8], start: usize, end: usize, tag: &[u8; 4]) -> Result<Header> {
    if start + 28 > end || end > d.len() || &d[start..start + 4] != tag {
        return Err(bad(&format!("expected {} at {start:#x}", String::from_utf8_lossy(tag))));
    }
    let w = |i: usize| u32_at(d, start + 4 * i).map(|v| v as usize);
    let h = Header { a: u32_at(d, start + 4)?, count: w(2)?, table: w(4)?, payload: w(5)?, total: w(6)? };
    if !(28 <= h.table && h.table <= h.payload && h.payload <= h.total) || start + h.total > end {
        return Err(bad("chunk bounds"));
    }
    Ok(h)
}

#[derive(Clone, Debug)]
pub struct Symbol {
    pub name: String,
    pub values: Vec<String>,
    pub multiplier: u32,
}

pub struct ShaderResource<'a> {
    data: &'a [u8],
    pub symbols: Vec<Symbol>,
    prm: usize,
    prm_header: Header,
}

impl<'a> ShaderResource<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self> {
        let top = header(data, 0, data.len(), b"SHAD")?;
        if top.total != data.len() {
            return Err(bad("unaccounted file bytes"));
        }
        let (mut p, mut strings, mut symbols, mut prm) = (top.payload, Vec::<String>::new(), Vec::new(), None);
        let mut multiplier = 1u32;
        for _ in 0..top.count {
            let tag: [u8; 4] = data.get(p..p + 4).ok_or_else(|| bad("truncated"))?.try_into().unwrap();
            let h = header(data, p, data.len(), &tag)?;
            let end = p + h.total;
            match &tag {
                b"TXT[" => {
                    let offs: Vec<usize> =
                        (0..h.count).map(|i| u32_at(data, p + h.table + 4 * i).map(|v| p + h.payload + v as usize)).collect::<Result<_>>()?;
                    for (i, &a) in offs.iter().enumerate() {
                        let b = offs.get(i + 1).copied().unwrap_or(end).min(end);
                        let s = data.get(a..b).ok_or_else(|| bad("string bounds"))?;
                        let z = s.iter().position(|&c| c == 0).ok_or_else(|| bad("unterminated string"))?;
                        strings.push(String::from_utf8_lossy(&s[..z]).into_owned());
                    }
                }
                b"SYM[" => {
                    let mut c = p + h.payload;
                    for _ in 0..h.count {
                        let s = header(data, c, end, b"SYM ")?;
                        let name = strings.get(s.a as usize).ok_or_else(|| bad("symbol name index"))?.clone();
                        let values = (0..s.count)
                            .map(|i| u32_at(data, c + s.payload + 4 * i).and_then(|v| strings.get(v as usize).cloned().ok_or_else(|| bad("symbol value index"))))
                            .collect::<Result<Vec<_>>>()?;
                        symbols.push(Symbol { name, multiplier, values: values.clone() });
                        multiplier = multiplier.checked_mul(values.len().max(1) as u32).ok_or_else(|| bad("permutation count overflow"))?;
                        c += s.total;
                    }
                }
                b"SHMD" => {
                    if prm.is_some() || h.count != 1 {
                        return Err(bad("unsupported SHMD form (one SHMD holding one PRM[ only)"));
                    }
                    let c = p + h.payload;
                    prm = Some((c, header(data, c, end, b"PRM[")?));
                }
                _ => return Err(bad(&format!("unknown chunk {}", String::from_utf8_lossy(&tag)))),
            }
            p = end;
        }
        let (prm, prm_header) = prm.ok_or_else(|| bad("no SHMD/PRM["))?;
        Ok(Self { data, symbols, prm, prm_header })
    }

    pub fn permutation_count(&self) -> usize {
        self.prm_header.count
    }

    /// Original request key from `(symbol, value)` pairs; unnamed symbols take ordinal 0.
    pub fn key(&self, request: &[(&str, &str)]) -> Result<u32> {
        key_of(&self.symbols, request)
    }

    /// Complete DXBC container of permutation `key` (original PRM[ table selection).
    pub fn dxbc(&self, key: u32) -> Result<&'a [u8]> {
        Ok(btcd(self.data, self.prm, self.prm_header, key)?.1)
    }

    /// Read versioned binding metadata and the same DXBC returned by [`Self::dxbc`].
    pub fn shader_code(&self, key: u32) -> Result<pmDxShaderCode<'a>> {
        let (prefix, code) = btcd(self.data, self.prm, self.prm_header, key)?;
        pmDxShaderCode::decode(prefix, code)
    }
}

fn key_of(symbols: &[Symbol], request: &[(&str, &str)]) -> Result<u32> {
    let mut key = 0u32;
    for (name, value) in request {
        let s = symbols.iter().find(|s| s.name == *name).ok_or_else(|| bad(&format!("no symbol {name}")))?;
        let o = s.values.iter().position(|v| v == value).ok_or_else(|| bad(&format!("{name} has no value {value}")))?;
        key += o as u32 * s.multiplier;
    }
    Ok(key)
}

fn btcd(d: &[u8], p: usize, h: Header, key: u32) -> Result<(&[u8], &[u8])> {
    if key as usize >= h.count {
        return Err(bad(&format!("permutation {key} outside 0..{}", h.count)));
    }
    let record = p + h.payload + u32_at(d, p + h.table + 4 * key as usize)? as usize;
    if record + 28 > p + h.total || &d[record..record + 4] != b"BTCD" {
        return Err(bad("BTCD record"));
    }
    let (a, b) = (record + u32_at(d, record + 0x14)? as usize, record + u32_at(d, record + 0x18)? as usize);
    if a + PREFIX > b || b > p + h.total {
        return Err(bad("BTCD payload bounds"));
    }
    let len = u32_at(d, a + 48)? as usize;
    let code = &d[a + PREFIX..b];
    if code.len() != len || code.len() < 32 || &code[..4] != b"DXBC" || u32_at(code, 24)? as usize != len {
        return Err(bad("DXBC span"));
    }
    Ok((&d[a..a + PREFIX], code))
}

/// Owned, pre-parsed `ShaderResource` backed by `Arc<[u8]>` so repeated permutation lookups
/// do not re-parse `SHAD` / `TXT[` / `SYM[` / `SHMD` / `PRM[` headers.
pub struct OwnedShaderResource {
    data: std::sync::Arc<[u8]>,
    pub symbols: Vec<Symbol>,
    prm: usize,
    prm_header: Header,
}

impl OwnedShaderResource {
    pub fn parse(data: std::sync::Arc<[u8]>) -> Result<Self> {
        let r = ShaderResource::parse(&data)?;
        Ok(Self { symbols: r.symbols, prm: r.prm, prm_header: r.prm_header, data })
    }

    pub fn key(&self, request: &[(&str, &str)]) -> Result<u32> {
        key_of(&self.symbols, request)
    }

    pub fn dxbc(&self, key: u32) -> Result<&[u8]> {
        Ok(btcd(&self.data, self.prm, self.prm_header, key)?.1)
    }

    /// Read versioned binding metadata and the same DXBC returned by [`Self::dxbc`].
    pub fn shader_code(&self, key: u32) -> Result<pmDxShaderCode<'_>> {
        let (prefix, code) = btcd(&self.data, self.prm, self.prm_header, key)?;
        pmDxShaderCode::decode(prefix, code)
    }
}

/// A resource's permutations compressed: equal DXBC containers once, in blocks that inflate independently.
#[derive(Clone)]
pub struct PackedShaderResource {
    pub symbols: Vec<Symbol>,
    /// Zlib blocks with their inflated length.
    blocks: Vec<(Box<[u8]>, usize)>,
    /// Block, offset and length of each distinct container.
    shaders: Vec<(u32, u32, u32)>,
    /// The container of each permutation; [`Self::INVALID`] = the original lookup refuses it.
    permutations: Vec<u32>,
}

impl PackedShaderResource {
    const BLOCK: usize = 256 << 10;
    const INVALID: u32 = u32::MAX;

    pub fn pack(r: &OwnedShaderResource) -> Result<Self> {
        fn close(raw: &mut Vec<u8>, blocks: &mut Vec<(Box<[u8]>, usize)>) -> Result<()> {
            use std::io::Write;
            let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(6));
            z.write_all(raw).map_err(|e| bad(&format!("pack: {e}")))?;
            blocks.push((z.finish().map_err(|e| bad(&format!("pack: {e}")))?.into_boxed_slice(), raw.len()));
            raw.clear();
            Ok(())
        }
        let (mut blocks, mut raw) = (Vec::new(), Vec::with_capacity(Self::BLOCK));
        let (mut shaders, mut permutations) = (Vec::new(), Vec::with_capacity(r.prm_header.count));
        let mut seen = std::collections::HashMap::<(&[u8], &[u8]), u32>::new();
        for key in 0..r.prm_header.count as u32 {
            if crate::stop::requested() {
                return Err(bad(crate::stop::STOPPED));
            }
            let Ok((prefix, code)) = btcd(&r.data, r.prm, r.prm_header, key) else {
                permutations.push(Self::INVALID);
                continue;
            };
            if let Some(&i) = seen.get(&(prefix, code)) {
                permutations.push(i);
                continue;
            }
            if !raw.is_empty() && raw.len() + PREFIX + code.len() > Self::BLOCK {
                close(&mut raw, &mut blocks)?;
            }
            let i = shaders.len() as u32;
            shaders.push((blocks.len() as u32, raw.len() as u32, code.len() as u32));
            raw.extend_from_slice(prefix);
            raw.extend_from_slice(code);
            seen.insert((prefix, code), i);
            permutations.push(i);
        }
        if !raw.is_empty() {
            close(&mut raw, &mut blocks)?;
        }
        Ok(Self { symbols: r.symbols.clone(), blocks, shaders, permutations })
    }

    pub fn key(&self, request: &[(&str, &str)]) -> Result<u32> {
        key_of(&self.symbols, request)
    }

    pub fn dxbc(&self, key: u32) -> Result<Vec<u8>> {
        self.read(key, |_, code| Ok(code.to_vec()))
    }

    /// Keep the binding metadata paired with its own code, including when
    /// two permutations have identical DXBC but different resource masks.
    pub fn with_shader_code<T>(&self, key: u32, read: impl FnOnce(pmDxShaderCode<'_>) -> Result<T>) -> Result<T> {
        self.read(key, |prefix, code| read(pmDxShaderCode::decode(prefix, code)?))
    }

    fn read<T>(&self, key: u32, read: impl FnOnce(&[u8], &[u8]) -> Result<T>) -> Result<T> {
        use std::io::Read;
        let shader = self.permutations.get(key as usize).ok_or_else(|| bad(&format!("permutation {key} outside 0..{}", self.permutations.len())))?;
        let &(block, at, len) = self.shaders.get(*shader as usize).ok_or_else(|| bad(&format!("permutation {key} is not a DXBC record")))?;
        let (packed, size) = &self.blocks[block as usize];
        let mut raw = Vec::with_capacity(*size);
        flate2::read::ZlibDecoder::new(&packed[..]).read_to_end(&mut raw).map_err(|e| bad(&format!("unpack: {e}")))?;
        let start = at as usize;
        let code = start + PREFIX;
        let span = raw.get(start..code + len as usize).ok_or_else(|| bad("packed DXBC span"))?;
        read(&span[..PREFIX], &span[PREFIX..])
    }

    /// Heap bytes held.
    pub fn bytes(&self) -> usize {
        self.blocks.iter().map(|(b, _)| b.len()).sum::<usize>() + self.shaders.len() * 12 + self.permutations.len() * 4
    }
}

#[cfg(test)]
mod packed_tests {
    use super::*;

    fn chunk(tag: &[u8; 4], a: u32, count: u32, table: &[u8], payload: &[u8]) -> Vec<u8> {
        let (t, p) = (28, 28 + table.len() as u32);
        let mut v = tag.to_vec();
        for w in [a, count, 0, t, p, p + payload.len() as u32] {
            v.extend(w.to_le_bytes());
        }
        v.extend(table);
        v.extend(payload);
        v
    }

    fn dxbc(fill: u8, len: usize) -> Vec<u8> {
        let mut v = b"DXBC".to_vec();
        v.resize(len, fill);
        v[24..28].copy_from_slice(&(len as u32).to_le_bytes());
        v
    }

    /// One symbol `S` with the values 0..n; `None` = a damaged record.
    fn resource(codes: &[Option<Vec<u8>>]) -> Vec<u8> {
        let words = |w: &[u32]| w.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
        let mut names = vec!["S".to_string()];
        names.extend((0..codes.len()).map(|i| i.to_string()));
        let (mut offs, mut text) = (Vec::new(), Vec::new());
        for n in &names {
            offs.push(text.len() as u32);
            text.extend(n.as_bytes());
            text.push(0);
        }
        let txt = chunk(b"TXT[", 0, names.len() as u32, &words(&offs), &text);
        let sym = chunk(b"SYM ", 0, codes.len() as u32, &[], &words(&(1..=codes.len() as u32).collect::<Vec<_>>()));
        let syms = chunk(b"SYM[", 0, 1, &[], &sym);
        let (mut at, mut records) = (Vec::new(), Vec::new());
        for c in codes {
            at.push(records.len() as u32);
            let code = c.clone().unwrap_or_else(|| dxbc(0, 64));
            records.extend(if c.is_some() { b"BTCD" } else { b"XXXX" });
            records.extend(words(&[0, 0, 0, 0, 28, 28 + (PREFIX + code.len()) as u32]));
            let mut prefix = [0u8; PREFIX];
            prefix[48..52].copy_from_slice(&(code.len() as u32).to_le_bytes());
            records.extend(prefix);
            records.extend(code);
        }
        let prm = chunk(b"PRM[", 0, codes.len() as u32, &words(&at), &records);
        chunk(b"SHAD", 0, 3, &[], &[txt, syms, chunk(b"SHMD", 0, 1, &[], &prm)].concat())
    }

    #[test]
    fn packed_binding_masks_are_per_permutation() {
        let c = Some(dxbc(1, 100));
        let mut bytes = resource(&[c.clone(), c]);
        let at: Vec<_> = bytes.windows(4).enumerate().filter_map(|(i, x)| (x == b"BTCD").then_some(i + 28)).collect();
        assert_eq!(at.len(), 2);
        for &i in &at {
            bytes[i] = 3;
            bytes[i + 52] = 4;
        }
        bytes[at[1] + 18] = 1 << 4;
        bytes[at[1] + 32] = 1;
        let raw = OwnedShaderResource::parse(bytes.into()).unwrap();
        let packed = PackedShaderResource::pack(&raw).unwrap();
        for key in 0..2 {
            let code = raw.shader_code(key).unwrap();
            packed.with_shader_code(key, |actual| {
                assert_eq!(code.code, actual.code);
                assert_eq!(actual.uses_srv(20) && actual.uses_sampler(0), key == 1);
                Ok(())
            }).unwrap();
        }
    }

    #[test]
    fn packed_lookups_equal_the_original_ones() {
        let big = PackedShaderResource::BLOCK;
        let codes = [Some(dxbc(1, 100)), Some(dxbc(2, big - 50)), Some(dxbc(1, 100)), None, Some(dxbc(3, big + 9)), Some(dxbc(4, 40))];
        let raw = OwnedShaderResource::parse(resource(&codes).into()).unwrap();
        let packed = PackedShaderResource::pack(&raw).unwrap();
        assert_eq!((packed.shaders.len(), packed.blocks.len()), (4, 4), "equal containers are kept once");
        assert_eq!(packed.key(&[("S", "4")]).unwrap(), raw.key(&[("S", "4")]).unwrap());
        for key in 0..=codes.len() as u32 {
            assert_eq!(packed.dxbc(key).ok(), raw.dxbc(key).ok().map(<[u8]>::to_vec), "permutation {key}");
        }
        assert!(packed.dxbc(3).is_err() && packed.dxbc(6).is_err());
    }
}

#[cfg(test)]
mod storage_tests {
    use super::{OwnedShaderResource, ShaderResource};

    fn fixture(prefix: [u32; 14]) -> Vec<u8> {
        fn chunk(tag: &[u8; 4], bytes: &[u8]) -> Vec<u8> {
            let payload = if tag == b"PRM[" { 32 } else { 28 };
            let mut out = tag.to_vec();
            for value in [0, 1, 0, 28, payload, payload + bytes.len() as u32] {
                out.extend(value.to_le_bytes());
            }
            out.resize(payload as usize, 0);
            out.extend_from_slice(bytes);
            out
        }
        let mut d = Vec::new();
        for word in prefix {
            d.extend(word.to_le_bytes());
        }
        let mut code = [0; 32];
        code[..4].copy_from_slice(b"DXBC");
        code[24] = 32;
        d.extend(code);
        chunk(b"SHAD", &chunk(b"SHMD", &chunk(b"PRM[", &chunk(b"BTCD", &d))))
    }

    #[test]
    fn shader_code_decodes_stage_registers_and_borrows_original_code() {
        let mut prefix = [0; 14];
        prefix[0] = 3;
        prefix[1] = u32::MAX; // alignment gap
        prefix[3] = 1 << 31;
        prefix[8] = 1 << 3;
        prefix[10] = 1 << 10;
        prefix[12] = 32;
        prefix[13] = 4;
        for slot in 0..128u32 {
            let mut row = prefix;
            row[4 + (slot / 32) as usize] = 1 << (slot % 32);
            let data = fixture(row);
            let resource = ShaderResource::parse(&data).unwrap();
            let shader = resource.shader_code(0).unwrap();
            assert_eq!(shader.version, 3);
            assert!(std::ptr::eq(shader.code, resource.dxbc(0).unwrap()));
            for index in 0..=128 {
                assert_eq!(shader.uses_srv(index), index == slot);
                assert_eq!(shader.uses_uav(index), index == 63);
                assert_eq!(shader.uses_sampler(index), index == 3);
                assert_eq!(shader.uses_cb(index), index == 10);
            }
            let owned = OwnedShaderResource::parse(data.into()).unwrap();
            let shader = owned.shader_code(0).unwrap();
            assert!(shader.uses_srv(slot));
            assert!(std::ptr::eq(shader.code, owned.dxbc(0).unwrap()));
            assert!(owned.shader_code(1).is_err());
        }
    }

    #[test]
    fn unknown_binding_layout_does_not_change_dxbc_access() {
        for (version, offset) in [(0, 0), (4, 4), (3, 0), (3, u32::MAX)] {
            let mut prefix = [0; 14];
            prefix[0] = version;
            prefix[12] = 32;
            prefix[13] = offset;
            let data = fixture(prefix);
            let r = ShaderResource::parse(&data).unwrap();
            assert!(r.shader_code(0).is_err());
            assert_eq!(r.dxbc(0).unwrap().len(), 32);
        }
        let mut prefix = [0; 14];
        prefix[0] = 3;
        prefix[12] = 33;
        prefix[13] = 4;
        let wrong_length = fixture(prefix);
        let r = ShaderResource::parse(&wrong_length).unwrap();
        assert!(r.shader_code(0).is_err());
        assert!(r.dxbc(0).is_err());
    }

    #[test]
    #[ignore = "requires installed D2R shaders"]
    fn installed_uber_normal_map_adds_only_srv_twenty() {
        crate::gamefiles::require();
        let game = crate::gamefiles::active().unwrap();
        for (family, expected) in [("billboard", 1536), ("mesh", 512)] {
            let data = game.read(&format!("data/hd/shaders/ps_popcorn_uber_{family}_p.bin")).unwrap();
            let ps = ShaderResource::parse(&data).unwrap();
            let step = ps.key(&[("POPCORN_LIGHTING", "1")]).unwrap();
            assert_eq!(ps.key(&[("POPCORN_LIGHTING", "2")]).unwrap(), 2 * step);
            let mut checked = 0;
            for key in (0..ps.permutation_count() as u32).filter(|k| k / step % 3 == 1) {
                let lit = ps.shader_code(key).unwrap();
                let normal = ps.shader_code(key + step).unwrap();
                assert!(!lit.uses_srv(20));
                assert!(normal.uses_srv(20) && normal.uses_sampler(0));
                let mut expected_resources = lit.resourceUseMask;
                expected_resources[0] |= 1 << 20;
                assert_eq!(normal.resourceUseMask, expected_resources);
                assert_eq!(normal.rwResourceUseMask, lit.rwResourceUseMask);
                assert_eq!(normal.cbUseMask, lit.cbUseMask);
                assert_eq!(normal.samplerUseMask, lit.samplerUseMask);
                checked += 1;
            }
            assert_eq!(checked, expected);
        }
    }

    /// CPU test against the installed storage (needs D2R_GAME_FILES + CascLib): the DXBC
    /// containers the renderer used to read from captured files are the original PRM[
    /// selections of the installed resources.
    #[test]
    #[ignore]
    fn captured_dxbc_are_original_permutations() {
        use sha2::{Digest, Sha256};
        crate::gamefiles::require();
        let rows: &[(&str, u32, &str)] = &[
            ("data/hd/shaders/vs_terrain.bin", 0, "2c12f546abbf316623b09f3d102e5f341cf910ec0e74abd2852b6473f5fd8cfc"),
            ("data/hd/shaders/hs_terrain_h.bin", 0, "eb5e004bdad33b588e7af8676bd92b42a258c8ae60617fa3672b6c1424a95197"),
            ("data/hd/shaders/ds_terrain_d.bin", 0, "f2d609f0b8fb85018cdb8426a90ce9070d142db79b44c1a82937976eebc2f8c0"),
            ("data/hd/shaders/ps_terrain.bin", 0, "6bf62d4eb835f430734fef9ef1474e4a25ea667ca8d149932e8ee8cb5dbbee37"),
            ("data/hd/shaders/vs_models_v.bin", 0, "86f4e86f236d3c5ae512733c3d54e319f08e6c8c299057eebbb3b6708e262340"),
            ("data/hd/shaders/ps_models_p.bin", 0, "7a396f77cfddbd13aec8f29a33bc1a3262a557fca37dcb8ada0fa97458b5fd1d"),
            ("data/hd/shaders/vs_models_v.bin", 1, "73fc27a632d87206f46ad99562fd0bb8b93e337f18c91c0e67592673439cce5f"),
            ("data/hd/shaders/ps_foliage_p.bin", 1, "a3e7889bda18585cbc5ddb1f9fa7aecc21e63347816c27ddd19bff51ab49fdcf"),
            ("data/hd/shaders/vs_grass_visibility_v.bin", 0, "b39b1faa0603830f5f4f76315a63edba35c6f57829be9c321caff66bc245c1fa"),
            ("data/hd/shaders/ps_grass_visibility_p.bin", 0, "e76a442eff51bd6cf6b7d5cdba93f31f4c9f82a7a7eda250491785daf3dcfd99"),
            ("data/hd/shaders/ps_grass_lighting_p.bin", 0, "332a05da3da2717fcca68ae5dacde3beeee3e7412d39a21bf0e6727188495ae3"),
            ("data/hd/shaders/vs_transparent_resolve.bin", 0, "a23789185ad92ecd1f4fda84538b3e114498e0d3d68da36dcff0c3a81ca9a177"),
            ("data/hd/shaders/ps_transparent_resolve.bin", 0, "37c94a4e28eae010f720e258267f9035b8b9fcfe83c3ffa5486eadddfac4364c"),
            ("data/hd/shaders/ps_models_shadows_p.bin", 0, "be1975491388c4ac9fe72b9c93e3c6f76e4703548c10b05bfcf4001da392c544"),
            ("data/hd/shaders/ps_models_shadows_p.bin", 1, "5478df4aa1ef19c230c64ecf8ff18bad98d7b31747ece99725ed34f1d8353725"),
            ("data/hd/shaders/ps_models_shadows_p.bin", 2, "de2070f8c2e7c2e03cfe1eeb768c47638d0c536d095bb4914d8166e75374737d"),
            ("data/hd/shaders/ps_models_shadows_p.bin", 3, "2946e2136437173303c2176aa385269b1d8698cf0255dc59addddb3f984cfaa8"),
            ("data/hd/shaders/vs_models_shadows_v.bin", 0, "96445be965831da8ff4e6970bfb36d5568ac93d3060a9aa70055a9abdfdcef69"),
            ("data/hd/shaders/vs_models_shadows_v.bin", 1, "d4d1cfb7abd86d83129702234308c728b9bc59850247e44273a236ff9c354adb"),
            ("data/hd/shaders/vs_models_shadows_v.bin", 2, "d2434a022245d8fbe232382adcb76cad55cdcc4453770e19d1e813be3490f131"),
            ("data/hd/shaders/vs_models_shadows_v.bin", 3, "84414e6ecd4c8db6b42b1df0ad402f77272899fb69303f0c16299924ac77fa7e"),
            ("data/hd/shaders/vs_models_shadows_v.bin", 4, "6301c1740ffeb9d8b0a8069262d5d1d84402d08d455e09e3919dfe5086622e1d"),
            ("data/hd/shaders/vs_models_shadows_v.bin", 5, "6301c1740ffeb9d8b0a8069262d5d1d84402d08d455e09e3919dfe5086622e1d"),
            ("data/hd/shaders/vs_models_shadows_v.bin", 6, "443d3ac606bb6a616de1c8cb28a63ba38f32c030f4bf20ba5298f00bf96ca921"),
            ("data/hd/shaders/vs_models_shadows_v.bin", 7, "443d3ac606bb6a616de1c8cb28a63ba38f32c030f4bf20ba5298f00bf96ca921"),
        ];
        for &(rel, key, sha) in rows {
            let code = crate::gamefiles::shader_permutation(rel, key).unwrap();
            let got: String = Sha256::digest(&code).iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!(got, sha, "{rel} key {key}");
        }
        // Original request keys of the foliage pair (selection936 evidence).
        let g = crate::gamefiles::active().unwrap();
        let vs = g.read("data/hd/shaders/vs_models_v.bin").unwrap();
        let vs = super::ShaderResource::parse(&vs).unwrap();
        assert_eq!(vs.key(&[("COLORS", "1"), ("SKINNING_MODE", "0")]).unwrap(), 1);
        let ps = g.read("data/hd/shaders/ps_foliage_p.bin").unwrap();
        let ps = super::ShaderResource::parse(&ps).unwrap();
        assert_eq!(ps.key(&[("ALPHA_BLEND", "1"), ("ALPHA_THRESHOLD", "0")]).unwrap(), 1);
    }
}
