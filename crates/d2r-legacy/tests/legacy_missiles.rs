//! Unit and installed-CASC verification tests for classic 2D table-driven
//! skill & missile simulation (`d2r_legacy::missiles`).

use d2r_assets::gamefiles;
use d2r_legacy::dc6::{Dc6, Dc6Frame};
use d2r_legacy::missiles::{
    delta_to_missile_dir, dir64_to_unit_vec, quantize_dir64, LegacyMissileSim,
    LegacyMissileSpriteCache, LegacyMissileTable, LegacySkillCastTable, MissileMotionKind,
    SkillCastRequest, LEGACY_TICK_DT,
};
use d2r_legacy::renderer::{
    LegacyActorSprite, LegacyBlendMode, LegacyRenderConfig, LegacyRenderer, LegacyResolution,
    LegacyScene,
};
use std::collections::HashSet;
use std::sync::Arc;

const SAMPLE_MISSILES_TSV: &str = concat!(
    "Missile\t*ID\tpCltDoFunc\tpCltHitFunc\tVel\tMaxVel\tAccel\tRange\tLevRange\tLight\tRed\tGreen\tBlue\tInitSteps\tActivate\tLoopAnim\tCelFile\tAnimLen\tAnimSpeed\tRandStart\tSubLoop\tSubStart\tSubStop\tClientSend\tCltSrcTown\tAlwaysExplode\tTrans\tNumDirections\tExplosionMissile\tCltSubMissile1\tCltSubMissile2\tCltSubMissile3\tCltHitSubMissile1\tCltHitSubMissile2\tCltHitSubMissile3\tCltHitSubMissile4\n",
    "firebolt\t58\t1\t0\t20\t20\t0\t50\t0\t7\t255\t178\t64\t1\t0\t1\tFirebolt\t5\t16\t0\t0\t0\t0\t0\t0\t0\t1\t16\tfireexplode\t\t\t\t\t\t\t\n",
    "fireexplode\t29\t1\t0\t0\t0\t0\t12\t0\t7\t255\t178\t64\t0\t0\t0\tFireArrowExplode2\t12\t16\t5\t0\t0\t0\t0\t0\t0\t1\t1\t\t\t\t\t\t\t\t\n",
    "fireball\t62\t1\t1\t20\t20\t0\t50\t0\t7\t255\t178\t64\t1\t0\t1\tFireball\t5\t16\t0\t0\t0\t0\t0\t0\t1\t1\t16\texplodingarrowexp\t\t\t\tfireexplosion2\t\t\t\n",
    "fireexplosion2\t265\t1\t0\t0\t0\t0\t12\t0\t7\t255\t178\t64\t0\t0\t0\tFireArrowExplode2\t12\t16\t0\t0\t0\t0\t0\t0\t0\t1\t1\t\t\t\t\t\t\t\t\n",
    "explodingarrowexp\t42\t1\t0\t0\t0\t0\t16\t0\t9\t255\t178\t64\t0\t0\t0\tExpArrowExplode\t16\t16\t0\t0\t0\t0\t0\t0\t0\t1\t1\t\t\t\t\t\t\t\t\n",
    "glacialspike\t96\t1\t14\t16\t16\t0\t40\t0\t5\t81\t81\t255\t1\t0\t1\tGlacialSpike\t6\t16\t0\t0\t0\t0\t0\t0\t1\t1\t16\t\t\t\t\tfreezingarrowexp1\tfreezingarrowexp2\t\t\n",
    "freezingarrowexp1\t88\t1\t0\t0\t0\t0\t16\t0\t5\t81\t81\t255\t0\t0\t0\tFreezeExplodeCenter\t15\t16\t0\t0\t0\t0\t0\t0\t0\t1\t1\t\t\t\t\t\t\t\t\n",
    "freezingarrowexp2\t89\t1\t0\t8\t8\t0\t16\t0\t5\t81\t81\t255\t0\t0\t0\tFreezeExplodeEjecta\t15\t16\t0\t0\t0\t0\t0\t0\t0\t1\t8\t\t\t\t\t\t\t\t\n",
    "nova\t90\t1\t10\t24\t24\t-1000\t13\t0\t0\t255\t255\t255\t0\t0\t0\tElectricNova\t13\t16\t0\t0\t0\t0\t0\t0\t0\t1\t16\t\t\t\t\t\t\t\t\n",
    "frostnova\t119\t1\t10\t24\t24\t-1000\t14\t0\t0\t81\t81\t255\t0\t0\t0\tFrostNova\t14\t16\t0\t0\t0\t0\t0\t0\t0\t1\t16\t\t\t\t\t\t\t\t\n",
    "poisonnova\t118\t1\t0\t12\t12\t0\t30\t0\t0\t0\t255\t0\t0\t0\t0\tpoisonNova\t30\t16\t0\t0\t0\t0\t0\t0\t0\t1\t32\t\t\t\t\t\t\t\t\n",
    "warcry\t235\t1\t10\t12\t12\t-600\t16\t0\t0\t192\t192\t192\t1\t0\t0\tWarcryShockwave\t16\t16\t0\t0\t0\t0\t0\t0\t0\t1\t32\t\t\t\t\t\t\t\t\n",
    "chargedbolt\t56\t1\t10\t12\t12\t0\t98\t0\t3\t255\t255\t255\t1\t0\t1\tChargedBolt\t10\t16\t0\t1\t2\t8\t0\t0\t0\t1\t16\t\t\t\t\t\t\t\t\n",
    "lightningbolt\t98\t8\t0\t30\t30\t0\t25\t0\t4\t255\t255\t255\t0\t0\t1\tnull\t2\t16\t0\t0\t0\t0\t0\t0\t0\t1\t1\t\tlightninghit\t\t\t\t\t\t\n",
    "chainlightning\t93\t8\t16\t30\t30\t0\t25\t0\t4\t255\t255\t255\t0\t0\t1\tLightningStrike\t8\t16\t0\t0\t0\t0\t0\t0\t0\t1\t32\t\tlightninghit\t\t\t\t\t\t\n",
    "lightninghit\t99\t1\t10\t0\t0\t0\t12\t0\t3\t255\t255\t255\t0\t0\t1\tLightningStrike\t8\t16\t0\t1\t0\t7\t0\t0\t0\t1\t32\t\t\t\t\t\t\t\t\n",
    "meteorcenter\t101\t9\t18\t0\t0\t0\t60\t0\t4\t255\t64\t64\t0\t0\t1\tMeteorTargetIndicator\t17\t16\t0\t0\t0\t0\t1\t0\t1\t1\t1\t\tmeteor\tmeteortail\t\tmeteorexplode\twhitelightmissile\tfiremedium\t\n",
    "meteor\t100\t1\t0\t0\t0\t0\t60\t0\t0\t0\t0\t0\t0\t0\t1\tMeteor\t12\t16\t0\t0\t0\t0\t1\t0\t0\t0\t1\t\t\t\t\t\t\t\t\n",
    "meteortail\t102\t1\t0\t0\t0\t0\t60\t0\t0\t0\t0\t0\t0\t0\t1\tMeteorTail\t12\t16\t0\t0\t0\t0\t0\t0\t0\t1\t1\t\t\t\t\t\t\t\t\n",
    "meteorexplode\t103\t1\t0\t0\t0\t0\t16\t0\t13\t255\t178\t64\t0\t0\t0\tExpArrowExplode\t16\t16\t0\t0\t0\t0\t0\t0\t0\t1\t1\t\t\t\t\t\t\t\t\n",
    "meteorfire\t240\t5\t0\t0\t0\t0\t90 + (lvl * 25)\t0\t3\t255\t178\t64\t0\t0\t1\tgroundFireMedium\t37\t16\t0\t1\t12\t36\t1\t12\t0\t1\t1\t\t\t\t\t\t\t\t\n",
    "blizzardcenter\t158\t13\t0\t0\t0\t0\t100\t0\t9\t81\t81\t255\t0\t0\t1\tnull\t2\t16\t0\t0\t0\t0\t0\t0\t0\t1\t1\t\tblizzard1\tblizzard4\t\t\t\t\t\n",
    "blizzard1\t159\t1\t19\t0\t0\t0\t9\t0\t0\t0\t0\t0\t0\t0\t1\ticestormfallvar01\t6\t16\t0\t0\t0\t0\t0\t0\t1\t1\t1\t\t\t\t\tblizzardexplode1\tblizzardexplode3\t\t\n",
    "blizzard4\t162\t1\t19\t0\t0\t0\t9\t0\t0\t0\t0\t0\t0\t0\t1\tBlizzard\t8\t16\t0\t0\t0\t0\t0\t0\t1\t1\t1\t\t\t\t\tblizzardexplode1\tblizzardexplode3\t\t\n",
    "blizzardexplode1\t163\t1\t0\t0\t0\t0\t6\t0\t0\t0\t0\t0\t0\t0\t0\ticestormimpactvar01\t6\t16\t0\t0\t0\t0\t0\t0\t0\t1\t1\t\t\t\t\t\t\t\t\n",
    "blizzardexplode3\t165\t1\t0\t0\t0\t0\t6\t0\t0\t0\t0\t0\t0\t0\t0\ticestormimpactvar02\t6\t16\t0\t0\t0\t0\t0\t0\t0\t1\t1\t\t\t\t\t\t\t\t\n",
    "firewallmaker\t68\t6\t0\t12\t12\t0\t7\t2\t8\t255\t178\t64\t0\t0\t1\tgroundFireBig\t2\t16\t0\t1\t1\t2\t0\t0\t0\t1\t1\t\tfirewall\tfiresmall\tfiremedium\t\t\t\t\n",
    "firewall\t69\t5\t0\t0\t0\t0\t90\t0\t5\t255\t178\t64\t0\t0\t1\tgroundFireBig\t37\t16\t0\t1\t12\t36\t1\t12\t0\t1\t1\t\t\t\t\t\t\t\t\n",
    "blaze\t67\t5\t0\t0\t0\t0\t90 + (lvl * 25)\t0\t5\t255\t178\t64\t0\t0\t1\tgroundFireBig\t37\t16\t0\t1\t12\t36\t0\t0\t0\t1\t1\t\t\t\t\t\t\t\t\n",
    "infernoflame1\t60\t1\t0\t12\t12\t0\t30\t0\t5\t255\t178\t64\t1\t0\t0\tFlamethrower\t15\t16\t0\t0\t0\t0\t0\t0\t0\t1\t1\t\t\t\t\t\t\t\t\n",
    "infernoflame2\t61\t1\t0\t12\t12\t0\t30\t0\t5\t255\t178\t64\t1\t0\t0\tFlamethrower2\t15\t16\t0\t0\t0\t0\t0\t0\t0\t1\t1\t\t\t\t\t\t\t\t\n",
    "blessedhammer\t92\t1\t0\t18\t30\t250\t120\t0\t5\t222\t222\t255\t0\t0\t1\tblessedhammer\t6\t16\t6\t0\t0\t0\t0\t8\t0\t1\t16\t\t\t\t\t\t\t\t\n",
    "frozenorb\t260\t19\t30\t10\t10\t0\t30\t0\t6\t81\t81\t255\t1\t0\t1\tIceOrb\t16\t16\t0\t0\t0\t0\t0\t0\t1\t1\t1\t\tfrozenorbbolt\t\t\tfrozenorbnova\t\t\t\n",
    "frozenorbbolt\t261\t1\t0\t18\t18\t0\t25\t0\t4\t81\t81\t255\t0\t0\t1\tIceBolt\t6\t16\t0\t0\t0\t0\t0\t0\t0\t1\t16\t\t\t\t\t\t\t\t\n",
    "frozenorbnova\t262\t20\t0\t24\t24\t0\t25\t0\t4\t81\t81\t255\t0\t0\t1\tIceBolt\t6\t16\t0\t0\t0\t0\t0\t0\t0\t1\t16\t\t\t\t\t\t\t\t\n",
    "frozenorbexplode\t263\t1\t0\t0\t0\t0\t16\t0\t6\t81\t81\t255\t0\t0\t0\tIceOrbExplode\t16\t16\t0\t0\t0\t0\t0\t0\t0\t1\t1\t\t\t\t\t\t\t\t\n",
    "tornado\t478\t1\t0\t8\t8\t0\t75\t0\t0\t255\t255\t255\t0\t0\t1\texpansion\\tornado\t40\t16\t0\t1\t12\t36\t0\t0\t0\t1\t1\t\t\t\t\t\t\t\t\n",
    "twister\t477\t1\t0\t10\t10\t0\t50\t0\t0\t255\t255\t255\t0\t0\t1\texpansion\\twister\t40\t16\t0\t1\t18\t36\t0\t0\t0\t1\t4\t\t\t\t\t\t\t\t\n",
    "hurricaneswoosh\t581\t60\t0\t20\t20\t0\t22\t0\t0\t0\t0\t0\t0\t0\t1\texpansion\\hurricane_swoosh\t11\t8\t0\t0\t0\t0\t0\t0\t0\t1\t8\t\t\t\t\t\t\t\t\n",
    "hurricanerock\t583\t60\t0\t18\t18\t0\t20\t0\t0\t0\t0\t0\t0\t0\t1\texpansion\\hurricane_rocks\t20\t16\t0\t0\t0\t0\t0\t0\t0\t0\t1\t\t\t\t\t\t\t\t\n",
    "hurricanetree\t585\t60\t0\t18\t18\t0\t20\t0\t0\t0\t0\t0\t0\t0\t1\texpansion\\hurricane_tree\t20\t16\t0\t0\t0\t0\t0\t0\t0\t0\t1\t\t\t\t\t\t\t\t\n",
    "corpseexplosion\t115\t69\t0\t0\t0\t0\t13\t0\t5\t255\t178\t64\t0\t0\t0\tCorpseExplodeGuts\t13\t16\t0\t0\t0\t0\t0\t0\t0\t0\t4\t\t\t\t\t\t\t\t\n",
    "bonespear\t192\t18\t24\t24\t24\t0\t40\t0\t3\t255\t255\t255\t0\t0\t1\tBoneSpear\t6\t16\t0\t0\t0\t0\t0\t0\t0\t1\t16\tbonespearexplode\tbonespeartrail\t\t\tteethexplode\t\t\t\n",
    "bonespeartrail\t248\t1\t0\t0\t0\t0\t8\t0\t0\t255\t255\t255\t0\t0\t0\tBoneSpearTrail\t9\t16\t0\t0\t0\t0\t0\t0\t0\t1\t32\t\t\t\t\t\t\t\t\n",
    "bonespirit\t193\t7\t13\t12\t12\t0\t128\t0\t3\t255\t255\t255\t1\t0\t1\tBoneSpirit\t8\t16\t0\t0\t0\t0\t0\t0\t0\t1\t8\tbonespiritexplode\t\t\t\t\t\t\t\n",
    "bonespiritexplode\t327\t1\t0\t0\t0\t0\t12\t0\t0\t255\t255\t255\t0\t0\t0\tBoneSpiritExplode\t13\t16\t0\t0\t0\t0\t0\t0\t0\t1\t1\t\t\t\t\t\t\t\t\n",
    "holybolt\t55\t1\t9\t20\t20\t0\t50\t0\t7\t222\t222\t255\t0\t0\t1\tHolyBoltMissile\t16\t16\t0\t0\t0\t0\t0\t0\t0\t1\t1\t\t\t\t\tteethexplode\t\t\t\n",
    "teethexplode\t113\t1\t0\t0\t0\t0\t12\t0\t3\t255\t255\t255\t0\t0\t0\tTeethExplode\t12\t16\t0\t0\t0\t0\t0\t0\t0\t1\t1\t\t\t\t\t\t\t\t\n",
    "fistoftheheavensdelay\t233\t1\t0\t0\t0\t0\t10\t0\t0\t0\t0\t0\t0\t0\t0\tnull\t2\t16\t0\t0\t0\t0\t0\t0\t1\t0\t1\t\t\t\t\tfistoftheheavensbolt\t\t\t\n",
    "fistoftheheavensbolt\t234\t1\t9\t12\t12\t0\t50\t0\t7\t222\t222\t255\t0\t0\t1\tHolyBoltMissile\t16\t16\t0\t0\t0\t0\t0\t0\t0\t1\t1\t\t\t\t\tteethexplode\t\t\t\n",
    "lightningfury\t206\t1\t25\t30\t30\t0\t25\t0\t5\t255\t255\t255\t0\t0\t1\tLightningJavelin\t5\t16\t0\t0\t0\t0\t0\t0\t0\t1\t16\t\t\t\t\tfurylightning\t\t\t\n",
    "furylightning\t207\t1\t0\t24\t24\t0\t25\t0\t5\t255\t255\t255\t0\t0\t1\tLightningBolt\t8\t16\t0\t0\t0\t0\t0\t0\t0\t1\t16\t\t\t\t\t\t\t\t\n",
    "sentrylightningbolt\t526\t8\t0\t30\t30\t0\t10\t2\t4\t255\t255\t255\t0\t0\t1\tnull\t2\t16\t0\t0\t0\t0\t0\t0\t0\t1\t1\t\tlightninghit\t\t\t\t\t\t\n",
    "sentrylightningbolt2\t641\t8\t0\t30\t30\t0\t10\t2\t4\t255\t255\t255\t0\t0\t1\tnull\t2\t16\t0\t0\t0\t0\t0\t0\t0\t1\t1\t\tlightninghit\t\t\t\t\t\t\n",
    "deathsentryexplode\t519\t1\t0\t0\t0\t0\t24\t0\t0\t0\t0\t0\t0\t0\t0\tExpansion\\dethsentry02\t12\t16\t0\t0\t0\t0\t0\t0\t0\t0\t1\t\t\t\t\t\t\t\t\n",
    "wake of destruction maker\t517\t52\t0\t10\t10\t0\t25\t2\t8\t255\t178\t64\t0\t0\t1\tgroundFireSmall\t2\t16\t0\t0\t0\t0\t0\t0\t0\t1\t1\t\twake of destruction\t\t\t\t\t\t\n",
    "wake of destruction\t518\t1\t0\t8\t8\t0\t20\t0\t5\t255\t178\t64\t0\t0\t1\tgroundFireSmall\t37\t16\t0\t0\t0\t0\t0\t0\t0\t1\t1\t\t\t\t\t\t\t\t\n",
);

