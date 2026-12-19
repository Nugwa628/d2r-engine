use serde_json::Value;

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct EntityVfx {
    pub entity: String,
    pub program: String,
    pub offset: [f32; 3],
    pub scale: f32,
    pub track: Option<f32>,
    pub hard_kill: bool,
}

fn transform(t: &Value, path: &str) -> Result<([f32; 3], f32), String> {
    const EPS: f32 = 1e-4;
    let xyz = |v: &Value| ["x", "y", "z"].map(|k| v[k].as_f64().unwrap_or(0.0) as f32);
    let offset = xyz(&t["position"]);
    if !offset.iter().all(|v| v.is_finite()) {
        return Err(format!("{path}: non-finite entity position"));
    }
    let q = &t["orientation"];
    if !q.is_null() {
        let w = q["w"].as_f64().unwrap_or(0.0) as f32;
        if !xyz(q).iter().all(|v| v.abs() <= EPS) || !w.is_finite() || (w.abs() - 1.0).abs() > EPS {
            return Err(format!(
                "{path}: expected finite identity entity orientation"
            ));
        }
    }
    let scale = &t["scale"];
    if scale.is_null() {
        return Ok((offset, 1.0));
    }
    let axes @ [x, y, z] = xyz(scale);
    if !axes.iter().all(|v| v.is_finite() && *v > 0.0)
        || (x - y).abs() > EPS
        || (y - z).abs() > EPS
        || (x - z).abs() > EPS
    {
        return Err(format!(
            "{path}: expected finite positive uniform entity scale"
        ));
    }
    Ok((
        offset,
        if x == y && y == z {
            x
        } else {
            (x + y + z) / 3.0
        },
    ))
}

pub(crate) fn resolve(
    def: &Value,
    path: &str,
    source_skill: Option<&str>,
) -> Result<Vec<EntityVfx>, String> {
    let mut picks = Vec::new();
    for e in def["entities"].as_array().into_iter().flatten() {
        let components = || e["components"].as_array().into_iter().flatten();
        let component = |kind: &str| {
            components()
                .find(|c| c["type"] == kind)
                .unwrap_or(&Value::Null)
        };
        let Some((vfx, program)) = components()
            .filter(|c| c["type"] == "VfxDefinitionComponent")
            .find_map(|c| {
                c["filename"]
                    .as_str()
                    .filter(|f| !f.is_empty())
                    .map(|f| (c, f))
            })
        else {
            continue;
        };
        let filter = component("UnitSourceSkillFilterComponent")["sourceSkill"]
            .as_str()
            .unwrap_or("");
        if !filter.is_empty() && source_skill != Some(filter) {
            continue;
        }
        let (offset, scale) = transform(component("TransformDefinitionComponent"), path)?;
        picks.push(EntityVfx {
            entity: e["name"].as_str().unwrap_or("").to_string(),
            program: program.to_string(),
            offset,
            scale,
            track: component("TrackReleasePointDefinitionComponent")["transitionTime"]
                .as_f64()
                .map(|v| v as f32),
            hard_kill: vfx["hardKillOnDestroy"].as_bool().unwrap_or(false),
        });
    }
    Ok(picks)
}

pub(crate) fn overlay_norm_key(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    let mut out = String::with_capacity(lower.len() + 2);
    let mut prev: Option<char> = None;
    for ch in lower.chars() {
        if ch.is_ascii_digit() && prev.is_some_and(|p| !p.is_ascii_digit() && p != '_') {
            out.push('_');
        }
        out.push(ch);
        prev = Some(ch);
    }
    out
}

pub(crate) fn load_overlay_json(
    read: super::cast::Read,
    folder: &str,
    overlay: &str,
) -> Result<(String, Value), String> {
    let ch = folder.trim().to_ascii_lowercase();
    let lower = overlay.trim().to_ascii_lowercase();
    let literal = format!("data/hd/overlays/{ch}/{lower}.json");
    match read(&literal) {
        Ok(bytes) => {
            let def = super::shared_tsv::json(&bytes).map_err(|e| format!("{literal}: {e}"))?;
            Ok((literal, def))
        }
        Err(primary_err) => {
            let norm = overlay_norm_key(&lower);
            if norm != lower {
                let fallback = format!("data/hd/overlays/{ch}/{norm}.json");
                if let Ok(bytes) = read(&fallback) {
                    let def =
                        super::shared_tsv::json(&bytes).map_err(|e| format!("{fallback}: {e}"))?;
                    return Ok((fallback, def));
                }
            }
            Err(primary_err)
        }
    }
}

