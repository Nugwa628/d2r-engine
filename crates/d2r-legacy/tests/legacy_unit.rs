//! Pure-CPU unit tests for `d2r-legacy` decoders, compositor, cache, and blit math.

use d2r_legacy::blit::{compute_present_uv, LegacyAspectMode, LegacyEmulation};
use d2r_legacy::cache::LegacyAssetCache;
use d2r_legacy::cof::{Cof, Component, CompositeActor};
use d2r_legacy::dc6::Dc6;
use d2r_legacy::dcc::Dcc;
use d2r_legacy::dt1::{Dt1, Dt1BlockEncoding, Dt1Library, Dt1Tile};
use d2r_legacy::palette::{gamma_contrast_lut, PalShift, Palette, Pl2, PAL_DAT_BYTES, PL2_BYTES};
use d2r_legacy::renderer::{
    iso_project, iso_unproject, LegacyActor, LegacyActorSprite, LegacyBlendMode, LegacyLight,
    LegacyLightingQuality, LegacyMissile, LegacyMissileSprite, LegacyRenderConfig, LegacyRenderer,
    LegacyResolution, LegacyScene, PlacedDt1Tile,
};
use d2r_legacy::anim_data::{
    cof_name_hash, AnimDataTable, ANIM_DATA_BUCKETS, ANIM_DATA_RECORD_BYTES,
};
use d2r_options::display::LegacyVideoOptions;
use std::sync::Arc;

struct BitWriter {
    bytes: Vec<u8>,
    bit_pos: usize,
}

impl BitWriter {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            bit_pos: 0,
        }
    }

    fn write_bits(&mut self, value: u32, count: u8) {
        for i in 0..count {
            let bit = ((value >> i) & 1) as u8;
            let byte_idx = self.bit_pos >> 3;
            let bit_in_byte = self.bit_pos & 7;
            if byte_idx >= self.bytes.len() {
                self.bytes.push(0);
            }
            self.bytes[byte_idx] |= bit << bit_in_byte;
            self.bit_pos += 1;
        }
    }

    fn write_signed(&mut self, value: i32, count: u8) {
        self.write_bits(value as u32, count);
    }

    fn bit_len(&self) -> usize {
        self.bit_pos
    }

    fn append_writer(&mut self, other: &BitWriter) {
        for i in 0..other.bit_pos {
            let b = (other.bytes[i >> 3] >> (i & 7)) & 1;
            self.write_bits(u32::from(b), 1);
        }
    }
}

fn build_test_palette() -> Palette {
    let mut colors = [[0u8; 3]; 256];
    for (i, rgb) in colors.iter_mut().enumerate() {
        let v = i as u8;
        *rgb = [v, v.wrapping_mul(3) / 2, (255u8.saturating_sub(v)) / 2];
    }
    colors[0] = [0, 0, 0];
    colors[1] = [40, 40, 40];
    colors[2] = [100, 100, 100];
    colors[3] = [180, 180, 180];
    colors[4] = [240, 240, 240];
    colors[10] = [200, 40, 40];
    colors[20] = [40, 200, 40];
    colors[30] = [40, 80, 220];
    colors[40] = [240, 200, 60];
    Palette { colors }
}

fn serialize_synthetic_pl2(pl2: &Pl2) -> Vec<u8> {
    let mut buf = Vec::with_capacity(PL2_BYTES);
    for [r, g, b] in pl2.base_palette.colors {
        buf.extend_from_slice(&[r, g, b, 0]);
    }
    for row in &pl2.light_level_variations {
        buf.extend_from_slice(row);
    }
    for row in &pl2.inv_color_variations {
        buf.extend_from_slice(row);
    }
    buf.extend_from_slice(&pl2.selected_unit_shift);
    for tbl in pl2.alpha_blend.iter() {
        buf.extend_from_slice(tbl);
    }
    buf.extend_from_slice(pl2.additive_blend.as_slice());
    buf.extend_from_slice(pl2.multiplicative_blend.as_slice());
    for row in pl2.hue_variations.iter() {
        buf.extend_from_slice(row);
    }
    buf.extend_from_slice(&pl2.red_tones);
    buf.extend_from_slice(&pl2.green_tones);
    buf.extend_from_slice(&pl2.blue_tones);
    for row in &pl2.extra_color_variations {
        buf.extend_from_slice(row);
    }
    buf.extend_from_slice(pl2.max_component_blend.as_slice());
    buf.extend_from_slice(&pl2.darkened_color_shift);
    for rgb in &pl2.text_colors {
        buf.extend_from_slice(rgb);
    }
    for row in &pl2.text_color_shifts {
        buf.extend_from_slice(row);
    }
    assert_eq!(buf.len(), PL2_BYTES);
    buf
}