const SAMPLE_SKILLS_TSV: &str = concat!(
    "skill\t*Id\tcharclass\tcltstfunc\tcltdofunc\tcltmissile\tcltmissilea\tcltmissileb\tcltmissilec\tcltmissiled\tcltcalc1\tcltcalc2\tcltcalc3\tsrvmissile\n",
    "Lightning Fury\t35\tama\t11\t0\tlightningfury\t\t\t\t\t\t\t\tlightningfury\n",
    "Fire Bolt\t36\tsor\t0\t0\tfirebolt\t\t\t\t\t\t\t\tfirebolt\n",
    "Charged Bolt\t38\tsor\t0\t23\t\tchargedbolt\t\t\t\t\t\t\t\n",
    "Inferno\t41\tsor\t15\t24\t\tinfernoflame1\tinfernoflame2\t\t\t\t\t\t\n",
    "Frost Nova\t44\tsor\t0\t25\t\tfrostnova\t\t\t\t0\t\t\t\n",
    "Blaze\t46\tsor\t0\t0\tblaze\tfirewall\t\t\t\t\t\t\t\n",
    "Fire Ball\t47\tsor\t0\t0\tfireball\t\t\t\t\t\t\t\tfireball\n",
    "Nova\t48\tsor\t0\t25\t\tnova\t\t\t\t0\t\t\t\n",
    "Lightning\t49\tsor\t0\t0\tlightningbolt\t\t\t\t\t\t\t\tlightningbolt\n",
    "Fire Wall\t51\tsor\t0\t26\t\tfirewallmaker\t\t\t\t\t\t\t\n",
    "Chain Lightning\t53\tsor\t0\t27\t\tchainlightning\tchainlightning\tchainlightning\t\t\t\t\t\n",
    "Glacial Spike\t55\tsor\t0\t0\tglacialspike\t\t\t\t\t\t\t\tglacialspike\n",
    "Meteor\t56\tsor\t0\t28\t\tmeteorcenter\t\t\t\t\t\t\t\n",
    "Blizzard\t59\tsor\t0\t28\t\tblizzardcenter\t\t\t\t\t\t\t\n",
    "Frozen Orb\t64\tsor\t0\t29\t\tfrozenorb\t\t\t\t\t\t\tfrozenorb\n",
    "Corpse Explosion\t74\tnec\t21\t32\t\tcorpseexplosion\texplodingarrowexp\t\t\t\t\t\t\n",
    "Bone Spear\t84\tnec\t19\t0\tbonespear\t\t\t\t\t\t\t\tbonespear\n",
    "Poison Nova\t92\tnec\t0\t25\t\tpoisonnova\t\t\t\t0\t\t\t\n",
    "Bone Spirit\t93\tnec\t0\t18\t\tbonespirit\t\t\t\t\t\t\t\n",
    "Holy Bolt\t101\tpal\t0\t0\tholybolt\t\t\t\t\t\t\t\tholybolt\n",
    "Blessed Hammer\t112\tpal\t0\t35\t\tblessedhammer\t\t\t\t\t\t\t\n",
    "Fist of the Heavens\t121\tpal\t0\t36\t\tfistoftheheavensdelay\t\t\t\t\t\t\t\n",
    "War Cry\t154\tbar\t0\t25\t\twarcry\t\t\t\t0\t\t\t\n",
    "Twister\t240\tdru\t0\t68\t\ttwister\t\t\t\t\t\t\t\n",
    "Tornado\t245\tdru\t0\t69\t\ttornado\t\t\t\t\t\t\t\n",
    "Hurricane\t250\tdru\t0\t0\t\thurricaneswoosh\thurricanerock\thurricanetree\t\t3\t75\t\t\n",
    "Wake of Fire Sentry\t262\tass\t0\t0\t\t\t\t\t\t\t\t\t\n",
    "Lightning Sentry\t271\tass\t0\t0\t\t\t\t\t\t\t\t\t\n",
    "Death Sentry\t276\tass\t0\t0\t\t\t\t\t\t\t\t\t\n",
);