pub(crate) fn resolve_one(
    def: &Value,
    path: &str,
    source_skill: Option<&str>,
) -> Result<EntityVfx, String> {
    let mut picks = resolve(def, path, source_skill)?;
    match picks.len() {
        0 => Err(format!("{path}: no program")),
        1 => Ok(picks.swap_remove(0)),
        n => {
            let skill = source_skill
                .map(|s| format!(" for {s}"))
                .unwrap_or_default();
            Err(format!("{path}: {n} programs{skill}, selection UNRESOLVED"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const PATH: &str = "data/hd/missiles/test.json";
    const FX: &str = "data/hd/vfx/particles/test/fx_a.particles";

    fn entity(name: &str) -> Value {
        json!({"name": name, "components": [{"type": "VfxDefinitionComponent", "filename": FX}]})
    }

    fn transformed(mut transform: Value) -> Result<EntityVfx, String> {
        transform["type"] = json!("TransformDefinitionComponent");
        let mut e = entity("root");
        e["components"].as_array_mut().unwrap().push(transform);
        resolve_one(&json!({"entities": [e]}), PATH, None)
    }

    #[test]
    fn defaults_and_authored_properties() {
        let mut e = entity("root");
        let default = resolve_one(&json!({"entities": [e]}), PATH, None).unwrap();
        assert_eq!(
            default,
            EntityVfx {
                entity: "root".into(),
                program: FX.into(),
                offset: [0.0; 3],
                scale: 1.0,
                track: None,
                hard_kill: false
            }
        );
        assert_eq!(
            transformed(json!({"position": null, "orientation": null, "scale": null})).unwrap(),
            default
        );
        e["components"][0]["hardKillOnDestroy"] = json!(true);
        e["components"].as_array_mut().unwrap().extend([
            json!({"type": "TransformDefinitionComponent", "position": {"x": 1, "y": -2, "z": 3}}),
            json!({"type": "TrackReleasePointDefinitionComponent", "transitionTime": 0.25}),
        ]);
        let pick = resolve_one(&json!({"entities": [e]}), PATH, None).unwrap();
        assert_eq!(
            pick,
            EntityVfx {
                offset: [1.0, -2.0, 3.0],
                track: Some(0.25),
                hard_kill: true,
                ..default
            }
        );
    }

    #[test]
    fn selection_requires_one_program() {
        let def = json!({"entities": [entity("a"), {}, entity("b")]});
        let picks = resolve(&def, PATH, None).unwrap();
        assert_eq!(
            picks.iter().map(|p| p.entity.as_str()).collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert_eq!(
            resolve_one(&def, PATH, None).unwrap_err(),
            format!("{PATH}: 2 programs, selection UNRESOLVED")
        );
        for empty in [
            json!({"entities": []}),
            json!({"entities": [{"components": [{"type": "VfxDefinitionComponent", "filename": ""}]}]}),
        ] {
            assert!(resolve(&empty, PATH, None).unwrap().is_empty());
            assert_eq!(
                resolve_one(&empty, PATH, None).unwrap_err(),
                format!("{PATH}: no program")
            );
        }
    }

    #[test]
    fn filters_use_exact_skill_names() {
        let filtered = |skill: &str| {
            let mut e = entity(skill);
            e["components"]
                .as_array_mut()
                .unwrap()
                .push(json!({"type": "UnitSourceSkillFilterComponent", "sourceSkill": skill}));
            e
        };
        let def = json!({"entities": [filtered("alpha_skill"), filtered("beta_skill"), filtered(""), entity("plain")]});
        let names = |skill| {
            resolve(&def, PATH, skill)
                .unwrap()
                .into_iter()
                .map(|p| p.entity)
                .collect::<Vec<_>>()
        };
        assert_eq!(names(Some("alpha_skill")), ["alpha_skill", "", "plain"]);
        for skill in [None, Some(""), Some("Alpha_skill")] {
            assert_eq!(names(skill), ["", "plain"]);
        }
    }

    #[test]
    fn scale_must_be_positive_finite_and_uniform() {
        let scaled = |[x, y, z]: [f64; 3]| transformed(json!({"scale": {"x": x, "y": y, "z": z}}));
        assert_eq!(scaled([2.5; 3]).unwrap().scale, 2.5);
        assert_eq!(
            scaled([1.5, 1.50005, 1.49996]).unwrap().scale,
            (1.5_f32 + 1.50005 + 1.49996) / 3.0
        );
        for axes in [
            [1.0, 2.0, 1.0],
            [1.0, 1.00008, 1.00016],
            [0.0; 3],
            [-1.0; 3],
            [1e100; 3],
        ] {
            let err = scaled(axes).unwrap_err();
            assert!(err.contains(PATH) && err.contains("scale"));
        }
    }

    #[test]
    fn requires_finite_position_and_identity_orientation() {
        assert!(
            transformed(json!({"position": {"x": 1e100}}))
                .unwrap_err()
                .contains(PATH)
        );
        assert!(transformed(json!({"orientation": {"w": -1}})).is_ok());
        let quarter_turn_component = std::f64::consts::FRAC_1_SQRT_2;
        for [x, y, z, w] in [
            [0.0, quarter_turn_component, 0.0, quarter_turn_component],
            [0.1, 0.0, 0.0, 0.995],
            [0.0; 4],
            [1e100, 0.0, 0.0, 1.0],
        ] {
            let err =
                transformed(json!({"orientation": {"x": x, "y": y, "z": z, "w": w}})).unwrap_err();
            assert!(err.contains(PATH) && err.contains("orientation"));
        }
    }

    #[test]
    fn overlay_norm_key_inserts_underscore_before_digit_runs() {
        assert_eq!(overlay_norm_key("castfx2"), "castfx_2");
        assert_eq!(overlay_norm_key("CastFx12"), "castfx_12");
        assert_eq!(overlay_norm_key("cyclonearmor1front"), "cyclonearmor_1front");
        assert_eq!(overlay_norm_key("fire_cast_2"), "fire_cast_2");
        assert_eq!(overlay_norm_key("1cast"), "1cast");
        assert_eq!(overlay_norm_key("cast_1part2"), "cast_1part_2");
        assert_eq!(overlay_norm_key("plain"), "plain");
    }

    #[test]
    fn load_overlay_json_prefers_literal_and_falls_back_to_norm_key() {
        let literal_body = br#"{"name":"literal","entities":[]}"#.to_vec();
        let fallback_body = br#"{"name":"fallback","entities":[]}"#.to_vec();
        let read_both = |path: &str| match path {
            "data/hd/overlays/common/castfx2.json" => Ok(literal_body.clone()),
            "data/hd/overlays/common/castfx_2.json" => Ok(fallback_body.clone()),
            _ => Err(format!("{path} missing")),
        };
        let (path, def) = load_overlay_json(&read_both, "Common", "CastFx2").unwrap();
        assert_eq!(path, "data/hd/overlays/common/castfx2.json");
        assert_eq!(def["name"], "literal");

        let read_fallback = |path: &str| match path {
            "data/hd/overlays/common/castfx_2.json" => Ok(fallback_body.clone()),
            _ => Err(format!("{path} missing")),
        };
        let (path, def) = load_overlay_json(&read_fallback, "Common", "castfx2").unwrap();
        assert_eq!(path, "data/hd/overlays/common/castfx_2.json");
        assert_eq!(def["name"], "fallback");

        let err = load_overlay_json(&read_fallback, "Common", "fire_cast_2").unwrap_err();
        assert!(err.contains("data/hd/overlays/common/fire_cast_2.json"));
        let err = load_overlay_json(&read_fallback, "Common", "missing9").unwrap_err();
        assert!(err.contains("data/hd/overlays/common/missing9.json"));

        let read_bad_literal = |path: &str| match path {
            "data/hd/overlays/common/castfx2.json" => Ok(b"{bad json".to_vec()),
            "data/hd/overlays/common/castfx_2.json" => Ok(fallback_body.clone()),
            _ => Err(format!("{path} missing")),
        };
        let err = load_overlay_json(&read_bad_literal, "Common", "castfx2").unwrap_err();
        assert!(err.contains("data/hd/overlays/common/castfx2.json"));
    }
}
