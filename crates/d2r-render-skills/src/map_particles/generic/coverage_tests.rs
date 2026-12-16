//! Registry audit and unknown-function refusal over synthetic tables.
use super::*;
use serde_json::json;
use std::collections::BTreeMap;

const SKILLS: &str = "skill\t*Id\tsrvdofunc\tlob\tsrvmissile\tcltdofunc\n\
    gen_ring\t901\t17\t\tgenbolt\t\n\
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
    assert!(ids.contains(&0) && ids.contains(&22));
}

#[test]
fn unknown_srvdofunc_names_kind_and_id() {
    assert!(resolve(901).unwrap_err().contains("srvdofunc 17"));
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