fn sample_tables() -> (LegacyMissileTable, LegacySkillCastTable) {
    (
        LegacyMissileTable::from_tsv(SAMPLE_MISSILES_TSV),
        LegacySkillCastTable::from_tsv(SAMPLE_SKILLS_TSV),
    )
}

fn synthetic_dc6(directions: u32, frames_per_direction: u32) -> Arc<Dc6> {
    let total = (directions * frames_per_direction) as usize;
    let mut frames = Vec::with_capacity(total);
    for i in 0..total {
        frames.push(Dc6Frame {
            flip: true,
            width: 8,
            height: 8,
            offset_x: -4,
            offset_y: -4,
            pixels: vec![((i % 200) + 20) as u8; 64],
        });
    }
    Arc::new(Dc6 {
        version: 6,
        flags: 1,
        encoding: 0,
        termination: [0xEE; 4],
        directions,
        frames_per_direction,
        frames,
    })
}

#[test]
fn parse_missiles_and_skills_tsv_columns() {
    let (missiles, skills) = sample_tables();
    assert!(missiles.len() >= 30);
    assert!(skills.len() >= 25);

    let fb = missiles.get_by_name("FireBall").expect("fireball");
    assert_eq!(fb.id, 62);
    assert_eq!(fb.cel_file, "fireball");
    assert_eq!(fb.dir, 16);
    assert_eq!(fb.vel, 20);
    assert_eq!(fb.max_vel, 20);
    assert_eq!(fb.light, 7);
    assert_eq!((fb.red, fb.green, fb.blue), (255, 178, 64));
    assert_eq!(fb.init_steps, 1);
    assert!(fb.loop_anim);
    assert_eq!(fb.blend_mode(), LegacyBlendMode::Additive);
    assert_eq!(fb.clt_hit_func, 1);
    assert_eq!(fb.clt_hit_sub_missiles[0].as_deref(), Some("fireexplosion2"));
    assert_eq!(fb.explosion_missile.as_deref(), Some("explodingarrowexp"));

    // Verify D2R Range formula parsing (`90 + (lvl * 25)`) + CltSrcTown + ClientSend + SubLoop.
    let mfire = missiles.get_by_name("meteorfire").expect("meteorfire");
    assert_eq!(mfire.range, 90);
    assert_eq!(mfire.lev_range, 25);
    assert_eq!(mfire.range_for_level(1), 90);
    assert_eq!(mfire.range_for_level(5), 190);
    assert!(mfire.sub_loop);
    assert_eq!((mfire.sub_start, mfire.sub_stop), (12, 36));
    assert_eq!(mfire.clt_src_town, 12);
    assert!(mfire.client_send);

    // Backslash path normalization and `"null"` empty CelFile handling.
    let tornado = missiles.get_by_name("tornado").expect("tornado");
    assert_eq!(tornado.cel_file, "expansion/tornado");
    let lbolt = missiles.get_by_name("lightningbolt").expect("lightningbolt");
    assert!(lbolt.cel_file.is_empty());

    // Classic `Dir` column alias support.
    let alias_tsv = "Missile\t*ID\tDir\tCltDoFunc\tCltHitFunc\tCelFile\tRange\n\
                     custom\t7\t8\t1\t2\tCustomCel\t20\n";
    let alias_table = LegacyMissileTable::from_tsv(alias_tsv);
    let custom = alias_table.get_by_id(7).expect("custom");
    assert_eq!(custom.dir, 8);
    assert_eq!(custom.clt_do_func, 1);
    assert_eq!(custom.clt_hit_func, 2);
    assert_eq!(custom.cel_file, "customcel");

    // Skills table lookup by ID and name.
    let fo = skills.get_by_name("frozen orb").expect("frozen orb");
    assert_eq!(fo.id, 64);
    assert_eq!(fo.char_class, "sor");
    assert_eq!(fo.clt_do_func, 29);
    assert_eq!(fo.primary_missile_name(), Some("frozenorb"));
    assert_eq!(fo.srv_missile.as_deref(), Some("frozenorb"));

    let hurr = skills.get_by_id(250).expect("hurricane");
    assert_eq!(hurr.char_class, "dru");
    assert_eq!(hurr.clt_calc[0], "3");
    assert_eq!(hurr.clt_calc[1], "75");
}

