//! Registry audit and unknown-function refusal over synthetic tables.
use super::*;
use serde_json::json;
use std::collections::BTreeMap;

const SKILLS: &str = "skill\t*Id\tsrvdofunc\tlob\tsrvmissile\tcltdofunc\n\
    gen_ring\t901\t17\t\t\t\n\
    gen_lob\t902\t\t1\tgenbolt\t\n\
    gen_cast\t903\t\t\tgenbolt\t4242\n";
const MISSILES: &str = "Missile\tVel\tRange\tpCltDoFunc\tpCltHitFunc\n\
    genmiss\t10\t30\t777\t\n\
    genhit\t10\t30\t\t888\n";

fn files() -> BTreeMap<String, Vec<u8>> {
    BTreeMap::from([
        (SKILLS_TXT.to_string(), SKILLS.as_bytes().to_vec()),
        (MISSILES_TXT.to_string(), MISSILES.as_bytes().to_vec()),
        (MISSILES_JSON.to_string(), json!({}).to_string().into_bytes()),
    ])
}

fn resolve(skill: u32) -> Result<GenericPlan, String> {
    let files = files();
    plan(&|rel| files.get(rel).cloned().ok_or(format!("{rel}: missing")), skill, 1)
}

fn missile_layers_of(name: &str) -> Result<Vec<Bound>, String> {
    let files = files();
    let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
    let tables = Tables::read(&read)?;
    let cx = Ctx { read: &read, tables: &tables, skill: tables.skill(901)?, id: 901, name: "gen_ring", lvl: 1 };
    missile_layers(&cx, name)
}

#[test]
fn registry_has_no_duplicate_or_contradicting_ids() {
    assert_eq!(audit(), Vec::<String>::new());
}

#[test]
fn table_creation_covers_the_classic_ids() {
    let (ids, _) = coverage(FuncKind::SrvDo);
    assert!([0, 22, 35, 124].iter().all(|id| ids.contains(id)));
}

#[test]
fn unknown_srvdofunc_names_kind_and_id() {
    assert!(resolve(901).unwrap_err().contains("srvdofunc 17"));
}

const CLT_SKILLS: &str = "skill\t*Id\tsrvdofunc\tsrvmissile\tcltdofunc\tcltmissilea\tcltcalc1\tcalc1\tParam1\tParam2\n\
    server_only\t911\t8\t\t17\tfanarrow\t\t4\t3\t1\n\
    server_only_bare\t912\t17\t\t\tfanarrow\t\t4\t3\t1\n";
const CLT_MISSILES: &str = "Missile\t*ID\tVel\tRange\n\
    fanarrow\t2\t24\t50\n";

fn clt_files() -> BTreeMap<String, Vec<u8>> {
    let entity = json!({"entities": [{"name": "fanarrow0", "components": [{"type": "VfxDefinitionComponent", "filename": "data/hd/vfx/particles/test/fanarrow_0.particles"}]}]});
    BTreeMap::from([
        (SKILLS_TXT.to_string(), CLT_SKILLS.as_bytes().to_vec()),
        (MISSILES_TXT.to_string(), CLT_MISSILES.as_bytes().to_vec()),
        (MISSILES_JSON.to_string(), json!({"fanarrow": "fanarrow"}).to_string().into_bytes()),
        ("data/hd/missiles/fanarrow.json".to_string(), entity.to_string().into_bytes()),
    ])
}

#[test]
fn ported_cltdofunc_drives_a_skill_whose_srvdofunc_is_server_only() {
    let files = clt_files();
    let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
    let gp = plan(&read, 911, 1).unwrap();
    assert!(gp.base.program.ends_with("fanarrow_0.particles"), "{}", gp.base.program);
    assert!(!gp.plans().is_empty());
    let cast = CastInput {
        origin: [0.0; 3],
        target: [20.0, 0.0, 0.0],
        facing: [1.0, 0.0, 0.0],
        release: crate::map_particles::cast::Release { time: 0.5, bone: String::new(), offset: [0.0; 3] },
        release_rel: None,
        clip: "bow_sc".into(),
        clip_s: 1.0,
        caster: None,
        grid: None,
    };
    let units = gp.spawn(&cast).unwrap();
    assert!(!units.is_empty() && units.iter().all(|u| u.program.ends_with("fanarrow_0.particles")));
}