fn build_synthetic_dt1() -> Vec<u8> {
    // 3 tiles:
    // Tile 0: orientation=0, main=1, sub=2, rarity=1, 1 isometric diamond block (color 20)
    // Tile 1: orientation=0, main=1, sub=2, rarity=3, 1 isometric diamond block (color 30)
    // Tile 2: orientation=1, main=5, sub=0, rarity=1, 1 RLE 32x32 block (color 10)
    let tile_count = 3usize;
    let body_offset = 276usize;
    let mut buf = vec![0u8; body_offset + tile_count * 96];

    buf[0..4].copy_from_slice(&7i32.to_le_bytes());
    buf[4..8].copy_from_slice(&6i32.to_le_bytes());
    buf[268..272].copy_from_slice(&(tile_count as i32).to_le_bytes());
    buf[272..276].copy_from_slice(&(body_offset as i32).to_le_bytes());

    let iso_block_a = vec![20u8; 256];
    let iso_block_b = vec![30u8; 256];
    // RLE block: skip 2 rows, on row 2 skip 4 draw 6 pixels of color 10, then newline.
    let mut rle_block = Vec::new();
    rle_block.extend_from_slice(&[0, 0, 0, 0]); // rows 0, 1 empty
    rle_block.extend_from_slice(&[4, 6, 10, 10, 10, 10, 10, 10]); // row 2: x=4..10 color 10
    rle_block.extend_from_slice(&[0, 0]);

    let specs: [(i32, i32, i32, i32, i16, i16, u16, &[u8]); 3] = [
        (0, 1, 2, 1, 64, 0, 1, &iso_block_a),
        (0, 1, 2, 3, 64, 0, 1, &iso_block_b),
        (1, 5, 0, 1, 0, -32, 0x1001, &rle_block),
    ];

    for (idx, &(ori, main_i, sub_i, rarity, bx, by, fmt, data)) in specs.iter().enumerate() {
        let block_ptr = buf.len();
        let off = body_offset + idx * 96;
        buf[off..off + 4].copy_from_slice(&3i32.to_le_bytes()); // direction
        buf[off + 4..off + 6].copy_from_slice(&0u16.to_le_bytes()); // roof_height
        buf[off + 6] = 7; // sound
        buf[off + 7] = 0; // animated
        buf[off + 8..off + 12].copy_from_slice(&(-128i32).to_le_bytes());
        buf[off + 12..off + 16].copy_from_slice(&160i32.to_le_bytes());
        buf[off + 20..off + 24].copy_from_slice(&ori.to_le_bytes());
        buf[off + 24..off + 28].copy_from_slice(&main_i.to_le_bytes());
        buf[off + 28..off + 32].copy_from_slice(&sub_i.to_le_bytes());
        buf[off + 32..off + 36].copy_from_slice(&rarity.to_le_bytes());
        buf[off + 40] = 0x05; // subtile flag 0
        buf[off + 64] = 0xAA; // subtile flag 24
        buf[off + 72..off + 76].copy_from_slice(&(block_ptr as i32).to_le_bytes());
        buf[off + 76..off + 80].copy_from_slice(&((20 + data.len()) as i32).to_le_bytes());
        buf[off + 80..off + 84].copy_from_slice(&1i32.to_le_bytes()); // 1 block

        // 20-byte block header
        let mut blk_hdr = [0u8; 20];
        blk_hdr[0..2].copy_from_slice(&bx.to_le_bytes());
        blk_hdr[2..4].copy_from_slice(&by.to_le_bytes());
        blk_hdr[6] = 2; // grid_x
        blk_hdr[7] = 1; // grid_y
        blk_hdr[8..10].copy_from_slice(&fmt.to_le_bytes());
        blk_hdr[10..14].copy_from_slice(&(data.len() as i32).to_le_bytes());
        blk_hdr[16..20].copy_from_slice(&20i32.to_le_bytes()); // file_offset relative to block_ptr
        buf.extend_from_slice(&blk_hdr);
        buf.extend_from_slice(data);
    }

    buf
}

fn build_synthetic_dc6(flip: bool) -> Vec<u8> {
    // 1 direction, 1 frame, 4x3 sprite:
    // Top row (y=0):    [0, 10, 10, 0]
    // Middle row (y=1): [20, 0,  0, 30]
    // Bottom row (y=2): [40, 40, 40, 40]
    let rows_top_down: [&[u8]; 3] = [
        &[0x81, 2, 10, 10, 0x80],
        &[1, 20, 0x82, 1, 30, 0x80],
        &[4, 40, 40, 40, 40, 0x80],
    ];
    let mut rle = Vec::new();
    if flip {
        for r in &rows_top_down {
            rle.extend_from_slice(r);
        }
    } else {
        for r in rows_top_down.iter().rev() {
            rle.extend_from_slice(r);
        }
    }

    let mut buf = Vec::new();
    buf.extend_from_slice(&6i32.to_le_bytes()); // version
    buf.extend_from_slice(&1u32.to_le_bytes()); // flags
    buf.extend_from_slice(&0u32.to_le_bytes()); // encoding
    buf.extend_from_slice(&[0xEE; 4]); // termination
    buf.extend_from_slice(&1u32.to_le_bytes()); // directions
    buf.extend_from_slice(&1u32.to_le_bytes()); // frames_per_direction
    let frame_ptr = 28u32;
    buf.extend_from_slice(&frame_ptr.to_le_bytes());
    // Frame header (32 bytes)
    buf.extend_from_slice(&(u32::from(flip)).to_le_bytes());
    buf.extend_from_slice(&4u32.to_le_bytes()); // width
    buf.extend_from_slice(&3u32.to_le_bytes()); // height
    buf.extend_from_slice(&(-2i32).to_le_bytes()); // offset_x
    buf.extend_from_slice(&5i32.to_le_bytes()); // offset_y
    buf.extend_from_slice(&0u32.to_le_bytes()); // alloc
    buf.extend_from_slice(&0u32.to_le_bytes()); // next
    buf.extend_from_slice(&(rle.len() as u32).to_le_bytes());
    buf.extend_from_slice(&rle);
    buf.extend_from_slice(&[0xEE, 0xEE, 0xEE]);
    buf
}

