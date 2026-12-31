//! The original player light inputs of the actor bank.
//!
//! The original player unit init (category 0, the Sorceress row) gives the instance
//! light mask 5 and the character brightness/contrast adjustment (STATIC):
//! - PS CB2[18] = the cubic character V curve of the blended `characterContrastPoints`
//!   through (0,0), the two points and (1,1);
//! - PS CB2[19] = (item factor 0, `characterBrightnessFactor`, unchanged z, enable 1);
//! - PS CB2[20].x = mask 5: no unit-light bit 2, so the player unit light lights the ground
//!   and other units but not the player itself (this reverses part of face's
//!   unit-light hook for the player draws);
//! - PS CB1 = directional set 1 (the per-draw selector on mask 5), i.e. the profile's
//!   player lights (Act I: player_key_light power 30 + player_fill_light power 4), built by
//!   the already ported `light_sets` and `cb1_set_rows`.
//!
//! The directional shadow selector and screen-space attenuation use separate inputs.
//! The selector is a raw word in the power row. In the inspected player shaders
//! the following row's w multiplies CB2[20].y for the directional attenuation test.
//! The generated donor starts with y = 0. Preserve it. No t44 pass is produced.
//!
//! `D2R_PLAYER_LIGHT_BANK=0` keeps the previous bank (set-0 key, unit light on, adjustment
//! off): a labelled before/after diagnostic.
use crate::map_environment::{MapEnvironment, cb1_set_rows};
use crate::standard_rock_component::AuthoredFrame;
use crate::{Result, need};

/// Instance light mask of the original player unit (category 0).
pub const PLAYER_LIGHT_MASK: u32 = 5;
const CB1_AT: usize = 15 * 1536;
const CB2_AT: usize = 16 * 1536;

/// False only with `D2R_PLAYER_LIGHT_BANK=0` (labelled before/after diagnostic).
pub fn enabled() -> bool {
    std::env::var("D2R_PLAYER_LIGHT_BANK").as_deref() != Ok("0")
}

/// Coefficients (c0..c3) of the cubic through (0,0), (x1,y1), (x2,y2), (1,1) with c0 = 0, as
/// the original curve producer writes them (points = (x1, y1, x2, y2)).
pub fn contrast_curve(points: [f32; 4]) -> Result<[f32; 4]> {
    let [x1, y1, x2, y2] = points.map(f64::from);
    // a1 x + a2 x^2 + a3 x^3 = y at x1, x2 and 1.
    let m = [[x1, x1 * x1, x1 * x1 * x1], [x2, x2 * x2, x2 * x2 * x2], [1., 1., 1.]];
    let y = [y1, y2, 1.];
    let det = |m: &[[f64; 3]; 3]| m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0]) + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    let d = det(&m);
    need(d.abs() > 1e-12 && points.iter().all(|v| v.is_finite()), "contrast points give a solvable curve")?;
    let mut c = [0f32; 4];
    for (k, out) in c.iter_mut().skip(1).enumerate() {
        let mut mk = m;
        for (r, row) in mk.iter_mut().enumerate() {
            row[k] = y[r];
        }
        *out = (det(&mk) / d) as f32;
    }
    Ok(c)
}

/// PS CB2 rows 18 and 19 of the player (row 19.z keeps the bank's value).
pub fn adjustment_rows(brightness: f32, points: [f32; 4], row19_z: f32) -> Result<[f32; 8]> {
    need(brightness.is_finite(), "finite character brightness")?;
    let c = contrast_curve(points)?;
    Ok([c[0], c[1], c[2], c[3], 0., brightness, row19_z, f32::from_bits(1)])
}