#[test]
fn unported_srvdofunc_without_a_cltdofunc_still_names_the_id() {
    let files = clt_files();
    let err = plan(&|rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing")), 912, 1).err().expect("refused");
    assert!(err.contains("srvdofunc 17"), "{err}");
}

#[test]
fn lob_row_is_claimed_by_lob_creator() {
    let err = resolve(902).unwrap_err();
    assert!(err.contains("genbolt"), "expected LobCreate to claim row 902 and look up genbolt, got: {err}");
}

#[test]
fn unknown_cltdofunc_names_kind_and_id() {
    assert!(resolve(903).unwrap_err().contains("cltdofunc 4242"));
}

#[test]
fn unknown_missile_client_function_names_kind_and_id() {
    let err = missile_layers_of("genmiss").unwrap_err();
    assert!(err.contains("pCltDoFunc 777") && err.contains("genmiss"), "{err}");
}

#[test]
fn unknown_missile_hit_function_names_kind_and_id() {
    let err = missile_layers_of("genhit").unwrap_err();
    assert!(err.contains("pCltHitFunc 888") && err.contains("genhit"), "{err}");
}

#[test]
fn lookup_reports_refusals_with_their_reason() {
    struct Refuser;
    impl CltDo for Refuser {
        fn ids(&self) -> &'static [u32] {
            &[1]
        }
        fn refused(&self) -> &'static [(u32, &'static str)] {
            &[(2, "needs the server")]
        }
        fn plan(&self, _: &Ctx, func: u32) -> Result<Layer, String> {
            Ok(Layer::new(func, ""))
        }
        fn spawn(&self, _: &Layer, _: &GenericPlan, _: &CastInput) -> Result<Vec<EffectUnit>, String> {
            Ok(Vec::new())
        }
    }
    static R: Refuser = Refuser;
    let all = || std::iter::once(&R as &'static dyn CltDo);
    let find = |f| lookup(FuncKind::CltDo, f, all(), |h| h.ids(), |h| h.refused()).map(|_| ());
    assert_eq!(find(1), Ok(()));
    assert_eq!(find(2).unwrap_err(), "cltdofunc 2 refused: needs the server");
    assert!(find(3).unwrap_err().starts_with("cltdofunc 3 not ported"));
}

const KINDS: [FuncKind; 4] = [FuncKind::SrvDo, FuncKind::CltDo, FuncKind::MissDo, FuncKind::MissHit];

#[test]
fn every_function_column_has_ported_ids_and_disjoint_sets() {
    for kind in KINDS {
        let (ported, refused) = coverage(kind);
        let column = kind.column();
        assert!(!ported.is_empty(), "{column}: no ported ids");
        assert!(ported.windows(2).all(|w| w[0] != w[1]), "{column}: duplicate ported id in {ported:?}");
        let ids: Vec<u32> = refused.iter().map(|(id, _)| *id).collect();
        assert!(ids.windows(2).all(|w| w[0] != w[1]), "{column}: duplicate refused id in {ids:?}");
        assert!(ids.iter().all(|id| !ported.contains(id)), "{column}: ported and refused overlap in {ids:?}");
        assert!(refused.iter().all(|(_, why)| !why.trim().is_empty()), "{column}: a refusal without a reason");
    }
}

/// How one failed resolution is accounted for.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Outcome {
    Refused(FuncKind, u32, String),
    NotPorted(FuncKind, u32),
    Diagnostic(String),
    NoVfx(String),
    ClientRemoves(String),
    Parked(String),
    Unexpected(String),
}

fn kind_of(column: &str) -> Option<FuncKind> {
    KINDS.into_iter().find(|k| k.column() == column)
}

/// `<column> <id> refused: <why>` and `<column> <id> not ported...` as the registry lookup words them.
fn classify(err: &str) -> Outcome {
    let words: Vec<&str> = err.split_whitespace().collect();
    let found = words.windows(2).enumerate().find_map(|(i, w)| Some((i, kind_of(w[0].trim_end_matches(':'))?, w[1].parse::<u32>().ok()?)));
    if let Some((i, kind, id)) = found {
        let rest = words[i + 2..].join(" ");
        if let Some(why) = rest.strip_prefix("refused: ") {
            return Outcome::Refused(kind, id, why.to_string());
        }
        if rest.starts_with("not ported") {
            return Outcome::NotPorted(kind, id);
        }
    }
    // Known gaps of the viewer's preview formulas and plans, parked with their cause until a lane owns them.
    const PARKED: [(&str, &str); 3] = [
        ("formula keyword \"stat\" not ported", "formula reads the casting unit's stats (no unit in the viewer)"),
        ("formula keyword \"clc2\" not ported", "formula keyword clc2 has no known meaning"),
        (" has no Range", "the row declares no Range (a zero lifetime)"),
    ];
    if let Some((_, why)) = PARKED.iter().find(|(m, _)| err.contains(m)) {
        return Outcome::Parked(format!("{why}: {err}"));
    }
    if err.contains(": no program") {
        return Outcome::NoVfx(err.to_string());
    }
    if err.contains("(the client removes the missile") {
        return Outcome::ClientRemoves(err.to_string());
    }
    const MISSING: [&str; 7] = ["has no row", "has no entry", "missing", "No such file", "not found", "names no", "not in the game storage"];
    if MISSING.iter().any(|m| err.contains(m)) {
        return Outcome::Diagnostic(err.to_string());
    }
    Outcome::Unexpected(err.to_string())
}