fn build_synthetic_dcc_two_frames() -> Vec<u8> {
    // 1 direction, 2 frames, each 8x4 (two 4x4 cells: left cell and right cell).
    // Palette values key: indices {0, 10, 20, 30} -> pixel_values = [0, 10, 20, 30].
    // Frame 0:
    //   Left 4x4 cell: 2 colors (10 and 0) -> stack=[1] (pv[1]=10), val=[10, 0, 0, 0], 1 bit/pixel:
    //     checkerboard of 10 (code 0) and 0 (code 1).
    //   Right 4x4 cell: 3 colors (30, 20, 10) -> raw encoding (et=1): raw=[1, 2, 3, 3(stop? no: raw=[1,2,3,0?])]:
    //     use displacement encoding (et=0): disp=1 (1), disp=1 (2), disp=1 (3), disp=0 (stop) -> stack=[1,2,3],
    //     val=[30, 20, 10, 0], 2 bits/pixel cycling 0,1,2,3!
    // Frame 1:
    //   Left 4x4 cell: equal_cell = 1 (reuses Frame 0's exact checkerboard!)
    //   Right 4x4 cell: equal_cell = 0, pixel_mask = 0b0001 (replace val[0] only via raw encoding with pv[2]=20 -> val=[20,20,10,0] -> 0 bits -> solid 20!)
    let mut eq = BitWriter::new();
    let mut pm = BitWriter::new();
    let mut et = BitWriter::new();
    let mut rp = BitWriter::new();
    let mut pcd = BitWriter::new();

    // --- Stage 1 ---
    // Frame 0, cell 0 (new -> pmask=0xF, nb_pix=4): et=0 (displacement)
    et.write_bits(0, 1);
    pcd.write_bits(1, 4); // pix = 1 (pv[1]=10)
    pcd.write_bits(0, 4); // stop -> decoded=[1] -> val=[10, 0, 0, 0]

    // Frame 0, cell 1 (new -> pmask=0xF, nb_pix=4): et=0 (displacement)
    et.write_bits(0, 1);
    pcd.write_bits(1, 4); // pix = 1
    pcd.write_bits(1, 4); // pix = 2
    pcd.write_bits(1, 4); // pix = 3
    pcd.write_bits(0, 4); // stop -> decoded=[1,2,3] -> val=[30, 20, 10, 0]

    // Frame 1, cell 0: equal_cell = 1
    eq.write_bits(1, 1);

    // Frame 1, cell 1: equal_cell = 0, pmask = 0b0001 (1 pixel replaced), et = 1 (raw), raw = 2 (pv[2]=20)
    // Resulting val = [20, 20, 10, 0] -> v[0] == v[1] -> 0 bits per pixel -> solid 20!
    eq.write_bits(0, 1);
    pm.write_bits(0b0001, 4);
    et.write_bits(1, 1);
    rp.write_bits(2, 8);

    // --- Stage 2 ---
    // Frame 0, cell 0: val=[10, 0, 0, 0] (1 bit/px, 16 pixels)
    for y in 0..4 {
        for x in 0..4 {
            let code = ((x + y) & 1) as u32;
            pcd.write_bits(code, 1);
        }
    }
    // Frame 0, cell 1: val=[30, 20, 10, 0] (2 bits/px, 16 pixels)
    for i in 0..16u32 {
        pcd.write_bits(i & 3, 2);
    }
    // Frame 1, cell 1: val=[20, 20, 10, 0] -> 0 bits!

    // Build direction bitstream
    let mut dir = BitWriter::new();
    dir.write_bits(0, 32); // outsize_coded
    dir.write_bits(3, 2); // compression_flag = 3 (raw + equal cells)
    // Width selectors: var0=0(0), width=4(3), height=4(3), xoff=4(3), yoff=4(3), opt=0(0), coded=0(0)
    dir.write_bits(0, 4);
    dir.write_bits(3, 4);
    dir.write_bits(3, 4);
    dir.write_bits(3, 4);
    dir.write_bits(3, 4);
    dir.write_bits(0, 4);
    dir.write_bits(0, 4);

    // 2 frame headers: w=8, h=4, xoff=-4, yoff=3 (ymin=0, ymax=3), bottom_up=0
    for _ in 0..2 {
        dir.write_bits(8, 4); // width
        dir.write_bits(4, 4); // height
        dir.write_signed(-4, 4); // x_offset
        dir.write_signed(3, 4); // y_offset
        dir.write_bits(0, 1); // bottom_up = false
    }

    dir.write_bits(eq.bit_len() as u32, 20);
    dir.write_bits(pm.bit_len() as u32, 20);
    dir.write_bits(et.bit_len() as u32, 20);
    dir.write_bits(rp.bit_len() as u32, 20);

    // 256-bit pixel_values bitmap: {0, 10, 20, 30}
    for i in 0..256 {
        let bit = u32::from(matches!(i, 0 | 10 | 20 | 30));
        dir.write_bits(bit, 1);
    }
    dir.append_writer(&eq);
    dir.append_writer(&pm);
    dir.append_writer(&et);
    dir.append_writer(&rp);
    dir.append_writer(&pcd);

    let mut file = Vec::new();
    file.push(0x74); // signature
    file.push(6); // version
    file.push(1); // 1 direction
    file.extend_from_slice(&2u32.to_le_bytes()); // 2 frames
    file.extend_from_slice(&1u32.to_le_bytes()); // tag
    file.extend_from_slice(&0u32.to_le_bytes()); // final_dc6_size
    let dir_off = (15 + 4) as u32;
    file.extend_from_slice(&dir_off.to_le_bytes());
    file.extend_from_slice(&dir.bytes);
    file
}

fn build_synthetic_cof() -> Vec<u8> {
    // 3 layers (TR=1, HD=0, RH=5), 2 frames, 1 direction, speed=256 (25 fps).
    // Frame 0 priority: [TR(1), HD(0), RH(5)]
    // Frame 1 priority: [RH(5), TR(1), HD(0)]
    let mut buf = vec![0u8; 28];
    buf[0] = 3; // layers
    buf[1] = 2; // fpd
    buf[2] = 1; // dirs
    buf[8..12].copy_from_slice(&(-16i32).to_le_bytes());
    buf[12..16].copy_from_slice(&16i32.to_le_bytes());
    buf[16..20].copy_from_slice(&(-32i32).to_le_bytes());
    buf[20..24].copy_from_slice(&4i32.to_le_bytes());
    buf[24..28].copy_from_slice(&256i32.to_le_bytes());

    // Layer 0: TR (1), shadow=1, selectable=1, translucent=0, effect=0, "hth\0"
    buf.extend_from_slice(&[1, 1, 1, 0, 0, b'h', b't', b'h', 0]);
    // Layer 1: HD (0), shadow=1, selectable=1, translucent=0, effect=0, "hth\0"
    buf.extend_from_slice(&[0, 1, 1, 0, 0, b'h', b't', b'h', 0]);
    // Layer 2: RH (5), shadow=0, selectable=0, translucent=1, effect=3 (Additive), "stf\0"
    buf.extend_from_slice(&[5, 0, 0, 1, 3, b's', b't', b'f', 0]);

    // Frame triggers (2 bytes)
    buf.extend_from_slice(&[0, 1]);
    // Priority table (1 * 2 * 3 = 6 bytes)
    buf.extend_from_slice(&[1, 0, 5, 5, 1, 0]);
    buf
}