#[test]
fn direction_quantization_1_8_16_32_and_roundtrip() {
    // Cardinal and intercardinal compass directions round-trip cleanly.
    for dir64 in [0u8, 8, 16, 24, 32, 40, 48, 56] {
        let v = dir64_to_unit_vec(dir64);
        let (back, _) = delta_to_missile_dir(v[0], v[1], 16);
        assert_eq!(back, dir64, "dir64 {dir64} round-trip mismatch");
    }

    // 1 / 4 / 8 / 16 / 32 directions produce exact in-bounds coverage of all N sprite directions.
    for num_dirs in [1usize, 4, 8, 16, 32] {
        let mut seen = HashSet::new();
        for d in 0u8..64 {
            let idx = quantize_dir64(d, num_dirs);
            assert!(idx < num_dirs, "index {idx} out of bounds for {num_dirs}");
            seen.insert(idx);
        }
        assert_eq!(
            seen.len(),
            num_dirs,
            "expected all {num_dirs} distinct direction indices to be reachable"
        );
    }
}

#[test]
fn linear_accelerating_physics_interpolation_and_determinism() {
    let (missiles, _) = sample_tables();
    let mut sim_a = LegacyMissileSim::new(42);
    let mut sim_b = LegacyMissileSim::new(42);

    // Firebolt: Vel=20, InitSteps=1 -> starts ahead of origin.
    let id_a = sim_a
        .spawn_missile_by_name(&missiles, "firebolt", [10.0, 10.0], [20.0, 10.0], 1)
        .expect("spawn firebolt");
    let _ = sim_b
        .spawn_missile_by_name(&missiles, "firebolt", [10.0, 10.0], [20.0, 10.0], 1)
        .expect("spawn firebolt");
    let inst0 = sim_a.get(id_a).unwrap();
    assert!(inst0.subtile[0] > 10.5, "InitSteps=1 should advance initial position");

    // Smooth sub-frame interpolation halfway through a 25Hz tick.
    let stepped = sim_a.update(&missiles, LEGACY_TICK_DT * 1.5);
    assert_eq!(stepped, 1);
    assert!((sim_a.alpha() - 0.5).abs() < 1e-4);
    let inst1 = sim_a.get(id_a).unwrap();
    let mid = inst1.interpolated_subtile(sim_a.alpha());
    assert!(mid[0] > inst1.prev_subtile[0] && mid[0] < inst1.subtile[0]);

    let _ = sim_b.update(&missiles, LEGACY_TICK_DT * 1.5);
    assert_eq!(
        sim_a.get(id_a).unwrap().subtile,
        sim_b.instances()[0].subtile,
        "identical seeds must yield identical positions"
    );

    // Deceleration test: Frost Nova Accel = -1000 slows down every 5th tick.
    let mut sim_fn = LegacyMissileSim::new(7);
    let fn_id = sim_fn
        .spawn_missile_by_name(&missiles, "frostnova", [0.0, 0.0], [10.0, 0.0], 1)
        .expect("spawn frostnova");
    let v0 = sim_fn.get(fn_id).unwrap().stored_vel_fp;
    for _ in 0..4 {
        sim_fn.step_tick(&missiles);
    }
    assert_eq!(sim_fn.get(fn_id).unwrap().stored_vel_fp, v0);
    sim_fn.step_tick(&missiles); // 5th tick applies Accel
    assert_eq!(sim_fn.get(fn_id).unwrap().stored_vel_fp, v0 - 1000);
}