#[test]
fn classify_reads_the_registry_wordings() {
    assert_eq!(classify("srvdofunc 9 refused: needs the server"), Outcome::Refused(FuncKind::SrvDo, 9, "needs the server".into()));
    assert_eq!(classify("missile foo: pCltHitFunc 7 not ported: no generic handler registered"), Outcome::NotPorted(FuncKind::MissHit, 7));
    assert!(matches!(classify("data/hd/missiles/missiles.json has no entry for foo"), Outcome::Diagnostic(_)));
    assert!(matches!(classify("data/hd/missiles/null.json: no program"), Outcome::NoVfx(_)));
    assert!(matches!(classify("missile x: no CltSubMissile1 (the client removes the missile without it)"), Outcome::ClientRemoves(_)));
    assert!(matches!(classify("data/hd/overlays/common/a.json: not in the game storage"), Outcome::Diagnostic(_)));
    assert!(matches!(classify("data/hd/missiles/null.json: no program for Typhoon"), Outcome::NoVfx(_)));
    assert!(matches!(classify("missile x has no Range"), Outcome::Parked(_)));
    assert!(matches!(classify("something else broke"), Outcome::Unexpected(_)));
}

/// Mounts `D2R_MOD_DIR` as the asset overlay of the installed game files, so reads and the retail skill identity see the mod.
fn mod_read() -> impl Fn(&str) -> Result<Vec<u8>, String> {
    let dir = std::env::var_os("D2R_MOD_DIR").map(std::path::PathBuf::from).filter(|d| !d.as_os_str().is_empty()).expect("D2R_MOD_DIR is not set");
    let game = d2r_assets::gamefiles::active().or_else(|| d2r_assets::gamefiles::init_from_env().ok().flatten()).expect("D2R_GAME_FILES: installed game files");
    let manifest = d2_mod::ModManifest::load_from_file(&dir.join("mod.toml")).map_err(|e| format!("{}: {e}", dir.display())).expect("mod.toml");
    let roots = d2_mod::resolve_asset_overlays([(dir.as_path(), &manifest)]).map_err(|e| e.to_string()).expect("asset overlays");
    if !game.has_overlays() {
        game.mount_overlays(&roots).expect("mount the mod overlays");
    }
    move |rel: &str| game.read_io(rel).map_err(|e| format!("{rel}: {e}"))
}

fn names_missile(row: &Row) -> bool {
    row.iter().any(|(col, v)| (col.starts_with("srvmissile") || col.starts_with("cltmissile")) && !v.trim().is_empty())
}