#[test]
fn palette_dat_bgr_and_pl2_roundtrip() {
    let pal = build_test_palette();
    let mut dat = vec![0u8; PAL_DAT_BYTES];
    for (i, [r, g, b]) in pal.colors.iter().enumerate() {
        dat[i * 3] = *b;
        dat[i * 3 + 1] = *g;
        dat[i * 3 + 2] = *r;
    }
    let decoded = Palette::parse_dat(&dat).expect("parse pal.dat");
    assert_eq!(decoded, pal);
    assert_eq!(decoded.rgba_transparent_zero(0), [0, 0, 0, 0]);
    assert_eq!(decoded.rgba_opaque(10), [200, 40, 40, 255]);

    let synth_pl2 = Pl2::synthetic_from_palette(pal.clone());
    let raw_pl2 = serialize_synthetic_pl2(&synth_pl2);
    let parsed_pl2 = Pl2::parse(&raw_pl2).expect("parse pal.pl2");
    assert_eq!(parsed_pl2.base_palette, pal);
    assert_eq!(parsed_pl2.apply_light(10, 31), 10);
    assert_eq!(parsed_pl2.apply_light(10, 0), 0);
    assert_ne!(parsed_pl2.darken(4), 4);
    assert_ne!(parsed_pl2.blend_additive(10, 20), 0);

    let mut shift_bytes = vec![0u8; 512];
    for i in 0..256 {
        shift_bytes[i] = i as u8;
        shift_bytes[256 + i] = (255 - i) as u8;
    }
    let ps = PalShift::parse(&shift_bytes).expect("parse palshift");
    assert_eq!(ps.tables.len(), 2);
    assert_eq!(ps.remap(1, 10), 245);
    assert_eq!(ps.remap(1, 0), 0);

    // Gamma/contrast LUT honors option bounds and preserves endpoints.
    let lut_default = gamma_contrast_lut(155, 100);
    let lut_clamped_low = gamma_contrast_lut(-999, -50);
    let lut_min = gamma_contrast_lut(55, 0);
    assert_eq!(lut_clamped_low, lut_min);
    assert_eq!(lut_default[0], 0);
    assert_eq!(lut_default[255], 255);
}

#[test]
fn dt1_isometric_and_rle_decode_and_rarity_selection() {
    let raw = build_synthetic_dt1();
    let dt1 = Arc::new(Dt1::parse(&raw).expect("parse synthetic DT1"));
    assert_eq!(dt1.version, (7, 6));
    assert_eq!(dt1.tiles.len(), 3);

    let floor = &dt1.tiles[0];
    assert_eq!(floor.orientation, 0);
    assert_eq!(floor.blocks[0].encoding, Dt1BlockEncoding::Isometric);
    assert_eq!(floor.subtile_flags[0], 0x05);
    assert_eq!(floor.subtile_flags[24], 0xAA);
    // Isometric diamond center pixel (x=16, y=7) is opaque color 20; top-left corner (0, 0) is outside diamond.
    let pw = floor.pixel_width as usize;
    assert_eq!(floor.pixels[7 * pw + 16], 20);
    assert_eq!(floor.opaque_mask[7 * pw + 16], 1);
    assert_eq!(floor.opaque_mask[0], 0);

    let wall = &dt1.tiles[2];
    assert_eq!(wall.orientation, 1);
    assert_eq!(wall.blocks[0].encoding, Dt1BlockEncoding::Rle);
    let wpw = wall.pixel_width as usize;
    assert_eq!(wall.pixels[2 * wpw + 4], 10);
    assert_eq!(wall.pixels[2 * wpw + 9], 10);
    assert_eq!(wall.pixels[2 * wpw + 3], 0);
    assert_eq!(wall.screen_origin(100, 200), (20, 248));

    let mut lib = Dt1Library::new();
    lib.add_dt1(dt1);
    assert_eq!(lib.variants(0, 1, 2).len(), 2);
    // Deterministic selection: same coords -> same tile; across many tiles both variants appear with rarity bias.
    let first = lib.select(0, 1, 2, 42, 7, 9).unwrap().rarity;
    assert_eq!(first, lib.select(0, 1, 2, 42, 7, 9).unwrap().rarity);
    let mut count_r3 = 0usize;
    for y in 0..20 {
        for x in 0..20 {
            if lib.select(0, 1, 2, 42, x, y).unwrap().rarity == 3 {
                count_r3 += 1;
            }
        }
    }
    assert!(count_r3 > 250 && count_r3 < 350, "expected ~75% rarity-3 picks, got {count_r3}/400");
}

#[test]
fn dc6_bottom_up_and_top_down_rle_decode() {
    for flip in [false, true] {
        let raw = build_synthetic_dc6(flip);
        let dc6 = Dc6::parse(&raw).expect("parse synthetic DC6");
        assert_eq!(dc6.version, 6);
        assert_eq!(dc6.directions, 1);
        assert_eq!(dc6.frames_per_direction, 1);
        let f = dc6.frame(0, 0).unwrap();
        assert_eq!((f.width, f.height), (4, 3));
        assert_eq!(
            f.pixels,
            vec![
                0, 10, 10, 0, // row 0
                20, 0, 0, 30, // row 1
                40, 40, 40, 40, // row 2
            ]
        );
        if flip {
            assert_eq!(f.draw_origin(), (-2, 5));
        } else {
            assert_eq!(f.draw_origin(), (-2, 2));
        }
    }
}

#[test]
fn dcc_bitstream_decode_multi_frame_and_equal_cells() {
    let raw = build_synthetic_dcc_two_frames();
    let dcc = Dcc::parse(&raw).expect("parse synthetic DCC");
    assert_eq!(dcc.direction_count(), 1);
    assert_eq!(dcc.frames_per_direction, 2);

    let f0 = dcc.frame(0, 0).unwrap();
    let f1 = dcc.frame(0, 1).unwrap();
    assert_eq!((f0.width, f0.height, f0.offset_x, f0.offset_y), (8, 4, -4, 0));
    assert_eq!((f1.width, f1.height, f1.offset_x, f1.offset_y), (8, 4, -4, 0));

    // Check Frame 0 left cell (checkerboard 10/0) and right cell (cycling 30, 20, 10, 0).
    for y in 0..4usize {
        for x in 0..4usize {
            let expected_left = if ((x + y) & 1) == 0 { 10 } else { 0 };
            assert_eq!(f0.pixels[y * 8 + x], expected_left);
            // Frame 1 left cell was equal_cell=1 -> must match Frame 0 identically!
            assert_eq!(f1.pixels[y * 8 + x], expected_left);
        }
        for x in 0..4usize {
            let idx = y * 4 + x;
            let expected_right = [30, 20, 10, 0][idx & 3];
            assert_eq!(f0.pixels[y * 8 + 4 + x], expected_right);
            // Frame 1 right cell updated val[0]=20 matching val[1]=20 -> 0-bit solid 20!
            assert_eq!(f1.pixels[y * 8 + 4 + x], 20);
        }
    }
}

