//! Character Sheet hover tooltips: vanilla combat figures and their text. Pure functions, no drawing.

use d2r_bestiary::Tables;
use d2r_bestiary::tsv::Tsv;

pub use d2r_bestiary::Tables as BestiaryTables;

use crate::character_panel::format_string;

/// The tables the combat tooltips read: monstats.txt and monlvl.txt.
pub fn monster_tables(monstats: &[u8], monlvl: &[u8]) -> Tables {
    let mut tables = Tables::default();
    tables.monstats = Tsv::parse(monstats);
    tables.monlvl = Tsv::parse(monlvl);
    tables
}

/// Percent chance of an attack to land, `5..=95`; a negative rating or defense moves to the other side.
pub fn chance_to_hit(attack_rating: i32, defense: i32, attacker_level: i32, defender_level: i32) -> i32 {
    let (mut ar, mut def) = (i64::from(attack_rating), i64::from(defense));
    if ar < 0 {
        def -= ar;
        ar = 0;
    }
    if def < 0 {
        ar -= def;
        def = 0;
    }
    let ratio = if ar + def == 0 { 100 } else { ar * 100 / (ar + def) };
    let levels = (i64::from(attacker_level) + i64::from(defender_level)).max(1);
    (2 * i64::from(attacker_level) * ratio / levels).clamp(5, 95) as i32
}

/// The monster's attack rating: A1, else A2, else S1.
pub fn monster_attack_rating(a1th: i32, a2th: i32, s1th: i32) -> i32 {
    [a1th, a2th].into_iter().find(|&th| th > 0).unwrap_or(s1th)
}

/// Classic (non-expansion) Nightmare and Hell lower a hostile monster's `(defense, attack rating)`.
pub fn classic_difficulty_scaled(defense: i32, attack_rating: i32, difficulty: u8, expansion: bool, ally: bool) -> (i32, i32) {
    if expansion || difficulty == 0 || ally {
        return (defense, attack_rating);
    }
    ((i64::from(defense) * 10 / 12) as i32, (i64::from(attack_rating) * 10 / 15) as i32)
}

/// `(defense, attack rating)` of monstats row `class` at monster level `level`.
pub fn monster_defense_and_attack_rating(tables: &Tables, class: usize, difficulty: u8, level: i32, l_columns: bool, expansion: bool) -> (i32, i32) {
    let stats = tables.stats_at(class, usize::from(difficulty), level, l_columns);
    let to_hit = |mode: &str| stats.attacks.iter().find(|a| a.mode == mode).map_or(0, |a| a.to_hit);
    let attack_rating = monster_attack_rating(to_hit("A1"), to_hit("A2"), to_hit("S1"));
    let ally = tables.monstats.int(class, "Align") == 1;
    classic_difficulty_scaled(stats.defense, attack_rating, difficulty, expansion, ally)
}

/// The player figures block chance comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BlockStats {
    pub has_shield: bool,
    /// Total `toblock` of the equipment and skills.
    pub to_block: i32,
    /// The class block factor (charstats `BlockFactor`).
    pub block_factor: i32,
    pub dexterity: i32,
    pub level: i32,
    pub expansion: bool,
    /// Dual-claw passive weapon block, `0` without it; used only without a shield.
    pub weapon_block_pct: i32,
}

/// Percent chance to block, `0..=75`.
pub fn chance_to_block(stats: BlockStats) -> i32 {
    if !stats.has_shield {
        return stats.weapon_block_pct.clamp(0, 75);
    }
    let base = i128::from(stats.to_block) + i128::from(stats.block_factor);
    let chance = if stats.expansion {
        base * (i128::from(stats.dexterity) - 15) / (2 * i128::from(stats.level.max(1)))
    } else {
        base
    };
    chance.clamp(0, 75) as i32
}

/// The monster the combat tooltips are measured against.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Monster<'a> {
    pub name: &'a str,
    pub level: i32,
    pub defense: i32,
    pub attack_rating: i32,
}