#[test]
#[ignore = "needs D2R_MOD_DIR (mod package dir with mod.toml) and the installed game files via D2R_GAME_FILES"]
fn every_mod_missile_skill_is_ported_or_accounted_for() {
    let read = mod_read();
    let tables = Tables::read(&read).expect("mod skills.txt, missiles.txt and missiles.json");
    let (mut retail, mut ported, mut total) = (0usize, 0usize, 0usize);
    let mut by_class: BTreeMap<String, usize> = BTreeMap::new();
    let mut table: BTreeMap<Outcome, usize> = BTreeMap::new();
    for row in tables.skills.iter().filter(|r| names_missile(r)) {
        let Some(id) = int(row, "*Id").filter(|id| *id >= 0).map(|id| id as u32) else { continue };
        total += 1;
        if d2r_assets::skill_identity::retail(id) {
            retail += 1;
            continue;
        }
        match plan(&read, id, 1) {
            Ok(p) if p.has_visible_presentation() => {
                ported += 1;
                *by_class.entry(row.get("charclass").filter(|c| !c.is_empty()).cloned().unwrap_or_else(|| "none".into())).or_default() += 1;
            }
            Ok(p) => *table.entry(Outcome::Diagnostic(format!("skill {id} {}: plan has no program", p.name))).or_default() += 1,
            Err(e) => *table.entry(classify(&e)).or_default() += 1,
        }
    }
    let first = tables.skills.first().expect("skills.txt has rows");
    let cx = Ctx { read: &read, tables: &tables, skill: first, id: 0, name: "", lvl: 1 };
    let entities: Vec<&String> = tables.map.as_object().into_iter().flatten().filter(|(_, v)| v.is_string()).map(|(k, _)| k).collect();
    let mut entity_rows = 0usize;
    for name in entities.into_iter().filter(|n| tables.missile(n).is_ok()) {
        entity_rows += 1;
        if let Err(e) = missile_layers(&cx, name) {
            *table.entry(classify(&e)).or_default() += 1;
        }
    }
    println!("skills naming a missile: {total} (retail {retail}, generic ok {ported}); overlay missile entities resolved to rows: {entity_rows}");
    println!("generic ok by charclass: {by_class:?}");
    let group = |f: fn(&Outcome) -> bool| table.iter().filter(|(o, _)| f(o)).map(|(_, n)| n).sum::<usize>();
    println!(
        "refused {}, no-vfx {}, client-removes {}, parked {}, missing-mod-asset {}",
        group(|o| matches!(o, Outcome::Refused(..) | Outcome::NotPorted(..))),
        group(|o| matches!(o, Outcome::NoVfx(_))),
        group(|o| matches!(o, Outcome::ClientRemoves(_))),
        group(|o| matches!(o, Outcome::Parked(_))),
        group(|o| matches!(o, Outcome::Diagnostic(_))),
    );
    println!("{:<8} {:<11} {:>5}  reason", "kind", "func id", "rows");
    for (outcome, rows) in &table {
        match outcome {
            Outcome::Refused(k, id, why) => println!("refused  {:<11} {id:>5}  {rows} rows: {why}", k.column()),
            Outcome::NotPorted(k, id) => println!("unmapped {:<11} {id:>5}  {rows} rows: not ported", k.column()),
            Outcome::Diagnostic(d) => println!("missing  {:<11} {:>5}  {rows} rows: {d}", "-", "-"),
            Outcome::NoVfx(d) => println!("no-vfx   {:<11} {:>5}  {rows} rows: {d}", "-", "-"),
            Outcome::Parked(d) => println!("parked   {:<11} {:>5}  {rows} rows: {d}", "-", "-"),
            Outcome::ClientRemoves(d) => println!("removed  {:<11} {:>5}  {rows} rows: {d}", "-", "-"),
            Outcome::Unexpected(d) => println!("UNEXPECTED {rows} rows: {d}"),
        }
    }
    let unexpected: Vec<&Outcome> = table.keys().filter(|o| matches!(o, Outcome::Unexpected(_))).collect();
    assert!(unexpected.is_empty(), "unexpected failures on ported or unclassified ids: {unexpected:#?}");
    let overlap: Vec<&Outcome> = table.keys().filter(|o| matches!(o, Outcome::Refused(k, id, _) if coverage(*k).0.contains(id))).collect();
    assert!(overlap.is_empty(), "refusal of a family-ported id: {overlap:#?}");
    assert_eq!(audit(), Vec::<String>::new());
}

const GAP_SKILLS: &str = "skill\t*Id\tsrvdofunc\tlob\tprogressive\tcltdofunc\tsrvmissilea\tcltmissilea\tcltmissileb\n\
    periodic_idol\t921\t124\t\t\t\tidol\t\tidol\n\
    periodic_idol_client\t922\t124\t\t\t\t\t\tidol\n\
    periodic_idol_lob\t923\t124\t1\t\t\tidol\t\t\n\
    spider_self\t924\t101\t\t\t57\t\tspider_missile\t\n\
    spider_trail\t925\t101\t\t\t57\t\tspider_dropper\t\n\
    charge_nova\t926\t35\t\t1\t\tcharge_bolt\tcharge_bolt\t\n\
    charge_nova_server\t927\t35\t\t1\t\tcharge_bolt\t\t\n\
    charge_nova_lob\t928\t35\t1\t1\t\tcharge_bolt\tcharge_bolt\t\n\
    spider_server\t929\t35\t\t\t\t\tspider_missile\t\n\
    spider_chain\t930\t35\t\t\t\t\tspider_a\t\n";