#[test]
fn cof_parse_and_composite_actor_priority_order() {
    let cof = Arc::new(Cof::parse(&build_synthetic_cof()).expect("parse synthetic COF"));
    assert_eq!(cof.layer_count, 3);
    assert_eq!(cof.frames_per_direction, 2);
    assert_eq!(cof.directions, 1);
    assert!((cof.fps() - 25.0).abs() < 1e-4);
    assert_eq!(cof.layer(Component::Rh).unwrap().weapon_class, "stf");
    assert!(cof.layer(Component::Rh).unwrap().override_translucent);

    let dcc = Arc::new(Dcc::parse(&build_synthetic_dcc_two_frames()).unwrap());
    let mut actor = CompositeActor::new(cof);
    actor.set_component(Component::Tr, Arc::clone(&dcc));
    actor.set_component(Component::Hd, Arc::clone(&dcc));
    actor.set_component(Component::Rh, Arc::clone(&dcc));
    actor.set_default_palshift(Arc::new(PalShift::identity()), 0);
    assert_eq!(actor.attached_layer_count(), 3);

    let order0: Vec<Component> = actor
        .ordered_layers(0, 0)
        .into_iter()
        .map(|l| l.component)
        .collect();
    let order1: Vec<Component> = actor
        .ordered_layers(0, 1)
        .into_iter()
        .map(|l| l.component)
        .collect();
    assert_eq!(order0, vec![Component::Tr, Component::Hd, Component::Rh]);
    assert_eq!(order1, vec![Component::Rh, Component::Tr, Component::Hd]);
}

#[test]
fn legacy_renderer_depth_sort_shadows_roof_cutaway_lighting_and_blends() {
    // Verify classic isometric projection math (subtile 16x8, full tile 80x40).
    assert_eq!(iso_project(1.0, 0.0), (16.0, 8.0));
    assert_eq!(iso_project(0.0, 1.0), (-16.0, 8.0));
    assert_eq!(iso_project(5.0, 0.0), (80.0, 40.0));
    let (ux, uy) = iso_unproject(48.0, 56.0);
    let (rx, ry) = iso_project(ux, uy);
    assert!((rx - 48.0).abs() < 1e-4 && (ry - 56.0).abs() < 1e-4);

    let pl2 = Pl2::synthetic_from_palette(build_test_palette());
    let dc6_front = Arc::new(Dc6::parse(&build_synthetic_dc6(true)).unwrap());
    let dcc_back = Arc::new(Dcc::parse(&build_synthetic_dcc_two_frames()).unwrap());

    // Build a simple roof tile (orientation 15, roof_height 0, solid 16x16 color 30).
    let roof_pixels = vec![30; 16 * 16];
    let roof_mask = vec![1; 16 * 16];
    let roof_spans = Dt1Tile::opaque_spans_from_mask(16, 16, &roof_pixels, &roof_mask);
    let roof_tile = Dt1Tile {
        direction: 3,
        roof_height: 0,
        sound: 0,
        animated: false,
        height: -16,
        width: 160,
        orientation: 15,
        main_index: 0,
        sub_index: 0,
        rarity: 1,
        subtile_flags: [0; 25],
        blocks: Vec::new(),
        origin_x: 72,
        origin_y: 0,
        pixel_width: 16,
        pixel_height: 16,
        pixels: roof_pixels,
        opaque_mask: roof_mask,
        opaque_spans: roof_spans,
    };

    let mut scene = LegacyScene::default();
    scene.ambient_light = 10;
    scene.lights.push(LegacyLight {
        world_x: 0.0,
        world_y: 0.0,
        radius_subtiles: 8.0,
        intensity: 1.0,
        tint_rgb: [1.15, 1.05, 0.9],
    });
    // Back actor at (-1, -1) and front actor at (0, 0) overlapping center.
    scene.actors.push(LegacyActor {
        world_x: 0.0,
        world_y: 0.0,
        sprite: LegacyActorSprite::Dc6 {
            sprite: Arc::clone(&dc6_front),
            direction: 0,
            frame: 0,
            palshift: None,
            blend: LegacyBlendMode::Opaque,
        },
        cast_shadow: true,
        selected: false,
        draw_under: false,
        color_map: None,
    });
    scene.actors.push(LegacyActor {
        world_x: -0.2,
        world_y: -0.2,
        sprite: LegacyActorSprite::Dcc {
            sprite: Arc::clone(&dcc_back),
            direction: 0,
            frame: 1,
            palshift: None,
            blend: LegacyBlendMode::Opaque,
        },
        cast_shadow: true,
        selected: false,
        draw_under: false,
        color_map: None,
    });
    scene.missiles.push(LegacyMissile {
        world_x: 2.0,
        world_y: 2.0,
        z_px: 8,
        sprite: LegacyMissileSprite::Dc6 {
            sprite: Arc::clone(&dc6_front),
            direction: 0,
            frame: 0,
        },
        blend: LegacyBlendMode::Additive,
        full_bright: true,
    });
    scene.roofs.push(PlacedDt1Tile {
        tile_x: 0,
        tile_y: 0,
        tile: roof_tile,
    });

    // Without hero beneath roof: roof draws at center (tile 0,0 -> screen (320, 240..256)).
    let opts = LegacyVideoOptions {
        active: true,
        resolution: "640x480".into(),
        emulation: "glide".into(),
        blended_shadows: true,
        lighting_quality: "high".into(),
        gamma: 155,
        contrast: 100,
        ..LegacyVideoOptions::default()
    };
    let mut renderer = LegacyRenderer::new(LegacyRenderConfig::from_options(&opts));
    let frame_roof = renderer.render(&scene, &pl2, 0.0, 0.0);
    assert_eq!((frame_roof.width, frame_roof.height), (640, 480));
    assert_eq!(frame_roof.rgba.len(), 640 * 480 * 4);
    // Center lightmap is bright (31), far corner is ambient (10).
    assert_eq!(frame_roof.lightmap[240 * 640 + 320], 31);
    assert_eq!(frame_roof.lightmap[0], 10);
    // Roof pixel at (320, 244) is color 30.
    assert_eq!(frame_roof.indexed[244 * 640 + 320], 30);

    // Move hero under roof -> indoor cutaway hides the roof!
    scene.hero_pos = Some((1.0, 1.0));
    let frame_cutaway = renderer.render(&scene, &pl2, 0.0, 0.0);
    assert_ne!(frame_cutaway.indexed[244 * 640 + 320], 30);

    // Switching resolution to 800x600 and lighting to Low works cleanly.
    renderer.set_config(LegacyRenderConfig {
        resolution: LegacyResolution::Res800x600,
        blended_shadows: false,
        lighting_quality: LegacyLightingQuality::Low,
        gamma: 155,
        contrast: 100,
    });
    let frame_800 = renderer.render(&scene, &pl2, 0.0, 0.0);
    assert_eq!((frame_800.width, frame_800.height), (800, 600));
    assert_eq!(frame_800.rgba.len(), 800 * 600 * 4);
}