#[test]
fn animation_frame_loop_subloop_and_clamping() {
    let (missiles, _) = sample_tables();

    // LoopAnim=1 (`fireball`, AnimLen=5) wraps modulo 5.
    let fb = missiles.get_by_name("fireball").unwrap();
    assert_eq!(fb.frame_for_tick(0.0, 50, 0, 5), 0);
    assert_eq!(fb.frame_for_tick(7.0, 43, 0, 5), 2);

    // LoopAnim=0 (`nova`, AnimLen=13) clamps at final frame 12.
    let nova = missiles.get_by_name("nova").unwrap();
    assert_eq!(nova.frame_for_tick(0.0, 13, 0, 13), 0);
    assert_eq!(nova.frame_for_tick(25.0, 1, 0, 13), 12);

    // SubLoop=1 (`firewall`, SubStart=12, SubStop=36, AnimLen=37).
    let fw = missiles.get_by_name("firewall").unwrap();
    assert_eq!(fw.frame_for_tick(5.0, 85, 0, 37), 5);
    let looped = fw.frame_for_tick(40.0, 50, 0, 37);
    assert!(
        (12..36).contains(&looped),
        "expected subloop frame in 12..36, got {looped}"
    );
    // Final tick plays out the tail frame 36.
    assert_eq!(fw.frame_for_tick(89.0, 1, 0, 37), 36);

    // Half-speed animation (`hurricaneswoosh`, AnimSpeed=8 -> 0.5 frames/tick).
    let hs = missiles.get_by_name("hurricaneswoosh").unwrap();
    assert_eq!(hs.frame_for_tick(4.0, 18, 0, 11), 2);
}

#[test]
fn hit_bursts_and_sub_missile_trails() {
    let (missiles, skills) = sample_tables();

    // Fireball impact spawns `fireexplosion2` + `explodingarrowexp`.
    let mut sim = LegacyMissileSim::new(11);
    let fb_ids = sim.cast_skill_by_name(&skills, &missiles, "Fire Ball", [0.0, 0.0], [10.0, 0.0], 5);
    assert_eq!(fb_ids.len(), 1);
    for _ in 0..5 {
        sim.step_tick(&missiles);
    }
    let burst = sim.trigger_hit(&missiles, fb_ids[0]);
    assert_eq!(burst.len(), 2, "Fireball hit should spawn fireexplosion2 and explodingarrowexp");

    // Glacial Spike impact spawns center `freezingarrowexp1` + 8-way `freezingarrowexp2`.
    let gs_ids = sim.cast_skill_by_name(&skills, &missiles, "Glacial Spike", [0.0, 0.0], [10.0, 0.0], 3);
    let gs_burst = sim.trigger_hit(&missiles, gs_ids[0]);
    assert_eq!(gs_burst.len(), 9, "Glacial Spike should spawn 1 center + 8 ejecta");

    // Bone Spear drops `bonespeartrail` behind it each tick.
    let mut sim_bs = LegacyMissileSim::new(12);
    let _ = sim_bs.cast_skill_by_name(&skills, &missiles, "Bone Spear", [0.0, 0.0], [15.0, 0.0], 4);
    for _ in 0..4 {
        sim_bs.step_tick(&missiles);
    }
    let trail_id = missiles.id_by_name("bonespeartrail").unwrap();
    let trail_count = sim_bs
        .instances()
        .iter()
        .filter(|m| m.missile_id == trail_id)
        .count();
    assert!(trail_count >= 3, "expected >=3 Bone Spear trail segments, got {trail_count}");

    // Lightning Fury hit bursts into radial `furylightning` bolts.
    let mut sim_lf = LegacyMissileSim::new(13);
    let lf_ids = sim_lf.cast_skill_by_name(&skills, &missiles, "Lightning Fury", [0.0, 0.0], [10.0, 0.0], 6);
    let lf_burst = sim_lf.trigger_hit(&missiles, lf_ids[0]);
    assert!(lf_burst.len() >= 8, "Lightning Fury should spawn radial bolts on hit");
}

#[test]
fn radial_rings_16_and_32_way() {
    let (missiles, skills) = sample_tables();

    for (skill_name, expected_count) in [
        ("Nova", 16usize),
        ("Frost Nova", 16),
        ("Poison Nova", 32),
        ("War Cry", 32),
    ] {
        let mut sim = LegacyMissileSim::new(99);
        let ids = sim.cast_skill_by_name(&skills, &missiles, skill_name, [50.0, 50.0], [55.0, 50.0], 5);
        assert_eq!(
            ids.len(),
            expected_count,
            "{skill_name} should spawn {expected_count}-way radial ring"
        );
        let dirs: HashSet<u8> = sim.instances().iter().map(|m| m.dir64).collect();
        assert_eq!(
            dirs.len(),
            expected_count,
            "{skill_name} ring directions should be evenly distributed"
        );
        for _ in 0..5 {
            sim.step_tick(&missiles);
        }
        // Every bolt should have expanded radially outward from (50, 50).
        for inst in sim.instances() {
            let dx = inst.subtile[0] - 50.0;
            let dy = inst.subtile[1] - 50.0;
            assert!(
                (dx * dx + dy * dy).sqrt() > 1.0,
                "{skill_name} bolt failed to expand outward"
            );
        }
    }
}

#[test]
fn linked_lightning_and_charged_bolt_jitter() {
    let (missiles, skills) = sample_tables();

    // Lightning emits contiguous `lightninghit` segments along the beam.
    let mut sim_l = LegacyMissileSim::new(21);
    let _ = sim_l.cast_skill_by_name(&skills, &missiles, "Lightning", [0.0, 0.0], [20.0, 0.0], 5);
    for _ in 0..6 {
        sim_l.step_tick(&missiles);
    }
    let hit_id = missiles.id_by_name("lightninghit").unwrap();
    let segs = sim_l.instances().iter().filter(|m| m.missile_id == hit_id).count();
    assert!(segs >= 5, "Lightning should emit contiguous lightninghit segments, got {segs}");

    // Chain Lightning bounces heading during flight.
    let mut sim_cl = LegacyMissileSim::new(22);
    let cl_ids = sim_cl.cast_skill_by_name(&skills, &missiles, "Chain Lightning", [0.0, 0.0], [20.0, 0.0], 5);
    let initial_dir = sim_cl.get(cl_ids[0]).unwrap().dir64;
    for _ in 0..8 {
        sim_cl.step_tick(&missiles);
    }
    let after_dir = sim_cl.get(cl_ids[0]).unwrap().dir64;
    assert_ne!(initial_dir, after_dir, "Chain Lightning should bounce heading");

    // Charged Bolt spawns multiple jittering bolts that alter heading over time.
    let mut sim_cb = LegacyMissileSim::new(23);
    let cb_ids = sim_cb.cast_skill_by_name(&skills, &missiles, "Charged Bolt", [0.0, 0.0], [10.0, 0.0], 6);
    assert_eq!(cb_ids.len(), 8);
    let initial_dirs: Vec<u8> = cb_ids.iter().map(|&id| sim_cb.get(id).unwrap().dir64).collect();
    for _ in 0..10 {
        sim_cb.step_tick(&missiles);
    }
    let after_dirs: Vec<u8> = cb_ids.iter().map(|&id| sim_cb.get(id).unwrap().dir64).collect();
    assert_ne!(initial_dirs, after_dirs, "Charged Bolt headings should jitter during flight");
}

