//! SrvDo065 pulse scheduling and eligible recipients for Might and the elemental resistance auras.
use super::{Roster, Tsv, UnitRegistry, nav, xz};
use std::collections::BTreeSet;
#[cfg(feature = "map-viewer")]
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(feature = "map-viewer")]
static ENTRIES: AtomicU64 = AtomicU64::new(0);

#[cfg(feature = "map-viewer")]
pub(crate) fn selected() {
    ENTRIES.fetch_add(1, Ordering::Relaxed);
}

pub(super) struct Rules {
    period: u64,
    radius: [i32; 2],
    damage: [i32; 2],
}

impl Rules {
    fn read(skills: &Tsv) -> Option<Self> {
        if !crate::skill_identity::retail(98) {
            return None;
        }
        let row = skills.rows.iter().find(|r| skills.get(r, "*Id") == "98")?;
        let value = |key| skills.get(row, key);
        if ![
            ("skill", "Might"),
            ("srvdofunc", "65"),
            ("aurafilter", "73731"),
            ("aurastate", "might"),
            ("auratargetstate", "might"),
            ("aurarangecalc", "ln12"),
            ("aurastat1", "damagepercent"),
            ("aurastatcalc1", "ln34"),
            ("immediate", "1"),
        ]
        .into_iter()
        .all(|(key, expected)| value(key) == expected)
        {
            return None;
        }
        Some(Self {
            period: value("perdelay").parse::<u64>().ok()?.max(5),
            radius: [value("Param1").parse().ok()?, value("Param2").parse().ok()?],
            damage: [value("Param3").parse().ok()?, value("Param4").parse().ok()?],
        })
    }
}

fn eligible_kinds(mons: &Tsv, sizes: &Tsv) -> BTreeSet<String> {
    if !["noAura", "npc", "MonStatsEx"]
        .iter()
        .all(|key| mons.has(key))
    {
        return BTreeSet::new();
    }
    let attackable: BTreeSet<_> = sizes
        .rows
        .iter()
        .filter(|r| sizes.get(r, "isAtt") == "1")
        .map(|r| sizes.get(r, "Id"))
        .collect();
    mons.rows
        .iter()
        .filter(|r| {
            matches!(mons.get(r, "npc"), "" | "0")
                && matches!(mons.get(r, "noAura"), "" | "0")
                && attackable.contains(mons.get(r, "MonStatsEx"))
        })
        .map(|r| mons.get(r, "Id").to_owned())
        .collect()
}

#[derive(Default)]
pub(super) struct Source {
    rules: Option<Rules>,
    eligible: BTreeSet<String>,
    entry: Option<u64>,
    next: u64,
    last: u64,
}

#[derive(Default)]
pub(super) struct Recipient {
    expires: u64,
    rank: i32,
    percent: i32,
}

impl Recipient {
    pub(super) fn percent(&self, frame: u64) -> i32 {
        if frame < self.expires {
            self.percent
        } else {
            0
        }
    }
}

impl Roster {
    pub fn load_might(&mut self, skills: &[u8], monsters: &[u8], sizes: &[u8]) {
        self.might = Source {
            rules: Rules::read(&Tsv::parse(skills)),
            eligible: eligible_kinds(&Tsv::parse(monsters), &Tsv::parse(sizes)),
            ..Default::default()
        };
    }

    #[cfg(feature = "map-viewer")]
    pub(super) fn tick_paladin_auras(&mut self, reg: &mut UnitRegistry, owner: [f32; 3]) {
        let id = crate::classfx::selected_aura();
        let retail = crate::skill_identity::retail(id);
        let source = &mut self.might;
        let resistance = retail
            .then(|| crate::classfx::paladin_resistance::rule(id))
            .flatten();
        // CL1.skill-103: Thorns has the same recipient rules (aurafilter 73731, `ln12` range, perdelay).
        let thorns = retail && id == crate::classfx::paladin_thorns::ID;
        let settings = if retail && id == 98 {
            source.rules.as_ref().map(|r| (r.radius, r.period))
        } else if thorns {
            crate::classfx::paladin_thorns::area()
        } else {
            resistance.map(|r| (r.radius, r.period))
        };
        let entry = settings
            .filter(|_| crate::map_player_hit::player_life().is_some_and(|p| p.life256 > 0))
            .map(|_| ENTRIES.load(Ordering::Relaxed));
        if reg.frame < source.last {
            source.entry = None;
            for pet in &mut self.pets {
                pet.might = Recipient::default();
                pet.thorns = Default::default();
                if let Some(u) = self.actors.unit_mut(pet.id) {
                    u.resistance_auras = None;
                }
            }
        }
        source.last = reg.frame;
        let previous = std::mem::replace(&mut source.entry, entry);
        if entry.is_none() {
            return;
        }
        if previous != entry {
            source.next = reg.frame;
        }
        if source.next > reg.frame {
            return;
        }
        let Some(rank) = reg.damage_tables().map(|t| t.level).filter(|r| *r > 0) else {
            source.entry = None;
            return;
        };
        let (radius, period) = settings.unwrap();
        let radius = i64::from(radius[0] + (rank - 1) * radius[1]);
        let percent = source
            .rules
            .as_ref()
            .map_or(0, |r| r.damage[0] + (rank - 1) * r.damage[1]);
        let [cx, cy] = nav::cell_of(xz(owner));
        // A late host tick needs only the most recent due refresh for this position.
        let frame = source.next + (reg.frame - source.next) / period * period;
        source.next = frame.div_ceil(period) * period + 1;
        let eligible = |unit: &crate::map_units::Unit| {
            let [x, y] = nav::cell_of(xz(unit.pos));
            let dx = i64::from(x) - i64::from(cx);
            let dy = i64::from(y) - i64::from(cy);
            unit.live()
                && unit.hp256 > 0
                && source.eligible.contains(&unit.monstats)
                && !crate::corpse::in_town(reg, unit.pos)
                && dx * dx + dy * dy <= radius * radius
        };
        let pet_frame = self.actors.frame;
        for pet in &mut self.pets {
            let Some(u) = self.actors.unit_mut(pet.id).filter(|u| eligible(u)) else {
                continue;
            };
            if let Some(rule) = resistance {
                u.resistance_auras.get_or_insert_default().refresh(
                    rule,
                    rank,
                    u.life_generation,
                    pet_frame,
                    pet_frame + (source.next + 1 - reg.frame),
                );
            } else if thorns {
                pet.thorns.refresh(rank, frame, source.next + 1);
            } else if pet.might.expires <= frame || pet.might.rank <= rank {
                pet.might = Recipient {
                    rank,
                    percent,
                    expires: source.next + 1,
                };
            }
        }
        if reg.has_converted {
            let ids: Vec<_> = reg
                .units()
                .iter()
                .filter(|u| u.converted() && eligible(u))
                .map(|u| u.id)
                .collect();
            for id in ids {
                if thorns {
                    // UNRESOLVED (CL1.skill-103): Thorns on converted monsters; they must not get Might stats.
                    continue;
                }
                let u = reg.unit_mut(id).unwrap();
                if let Some(rule) = resistance {
                    u.resistance_auras.get_or_insert_default().refresh(
                        rule,
                        rank,
                        u.life_generation,
                        frame,
                        source.next + 1,
                    );
                } else if u
                    .conversion_might
                    .is_none_or(|a| a.until <= frame || a.rank <= rank)
                {
                    u.conversion_might = Some(crate::map_units::conversion::Might {
                        generation: u.life_generation,
                        rank,
                        percent,
                        until: source.next + 1,
                    });
                }
            }
        }
    }
}