#[test]
fn legacy_blit_pillarbox_uv_and_emulation_modes() {
    assert_eq!(LegacyEmulation::from_option_str("none"), LegacyEmulation::None);
    assert_eq!(LegacyEmulation::from_option_str("glide"), LegacyEmulation::Glide);
    assert_eq!(
        LegacyEmulation::from_option_str("glide-resurrected"),
        LegacyEmulation::GlideResurrected
    );
    assert_eq!(LegacyEmulation::from_option_str("gdi"), LegacyEmulation::Gdi);

    // 4:3 (800x600) on 16:9 (1920x1080): centered pillarbox (x=0.5 maps to 0.5; edges outside [0,1]).
    let (scale, offset) = compute_present_uv(800, 600, 1920, 1080, LegacyAspectMode::Pillarbox4x3);
    assert!((scale[0] - 4.0 / 3.0).abs() < 1e-4);
    assert!((scale[1] - 1.0).abs() < 1e-4);
    assert!((0.5 * scale[0] + offset[0] - 0.5).abs() < 1e-4);
    assert!(0.0 * scale[0] + offset[0] < 0.0);
    assert!(1.0 * scale[0] + offset[0] > 1.0);

    // WidescreenFit preserves exact src aspect without stretching.
    let (wscale, woff) = compute_present_uv(800, 600, 1920, 1080, LegacyAspectMode::WidescreenFit);
    assert_eq!(wscale, scale);
    assert_eq!(woff, offset);

    let (fit_scale, fit_off) =
        compute_present_uv(960, 600, 1920, 1200, LegacyAspectMode::WidescreenFit);
    assert_eq!(fit_scale, [1.0, 1.0]);
    assert_eq!(fit_off, [0.0, 0.0]);
}

#[test]
fn legacy_cache_shares_immutable_arcs() {
    let cache = LegacyAssetCache::new();
    let p1 = cache.insert_palette("Data\\Global\\Palette\\Act1\\pal.dat", build_test_palette());
    let p2 = cache
        .get_palette("data/global/palette/act1/pal.dat")
        .expect("normalized cache hit");
    assert!(Arc::ptr_eq(&p1, &p2));
    assert_eq!(cache.stats().hits, 1);
}

#[test]
fn legacy_viewport_screen_world_roundtrip_both_aspects_and_resolutions() {
    use d2r_legacy::renderer::LegacyViewport;

    for res in [LegacyResolution::Res640x480, LegacyResolution::Res800x600] {
        for aspect in [LegacyAspectMode::Pillarbox4x3, LegacyAspectMode::WidescreenFit] {
            let src = res.effective_size((1920, 1080), aspect);
            let vp = LegacyViewport::new(src, (1920, 1080), aspect, (120.0, 80.0));
            // Camera center always projects to swapchain center (960, 540).
            let (cx, cy) = vp.world_to_screen(120.0, 80.0);
            assert!((cx - 960.0).abs() < 1e-3 && (cy - 540.0).abs() < 1e-3);

            // World -> screen -> world roundtrip for multiple offsets.
            for (wx, wy) in [(120.0, 80.0), (125.5, 76.25), (114.0, 84.5)] {
                let (sx, sy) = vp.world_to_screen(wx, wy);
                let (rwx, rwy) = vp.screen_to_world(sx, sy).expect("in-bounds");
                assert!(
                    (rwx - wx).abs() < 1e-3 && (rwy - wy).abs() < 1e-3,
                    "src={src:?} aspect={aspect:?}: ({wx},{wy}) -> ({sx},{sy}) -> ({rwx},{rwy})"
                );
            }

            // Pillarbox left bar (x=10) returns None for strict mapping and clamps cleanly for held walk.
            if aspect == LegacyAspectMode::Pillarbox4x3 {
                assert!(vp.screen_to_legacy_px(10.0, 540.0).is_none());
                let (clx, _) = vp.screen_to_legacy_px_clamped(10.0, 540.0);
                assert!(clx.abs() < 1e-3);
            } else {
                assert!(vp.screen_to_legacy_px(10.0, 540.0).is_some());
            }

            // World sprite box projection preserves positive width/height.
            let rect = vp.world_box_to_screen(120.0, 80.0, [-20, -60, 20, 4]);
            assert!(rect[2] > 20.0 && rect[3] > 60.0);
        }
    }
}

#[test]
fn legacy_tile_map_viewport_culling_and_chunking() {
    use d2r_legacy::renderer::LegacyTileMap;

    let raw = build_synthetic_dt1();
    let dt1 = Arc::new(Dt1::parse(&raw).expect("parse synthetic DT1"));
    let mut lib = Dt1Library::new();
    lib.add_dt1(dt1);

    // Populate a 120x120 tile grid (14,400 tiles across 225 spatial chunks) with zero bitmap cloning.
    let mut tile_map = LegacyTileMap::new();
    // Packed floor word matching (ori=0, main=1, sub=2, prop1=0x02).
    let packed = (1u32 << 20) | (2u32 << 8) | 0x02;
    for ty in 0..120 {
        for tx in 0..120 {
            tile_map.add_packed_tile(tx, ty, 0, packed, &lib, 0x1234);
        }
    }
    assert_eq!(tile_map.tile_count(), 14_400);
    assert_eq!(tile_map.chunk_count(), 15 * 15);

    let (min_tx, max_tx, min_ty, max_ty) =
        LegacyTileMap::visible_tile_bounds(300.0, 300.0, 800, 600, 2);
    assert!(min_tx > 40 && max_tx < 80, "expected tight X cull bounds, got {min_tx}..{max_tx}");
    assert!(min_ty > 40 && max_ty < 80, "expected tight Y cull bounds, got {min_ty}..{max_ty}");

    let pl2 = Pl2::synthetic_from_palette(build_test_palette());
    let mut renderer = LegacyRenderer::new(LegacyRenderConfig::default());
    let frame = renderer.render_with_tile_map(
        &tile_map,
        &[],
        &[],
        &[],
        31,
        Some((300.0, 300.0)),
        3,
        &pl2,
        300.0,
        300.0,
    );
    assert_eq!((frame.width, frame.height), (800, 600));
    let lit = frame.indexed.iter().filter(|&&c| c == 20 || c == 30).count();
    assert!(lit > 1000, "expected culled visible floor tiles to render, got {lit} pixels");
}