#[test]
fn area_skyfall_and_ground_patches() {
    let (missiles, skills) = sample_tables();

    // Meteor: target indicator -> descending meteor + tail -> crater explosion + ground fire.
    let mut sim_m = LegacyMissileSim::new(31);
    let _ = sim_m.cast_skill_by_name(&skills, &missiles, "Meteor", [0.0, 0.0], [12.0, 12.0], 5);
    let meteor_id = missiles.id_by_name("meteor").unwrap();
    let meteor_fire_id = missiles.id_by_name("meteorfire").unwrap();
    let meteor_expl_id = missiles.id_by_name("meteorexplode").unwrap();
    let mut saw_falling_meteor = false;
    let mut max_height = 0.0f32;
    let mut saw_impact = false;
    for _ in 0..65 {
        sim_m.step_tick(&missiles);
        for inst in sim_m.instances() {
            if inst.missile_id == meteor_id {
                saw_falling_meteor = true;
                max_height = max_height.max(inst.height_px);
            }
            if inst.missile_id == meteor_expl_id {
                saw_impact = true;
            }
        }
    }
    assert!(saw_falling_meteor && max_height > 200.0, "Meteor should fall from sky height");
    assert!(saw_impact, "Meteor should spawn meteorexplode on impact");
    let fire_patches = sim_m.instances().iter().filter(|m| m.missile_id == meteor_fire_id).count();
    assert!(fire_patches >= 5, "Meteor should leave ground fire patches, got {fire_patches}");

    // Blizzard: drops elevated falling ice shards that explode into blizzardexplode1/3 on landing.
    let mut sim_b = LegacyMissileSim::new(32);
    let _ = sim_b.cast_skill_by_name(&skills, &missiles, "Blizzard", [0.0, 0.0], [10.0, 10.0], 5);
    let b1 = missiles.id_by_name("blizzard1").unwrap();
    let b4 = missiles.id_by_name("blizzard4").unwrap();
    let be1 = missiles.id_by_name("blizzardexplode1").unwrap();
    let be3 = missiles.id_by_name("blizzardexplode3").unwrap();
    let mut saw_shard_sky = false;
    let mut saw_shard_impact = false;
    for _ in 0..25 {
        sim_b.step_tick(&missiles);
        for inst in sim_b.instances() {
            if (inst.missile_id == b1 || inst.missile_id == b4) && inst.height_px > 50.0 {
                saw_shard_sky = true;
            }
            if inst.missile_id == be1 || inst.missile_id == be3 {
                saw_shard_impact = true;
            }
        }
    }
    assert!(saw_shard_sky, "Blizzard should spawn falling ice shards from sky");
    assert!(saw_shard_impact, "Blizzard shards should explode on landing");

    // Fire Wall: dual perpendicular wall-makers lay down a line of `firewall` patches.
    let mut sim_fw = LegacyMissileSim::new(33);
    let _ = sim_fw.cast_skill_by_name(&skills, &missiles, "Fire Wall", [0.0, 0.0], [10.0, 0.0], 5);
    for _ in 0..10 {
        sim_fw.step_tick(&missiles);
    }
    let fw_id = missiles.id_by_name("firewall").unwrap();
    let fw_count = sim_fw.instances().iter().filter(|m| m.missile_id == fw_id).count();
    assert!(fw_count >= 5, "Fire Wall should lay down a line of fire patches, got {fw_count}");

    // Blaze + Inferno stream.
    let mut sim_st = LegacyMissileSim::new(34);
    let blaze_ids = sim_st.cast_skill_by_name(&skills, &missiles, "Blaze", [5.0, 5.0], [5.0, 5.0], 2);
    assert_eq!(blaze_ids.len(), 1);
    let inf_ids = sim_st.cast_skill_by_name(&skills, &missiles, "Inferno", [5.0, 5.0], [15.0, 5.0], 4);
    assert_eq!(inf_ids.len(), 3);
}

#[test]
fn spiral_orbital_frozen_orb_and_wandering_paths() {
    let (missiles, skills) = sample_tables();

    // Blessed Hammer: outward spiral with monotonically growing radius and rotating heading.
    let mut sim_bh = LegacyMissileSim::new(41);
    let bh_ids = sim_bh.cast_skill_by_name(&skills, &missiles, "Blessed Hammer", [20.0, 20.0], [25.0, 20.0], 5);
    assert_eq!(bh_ids.len(), 1);
    let mut prev_r = 0.0f32;
    let mut seen_dirs = HashSet::new();
    for _ in 0..30 {
        sim_bh.step_tick(&missiles);
        let inst = sim_bh.get(bh_ids[0]).unwrap();
        let dx = inst.subtile[0] - 20.0;
        let dy = inst.subtile[1] - 20.0;
        let r = (dx * dx + dy * dy).sqrt();
        assert!(r > prev_r, "Blessed Hammer spiral radius must expand ({r} <= {prev_r})");
        prev_r = r;
        seen_dirs.insert(inst.dir64);
    }
    assert!(seen_dirs.len() >= 8, "Blessed Hammer should sweep through many compass directions");

    // Frozen Orb: emits `frozenorbbolt` during flight, then bursts into 16 `frozenorbnova` + `frozenorbexplode`.
    let mut sim_fo = LegacyMissileSim::new(42);
    let _ = sim_fo.cast_skill_by_name(&skills, &missiles, "Frozen Orb", [0.0, 0.0], [15.0, 0.0], 5);
    let bolt_id = missiles.id_by_name("frozenorbbolt").unwrap();
    let nova_id = missiles.id_by_name("frozenorbnova").unwrap();
    let expl_id = missiles.id_by_name("frozenorbexplode").unwrap();
    let mut max_bolts = 0usize;
    let mut saw_nova = 0usize;
    let mut saw_expl = false;
    for _ in 0..32 {
        sim_fo.step_tick(&missiles);
        max_bolts = max_bolts.max(sim_fo.instances().iter().filter(|m| m.missile_id == bolt_id).count());
        saw_nova = saw_nova.max(sim_fo.instances().iter().filter(|m| m.missile_id == nova_id).count());
        if sim_fo.instances().iter().any(|m| m.missile_id == expl_id) {
            saw_expl = true;
        }
    }
    assert!(max_bolts >= 6, "Frozen Orb should emit radial ice bolts in flight, saw {max_bolts}");
    assert_eq!(saw_nova, 16, "Frozen Orb burst should emit 16-way frozenorbnova");
    assert!(saw_expl, "Frozen Orb burst should emit frozenorbexplode");

    // Tornado / Twister wandering paths deviate laterally from straight cast line.
    let mut sim_tw = LegacyMissileSim::new(43);
    let tw_ids = sim_tw.cast_skill_by_name(&skills, &missiles, "Twister", [0.0, 0.0], [20.0, 0.0], 3);
    assert_eq!(tw_ids.len(), 3);
    let torn_ids = sim_tw.cast_skill_by_name(&skills, &missiles, "Tornado", [0.0, 0.0], [20.0, 0.0], 3);
    assert_eq!(torn_ids.len(), 1);
    let mut max_lat = 0.0f32;
    for _ in 0..20 {
        sim_tw.step_tick(&missiles);
        let t = sim_tw.get(torn_ids[0]).unwrap();
        max_lat = max_lat.max(t.subtile[1].abs());
    }
    assert!(max_lat > 0.25, "Tornado should wander laterally off the cast axis");

    // Hurricane circular orbit maintains constant radius around caster.
    let mut sim_hu = LegacyMissileSim::new(44);
    let hu_ids = sim_hu.cast_skill_by_name(&skills, &missiles, "Hurricane", [30.0, 30.0], [35.0, 30.0], 5);
    assert!(hu_ids.len() >= 6);
    let first_id = hu_ids[0];
    let r0 = {
        let p = sim_hu.get(first_id).unwrap().subtile;
        ((p[0] - 30.0).powi(2) + (p[1] - 30.0).powi(2)).sqrt()
    };
    for _ in 0..10 {
        sim_hu.step_tick(&missiles);
    }
    let r1 = {
        let p = sim_hu.get(first_id).unwrap().subtile;
        ((p[0] - 30.0).powi(2) + (p[1] - 30.0).powi(2)).sqrt()
    };
    assert!((r1 - r0).abs() < 0.05, "Hurricane orbital radius should stay constant ({r0} vs {r1})");
}