/// Localized formats; `None` (or an unresolved key) uses the vanilla English text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CombatTemplates<'a> {
    /// `charmonsterX`: `%s: %d%%`
    pub monster_line: Option<&'a str>,
    /// `charavghit`
    pub average_hit: Option<&'a str>,
    /// `charmontohit1X`: monster name, chance
    pub to_be_hit: Option<&'a str>,
    /// `charmontohit2X`: block, monster name, chance
    pub block_and_to_be_hit: Option<&'a str>,
}

/// Localized resistance breakdown formats, as [`CombatTemplates`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ResistanceTemplates<'a> {
    /// `TooltipResistanceMaximum`
    pub maximum: Option<&'a str>,
    /// `TooltipResistanceDifficultyPenalty`
    pub difficulty_penalty: Option<&'a str>,
    /// `TooltipResistanceBonus`
    pub bonus: Option<&'a str>,
}

fn template<'a>(provided: Option<&'a str>, vanilla: &'a str) -> &'a str {
    provided.filter(|t| !t.is_empty() && !t.starts_with('@')).unwrap_or(vanilla)
}

/// The player's chance to hit `monster`; `None` without a monster or an attack rating.
pub fn attack_rating_tooltip(monster: Option<Monster<'_>>, player_level: i32, attack_rating: i32, templates: CombatTemplates<'_>) -> Option<String> {
    let monster = monster.filter(|m| !m.name.is_empty() && attack_rating > 0)?;
    let chance = chance_to_hit(attack_rating, monster.defense, player_level, monster.level);
    let line = format_string(template(templates.monster_line, "%s: %d%%"), &[monster.name.to_string(), chance.to_string()]);
    Some(format!("{line}\n{}", template(templates.average_hit, "Average chance to hit")))
}

/// Block chance (when any) and `monster`'s chance to hit the player.
pub fn defense_tooltip(
    monster: Option<Monster<'_>>,
    player_level: i32,
    defense: i32,
    armorclass_vs_hth: i32,
    block_pct: i32,
    templates: CombatTemplates<'_>,
) -> Option<String> {
    let monster = monster.filter(|m| !m.name.is_empty())?;
    let effective = defense.saturating_add(armorclass_vs_hth);
    let chance = chance_to_hit(monster.attack_rating, effective, monster.level, player_level).to_string();
    let name = monster.name.to_string();
    Some(if block_pct > 0 {
        let format = template(templates.block_and_to_be_hit, "Chance to Block: %d%%\nAverage chance %s will hit you: %d%%");
        format_string(format, &[block_pct.to_string(), name, chance])
    } else {
        format_string(template(templates.to_be_hit, "Average chance %s will hit you: %d%%"), &[name, chance])
    })
}

/// Cap bonus, difficulty penalty and item bonus lines, in that order; `None` when none applies.
pub fn resistance_tooltip(max_bonus: i32, difficulty_penalty: i32, raw_total: i32, templates: ResistanceTemplates<'_>) -> Option<String> {
    let line = |provided, vanilla, value: i32| format_string(template(provided, vanilla), &[value.to_string()]);
    let mut lines = Vec::new();
    if max_bonus > 0 {
        lines.push(line(templates.maximum, "Max: %+d%%", max_bonus));
    }
    if difficulty_penalty != 0 {
        lines.push(line(templates.difficulty_penalty, "Difficulty Penalty: %d%%", difficulty_penalty));
    }
    if raw_total > 0 && (difficulty_penalty != 0 || raw_total > 75i32.saturating_add(max_bonus)) {
        lines.push(line(templates.bonus, "Bonus: %+d%%", raw_total));
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// `TooltipBaseValue` for a value raised above its base.
pub fn base_value_tooltip(current: u32, base: u32, localized: Option<&str>) -> Option<String> {
    (current > base).then(|| format_string(template(localized, "Base Value: %d"), &[base.to_string()]))
}

#[cfg(test)]
#[path = "character_tooltips/tests.rs"]
mod tests;