#[test]
fn classic_direction_mapping_compass_to_dcc() {
    use d2r_legacy::cof::{classic_dir_to_dcc, delta_to_dir64};

    // South (+1, +1) -> dir64 = 0 -> DCC 8-dir index 4 (S), 16-dir index 4 (S).
    let south = delta_to_dir64(1.0, 1.0);
    assert_eq!(south, 0);
    assert_eq!(classic_dir_to_dcc(south, 8), 4);
    assert_eq!(classic_dir_to_dcc(south, 16), 4);

    // SW (0, +1) -> dir64 = 8 -> DCC index 0 (SW).
    let sw = delta_to_dir64(0.0, 1.0);
    assert_eq!(sw, 8);
    assert_eq!(classic_dir_to_dcc(sw, 8), 0);
    assert_eq!(classic_dir_to_dcc(sw, 16), 0);

    // NE (0, -1) -> dir64 = 40 -> DCC index 2 (NE).
    let ne = delta_to_dir64(0.0, -1.0);
    assert_eq!(ne, 40);
    assert_eq!(classic_dir_to_dcc(ne, 8), 2);
    assert_eq!(classic_dir_to_dcc(ne, 16), 2);
}

#[test]
fn pl2_item_transform_map_and_animdata_parse() {
    let mut pl2 = Pl2::synthetic_from_palette(build_test_palette());
    for (i, row) in pl2.inv_color_variations.iter_mut().enumerate() {
        row[10] = (16 + i) as u8;
    }
    for (i, row) in pl2.hue_variations.iter_mut().enumerate() {
        row[10] = (64 + i) as u8;
    }
    for (i, row) in pl2.extra_color_variations.iter_mut().enumerate() {
        row[10] = (200 + i) as u8;
    }

    for color_idx in 0..=20 {
        assert!(
            pl2.item_transform_map(color_idx).is_some(),
            "colors.txt index {color_idx} should map to a Pl2 colormap"
        );
    }
    assert_eq!(pl2.item_transform_map(0), pl2.inv_color_map(6));
    assert_eq!(pl2.item_transform_map(3), pl2.light_level_variations.get(6));
    assert_eq!(pl2.item_transform_map(4), pl2.extra_color_map(0));
    assert_eq!(pl2.item_transform_map(9), pl2.hue_map(99));
    assert_eq!(pl2.item_transform_map(20), pl2.inv_color_map(15));
    assert!(pl2.item_transform_map(21).is_none());

    let mut buckets: Vec<Vec<[u8; ANIM_DATA_RECORD_BYTES]>> = vec![Vec::new(); ANIM_DATA_BUCKETS];
    for &(name, frames, speed, trigger_frame, trigger_val) in &[
        ("SOTNSTF", 16u32, 256u32, 7usize, 1u8),
        ("ama1hth", 12u32, 192u32, 5usize, 2u8),
    ] {
        let mut rec = [0u8; ANIM_DATA_RECORD_BYTES];
        rec[..name.len()].copy_from_slice(name.as_bytes());
        rec[8..12].copy_from_slice(&frames.to_le_bytes());
        rec[12..16].copy_from_slice(&speed.to_le_bytes());
        rec[16 + trigger_frame] = trigger_val;
        buckets[cof_name_hash(name) as usize].push(rec);
    }
    let mut raw = Vec::new();
    for bucket in buckets {
        raw.extend_from_slice(&(bucket.len() as u32).to_le_bytes());
        for rec in bucket {
            raw.extend_from_slice(&rec);
        }
    }

    let anim = AnimDataTable::parse(&raw).expect("parse synthetic animdata.d2");
    assert_eq!(anim.len(), 2);
    let sorc = anim.get("sotnstf.cof").expect("lookup with .cof suffix");
    assert_eq!(sorc.frames_per_dir, 16);
    assert!((sorc.fps() - 25.0).abs() < 1e-5);
    assert_eq!(sorc.frame_flag(7), 1);
    assert_eq!(sorc.first_action_frame(), Some((7, 1)));

    let amazon = anim.get("AMA1HTH").expect("case-insensitive lookup");
    assert_eq!(amazon.frames_per_dir, 12);
    assert!((amazon.fps() - 18.75).abs() < 1e-5);
    assert_eq!(amazon.first_action_frame(), Some((5, 2)));
}

#[test]
fn legacy_resolution_effective_size_widescreen_and_pillarbox() {
    let wide_800 = LegacyResolution::Res800x600
        .effective_size((1920, 1080), LegacyAspectMode::WidescreenFit);
    assert_eq!(wide_800, (1066, 600));
    assert_eq!(wide_800.0 % 2, 0);

    let pillar_800 = LegacyResolution::Res800x600
        .effective_size((1920, 1080), LegacyAspectMode::Pillarbox4x3);
    assert_eq!(pillar_800, (800, 600));

    let wide_640 = LegacyResolution::Res640x480
        .effective_size((1920, 1080), LegacyAspectMode::WidescreenFit);
    assert_eq!(wide_640, (853, 480));

    let pillar_640 = LegacyResolution::Res640x480
        .effective_size((1920, 1080), LegacyAspectMode::Pillarbox4x3);
    assert_eq!(pillar_640, (640, 480));

    assert_eq!(
        LegacyResolution::Res800x600.effective_size((2560, 1080), LegacyAspectMode::WidescreenFit),
        (1066, 600)
    );
    assert_eq!(
        LegacyResolution::Res640x480.effective_size((2560, 1080), LegacyAspectMode::WidescreenFit),
        (853, 480)
    );
    assert_eq!(
        LegacyResolution::Res800x600.effective_size((1920, 1200), LegacyAspectMode::WidescreenFit),
        (960, 600)
    );
    assert_eq!(
        LegacyResolution::Res640x480.effective_size((1920, 1200), LegacyAspectMode::WidescreenFit),
        (768, 480)
    );

    assert_eq!(
        LegacyResolution::Res800x600.effective_size((0, 0), LegacyAspectMode::WidescreenFit),
        (800, 600)
    );

    let pl2 = Pl2::synthetic_from_palette(build_test_palette());
    let mut renderer = LegacyRenderer::new(LegacyRenderConfig::default());
    assert_eq!(
        renderer.set_effective_resolution((1920, 1080), LegacyAspectMode::WidescreenFit),
        (1066, 600)
    );
    let frame = renderer.render(&LegacyScene::default(), &pl2, 0.0, 0.0);
    assert_eq!((frame.width, frame.height), (1066, 600));
}

