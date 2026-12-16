//! Minimal reader for original D2 `.ds1` room files (versions 8..=18).
//!
//! Mirrors the layer walk of `artifacts/blood-moor-map-worker/inventory_ds1.py`, which
//! produced the tables compiled into PieceGenerator.cpp: header, tile-file names, wall
//! layers (each a wall + orientation pair), floor layers, one shadow layer, an optional
//! substitution tag layer, then preset objects. Bytes after the objects are kept as the
//! trailing block that carries the substitution groups.

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LayerKind {
    /// Wall layer stream; even `index` = wall, odd `index` = orientation (tile type).
    Wall,
    Floor,
    Shadow,
    Tag,
}

#[derive(Clone, Debug)]
pub(crate) struct Layer {
    pub kind: LayerKind,
    pub index: usize,
    pub values: Vec<u32>,
}

#[derive(Clone, Debug)]
pub(crate) struct Object {
    pub kind: u32,
    pub id: u32,
    pub x: u32,
    pub y: u32,
}

#[derive(Clone, Debug)]
pub(crate) struct Ds1 {
    pub version: u32,
    pub width: i32,
    pub height: i32,
    /// Substitution type (`tag` in inventory_ds1.py; becomes `nSubstMethod`).
    pub tag: u32,
    pub layers: Vec<Layer>,
    pub objects: Vec<Object>,
    /// Offset of the first byte after the object list.
    pub trailing_offset: usize,
}

struct Cursor<'a> {
    b: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn u32(&mut self) -> Result<u32, String> {
        let s = self
            .b
            .get(self.at..self.at + 4)
            .ok_or_else(|| format!("ds1 truncated at {}", self.at))?;
        self.at += 4;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
}

impl Cursor<'_> {
    /// `count` NUL-terminated tile file names, skipping the workspace markers a DS1 editor appends.
    fn tile_files(&mut self, count: u32) -> Result<Vec<String>, String> {
        let mut out = Vec::new();
        for _ in 0..count {
            let rel = self.b[self.at..]
                .iter()
                .position(|&x| x == 0)
                .ok_or("ds1 tile file name unterminated")?;
            let name = String::from_utf8_lossy(&self.b[self.at..self.at + rel]).into_owned();
            self.at += rel + 1;
            if !is_editor_marker(&name) {
                out.push(name);
            }
        }
        Ok(out)
    }
}

/// DS1 editor metadata (`DS1EDIT_WRKSPC_*`, `DS1EDIT_VERSION`, `DS1EDIT_SAVE_COUNT`, `=value`) stored as tile file entries; the game ignores them.
fn is_editor_marker(name: &str) -> bool {
    name.as_bytes().get(..8).is_some_and(|head| head.eq_ignore_ascii_case(b"DS1EDIT_"))
}

/// Tile file names of a DS1 header (version 3 and later), without editor workspace markers.
pub(crate) fn tile_files(b: &[u8]) -> Result<Vec<String>, String> {
    let mut c = Cursor { b, at: 0 };
    let v = c.u32()?;
    c.at += 8;
    if v >= 8 {
        c.u32()?;
    }
    if v >= 10 {
        c.u32()?;
    }
    let count = if v >= 3 { c.u32()? } else { 0 };
    c.tile_files(count)
}

pub(crate) fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

impl Ds1 {
    pub fn parse(b: &[u8]) -> Result<Self, String> {
        let mut c = Cursor { b, at: 0 };
        let v = c.u32()?;
        if !(8..=18).contains(&v) {
            return Err(format!("unsupported ds1 version {v}"));
        }
        let w = c.u32()? as i32 + 1;
        let h = c.u32()? as i32 + 1;
        if v >= 8 {
            c.u32()?; // act
        }
        let tag = if v >= 10 { c.u32()? } else { 0 };
        let files = c.u32()?;
        c.tile_files(files)?;
        if (9..14).contains(&v) {
            c.at += 8;
        }
        let nw = c.u32()? as usize;
        let nf = if v >= 16 { c.u32()? as usize } else { 1 };
        let cells = (w * h) as usize;
        let mut layers = Vec::new();
        let tag_layers = usize::from(tag == 1 || tag == 2);
        for (kind, count) in [
            (LayerKind::Wall, nw * 2),
            (LayerKind::Floor, nf),
            (LayerKind::Shadow, 1),
            (LayerKind::Tag, tag_layers),
        ] {
            for index in 0..count {
                let mut values = Vec::with_capacity(cells);
                for _ in 0..cells {
                    values.push(c.u32()?);
                }
                layers.push(Layer { kind: kind.clone(), index, values });
            }
        }
        let count = c.u32()?;
        let mut objects = Vec::new();
        for _ in 0..count {
            let a = [c.u32()?, c.u32()?, c.u32()?, c.u32()?, c.u32()?];
            objects.push(Object { kind: a[0], id: a[1], x: a[2], y: a[3] });
        }
        Ok(Self {
            version: v,
            width: w,
            height: h,
            tag,
            layers,
            objects,
            trailing_offset: c.at,
        })
    }

    pub fn layer(&self, kind: LayerKind, index: usize) -> Option<&Layer> {
        self.layers.iter().find(|l| l.kind == kind && l.index == index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(files: &[&str]) -> Vec<u8> {
        let mut b = Vec::new();
        for w in [18u32, 3, 3, 1, 0, files.len() as u32] {
            b.extend_from_slice(&w.to_le_bytes());
        }
        for f in files {
            b.extend_from_slice(f.as_bytes());
            b.push(0);
        }
        b
    }

    #[test]
    fn tile_files_skip_editor_markers_in_any_case() {
        let b = header(&[
            "DS1EDIT_WRKSPC_TILE_X=8",
            "data\\global\\tiles\\a.tg1",
            "ds1edit_wrkspc_tile_y=9",
            "Ds1Edit_Version=Build YYYY/MM/DD 2006/03/05, Allegro 4.2.1",
            "DS1EDIT_SAVE_COUNT=12",
            "data\\global\\tiles\\b.tg1",
        ]);
        assert_eq!(tile_files(&b).unwrap(), ["data\\global\\tiles\\a.tg1", "data\\global\\tiles\\b.tg1"]);
    }

    #[test]
    fn tile_files_keep_names_that_only_resemble_a_marker() {
        let b = header(&["DS1EDIT.tg1", "DS1EDIT", "x/DS1EDIT_WRKSPC"]);
        assert_eq!(tile_files(&b).unwrap().len(), 3);
    }

    #[test]
    fn tile_files_report_an_unterminated_name() {
        let mut b = header(&["a.tg1"]);
        b.pop();
        assert!(tile_files(&b).is_err());
    }
}