const GAP_MISSILES: &str = "Missile\t*ID\tCelFile\tVel\tRange\tpCltDoFunc\tCltParam1\tCltSubMissile1\tpCltHitFunc\tCltHitSubMissile1\n\
    idol\t1\tnull\t0\t1\t1\t\t\t30\tcreator_bolt\n\
    creator_bolt\t2\t\t12\t20\t1\t\t\t\t\n\
    spider_missile\t3\t\t6\t80\t15\t3\tspider_missile\t\t\n\
    spider_dropper\t4\t\t6\t80\t15\t3\tweb\t\t\n\
    web\t5\t\t0\t10\t1\t\t\t\t\n\
    charge_bolt\t6\t\t10\t45\t1\t\t\t\t\n\
    spider_a\t7\t\t6\t80\t15\t1\tspider_b\t\t\n\
    spider_b\t8\t\t6\t80\t15\t1\tweb\t\t\n";

fn gap_plan(skill: u32) -> Result<GenericPlan, String> {
    let entity = |name: &str| json!({"entities": [{"name": "root", "components": [{"type": "VfxDefinitionComponent", "filename": format!("data/hd/vfx/particles/test/{name}.particles")}]}]}).to_string().into_bytes();
    let names = ["creator_bolt", "spider_missile", "spider_dropper", "web", "charge_bolt", "spider_a", "spider_b"];
    let map: serde_json::Map<_, _> = names.iter().map(|n| (n.to_string(), json!(n))).collect();
    let mut files = BTreeMap::from([
        (SKILLS_TXT.to_string(), GAP_SKILLS.as_bytes().to_vec()),
        (MISSILES_TXT.to_string(), GAP_MISSILES.as_bytes().to_vec()),
        (MISSILES_JSON.to_string(), serde_json::Value::Object(map).to_string().into_bytes()),
    ]);
    files.extend(names.iter().map(|n| (format!("data/hd/missiles/{n}.json"), entity(n))));
    plan(&|rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing")), skill, 1)
}

fn gap_units(skill: u32) -> Vec<EffectUnit> {
    let cast = CastInput {
        origin: [101.0, 0.0, 101.0],
        target: [141.0, 0.0, 101.0],
        facing: [1.0, 0.0, 0.0],
        release: crate::map_particles::cast::Release { time: 0.2, bone: String::new(), offset: [0.0; 3] },
        release_rel: None,
        clip: String::new(),
        clip_s: 1.0,
        caster: None,
        grid: None,
    };
    let units = gap_plan(skill).unwrap().spawn(&cast).unwrap();
    assert!(units.iter().any(EffectUnit::is_visible), "skill {skill}");
    units
}

fn count(units: &[EffectUnit], missile: &str) -> usize {
    units.iter().filter(|u| u.is_visible() && u.missile.as_deref() == Some(missile)).count()
}

#[test]
fn a_periodic_idol_shows_what_it_creates() {
    for skill in [921, 922] {
        assert!(count(&gap_units(skill), "creator_bolt") > 0, "skill {skill}");
    }
    assert!(gap_plan(923).unwrap_err().contains("lob"));
}

#[test]
fn a_self_naming_spider_missile_flies_with_bounded_copies() {
    for skill in [924, 929] {
        let units = gap_units(skill);
        assert_eq!(count(&units, "spider_missile"), 1 + 26, "the flight and one copy every 3 of 80 frames, skill {skill}");
        assert!(units.iter().any(|u| u.motion.speed_at(0.0) > 0.0));
    }
}

#[test]
fn a_spider_missile_drops_its_sub_missile_periodically() {
    let units = gap_units(925);
    assert_eq!((count(&units, "spider_dropper"), count(&units, "web")), (1, 26));
}

#[test]
fn a_charge_launch_without_cltdofunc_flies_along_the_facing() {
    for skill in [926, 927] {
        let units = gap_units(skill);
        assert_eq!(count(&units, "charge_bolt"), 1, "skill {skill}");
        let (shift, _) = units[0].motion.path(1.0);
        assert!(shift[0] > 0.0 && shift[2].abs() < 1e-3, "{shift:?}");
    }
    assert!(gap_plan(928).unwrap_err().contains("lob"));
}

#[test]
fn a_multiplicative_spider_chain_is_rejected_during_planning() {
    let err = gap_plan(930).unwrap_err();
    assert!(err.contains("exceeds cap"), "{err}");
}