#[test]
fn corpse_explosion_bone_spirit_traps_holy_bolt_and_foh() {
    let (missiles, skills) = sample_tables();

    // Corpse Explosion spawns guts + explosion.
    let mut sim = LegacyMissileSim::new(51);
    let ce = sim.cast_skill_by_name(&skills, &missiles, "Corpse Explosion", [0.0, 0.0], [8.0, 4.0], 3);
    assert_eq!(ce.len(), 2);

    // Bone Spirit homes toward an off-axis target.
    let mut sim_sp = LegacyMissileSim::new(52);
    let sp_ids = sim_sp.cast_skill(
        &skills,
        &missiles,
        SkillCastRequest {
            skill_id: skills.id_by_name("Bone Spirit").unwrap(),
            caster_subtile: [0.0, 0.0],
            target_subtile: [0.0, 12.0],
            skill_level: 4,
            dir64: Some(48), // cast East while target sits South-West / +Y
        },
    );
    assert!(matches!(
        sim_sp.get(sp_ids[0]).unwrap().motion,
        MissileMotionKind::Homing { .. }
    ));
    let start_dir = sim_sp.get(sp_ids[0]).unwrap().dir64;
    for _ in 0..8 {
        sim_sp.step_tick(&missiles);
    }
    assert_ne!(
        sim_sp.get(sp_ids[0]).unwrap().dir64,
        start_dir,
        "Bone Spirit should steer toward target"
    );

    // Traps: Lightning Sentry, Death Sentry, Wake of Fire Sentry.
    let mut sim_tr = LegacyMissileSim::new(53);
    let _ = sim_tr.cast_skill_by_name(&skills, &missiles, "Lightning Sentry", [0.0, 0.0], [15.0, 0.0], 5);
    let _ = sim_tr.cast_skill_by_name(&skills, &missiles, "Death Sentry", [0.0, 5.0], [15.0, 5.0], 5);
    let _ = sim_tr.cast_skill_by_name(&skills, &missiles, "Wake of Fire Sentry", [0.0, 10.0], [15.0, 10.0], 5);
    for _ in 0..7 {
        sim_tr.step_tick(&missiles);
    }
    let lhit = missiles.id_by_name("lightninghit").unwrap();
    let wake = missiles.id_by_name("wake of destruction").unwrap();
    assert!(sim_tr.instances().iter().any(|m| m.missile_id == lhit));
    assert!(sim_tr.instances().iter().filter(|m| m.missile_id == wake).count() >= 3);

    // Holy Bolt + Fist of the Heavens.
    let mut sim_pal = LegacyMissileSim::new(54);
    let hb = sim_pal.cast_skill_by_name(&skills, &missiles, "Holy Bolt", [0.0, 0.0], [10.0, 0.0], 3);
    let hb_hit = sim_pal.trigger_hit(&missiles, hb[0]);
    assert_eq!(hb_hit.len(), 1);

    let _ = sim_pal.cast_skill_by_name(&skills, &missiles, "Fist of the Heavens", [0.0, 0.0], [10.0, 10.0], 4);
    let foh_bolt_id = missiles.id_by_name("fistoftheheavensbolt").unwrap();
    for _ in 0..12 {
        sim_pal.step_tick(&missiles);
    }
    let foh_bolts = sim_pal
        .instances()
        .iter()
        .filter(|m| m.missile_id == foh_bolt_id)
        .count();
    assert_eq!(foh_bolts, 8, "Fist of the Heavens should fan out 8 holy bolts after delay");
}

#[test]
fn sprite_cache_draw_call_emission_and_conversion() {
    let (missiles, skills) = sample_tables();
    let mut sim = LegacyMissileSim::new(61);
    let _ = sim.cast_skill_by_name(&skills, &missiles, "Fire Ball", [10.0, 10.0], [20.0, 10.0], 3);
    let _ = sim.update(&missiles, LEGACY_TICK_DT * 2.5);

    let mut cache = LegacyMissileSpriteCache::new();
    cache.insert_dc6("Fireball", synthetic_dc6(16, 5));
    assert_eq!(cache.loaded_count(), 1);

    let calls = cache.collect_draw_calls_from_cache(&sim, &missiles);
    assert_eq!(calls.len(), 1);
    let dc = &calls[0];
    assert_eq!(dc.blend, LegacyBlendMode::Additive);
    assert!(dc.light_radius > 0.0);
    assert!(dc.light_rgb[0] > 0.9 && dc.light_rgb[2] < 0.35);
    assert!(dc.dir_idx < 16);
    assert!(dc.frame_idx < 5);
    assert!(matches!(dc.sprite, LegacyActorSprite::Dc6 { .. }));

    let legacy_m = dc.to_legacy_missile(true).expect("convert to LegacyMissile");
    assert_eq!(legacy_m.blend, LegacyBlendMode::Additive);
    assert!(dc.to_legacy_light().is_some());
}

