use super::{KindPalette, body_colours};
use crate::map_cold::{self, VariantRows};
use serde_json::{Value, json};

fn vector(first: i32) -> Value {
    json!({"x": first, "y": first + 1, "z": first + 2, "w": first + 3})
}

fn channel(first: i32) -> Value {
    json!({
        "colorAdjustment": vector(first),
        "hueAdjustment0": vector(first + 4),
        "hueAdjustment1": vector(first + 8),
        "satAdjustment0": vector(first + 12),
        "satAdjustment1": vector(first + 16),
        "colorTint": vector(first + 20)
    })
}

fn entry(first: i32) -> Value {
    json!({"transforms": [channel(first), channel(first + 24), channel(first + 48)]})
}

fn expected(first: i32) -> VariantRows {
    let mut rows = [0; 0x120];
    for (i, word) in rows.chunks_exact_mut(4).enumerate() {
        word.copy_from_slice(&((first + i as i32) as f32).to_le_bytes());
    }
    rows
}

fn identity() -> Value {
    let zero = json!({"x": -0.0, "y": 0, "z": 0, "w": 0});
    let transform = json!({
        "colorAdjustment": {"x": 0, "y": 0, "z": 0, "w": 1},
        "hueAdjustment0": zero, "hueAdjustment1": zero,
        "satAdjustment0": zero, "satAdjustment1": zero, "colorTint": zero
    });
    json!({"transforms": [transform, transform, transform]})
}

#[test]
fn identity_and_missing_entries_leave_standard_bound() {
    let table = json!({"entries": [entry(0), entry(1), identity()]});
    for level in [0, 1, i32::MAX] {
        assert_eq!(map_cold::variant_rows(&table, level, true).unwrap(), None);
    }
}

#[test]
fn level_offset_selects_three_distinct_channels_in_shader_order() {
    let table = json!({"entries": [entry(0), entry(1), identity(), entry(-36)]});
    assert_eq!(map_cold::variant_rows(&table, 1, true).unwrap(), Some(expected(-36)));
    assert_eq!(map_cold::variant_rows(&table, -3, true).unwrap(), Some(expected(0)));
}

#[test]
fn a_change_in_only_the_last_lane_is_visible() {
    let mut changed = identity();
    changed["transforms"][2]["colorTint"]["w"] = json!(0.25);
    let table = json!({"entries": [null, null, changed]});
    let rows = map_cold::variant_rows(&table, 0, true).unwrap().unwrap();
    assert_eq!(&rows[284..], &0.25_f32.to_le_bytes());
}

#[test]
fn custom_shift_index_is_independent_of_level_and_global_shift_limit() {
    let table = json!({
        "entries": [null, null, entry(10)],
        "customColorShiftEntries": [
            {"colorShiftIndex": 131, "entry": entry(-99)},
            {"colorShiftIndex": 130, "entry": entry(100)}
        ]
    });
    let shifts = map_cold::custom_shifts(&serde_json::to_vec(&table).unwrap()).unwrap();
    assert_eq!(shifts[&130], expected(100));
    assert_eq!(shifts[&131], expected(-99));
    assert_eq!(map_cold::variant_rows(&table, 0, true).unwrap(), Some(expected(10)));
}

#[test]
fn off_switch_disables_only_the_permanent_palette() {
    let entity = br#"{"entities":[{"components":[{"type":"VariantDefinitionComponent","filename":"palette.json"}]}]}"#;
    let table = json!({
        "entries": [null, null, entry(5)],
        "customColorShiftEntries": [{"colorShiftIndex": 130, "entry": entry(7)}]
    });
    for (value, enabled) in [(None, true), (Some("1"), true), (Some("0"), false)] {
        let reads = std::cell::Cell::new(0);
        let read = |path: &str| {
            assert_eq!(path, "palette.json");
            reads.set(reads.get() + 1);
            Ok(serde_json::to_vec(&table).unwrap())
        };
        let palette = KindPalette::load(entity, &read, 0, map_cold::variant_enabled(value)).unwrap();
        assert_eq!(reads.get(), 1);
        assert_eq!(palette.rows.as_deref().copied(), enabled.then(|| expected(5)));
        assert_eq!(palette.custom[&130], expected(7));
        assert_eq!(palette.receipt["applied"], enabled);
    }
}

#[test]
fn malformed_channels_do_not_produce_partial_rows() {
    let mut bad = entry(1);
    bad["transforms"][1]["satAdjustment1"]["z"] = Value::Null;
    let table = json!({"entries": [null, null, bad, {"transforms": [channel(1)]}]});
    assert!(map_cold::variant_rows(&table, 0, true).unwrap_err().contains("satAdjustment1.z"));
    assert!(map_cold::variant_rows(&table, 1, true).is_err());
}

#[test]
fn state_replaces_all_channels_and_expires_without_tinting_held_items() {
    let base = expected(1);
    let active = expected(200);
    for shift in [108, 104, 130] {
        let (body, held) = body_colours(Some(&base), Some(shift), |s| {
            assert_eq!(s, shift);
            Some(&active)
        });
        assert_eq!(body, Some(active.as_slice()));
        assert_eq!(held, None);
    }
    for look in [None, Some(999)] {
        assert_eq!(body_colours(Some(&base), look, |_| None), (Some(base.as_slice()), None));
    }
    assert_eq!(body_colours(None, Some(108), |_| unreachable!()), (None, Some(108)));
}

#[test]
fn split_and_full_uploads_match_without_mutating_the_donor() {
    let donor = vec![0x7b; 28 * 1536];
    for rows in [expected(-5), expected(300)] {
        let mut full = donor.clone();
        map_cold::apply_root16(&mut full, &rows).unwrap();
        let root = map_cold::body_root16(&donor, &rows).unwrap();
        assert_eq!(root, full[16 * 1536..17 * 1536]);
        assert_eq!(root[..0x120], rows);
        assert_eq!(root[0x148..0x14c], 1f32.to_le_bytes());
        assert!(root[0x120..0x148].iter().chain(&root[0x14c..]).all(|&b| b == 0x7b));
    }
    assert!(donor.iter().all(|&b| b == 0x7b));
}