#[test]
fn legacy_viewport_ground_item_projection_pillarbox_and_widescreen() {
    use d2r_legacy::renderer::LegacyViewport;

    let camera = (120.0f32, 80.0f32);
    let vp_4x3 = LegacyViewport::new(
        LegacyResolution::Res800x600.effective_size((1920, 1080), LegacyAspectMode::Pillarbox4x3),
        (1920, 1080),
        LegacyAspectMode::Pillarbox4x3,
        camera,
    );
    let rect_4x3 = vp_4x3.present_rect();
    assert!((rect_4x3[0] - 240.0).abs() < 1e-3);
    assert!(rect_4x3[1].abs() < 1e-3);
    assert!((rect_4x3[2] - 1440.0).abs() < 1e-3);
    assert!((rect_4x3[3] - 1080.0).abs() < 1e-3);
    assert_eq!(vp_4x3.logical_ref_size(), [800.0, 600.0]);

    let wide_src =
        LegacyResolution::Res800x600.effective_size((1920, 1080), LegacyAspectMode::WidescreenFit);
    let vp_wide = LegacyViewport::new(
        wide_src,
        (1920, 1080),
        LegacyAspectMode::WidescreenFit,
        camera,
    );
    let rect_wide = vp_wide.present_rect();
    assert!(rect_wide[1].abs() < 1e-3);
    assert!((rect_wide[3] - 1080.0).abs() < 1e-3);
    assert!(((rect_wide[2] / rect_wide[3]) - (1066.0 / 600.0)).abs() < 1e-4);
    assert!((rect_wide[0] + rect_wide[2] * 0.5 - 960.0).abs() < 1e-3);
    assert_eq!(vp_wide.logical_ref_size(), [1066.0, 600.0]);

    for vp in [vp_4x3, vp_wide] {
        let present = vp.present_rect();
        for (wx, wy) in [(120.0, 80.0), (124.25, 77.5), (115.5, 83.25)] {
            let (sx, sy) = vp.world_to_screen(wx, wy);
            let (rwx, rwy) = vp.screen_to_world(sx, sy).expect("projected world point in bounds");
            assert!((rwx - wx).abs() < 1e-3 && (rwy - wy).abs() < 1e-3);

            let item_box = vp.world_box_to_screen(wx, wy, [-14, -28, 14, 0]);
            assert!(item_box[0] >= present[0] && item_box[0] + item_box[2] <= present[0] + present[2]);
            assert!(item_box[1] >= present[1] && item_box[1] + item_box[3] <= present[1] + present[3]);
            assert!(item_box[2] > 28.0 && item_box[3] > 28.0);
            assert!((item_box[2] - item_box[3]).abs() < 0.5);

            let anchor_x = item_box[0] + item_box[2] * 0.5;
            let anchor_y = item_box[1] + item_box[3];
            assert!((anchor_x - sx).abs() < 1e-2 && (anchor_y - sy).abs() < 1e-2);
            let (bwx, bwy) = vp.screen_to_world(anchor_x, anchor_y).expect("item anchor in bounds");
            assert!((bwx - wx).abs() < 1e-3 && (bwy - wy).abs() < 1e-3);
        }
    }

    assert!(vp_4x3.screen_to_world(120.0, 540.0).is_none());
    let (wing_wx, wing_wy) = vp_wide
        .screen_to_world(120.0, 540.0)
        .expect("widened wing maps to world coordinates");
    let (wing_sx, wing_sy) = vp_wide.world_to_screen(wing_wx, wing_wy);
    assert!((wing_sx - 120.0).abs() < 1e-2 && (wing_sy - 540.0).abs() < 1e-2);
}

#[test]
fn draw_under_actor_sorts_behind_same_depth_normal_actor() {
    // Two sprites at identical subtile (0, 0): the normal actor is added first, the draw_under actor second.
    // Because DrawUnderActor has tie-breaker 0 < Actor tie-breaker 3, the normal actor must paint on top.
    let mut raw_a = build_synthetic_dc6(false);
    let mut raw_b = build_synthetic_dc6(false);
    // Replace pixel value 40 in bottom row of raw_a with 120, and raw_b with 200.
    for b in &mut raw_a {
        if *b == 40 {
            *b = 120;
        }
    }
    for b in &mut raw_b {
        if *b == 40 {
            *b = 200;
        }
    }
    let dc6_normal = Arc::new(Dc6::parse(&raw_a).expect("parse normal dc6"));
    let dc6_under = Arc::new(Dc6::parse(&raw_b).expect("parse draw_under dc6"));

    let pl2 = Pl2::synthetic_from_palette(Palette::grayscale());
    let mut renderer = LegacyRenderer::new(LegacyRenderConfig {
        resolution: LegacyResolution::Res640x480,
        lighting_quality: LegacyLightingQuality::Low,
        gamma: 100,
        contrast: 100,
        ..LegacyRenderConfig::default()
    });
    let mut scene = LegacyScene::default();
    scene.ambient_light = 31;
    let mut normal = LegacyActor::new(
        0.0,
        0.0,
        LegacyActorSprite::Dc6 {
            sprite: dc6_normal,
            direction: 0,
            frame: 0,
            palshift: None,
            blend: LegacyBlendMode::Opaque,
        },
    );
    normal.cast_shadow = false;
    scene.actors.push(normal);

    let mut under = LegacyActor::new(
        0.0,
        0.0,
        LegacyActorSprite::Dc6 {
            sprite: dc6_under,
            direction: 0,
            frame: 0,
            palshift: None,
            blend: LegacyBlendMode::Opaque,
        },
    );
    under.cast_shadow = false;
    under.draw_under = true;
    scene.actors.push(under);

    let frame = renderer.render(&scene, &pl2, 0.0, 0.0);
    // Bottom row at y=244, x=318: normal actor (120) must overwrite draw_under actor (200).
    assert_eq!(frame.indexed[244 * 640 + 318], 120);
}