#[test]
#[ignore = "requires installed D2R game files"]
fn casc_load_real_missiles_and_skills_tables() {
    let gf = gamefiles::require();
    let missiles = LegacyMissileTable::from_game_files(gf).expect("load missiles.txt");
    let skills = LegacySkillCastTable::from_game_files(gf).expect("load skills.txt");

    assert!(
        missiles.len() >= 500,
        "expected >=500 missiles in installed missiles.txt, got {}",
        missiles.len()
    );
    assert!(
        skills.len() >= 250,
        "expected >=250 skills in installed skills.txt, got {}",
        skills.len()
    );

    // Verify iconic missile rows across all archetypes exist with valid metadata.
    for name in [
        "firebolt",
        "fireball",
        "icebolt",
        "glacialspike",
        "nova",
        "frostnova",
        "poisonnova",
        "meteorcenter",
        "meteor",
        "meteorfire",
        "blizzardcenter",
        "blizzard1",
        "firewallmaker",
        "firewall",
        "blaze",
        "infernoflame1",
        "chargedbolt",
        "lightningbolt",
        "chainlightning",
        "lightninghit",
        "blessedhammer",
        "frozenorb",
        "frozenorbbolt",
        "frozenorbnova",
        "tornado",
        "twister",
        "hurricaneswoosh",
        "corpseexplosion",
        "bonespear",
        "bonespeartrail",
        "bonespirit",
        "holybolt",
        "fistoftheheavensdelay",
        "fistoftheheavensbolt",
        "warcry",
        "arcticblast1",
        "sentrylightningbolt",
        "wake of destruction maker",
        "multipleshotarrow",
        "guidedarrow",
        "lightningfury",
    ] {
        assert!(
            missiles.get_by_name(name).is_some(),
            "installed missiles.txt missing expected row '{name}'"
        );
    }

    let fireball = missiles.get_by_name("fireball").unwrap();
    assert_eq!(fireball.dir, 16);
    assert_eq!(fireball.blend_mode(), LegacyBlendMode::Additive);
    assert!(fireball.light > 0);
    assert!(!fireball.cel_file.is_empty());

    let pnova = missiles.get_by_name("poisonnova").unwrap();
    assert_eq!(pnova.dir, 32);

    let foh = skills.get_by_name("Fist of the Heavens").unwrap();
    assert_eq!(foh.char_class, "pal");
    assert_eq!(foh.clt_do_func, 36);
}

#[test]
#[ignore = "requires installed D2R game files"]
fn casc_decode_iconic_missile_sprites_all_seven_classes() {
    let gf = gamefiles::require();
    let missiles = LegacyMissileTable::from_game_files(gf).expect("load missiles.txt");
    let skills = LegacySkillCastTable::from_game_files(gf).expect("load skills.txt");
    let mut sprite_cache = LegacyMissileSpriteCache::new();

    // Iconic skills covering all 7 classic Diablo II classes.
    let class_skills: &[(&str, &[&str])] = &[
        ("ama", &["Multiple Shot", "Guided Arrow", "Freezing Arrow", "Lightning Fury"]),
        (
            "sor",
            &[
                "Fire Ball",
                "Glacial Spike",
                "Nova",
                "Frost Nova",
                "Charged Bolt",
                "Lightning",
                "Chain Lightning",
                "Meteor",
                "Blizzard",
                "Fire Wall",
                "Blaze",
                "Inferno",
                "Frozen Orb",
            ],
        ),
        ("nec", &["Teeth", "Bone Spear", "Bone Spirit", "Poison Nova", "Corpse Explosion"]),
        ("pal", &["Holy Bolt", "Blessed Hammer", "Fist of the Heavens"]),
        ("bar", &["War Cry"]),
        ("dru", &["Arctic Blast", "Twister", "Tornado", "Hurricane", "Volcano"]),
        (
            "ass",
            &[
                "Charged Bolt Sentry",
                "Wake of Fire Sentry",
                "Lightning Sentry",
                "Inferno Sentry",
                "Death Sentry",
            ],
        ),
    ];

    let mut total_draw_calls = 0usize;
    let mut sample_render_missiles = Vec::new();
    let mut sample_render_lights = Vec::new();

    for (class_code, skill_list) in class_skills {
        let mut class_calls = 0usize;
        for &skill_name in *skill_list {
            let mut sim = LegacyMissileSim::new(0xC1A5_51C2);
            let spawned = sim.cast_skill_by_name(
                &skills,
                &missiles,
                skill_name,
                [40.0, 40.0],
                [52.0, 44.0],
                8,
            );
            assert!(
                !spawned.is_empty(),
                "class {class_code} skill '{skill_name}' spawned 0 missiles"
            );

            let mut skill_calls = 0usize;
            for tick in 0..36 {
                sim.step_tick(&missiles);
                // Trigger mid-flight impact for contact projectiles so hit bursts decode too.
                if tick == 6
                    && matches!(
                        skill_name,
                        "Fire Ball" | "Glacial Spike" | "Freezing Arrow" | "Lightning Fury" | "Holy Bolt"
                    )
                {
                    if let Some(&first_id) = spawned.first() {
                        let _ = sim.trigger_hit(&missiles, first_id);
                    }
                }
                let calls = sprite_cache.collect_draw_calls(&sim, &missiles, gf);
                for dc in &calls {
                    // Verify every emitted sprite has valid bounds and decodable frame.
                    match &dc.sprite {
                        LegacyActorSprite::Dcc {
                            sprite,
                            direction,
                            frame,
                            ..
                        } => {
                            let f = sprite.frame(*direction, *frame).expect("valid DCC frame");
                            assert!(f.width > 0 && f.height > 0);
                        }
                        LegacyActorSprite::Dc6 {
                            sprite,
                            direction,
                            frame,
                            ..
                        } => {
                            let f = sprite.frame(*direction, *frame).expect("valid DC6 frame");
                            assert!(f.width > 0 && f.height > 0);
                        }
                        LegacyActorSprite::Composite { .. } => {
                            panic!("missile draw call must not emit Composite sprite");
                        }
                    }
                    if sample_render_missiles.len() < 40 {
                        if let Some(lm) = dc.to_legacy_missile(true) {
                            sample_render_missiles.push(lm);
                        }
                        if let Some(ll) = dc.to_legacy_light() {
                            sample_render_lights.push(ll);
                        }
                    }
                }
                skill_calls += calls.len();
            }
            assert!(
                skill_calls > 0,
                "class {class_code} skill '{skill_name}' produced 0 decoded sprite draw calls"
            );
            class_calls += skill_calls;
        }
        assert!(
            class_calls > 0,
            "class {class_code} produced 0 missile draw calls"
        );
        total_draw_calls += class_calls;
    }

    assert!(
        sprite_cache.loaded_count() >= 25,
        "expected >=25 distinct decoded classic missile sprites across 7 classes, got {}",
        sprite_cache.loaded_count()
    );
    assert!(total_draw_calls >= 500);

    // Composite real decoded classic missiles onto an Act 1 `pal.pl2` framebuffer.
    let pl2 = sprite_cache
        .asset_cache()
        .load_pl2(gf, "data/global/palette/act1/pal.pl2")
        .expect("load act1 pal.pl2");
    let mut scene = LegacyScene::default();
    scene.ambient_light = 16;
    scene.missiles = sample_render_missiles;
    scene.lights = sample_render_lights;

    let mut renderer = LegacyRenderer::new(LegacyRenderConfig {
        resolution: LegacyResolution::Res800x600,
        ..Default::default()
    });
    let frame = renderer.render(&scene, &pl2, 46.0, 42.0);
    let non_black = frame.indexed.iter().filter(|&&px| px != 0).count();
    assert!(
        non_black > 500,
        "expected >500 non-black classic missile pixels rendered, got {non_black}"
    );
}