/// Writes the player rows into a whole bank: PS CB1 = `cb1_rows`, PS CB2[18..19] =
/// `adjustment`, CB2[20].x = mask 5 (CB2[20].y preserved).
pub fn patch_player(bank: &mut [u8], cb1_rows: &[u8; 160], adjustment: [f32; 8]) -> Result<()> {
    need(bank.len() == crate::map_terrain::BANK_BYTES, "whole28 bank")?;
    bank[CB1_AT..CB1_AT + 160].copy_from_slice(cb1_rows);
    for (i, v) in adjustment.iter().enumerate() {
        let at = CB2_AT + 18 * 16 + i * 4;
        bank[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    bank[CB2_AT + 20 * 16..CB2_AT + 20 * 16 + 4].copy_from_slice(&PLAYER_LIGHT_MASK.to_le_bytes());
    Ok(())
}

/// The player's frame bank: the canonical setter (unit-light flag off) over `source`, then
/// [`patch_player`] with the current set-1 rows and character adjustment of `env`.
pub fn player_bank(env: &MapEnvironment, source: &[u8], frame: &AuthoredFrame) -> Result<Vec<u8>> {
    if !enabled() {
        static DISABLED: std::sync::Once = std::sync::Once::new();
        DISABLED.call_once(|| println!("906 player light (face): D2R_PLAYER_LIGHT_BANK=0 diagnostic: using the Standard unit bank"));
        return env.bank_unit(source, frame, crate::map_standard::STANDARD_UNIT_LIGHT);
    }
    let mut b = env.bank_unit(source, frame, false)?;
    let sets = env.directional_sets()?;
    let set = &sets[d2r_map::environment::light_set_for_mask(PLAYER_LIGHT_MASK)];
    let rows = cb1_set_rows(set, frame)?;
    let (brightness, points) = env.character_adjustment()?;
    let z = f32::from_le_bytes(b[CB2_AT + 19 * 16 + 8..CB2_AT + 19 * 16 + 12].try_into().unwrap());
    patch_player(&mut b, &rows, adjustment_rows(brightness, points, z)?)?;
    Ok(b)
}

/// True for a bank produced by [`player_bank`] (light mask 5).
pub fn is_player_bank(bank: &[u8]) -> bool {
    bank.len() == crate::map_terrain::BANK_BYTES && u32::from_le_bytes(bank[CB2_AT + 320..CB2_AT + 324].try_into().unwrap()) == PLAYER_LIGHT_MASK
}

/// The Standard guards of the bank, with the player rows in place of the Standard ones:
/// CB1 count 0..=3 (a light set) instead of the single key, mask 5 instead of the unit flag.
pub fn player_guards(bank: &[u8]) -> Result<()> {
    need(is_player_bank(bank), "player bank: light mask 5")?;
    let word = |at: usize| u32::from_le_bytes(bank[at..at + 4].try_into().unwrap());
    need(word(CB1_AT) as usize <= d2r_map::environment::LIGHTS_PER_SET, "player CB1: at most three lights")?;
    let tiles = d2r_map::bank_template::viewer_light_grid();
    for (cb, row, lane, value) in [(10usize, 31usize, 3usize, 0u32), (10, 33, 3, 0), (10, 85, 3, 0), (10, 86, 3, 0), (10, 13, 2, tiles[0]), (10, 13, 3, tiles[1])] {
        let at = (14 + cb) * 1536 + row * 16 + lane * 4;
        need(word(at) == value, &format!("Standard668 guard PS b{cb}[{row}].{lane} = {value:#x} (actual {:#x})", word(at)))?;
    }
    need(word(CB2_AT + 19 * 16 + 12) == 1, "player character adjustment enabled")
}

/// Only a staged player bank consumes the actor's first report. The same stage
/// path accepts Standard unit banks, including the default front-end heroes.
pub fn report_once(done: &mut bool, bank: &[u8]) {
    if !*done && let Some(line) = player_report(bank) {
        println!("{line}");
        *done = true;
    }
}

fn player_report(bank: &[u8]) -> Option<String> {
    if !is_player_bank(bank) {
        return None;
    }
    let word = |at: usize| u32::from_le_bytes(bank[at..at + 4].try_into().unwrap());
    let f = |at| f32::from_bits(word(at));
    let count = word(CB1_AT) as usize;
    if count > d2r_map::environment::LIGHTS_PER_SET {
        return None;
    }
    let curve: Vec<_> = (0..4).map(|i| f(CB2_AT + 18 * 16 + i * 4)).collect();
    let power_row = |light: usize| CB1_AT + (2 + 3 * light) * 16;
    let powers: Vec<_> = (0..count).map(|i| f(power_row(i) + 8)).collect();
    let selectors: Vec<_> = (0..count).map(|i| word(power_row(i) + 12)).collect();
    let weights: Vec<_> = (0..count).map(|i| f(power_row(i) + 16 + 12)).collect();
    Some(format!(
        "906 player light (face): mask 5 (no unit light on the player), CB1 set 1 ({count} lights, powers {powers:?}), character curve {curve:?}, brightness {}, shadow selector words {selectors:08x?}, directional weights {weights:?}, CB2[20].y {} (t44 unavailable)",
        f(CB2_AT + 19 * 16 + 4),
        f(CB2_AT + 20 * 16 + 4),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curve_recovers_authored_cubics() {
        // Choose coefficients first. p(x) = x + x(1-x)(a + bx) fixes both
        // endpoints. Include exact binary samples and rounded decimal knots.
        for (a, b) in [(0_f32, 0.), (-0.75, 2.), (-1.125, 2.25), (1.75, -3.5)] {
            let want = [0., 1. + a, b - a, -b];
            let sample = |x: f32| x + x * (1. - x) * (a + b * x);
            for (left, right) in [(0.125, 0.875), (0.375, 0.875), (0.1875, 0.625), (0.22, 0.78)] {
                let points = [left, sample(left), right, sample(right)];
                let got = contrast_curve(points).unwrap();
                for k in 0..4 {
                    assert!((got[k] - want[k]).abs() < 4e-6, "{points:?} c{k}: {} vs {}", got[k], want[k]);
                }
            }
        }
    }

    #[test]
    fn rows_and_patch() {
        let r = adjustment_rows(0.4, [0.375, 0.375, 0.875, 0.984375], 0.5).unwrap();
        assert_eq!(&r[..4], &[0., 0.25, 2.75, -2.]);
        assert_eq!((r[4], r[5], r[6], r[7].to_bits()), (0., 0.4, 0.5, 1));
        let mut bank = vec![0u8; crate::map_terrain::BANK_BYTES];
        let mut cb1 = [0u8; 160];
        cb1[0] = 2;
        patch_player(&mut bank, &cb1, r).unwrap();
        assert!(is_player_bank(&bank));
        assert_eq!(bank[CB1_AT], 2);
        assert_eq!(&bank[CB2_AT + 20 * 16 + 4..CB2_AT + 20 * 16 + 8], &[0u8; 4], "zero attenuation input retained");
        assert!(player_guards(&bank).is_err(), "CB10 guards still apply");
    }

    #[test]
    fn player_report_ignores_unit_banks_and_reads_the_staged_directional_rows() {
        use d2r_map::bank_template as bank;
        let mut feed = bank::Feed::viewer([0.; 4]);
        feed.light_grid = bank::viewer_light_grid();
        let mut b = bank::template(&feed);
        b[CB1_AT] = 1;
        b[CB2_AT + 20 * 16] = 2;
        crate::map_standard::standard_guards(&b).unwrap();
        let mut done = false;
        report_once(&mut done, &b);
        assert!(!done, "unit staging must not suppress a later player report");
        assert!(player_report(&[]).is_none());

        // The middle selector is float 1.0, distinct from integer 1.
        let y = CB2_AT + 20 * 16 + 4;
        b[y..y + 4].copy_from_slice(&0.75f32.to_le_bytes());
        let mut cb1 = [0u8; 160];
        cb1[0] = 3;
        let inputs = [(1u32, 0.0f32), (1.0f32.to_bits(), 0.5), ((-1.0f32).to_bits(), 1.0)];
        for ((selector, weight), base) in inputs.into_iter().zip([44, 92, 140]) {
            cb1[base..base + 4].copy_from_slice(&selector.to_le_bytes());
            cb1[base + 16..base + 20].copy_from_slice(&weight.to_le_bytes());
        }
        let adjustment = adjustment_rows(0.4, [0.25, 0.25, 0.75, 0.75], 0.).unwrap();
        patch_player(&mut b, &cb1, adjustment).unwrap();
        player_guards(&b).unwrap();
        assert_eq!(&b[y..y + 4], &0.75f32.to_le_bytes());
        let line = player_report(&b).unwrap();
        assert!(line.contains("shadow selector words [00000001, 3f800000, bf800000]"), "{line}");
        assert!(line.contains("directional weights [0.0, 0.5, 1.0], CB2[20].y 0.75"), "{line}");
        report_once(&mut done, &b);
        assert!(done);
        b[CB1_AT] = 4;
        assert!(player_report(&b).is_none());
    }

    #[test]
    fn mask_5_selects_set_1() {
        assert_eq!(d2r_map::environment::light_set_for_mask(PLAYER_LIGHT_MASK), 1);
    }
}

#[cfg(test)]
#[test]
#[ignore = "installed Act I lighting data"]
fn installed_player_bank_report() {
    use crate::map_environment::ClockStart;
    use d2r_map::bank_template as bank;
    use d2r_map::environment::{AreaIndex, EnvironmentData, TimeOfDay};

    let files = d2r_assets::gamefiles::require();
    let index = AreaIndex::from_assembly(br#"{"biomes":[],"entities":[]}"#, 0, 2).unwrap();
    let data = EnvironmentData::load(&[&index.level_biome], &mut |path| Ok(files.read(path).unwrap())).unwrap();
    let mut env = MapEnvironment::from_parts(data, index, ClockStart::At(TimeOfDay::Day, 0.5));
    env.update([0.; 2], 0, 0.).unwrap();
    let frame = AuthoredFrame {
        width: 1920, height: 1080, seconds: 0.,
        view: d2r_animation::identity(), projection: d2r_animation::identity(),
    };
    let mut feed = bank::Feed::viewer([0.; 4]);
    feed.light_grid = bank::viewer_light_grid();
    let donor = crate::map_actor::actor_source_bank(&bank::template(&feed), &d2r_animation::identity()).unwrap();
    let unit = env.bank_unit(&donor, &frame, crate::map_standard::STANDARD_UNIT_LIGHT).unwrap();
    crate::map_standard::standard_guards(&unit).unwrap();
    let mut done = false;
    report_once(&mut done, &unit);
    assert!(!done);

    let body = player_bank(&env, &donor, &frame).unwrap();
    if enabled() {
        player_guards(&body).unwrap();
        let line = player_report(&body).unwrap();
        assert!(line.contains("powers [4.0, 30.0]"), "{line}");
        assert!(line.contains("shadow selector words [bf800000, 3f800000]"), "{line}");
        assert!(line.contains("directional weights [0.0, 0.0], CB2[20].y 0 "), "{line}");
    } else {
        assert_eq!(unit, body);
        assert!(player_report(&body).is_none());
    }
    report_once(&mut done, &body);
    assert_eq!(done, enabled());
    report_once(&mut done, &body);
}
