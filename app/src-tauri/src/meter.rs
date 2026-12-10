//! Encounter bookkeeping: totals, DPS and crit rate per attacker, mob types, history.

use crate::decode::{anniversary_weapon, EFFECT_MARKERS, Hit, PlayerInfo, RelayedCast, Spawn, skill_class, TALENT_PROCS, effect_skills, mercenary_name, skill_element, pretty_name, rank_category, skill_deals_damage, skill_name, summon_name, summon_skill};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};

/// Hits this soon after our own cast count as votes for "which entity is me".
const CAST_WINDOW: f64 = 1.5;
const ME_VOTES: usize = 30;
const RECENT_HITS: usize = 60;
const HISTORY: usize = 20;
/// Direct hits this soon after a damaging cast are credited to that skill.
const SKILL_WINDOW: f64 = 3.0;
/// Casts this long before a fight's first hit still count for that fight.
const PRE_FIGHT_CASTS: f64 = 5.0;
/// Effect damage (burns, explosions, auras like Toxic Explosion's) is credited to a matching skill
/// cast this recently.
const EFFECT_WINDOW: f64 = 20.0;
/// A talent's effect record follows its skill's cast by ~0.2 s.
const TALENT_PROC_WINDOW: f64 = 1.0;
pub const OTHER_SOURCE: &str = "Other hits";
/// Row for Rift Echo hits (Rift Force arcane vessel).
pub const RIFT_FORCE: &str = "Rift Force";
/// Summon whose spawn we didn't see (it was out before capture started): almost always the mercenary.
pub const UNKNOWN_MERCENARY: &str = "Mercenary";
/// Mage skill ids (Toxic Explosion is the mage's only poison damage).
const MAGE_SKILLS: std::ops::RangeInclusive<u16> = 0x073f..=0x0757;
const RANGER_SKILLS: std::ops::RangeInclusive<u16> = 0x0758..=0x076a;
const DK_SKILLS: std::ops::RangeInclusive<u16> = 0x072e..=0x073e;
/// Steam Mechanicus Mine's skill id.
const MINE_SKILL: u16 = 0x0771;
const BOMB_SKILL: u16 = 0x0772;
const BOMB_WINDOW: f64 = 3.0;
/// Bloody Wild Swing and Chimera Bloody Wild Swing: their Bleed ticks are untagged area hits from
/// the caster, once a second for 5 s after the last hit (2026-11-12_dragonknight, 2026-11-20_dk_skill_ids).
const BLEED_SKILLS: [u16; 2] = [0x0730, 0x0731];
const BLEED_WINDOW: f64 = 6.0;
/// Bleed ticks land this long after the swing's cast, plus whole seconds.
const BLEED_PHASE: f64 = 0.33;
/// Unleashed Dragon's rain follows its owner's Fury of the Dragon (last tick 9.9 s after the cast).
const FURY_SKILL: u16 = 0x073c;
const RAIN_WINDOW: f64 = 11.0;
const UNLEASHED_DRAGON: &str = "Unleashed Dragon";

/// Soulweaver skills that deal untagged area ticks: (skill, element, first tick after the cast, seconds
/// between ticks, last tick after the cast with some slack). captures/2026-11-30_soulweaver.pcapng.
const SOULWEAVER_TICKS: [(u16, &str, f64, f64, f64); 3] = [
    (0x873e, "Physical", 2.25, 1.0, 10.5), // Bone Storm
    (0x8744, "NetherMagic", 2.42, 1.0, 11.0), // Army of the Dead
    (0x8748, "NetherMagic", 2.20, 0.8, 12.5), // Shadow of Mortis
];

/// Bone Prison's hit (Bone Cleaver talent) comes this long after its cast.
const BONE_PRISON: u16 = 0x873c;
const BONE_PRISON_DELAY: f64 = 0.885;

/// Bone Reforge gives stacks of Bone Shield (4 s): hit while they last, you strike back for 1% of
/// your base damage per stack (50% at most; a Bone Storm tick does 200%).
const BONE_REFORGE: u16 = 0x873d;
const BONE_SHIELD: &str = "Bone Shield";
const BONE_SHIELD_WINDOW: f64 = 5.0;
const BONE_STORM: u16 = 0x873e;

/// A Soulweaver area tick already placed.
struct SoulTick {
    time: f64,
    owner: u32,
    crit: bool,
    max_hp: u64,
    damage: u32,
    skill: u16,
}

/// A rain tick seen: what later area hits of that player are compared with.
struct RainTick {
    time: f64,
    owner: u32,
    crit: bool,
    max_hp: u64,
    damage: u32,
}
/// Steam Conductor's second frost explosion comes 3 s after the cast.
const STEAM_CONDUCTOR_WINDOW: f64 = 4.5;
/// Turrets last 10 s (Mechanical Turret tooltip); with Master of Ice, Tactical Turret explodes when it disappears.
const TURRET_LIFETIME: f64 = 11.0;
/// Dwarf skills that leave a Poison DoT (Chimera Shot always, the rest with Master of Poison).
const DWARF_POISON: [&str; 4] = ["Chimera Shot", "Quick Shot", "Shrapnel Shot", "Oil Slick"];
/// Dwarf in the Box's damage comes ~0.9 s after its explosion aura; the aura is resent for ~2 s.
const BOX_EXPLOSION_WINDOW: f64 = 3.0;
/// Tighter for Lightning: the box's lightning field starts ticking right after the explosion.
/// How long Rocket Pack / Oil Slick burns keep ticking after their ground's last aura.
const FIRE_BURN_WINDOW: f64 = 5.0;
/// Explosive Support (dwarf talent) spawns this bomb; it explodes 0.2-2 s later.
const TALENT_BOMB: &str = "minion_talent_explosive_dwarf";
const TALENT_BOMB_WINDOW: f64 = 3.5;
const EXPLOSIVE_SUPPORT: &str = "Explosive Support";
const BOX_LIGHTNING_WINDOW: f64 = 1.5;
const MASTER_OF_LIGHTNING: &str = "Master of Lightning";
/// The anniversary weapons' cross aura: its damage records come with or right after its status
/// effect on the mob; values repeat for a while (captures/2026-12-10_scepter_swap_strong.pcapng:
/// 1867 of 1906 records found, 29 of 549 others taken).
const ANNIVERSARY_WINDOW: f64 = 0.1;
const ANNIVERSARY_VALUE_KEEP: f64 = 10.0;
/// Area damage (owner-tagged, no skill) we couldn't place.
const AREA_SOURCE: &str = "Area damage";
/// Ids at or above this are made up for targets whose id we never saw.
const UNNAMED_TARGET: u32 = 0xf000_0000;

#[derive(Default, Clone)]
struct Tally {
    damage: u64,
    hits: u32,
    crits: u32,
    max_hit: u32,
    /// Damage from effects that name an element (burns, frost explosions, ...).
    elements: HashMap<String, u64>,
}

impl Tally {
    fn add(&mut self, dmg: u32, crit: bool, element: Option<&str>) {
        self.damage += dmg as u64;
        self.hits += 1;
        self.crits += crit as u32;
        self.max_hit = self.max_hit.max(dmg);
        if let Some(e) = element {
            *self.elements.entry(e.to_string()).or_default() += dmg as u64;
        }
    }
    fn element_views(&self) -> Vec<ElementView> {
        let mut v: Vec<ElementView> =
            self.elements.iter().map(|(name, damage)| ElementView { name: name.clone(), damage: *damage }).collect();
        v.sort_by(|a, b| b.damage.cmp(&a.damage));
        v
    }
    fn merge(&mut self, o: &Tally) {
        self.damage += o.damage;
        self.hits += o.hits;
        self.crits += o.crits;
        self.max_hit = self.max_hit.max(o.max_hit);
        for (e, d) in &o.elements {
            *self.elements.entry(e.clone()).or_default() += d;
        }
    }
    /// Take back what `merge` added (the max hit stays).
    fn unmerge(&mut self, o: &Tally) {
        self.damage = self.damage.saturating_sub(o.damage);
        self.hits = self.hits.saturating_sub(o.hits);
        self.crits = self.crits.saturating_sub(o.crits);
        for (e, d) in &o.elements {
            if let Some(v) = self.elements.get_mut(e) {
                *v = v.saturating_sub(*d);
            }
        }
        self.elements.retain(|_, v| *v > 0);
    }
    fn crit_rate(&self) -> f64 {
        if self.hits > 0 { self.crits as f64 / self.hits as f64 } else { 0.0 }
    }
}

#[derive(Default, Clone)]
struct AttackerStats {
    total: Tally,
    /// Per skill (or summon type for summons we can't tie to a skill).
    sources: HashMap<String, Tally>,
    /// Skill uses; only known for your own character.
    casts: HashMap<String, u32>,
}

impl AttackerStats {
    fn merge(&mut self, o: &AttackerStats) {
        self.total.merge(&o.total);
        for (name, tally) in &o.sources {
            self.sources.entry(name.clone()).or_default().merge(tally);
        }
        for (name, n) in &o.casts {
            *self.casts.entry(name.clone()).or_default() += n;
        }
    }
    fn unmerge(&mut self, o: &AttackerStats) {
        self.total.unmerge(&o.total);
        for (name, tally) in &o.sources {
            if let Some(t) = self.sources.get_mut(name) {
                t.unmerge(tally);
            }
        }
        self.sources.retain(|_, t| t.hits > 0);
        for (name, n) in &o.casts {
            if let Some(c) = self.casts.get_mut(name) {
                *c = c.saturating_sub(*n);
            }
        }
        self.casts.retain(|_, c| *c > 0);
    }
}

#[derive(Clone)]
struct Encounter {
    start: f64,
    last: f64,
    attackers: HashMap<u32, AttackerStats>,
    /// The part of `attackers` given to whoever we took for you (effect hits, your casts): moved
    /// over if that guess changes.
    assumed: HashMap<u32, AttackerStats>,
    targets: HashMap<(String, String), u64>, // (name, rank) -> damage
    /// Boss killed: (time, name). The timer stops there.
    killed: Option<(f64, String)>,
    deaths: Vec<Death>,
    /// Already handed out by `take_finished` (written to disk).
    saved: bool,
    /// Set when the fight ends: who you were and the attackers' names and classes then. A zone
    /// change forgets names, and old fights are shown again later.
    frozen: Option<Frozen>,
}

/// A player died (at `time`); back up at `revived`.
#[derive(Clone)]
struct Death {
    time: f64,
    player: u32,
    blow: Option<Blow>,
    revived: Option<f64>,
}

/// A hit that brought a player to 0 HP. Second Chance can still save them.
#[derive(Clone)]
struct Blow {
    time: f64,
    by: Option<String>,
    damage: u32,
    element: Option<String>,
}

/// The server reports a death one tick (~40 ms) after the hit that caused it.
const BLOW_WINDOW: f64 = 0.3;

#[derive(Clone)]
struct Frozen {
    me: Option<u32>,
    labels: HashMap<u32, (String, Option<String>, Option<u16>)>,
}

impl Encounter {
    fn duration(&self) -> f64 {
        (self.killed.as_ref().map_or(self.last, |k| k.0) - self.start).max(1.0)
    }
}

/// Damage this soon after a boss kill (burns, last hits on adds) still goes to the boss fight.
const AFTER_KILL_GRACE: f64 = 5.0;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ElementView {
    pub name: String,
    pub damage: u64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SourceView {
    pub name: String,
    pub damage: u64,
    pub dps: f64,
    pub hits: u32,
    pub crits: u32,
    pub crit_rate: f64,
    pub max_hit: u32,
    /// Share of this attacker's damage.
    pub share: f64,
    /// Times you used this skill (your own character only).
    pub casts: u32,
    pub elements: Vec<ElementView>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AttackerView {
    pub id: u32,
    pub name: String,
    pub is_me: bool,
    pub damage: u64,
    pub dps: f64,
    pub hits: u32,
    pub crits: u32,
    pub crit_rate: f64,
    pub max_hit: u32,
    pub share: f64,
    pub sources: Vec<SourceView>,
    pub elements: Vec<ElementView>,
    /// "Ranger", "Spellweaver", ... (from zone entry, or for you from your skills).
    pub class: Option<String>,
    pub level: Option<u16>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TargetView {
    pub name: String,
    pub rank: String,
    pub damage: u64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DeathView {
    /// Seconds into the fight.
    pub time: f64,
    pub player: u32,
    pub name: String,
    pub is_me: bool,
    pub class: Option<String>,
    /// What landed the last hit; None if unknown (some damage over time, falls).
    pub by: Option<String>,
    pub damage: Option<u32>,
    pub element: Option<String>,
    /// Seconds spent dead; None if not revived during the fight.
    pub down_for: Option<f64>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EncounterView {
    pub start: f64,
    pub duration: f64,
    pub over: bool,
    /// Name of the boss whose death ended the fight.
    pub killed: Option<String>,
    pub total: u64,
    pub attackers: Vec<AttackerView>,
    pub targets: Vec<TargetView>,
    pub deaths: Vec<DeathView>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HitView {
    pub time: f64,
    pub damage: u32,
    pub crit: bool,
    pub attacker: u32,
    pub owner: u32,
    pub is_me: bool,
    pub target: u32,
    pub target_name: String,
    pub target_rank: String,
    pub counted: bool,
    /// The row it went to (empty if not counted). For the replay tool.
    pub source: String,
}

/// HP state of one target, from the HP fields carried by every hit on it.
#[derive(Clone)]
struct TargetState {
    hp: u64,
    max_hp: u64,
    first_hit: f64,
    last_hit: f64,
    /// Damage from everyone (you, party, pets) since we first saw it.
    damage: u64,
    my_damage: u64,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetHpView {
    pub id: u32,
    pub name: String,
    pub rank: String,
    pub hp: u64,
    pub max_hp: u64,
    pub pct: f64,
    pub dead: bool,
    /// Everyone's DPS on this target.
    pub dps: f64,
    pub my_damage: u64,
    /// Seconds until it dies at the current DPS (alive targets only).
    pub time_to_kill: Option<f64>,
    pub fight_time: f64,
    pub since_last_hit: f64,
}

/// Higher = more important; picks which target gets the HP bar.
fn rank_priority(rank: &str) -> u8 {
    match rank {
        "worldboss" => 8,
        "boss" => 7,
        "leader" => 6,
        "champion" => 5,
        "guardian" => 4,
        "add" => 3,
        "monster" => 2,
        "unknown" => 1,
        _ => 0, // minion (player summons)
    }
}

const ELITE_PRIORITY: u8 = 4; // guardian and up
const TARGET_MEMORY: f64 = 120.0; // forget targets not hit for this long
const MAX_TRACKED: usize = 8;

/// Your character, shown at all times (not only in a fight).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PlayerView {
    pub name: Option<String>,
    pub class: Option<String>,
    pub level: Option<u16>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub me: Option<u32>,
    pub player: Option<PlayerView>,
    pub encounter: Option<EncounterView>,
    /// The most important target hit recently (bosses first).
    pub focus_target: Option<TargetHpView>,
    /// Recently hit targets with HP, most important first.
    pub tracked_targets: Vec<TargetHpView>,
    pub recent_hits: Vec<HitView>,
    pub history: Vec<EncounterView>,
    pub known_entities: usize,
}

pub struct Meter {
    pub idle_timeout: f64,
    /// End the fight (stop the timer) when a boss dies.
    pub stop_on_boss_kill: bool,
    /// Rank categories to count; None = all.
    pub ranks: Option<Vec<String>>,
    pub include_unknown: bool,
    encounter: Option<Encounter>,
    history: VecDeque<Encounter>,
    /// Finished fights not yet handed out by `take_finished`.
    unsaved: Vec<EncounterView>,
    entities: HashMap<u32, (String, String)>, // id -> (template, rank id)
    names: HashMap<u32, String>,              // player id -> character name
    classes: HashMap<u32, (Option<&'static str>, Option<u16>)>, // player id -> class, level
    /// Your class from the skills you cast (for when no zone entry was captured).
    my_class: Option<&'static str>,
    /// Your character's name, from the zone-load message.
    my_name: Option<String>,
    /// Your entity id, from the zone load or your own player-info record. Beats the votes.
    me_known: Option<u32>,
    /// Your mercenary's name, once one of its spawns was seen. Kept across zones: the same
    /// mercenary comes back after each zone change, often spawned before we can see it.
    my_mercenary: Option<String>,
    /// Element -> (time, skill) of your last direct hit of that element. A DoT of that element
    /// with no matching skill of its own (e.g. poison mastery's stacking poison) goes to it.
    element_hits: HashMap<String, (f64, String)>,
    last_cast: Option<f64>,
    /// Your recent casts: (time, skill id).
    casts: VecDeque<(f64, u16)>,
    /// (skill, tick) of your recent casts, to spot the server relaying them back.
    my_ticks: VecDeque<(u16, u16)>,
    /// Party members' recent casts, from the server's relayed casts: player id -> (time, skill id).
    party_casts: HashMap<u32, VecDeque<(f64, u16)>>,
    me_votes: VecDeque<u32>,
    /// Effect hits that arrived before we knew which player is you (they name no attacker).
    /// Counted once a direct hit tells us; see on_hit.
    pending_effects: Vec<(f64, Hit)>,
    /// Last time a Dwarf in the Box explosion aura was seen.
    /// Dwarf in the Box explosion auras seen in the last minute (times).
    box_explosions: VecDeque<f64>,
    /// Effect auras seen in the last minute: (time, source), see decode::EFFECT_MARKERS. A history,
    /// not just the last time, because held-back effect hits are counted later with their own time.
    effect_markers: VecDeque<(f64, &'static str)>,
    /// Anniversary weapon cross aura: entity -> (time it was put on, weapon year), and its
    /// damage values -> (last time, year) for records whose own status didn't come first.
    anniversary_marks: HashMap<u32, (f64, u16)>,
    anniversary_damage: std::cell::RefCell<HashMap<u32, (f64, u16)>>,
    /// Master of Fire explosions credited recently: (time, damage). Its hits on every mob have the
    /// same damage, and some land after the aura window.
    fire_explosions: std::cell::RefCell<VecDeque<(f64, u32)>>,
    /// Rocket Pack / Oil Slick burn ticks credited recently: (time, damage). Explosions hit far
    /// harder, which keeps a burn tick inside the explosion aura's window out of Master of Fire.
    fire_burns: std::cell::RefCell<VecDeque<(f64, u32)>>,
    /// Explosive Support bomb spawns (times), and the damage of its area hits: (time, damage).
    /// Each bomb deals the same damage twice, physical (area record) and Fire (tagged record).
    talent_bombs: VecDeque<f64>,
    /// When each summon spawned (kept per zone, like `entities`).
    spawn_times: HashMap<u32, f64>,
    talent_bomb_hits: std::cell::RefCell<VecDeque<(f64, u32)>>,
    rain_ticks: std::cell::RefCell<VecDeque<RainTick>>,
    soul_ticks: std::cell::RefCell<VecDeque<SoulTick>>,
    /// Last hit that brought each player to 0 HP.
    blows: HashMap<u32, Blow>,
    /// Players dead right now.
    dead: std::collections::HashSet<u32>,
    recent: VecDeque<HitView>,
    targets: HashMap<u32, TargetState>,
    /// Every hit decoded so far, counted or not.
    pub hits_seen: u64,
}

impl Meter {
    pub fn new() -> Self {
        Self {
            idle_timeout: 30.0,
            stop_on_boss_kill: true,
            ranks: None,
            include_unknown: false,
            encounter: None,
            history: VecDeque::new(),
            unsaved: Vec::new(),
            entities: HashMap::new(),
            names: HashMap::new(),
            classes: HashMap::new(),
            my_class: None,
            my_name: None,
            me_known: None,
            my_mercenary: None,
            element_hits: HashMap::new(),
            last_cast: None,
            casts: VecDeque::new(),
            my_ticks: VecDeque::new(),
            party_casts: HashMap::new(),
            me_votes: VecDeque::new(),
            pending_effects: Vec::new(),
            box_explosions: VecDeque::new(),
            effect_markers: VecDeque::new(),
            anniversary_marks: HashMap::new(),
            anniversary_damage: std::cell::RefCell::new(HashMap::new()),
            fire_explosions: Default::default(),
            fire_burns: Default::default(),
            talent_bombs: VecDeque::new(),
            spawn_times: HashMap::new(),
            talent_bomb_hits: Default::default(),
            rain_ticks: Default::default(),
            soul_ticks: Default::default(),
            blows: HashMap::new(),
            dead: Default::default(),
            recent: VecDeque::new(),
            targets: HashMap::new(),
            hits_seen: 0,
        }
    }

    pub fn me(&self) -> Option<u32> {
        if self.me_known.is_some() {
            return self.me_known;
        }
        let mut counts: HashMap<u32, usize> = HashMap::new();
        for v in &self.me_votes {
            *counts.entry(*v).or_default() += 1;
        }
        counts.into_iter().max_by_key(|(id, c)| (*c, std::cmp::Reverse(*id))).map(|(id, _)| id)
    }

    /// Your recent casts (time, skill name), oldest first. For the replay tool.
    pub fn cast_log(&self) -> impl Iterator<Item = (f64, String)> + '_ {
        self.casts.iter().map(|(t, id)| (*t, skill_name(*id)))
    }

    pub fn on_cast(&mut self, t: f64, skill: u16, tick: u16) {
        self.last_cast = Some(t);
        self.casts.push_back((t, skill));
        self.my_ticks.push_back((skill, tick));
        if self.my_ticks.len() > 64 {
            self.my_ticks.pop_front();
        }
        if MAGE_SKILLS.contains(&skill) {
            self.my_class = Some("Spellweaver");
        } else if RANGER_SKILLS.contains(&skill) {
            self.my_class = Some("Ranger");
        } else if DK_SKILLS.contains(&skill) {
            self.my_class = Some("Dragonknight");
        } else if let Some(class) = skill_class(skill) {
            self.my_class = Some(class);
        }
        while self.casts.front().is_some_and(|c| t - c.0 > 60.0) {
            self.casts.pop_front();
        }
        // Count it in the running fight (casts before a fight are added when it starts).
        let idle = self.idle_timeout;
        if let (Some(me), Some(enc)) = (self.me(), self.encounter.as_mut()) {
            if t - enc.last <= idle {
                *enc.attackers.entry(me).or_default().casts.entry(skill_name(skill)).or_default() += 1;
                *enc.assumed.entry(me).or_default().casts.entry(skill_name(skill)).or_default() += 1;
            }
        }
    }

    /// A skill use the server relayed. It names no caster: skip your own (same skill and tick as
    /// one you sent), then credit it to the one other player in the zone of that skill's class.
    /// With two players of that class it can't be told apart, so it's dropped.
    pub fn on_relayed_cast(&mut self, t: f64, c: RelayedCast) {
        if self.my_ticks.contains(&(c.skill, c.tick)) {
            return;
        }
        let (Some(me), Some(class)) = (self.me(), skill_class(c.skill)) else { return };
        let mut who = self.classes.iter().filter(|(id, (cl, _))| **id != me && *cl == Some(class)).map(|(id, _)| *id);
        let (Some(id), None) = (who.next(), who.next()) else { return };
        let q = self.party_casts.entry(id).or_default();
        q.push_back((t, c.skill));
        while q.front().is_some_and(|c| t - c.0 > 60.0) {
            q.pop_front();
        }
        let idle = self.idle_timeout;
        if let Some(enc) = self.encounter.as_mut() {
            if t - enc.last <= idle {
                *enc.attackers.entry(id).or_default().casts.entry(skill_name(c.skill)).or_default() += 1;
            }
        }
    }

    /// Burns, explosions and talent procs: the most likely skill of that element cast recently.
    fn effect_source(&self, t: f64, element: Option<&str>, dmg: u32) -> String {
        let Some(element) = element else {
            return self.recent_skill(t).unwrap_or_else(|| OTHER_SOURCE.into());
        };
        // A frost explosion aura just before the record names its source exactly.
        if element == "Ice" && self.my_class == Some("Steam Mechanicus") {
            if let Some(source) = self.marker_near(t, "Ice") {
                return source.into();
            }
        }
        // Master of Fire (dwarf) level 2: a fire explosion right after its aura, the same damage on
        // every mob; hits of it that land after the aura window are matched by that damage.
        if element == "Fire" && self.my_class == Some("Steam Mechanicus") {
            // Explosive Support: the Fire half of a talent bomb. It comes in the same message as the
            // physical half (area record) but may crit on its own, or alone with the damage of an
            // earlier physical half (the mob died to it).
            let paired = self.talent_bomb_hits.borrow().iter().any(|(ht, d)| {
                let dt = t - ht;
                (0.0..=0.05).contains(&dt) || (*d == dmg && (0.0..=TALENT_BOMB_WINDOW).contains(&dt))
            });
            if paired {
                return EXPLOSIVE_SUPPORT.into();
            }
            // Iron Drone's explosion.
            if self.effect_markers.iter().any(|(mt, src)| *src == "Iron Drone" && (0.0..=0.8).contains(&(t - mt))) {
                return "Iron Drone".into();
            }
            // Its explosion on Rocket Pack landing / Iron Fist / Iron Pounce counts as the talent's.
            if self.effect_markers.iter().any(|(mt, src)| *src == EXPLOSIVE_SUPPORT && (0.0..=0.4).contains(&(t - mt))) {
                return EXPLOSIVE_SUPPORT.into();
            }
            let mut fe = self.fire_explosions.borrow_mut();
            fe.retain(|(ft, _)| t - ft <= 2.0);
            let burn_max = self.fire_burns.borrow().iter().filter(|(bt, _)| t - bt <= FIRE_BURN_WINDOW).map(|b| b.1).max().unwrap_or(0);
            let big = dmg as f64 > burn_max as f64 * 1.5;
            let aura = self.effect_markers.iter().any(|(mt, src)| *src == "Master of Fire" && (0.0..=0.4).contains(&(t - mt)));
            if big && (fe.iter().any(|(ft, d)| *d == dmg && *ft <= t) || aura) {
                fe.push_back((t, dmg));
                return "Master of Fire".into();
            }
            drop(fe);
            // With Master of Fire the box's explosion turns Fire, ~0.9 s after its own fire aura (the
            // plain box aura isn't enough: burns from other skills tick through it).
            let box_fire = |(mt, src): &(f64, &str)| *src == "Dwarf in the Box" && (0.0..=1.5).contains(&(t - mt));
            if self.effect_markers.iter().any(box_fire) {
                return "Dwarf in the Box".into();
            }
        }
        // Master of Lightning (dwarf): the box's explosion turns Lightning (its record comes ~0.9 s
        // after the aura), then the box leaves a lightning field for 10 s; getting stunned and
        // C14 Micro Rocket (level 2) also leave fields. The fields go under the mastery itself.
        if element == "Lightning" && self.my_class == Some("Steam Mechanicus") {
            let explosion = self.box_explosions.iter().any(|b| (0.0..=BOX_LIGHTNING_WINDOW).contains(&(t - b)));
            return if explosion { "Dwarf in the Box".into() } else { MASTER_OF_LIGHTNING.into() };
        }
        // Master of Lightning's fields (Lightning Strike's, and the one when you're stunned): their
        // ticks while the field aura is up, not the Lightning skill cast last.
        if element == "Lightning" && self.marker_near(t, "Lightning") == Some(MASTER_OF_LIGHTNING) {
            return MASTER_OF_LIGHTNING.into();
        }
        // With Master of Poison the box's explosion is a tagged DamageDonePoison record instead
        // of an area record; it still comes right after the explosion aura.
        // Master of Ice makes it an ice explosion the same way. Poison/Ice only: Fire burns keep
        // ticking through the ~2 s the aura is resent.
        if matches!(element, "Poison" | "Ice") && self.box_exploded_before(t) {
            return "Dwarf in the Box".into();
        }
        let recent_within = |name: &str, window: f64| {
            self.casts.iter().rev().find(|(ct, id)| *ct <= t && t - ct <= window && skill_name(*id) == name).map(|c| c.0)
        };
        // Master of Ice (dwarf, from its tooltip): Steam Conductor casts a frost explosion on use
        // and another 3 s later, Bomb adds one, and Tactical Turret explodes when it disappears.
        // Fallbacks for when no aura was seen.
        if element == "Ice" && self.my_class == Some("Steam Mechanicus") {
            if recent_within("Steam Conductor", STEAM_CONDUCTOR_WINDOW).is_some() {
                return "Steam Conductor".into();
            }
            if recent_within("Bomb", BOMB_WINDOW).is_some() {
                return "Bomb".into();
            }
            if recent_within("Tactical Turret", TURRET_LIFETIME).is_some() {
                return "Tactical Turret".into();
            }
        }
        // A talent proc right after its skill's cast wins over skills of the same element.
        if let Some((_, _, talent)) =
            TALENT_PROCS.iter().find(|(skill, el, _)| *el == element && recent_within(skill, TALENT_PROC_WINDOW).is_some())
        {
            return talent.to_string();
        }
        // Master of Fire burns (dwarf): ticks while Rocket Pack's burning ground or Oil Slick's
        // puddle is active go to that skill (after Heavy Shot's own Fire part, just above). The
        // burn keeps ticking a few seconds after the mob leaves the ground and the aura stops.
        if element == "Fire" && self.my_class == Some("Steam Mechanicus") {
            let burn = self
                .effect_markers
                .iter()
                .filter(|(mt, src)| matches!(*src, "Rocket Pack" | "Oil Slick" | "Heavy Shot") && (0.0..=FIRE_BURN_WINDOW).contains(&(t - mt)))
                .max_by(|a, b| a.0.total_cmp(&b.0));
            if let Some(&(_, source)) = burn {
                let mut fb = self.fire_burns.borrow_mut();
                fb.retain(|(bt, _)| t - bt <= FIRE_BURN_WINDOW);
                fb.push_back((t, dmg));
                return source.into();
            }
        }
        // Dragonknight Lightning effect ticks (not Outburst's, handled just above): Master of
        // Lightning's field, not whichever Lightning skill hit last.
        if element == "Lightning" && self.my_class == Some("Dragonknight") {
            return MASTER_OF_LIGHTNING.into();
        }
        let recent = |name: &str| recent_within(name, EFFECT_WINDOW);
        // Master of Poison (dwarf): Quick Shot, Shrapnel Shot and Oil Slick each leave a Poison
        // DoT; credit the one used last (captures/2026-11-13_dwarf_poison_mastery.pcapng).
        if element == "Poison" {
            if let Some((_, name)) = DWARF_POISON
                .iter()
                .filter_map(|s| recent(s).map(|ct| (ct, *s)))
                .max_by(|a, b| a.0.total_cmp(&b.0))
            {
                return name.into();
            }
        }
        effect_skills(element)
            .iter()
            .find(|s| recent(s).is_some())
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                // Toxic Explosion's skill id isn't known yet, so its cast can't be matched; but a
                // mage's only poison damage is Toxic Explosion.
                if let Some((ht, skill)) = self.element_hits.get(element) {
                    if *ht <= t + 0.05 && t - ht <= EFFECT_WINDOW {
                        return skill.clone();
                    }
                }
                let mage = self.casts.iter().any(|(_, id)| MAGE_SKILLS.contains(id));
                match element {
                    "Poison" if mage => "Toxic Explosion".into(),
                    // A frost DoT ticking once a second; with no Ice skill of yours behind it
                    // (rangers have none) it's Jewel of Eternal Scorn's ice field.
                    "Ice" if !mage => "Jewel of Eternal Scorn".into(),
                    // Dragonknights have no Lightning skill: it's Master of Lightning's field
                    // (SetLight2026_warrior_lightning_field_aura; the user says it's the mastery).
                    "Lightning" if self.my_class == Some("Dragonknight") => MASTER_OF_LIGHTNING.into(),
                    _ => format!("{element} effects"),
                }
            })
    }

    /// A box explosion aura in the few seconds before 	.
    fn box_exploded_before(&self, t: f64) -> bool {
        self.box_explosions.iter().any(|b| (0.0..=BOX_EXPLOSION_WINDOW).contains(&(t - b)))
    }

    pub fn on_box_explosion(&mut self, t: f64) {
        self.box_explosions.push_back(t);
        while self.box_explosions.front().is_some_and(|b| t - b > 60.0) {
            self.box_explosions.pop_front();
        }
    }

    /// The anniversary weapon's cross aura damaged `entity` (its status effect, sent with the damage).
    pub fn on_anniversary_effect(&mut self, t: f64, year: u16, entity: u32) {
        self.anniversary_marks.retain(|_, (mt, _)| t - *mt <= ANNIVERSARY_WINDOW);
        self.anniversary_marks.insert(entity, (t, year));
    }

    /// The anniversary weapon, if this effect record is its cross aura: its status effect was just
    /// put on the target, or the record repeats the damage of one that was (the aura's damage comes
    /// in a few fixed values, and some records arrive before their status effect).
    fn anniversary_source(&self, t: f64, hit: &Hit) -> Option<&'static str> {
        let mut values = self.anniversary_damage.borrow_mut();
        let year = match self.anniversary_marks.get(&hit.target) {
            Some(&(mt, year)) if (0.0..=ANNIVERSARY_WINDOW).contains(&(t - mt)) => {
                values.insert(hit.damage, (t, year));
                year
            }
            _ => match values.get(&hit.damage) {
                Some(&(vt, year)) if t - vt <= ANNIVERSARY_VALUE_KEEP => year,
                _ => return None,
            },
        };
        values.retain(|_, (vt, _)| t - *vt <= ANNIVERSARY_VALUE_KEEP);
        Some(anniversary_weapon(year, self.my_class))
    }

    pub fn on_effect_marker(&mut self, t: f64, source: &'static str) {
        self.effect_markers.push_back((t, source));
        while self.effect_markers.front().is_some_and(|m| t - m.0 > 60.0) {
            self.effect_markers.pop_front();
        }
    }

    /// An aura of this source seen just before `t` (within its own window).
    fn source_marker_near(&self, t: f64, source: &str) -> bool {
        self.effect_markers.iter().any(|(mt, src)| {
            *src == source && EFFECT_MARKERS.iter().any(|(_, s, _, win)| s == src && (0.0..=*win).contains(&(t - mt)))
        })
    }

    /// The effect aura of this element seen just before 	 (within its own window): the most recent,
    /// and on a tie (auras resent together) the source you cast last.
    fn marker_near(&self, t: f64, element: &str) -> Option<&'static str> {
        let cast_at = |name: &str| self.casts.iter().rev().find(|(_, id)| skill_name(*id) == name).map_or(f64::MIN, |c| c.0);
        self.effect_markers
            .iter()
            .filter(|(mt, src)| {
                EFFECT_MARKERS.iter().any(|(_, s, el, win)| s == src && *el == element && (0.0..=*win).contains(&(t - mt)))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0).then(cast_at(a.1).total_cmp(&cast_at(b.1))))
            .map(|m| m.1)
    }

    /// A Dragonknight's untagged Physical area hit: Bleed or Unleashed Dragon, going by that
    /// player's own casts (the rain aura doesn't say whose it is).
    fn dragonknight_area(&self, t: f64, hit: &Hit, casts: &VecDeque<(f64, u16)>) -> Option<String> {
        if hit.element.as_deref() != Some("Physical") {
            return None;
        }
        let cast_within = |ids: &[u16], window: f64| casts.iter().rev().find(|(ct, id)| ids.contains(id) && (0.0..=window).contains(&(t - ct)));
        let bleed = cast_within(&BLEED_SKILLS, BLEED_WINDOW);
        let rain = cast_within(&[FURY_SKILL], RAIN_WINDOW).is_some() && self.source_marker_near(t, UNLEASHED_DRAGON);
        if let Some((_, id)) = bleed {
            let is_bleed = !rain || {
                // Both running. The rain does 200% of base damage, the Bleed 2% a stack (100% at
                // most): compare with the rain on an equal mob, or by tick timing before there is one.
                let ticks = self.rain_ticks.borrow();
                let biggest = ticks
                    .iter()
                    .filter(|r| r.owner == hit.owner && r.crit == hit.crit && r.max_hp == hit.target_max_hp && t - r.time <= RAIN_WINDOW)
                    .map(|r| r.damage)
                    .max();
                match biggest {
                    Some(d) => (hit.damage as f64) < d as f64 * 0.6,
                    None => casts.iter().any(|(ct, id)| {
                        let after = t - ct - BLEED_PHASE;
                        BLEED_SKILLS.contains(id) && (-0.12..=BLEED_WINDOW).contains(&after) && (after - after.round()).abs() <= 0.12
                    }),
                }
            };
            if is_bleed {
                return Some(skill_name(*id));
            }
        }
        if !rain {
            return None;
        }
        let mut ticks = self.rain_ticks.borrow_mut();
        ticks.retain(|r| t - r.time <= RAIN_WINDOW);
        ticks.push_back(RainTick { time: t, owner: hit.owner, crit: hit.crit, max_hp: hit.target_max_hp, damage: hit.damage });
        Some(UNLEASHED_DRAGON.into())
    }

    /// A Soulweaver's untagged area tick, going by that player's own casts. With several of the
    /// skills running: the one that did this same damage on an equal mob before, else the one
    /// whose tick timing fits best.
    fn soulweaver_area(&self, t: f64, hit: &Hit, casts: &VecDeque<(f64, u16)>) -> Option<String> {
        // (skill, how far off its tick timing this hit is)
        let running: Vec<(u16, f64)> = SOULWEAVER_TICKS
            .iter()
            .filter_map(|&(skill, element, first, every, last)| {
                // A mastery may change the element, but never from one of these two to the other.
                let is = hit.element.as_deref().unwrap_or("Physical");
                if is != element && matches!(is, "Physical" | "NetherMagic") {
                    return None;
                }
                let (ct, _) = casts.iter().rev().find(|(ct, id)| *id == skill && (first - 0.3..=last).contains(&(t - ct)))?;
                let n = (t - ct - first) / every;
                Some((skill, (n - n.round()).abs() * every))
            })
            .collect();
        let mut ticks = self.soul_ticks.borrow_mut();
        ticks.retain(|s| t - s.time <= 12.5);
        let shield = hit.element.as_deref() == Some("Physical")
            && casts.iter().any(|(ct, id)| *id == BONE_REFORGE && (0.0..=BONE_SHIELD_WINDOW).contains(&(t - ct)));
        if shield {
            let storm = ticks
                .iter()
                .filter(|s| s.skill == BONE_STORM && s.owner == hit.owner && s.crit == hit.crit && s.max_hp == hit.target_max_hp)
                .map(|s| s.damage)
                .max();
            let is_shield = match storm {
                Some(d) => (hit.damage as f64) < d as f64 * 0.3,
                // Nothing to compare with: unless it fits Bone Storm's or Bone Prison's timing.
                None => {
                    let prison = self.source_marker_near(t, "Bone Prison")
                        && casts.iter().any(|(ct, id)| *id == BONE_PRISON && (t - ct - BONE_PRISON_DELAY).abs() <= 0.15);
                    !prison && running.iter().all(|r| r.1 > 0.15)
                }
            };
            if is_shield {
                return Some(BONE_SHIELD.into());
            }
        }
        // Bone Cleaver's Bone Prison hit, unless Bone Storm's timing fits it better.
        if hit.element.as_deref() == Some("Physical") && self.source_marker_near(t, "Bone Prison") {
            let off = casts.iter().rev().find(|(_, id)| *id == BONE_PRISON).map(|(ct, _)| (t - ct - BONE_PRISON_DELAY).abs());
            if off.is_some_and(|o| o <= 0.3 && running.iter().all(|r| o <= r.1)) {
                return Some(skill_name(BONE_PRISON));
            }
        }
        let known = ticks
            .iter()
            .rev()
            .find(|s| {
                s.owner == hit.owner
                    && s.crit == hit.crit
                    && s.max_hp == hit.target_max_hp
                    && s.damage == hit.damage
                    && running.iter().any(|r| r.0 == s.skill)
            })
            .map(|s| s.skill);
        let skill = known.or_else(|| running.iter().min_by(|a, b| a.1.total_cmp(&b.1)).map(|r| r.0))?;
        ticks.push_back(SoulTick { time: t, owner: hit.owner, crit: hit.crit, max_hp: hit.target_max_hp, damage: hit.damage, skill });
        Some(skill_name(skill))
    }

    /// Untagged area damage that names its owner: Dwarf in the Box right after its explosion
    /// aura, otherwise a Mine the owner placed (mines can wait a long time for a mob).
    fn area_source(&self, t: f64, hit: &Hit, mine: bool) -> String {
        let casts = if mine { Some(&self.casts) } else { self.party_casts.get(&hit.owner) };
        if let Some(source) = casts.and_then(|q| self.dragonknight_area(t, hit, q).or_else(|| self.soulweaver_area(t, hit, q))) {
            return source;
        }
        let dmg = hit.damage;
        if self.box_exploded_before(t) {
            return "Dwarf in the Box".into();
        }
        // Bomb's explosion lands ~1.8 s after the cast, together with its Fire record. Explosive
        // Support's bombs look the same; whichever came last.
        let bomb = casts.and_then(|q| q.iter().rev().find(|(ct, id)| *id == BOMB_SKILL && *ct <= t && t - ct <= BOMB_WINDOW)).map(|c| c.0);
        let talent = self.talent_bombs.iter().rev().find(|b| **b <= t && t - *b <= TALENT_BOMB_WINDOW).copied();
        match (bomb, talent) {
            (b, Some(tb)) if b.is_none_or(|b| tb >= b) => {
                let mut hits = self.talent_bomb_hits.borrow_mut();
                hits.retain(|(ht, _)| t - ht <= TALENT_BOMB_WINDOW);
                hits.push_back((t, dmg));
                return EXPLOSIVE_SUPPORT.into();
            }
            (Some(_), _) => return "Bomb".into(),
            _ => {}
        }
        if casts.is_some_and(|q| q.iter().any(|(ct, id)| *id == MINE_SKILL && *ct <= t && t - ct <= 60.0)) {
            return "Mine".into();
        }
        AREA_SOURCE.into()
    }

    /// The damaging skill you cast most recently before `t`.
    fn recent_skill(&self, t: f64) -> Option<String> {
        recent_damaging(&self.casts, t)
    }
}

/// The damaging skill in `casts` used most recently before `t`.
fn recent_damaging(casts: &VecDeque<(f64, u16)>, t: f64) -> Option<String> {
    {
        casts
            .iter()
            .rev()
            .filter(|(ct, id)| *ct <= t + 0.05 && t - ct <= SKILL_WINDOW && skill_deals_damage(*id))
            .map(|(_, id)| skill_name(*id))
            .next()
    }
}

impl Meter {

    pub fn on_spawn(&mut self, t: f64, s: Spawn) {
        if summon_skill(&s.template).is_some() {
            self.spawn_times.insert(s.id, t);
        }
        if s.template == TALENT_BOMB {
            self.talent_bombs.push_back(t);
            while self.talent_bombs.front().is_some_and(|b| t - b > 60.0) {
                self.talent_bombs.pop_front();
            }
        }
        self.entities.insert(s.id, (s.template, s.rank));
    }

    /// A spawned monster (any rank except player summons).
    fn is_mob(&self, id: u32) -> bool {
        self.entities.get(&id).is_some_and(|(_, rank)| rank_category(rank) != "minion")
    }

    /// New zone: entity ids are reused for different things, so forget them and end the fight.
    pub fn on_zone_change(&mut self) {
        self.finish();
        self.entities.clear();
        self.spawn_times.clear();
        self.names.clear();
        self.classes.clear();
        self.party_casts.clear();
        self.targets.clear();
        self.blows.clear();
        self.dead.clear();
        self.me_votes.clear();
        self.me_known = None;
        self.pending_effects.clear();
    }

    /// You entered a zone as `name` (decode::zone_load_player).
    pub fn on_local_player(&mut self, name: String, class: Option<&'static str>, id: Option<u32>) {
        if self.my_name.as_deref() != Some(name.as_str()) {
            // Another character: what we learned from casts was about the old one.
            self.my_class = None;
        }
        if class.is_some() {
            self.my_class = class;
        }
        self.my_name = Some(name);
        // The id in the zone load is not your entity id since the 2026-11 update; your player
        // record (on_player, matched by name) gives the real one.
        let _ = id;
    }

    /// Your character as far as we know it: name and class from the zone load and your player
    /// record, else from combat. None until either (the UI asks you to change map).
    pub fn player(&self) -> Option<PlayerView> {
        let me = self.me();
        let name = self.my_name.clone().or_else(|| me.and_then(|id| self.names.get(&id).cloned()));
        let (class, level) = me.and_then(|id| self.classes.get(&id).copied()).unwrap_or((None, None));
        let class = class.or(self.my_class);
        if name.is_none() && class.is_none() {
            return None;
        }
        Some(PlayerView { name, class: class.map(String::from), level })
    }

    pub fn on_player(&mut self, p: PlayerInfo) {
        if self.my_name.as_deref() == Some(p.name.as_str()) {
            self.me_known = Some(p.id);
            if p.class.is_some() {
                self.my_class = p.class;
            }
        }
        self.names.insert(p.id, p.name);
        if p.class.is_some() {
            self.classes.insert(p.id, (p.class, p.level));
        }
    }

    /// Class and level of a player, if known.
    fn player_class(&self, id: u32, is_me: bool) -> (Option<String>, Option<u16>) {
        match self.classes.get(&id) {
            Some((c, l)) => (c.map(String::from), *l),
            None if is_me => (self.my_class.map(String::from), None),
            None => (None, None),
        }
    }

    /// Character name if the server sent it, else a placeholder.
    pub fn player_name(&self, id: u32) -> String {
        match self.names.get(&id) {
            Some(n) => n.clone(),
            None if self.me() == Some(id) => "You".into(),
            None => format!("Player {:04x}", id & 0xffff),
        }
    }

    /// Which skill a hit belongs to. Summons map to the skill that creates them; your direct hits
    /// go to your last damaging cast, party members' to theirs (from relayed casts).
    fn source_name(&self, t: f64, hit: &Hit, mine: bool) -> String {
        // Rift Force's echo of any hit (yours, your mercenary's or your summons'): its own row.
        if hit.echo {
            return RIFT_FORCE.into();
        }
        // Area records come with their owner as attacker; tagged effects have none.
        if hit.effect && hit.attacker != 0 {
            return self.area_source(t, hit, mine);
        }
        if hit.effect {
            if let Some(weapon) = self.anniversary_source(t, hit) {
                return weapon.into();
            }
            return self.effect_source(t, hit.element.as_deref(), hit.damage);
        }
        if hit.attacker != hit.owner {
            return match self.entities.get(&hit.attacker) {
                Some((template, _)) => mercenary_name(template)
                    .or_else(|| summon_skill(template).map(String::from))
                    .unwrap_or_else(|| summon_name(template)),
                None if mine => self.my_mercenary.clone().unwrap_or_else(|| UNKNOWN_MERCENARY.into()),
                None => UNKNOWN_MERCENARY.into(),
            };
        }
        let skill = if mine {
            self.recent_skill(t)
        } else {
            self.party_casts.get(&hit.owner).and_then(|q| recent_damaging(q, t))
        };
        skill.unwrap_or_else(|| OTHER_SOURCE.into())
    }

    /// (readable name, rank category) of an entity.
    pub fn target_label(&self, id: u32) -> (String, String) {
        match self.entities.get(&id) {
            Some((template, rank)) => (pretty_name(template), rank_category(rank)),
            None => ("unknown".into(), "unknown".into()),
        }
    }

    fn counts(&self, rank: &str) -> bool {
        match &self.ranks {
            None => true,
            Some(r) if r.is_empty() => true,
            Some(r) => r.iter().any(|x| x == rank) || (rank == "unknown" && self.include_unknown),
        }
    }

    /// A mercenary or a summon from a player skill (minion_packofwolves, minion_summontree...).
    /// Mob summons are named after their boss (boss_grimmag_minion_...), so they don't match.
    fn is_player_summon(&self, id: u32) -> bool {
        self.entities.get(&id).is_some_and(|(tpl, _)| tpl.starts_with("mercenary_") || tpl.starts_with("minion_"))
    }

    /// Remember a hit that brought a player to 0 HP, in case they die of it.
    fn note_blow(&mut self, t: f64, hit: &Hit) {
        if hit.target_hp != 0 || !self.may_be_player(hit.victim) || self.dead.contains(&hit.victim) {
            return;
        }
        // Unseen monsters land here too; they never get a health record.
        self.blows.retain(|_, b| (t - b.time).abs() <= BLOW_WINDOW);
        let by = [hit.attacker, hit.owner].into_iter().find_map(|id| {
            if id == 0 {
                return None;
            }
            match self.entities.get(&id) {
                Some((template, _)) => Some(pretty_name(template)),
                None => self.names.get(&id).cloned(),
            }
        });
        self.blows.insert(hit.victim, Blow { time: t, by, damage: hit.damage, element: hit.element.clone() });
    }

    /// Not a known monster or summon. Health records only come for players (84 of 84 in the
    /// captures of the current client), also before we've seen their name.
    fn may_be_player(&self, id: u32) -> bool {
        id != 0 && !self.entities.contains_key(&id)
    }

    /// A player's health changed (decode::find_health): 0 = died, above 0 = alive.
    pub fn on_health(&mut self, t: f64, id: u32, hp: u32) {
        if hp > 0 {
            // Keeps the blow: a health record from just before the hit can share its message.
            if self.dead.remove(&id) {
                if let Some(d) = self.encounter.as_mut().and_then(|e| e.deaths.iter_mut().rev().find(|d| d.player == id)) {
                    d.revived.get_or_insert(t);
                }
            }
            return;
        }
        if !self.may_be_player(id) || !self.dead.insert(id) {
            return;
        }
        let blow = self.blows.remove(&id).filter(|b| t - b.time <= BLOW_WINDOW);
        let idle = self.idle_timeout;
        if let Some(e) = self.encounter.as_mut().filter(|e| !e.saved && e.killed.is_none() && t - e.last <= idle) {
            let time = blow.as_ref().map_or(t, |b| b.time);
            e.deaths.push(Death { time, player: id, blow, revived: None });
        }
    }

    pub fn on_hit(&mut self, t: f64, hit: Hit) {
        let me_before = self.me();
        self.note_blow(t, &hit);
        self.on_hit_inner(t, hit);
        // You turned out to be someone else (the first vote came from another player's hit right
        // after your cast, then your burns piled onto it): move what was counted as yours.
        if let (Some(old), Some(new)) = (me_before, self.me()) {
            if old != new && !self.names.contains_key(&old) {
                if let Some(enc) = self.encounter.as_mut() {
                    if let Some(moved) = enc.assumed.remove(&old) {
                        if let Some(a) = enc.attackers.get_mut(&old) {
                            a.unmerge(&moved);
                            if a.total.hits == 0 && a.casts.is_empty() {
                                enc.attackers.remove(&old);
                            }
                        }
                        enc.attackers.entry(new).or_default().merge(&moved);
                        enc.assumed.entry(new).or_default().merge(&moved);
                    }
                }
            }
        }
        // You're known now: count the effect hits that came first (a Bomb opening a fight).
        if !self.pending_effects.is_empty() && self.me().is_some() {
            for (pt, ph) in std::mem::take(&mut self.pending_effects) {
                self.on_hit_inner(pt, ph);
            }
        }
    }

    fn on_hit_inner(&mut self, t: f64, mut hit: Hit) {
        let mut retargeted = false;
        if self.is_player_summon(hit.target) {
            // Damage your summons take: mob hits, and burns (effect records have no attacker).
            let from_us = self.is_player_summon(hit.attacker) || (hit.owner != 0 && Some(hit.owner) == self.me());
            if hit.effect || !from_us {
                return;
            }
            // Summon hits sometimes carry a summon's id in the target slot while the HP fields
            // are the real target's (seen with Wild Pack on Grimmag): find it by max HP instead.
            hit.target = 0;
            retargeted = true;
        }
        if hit.target == 0 {
            // No target id in the record: use the recently hit target with the same max HP.
            let found = self
                .targets
                .iter()
                .filter(|(_, ts)| ts.max_hp == hit.target_max_hp && t - ts.last_hit < self.idle_timeout)
                .max_by(|a, b| a.1.last_hit.total_cmp(&b.1.last_hit).then(a.0.cmp(b.0)))
                .map(|(id, _)| *id);
            // Not seen yet (e.g. pets, whose hits never carry the target id): track it under a
            // made-up id per max HP so its damage and HP still count.
            // A hit on your own summon with no matching enemy (Flamethrower burning your own
            // Dwarf in the Box) is not damage to anything.
            if found.is_none() && retargeted {
                return;
            }
            hit.target = found.unwrap_or(UNNAMED_TARGET | (hit.target_max_hp as u32 & 0x0fff_ffff));
        }
        // Effect damage has no attacker; the server only sends it for your own damage.
        // Area records (box explosion, mines) name their owner instead: keep it. With no direct
        // hit yet to tell who you are, an owner while you've been casting is most likely you.
        if hit.effect && hit.owner != 0 && self.me().is_none() && self.last_cast.is_some_and(|c| t - c <= 60.0) {
            self.me_votes.push_back(hit.owner);
        }
        // Effect hits we give to you don't vote for who you are (or one wrong guess sticks).
        let mut assumed_mine = false;
        if hit.effect && hit.owner == 0 {
            match self.me() {
                Some(me) => {
                    // attacker stays 0: that's how source_name tells these from area records.
                    hit.owner = me;
                    assumed_mine = true;
                }
                None => {
                    // Only worth keeping if you've been casting: then it's most likely yours.
                    if self.last_cast.is_some_and(|c| t - c <= EFFECT_WINDOW) {
                        self.pending_effects.retain(|(pt, _)| t - pt <= EFFECT_WINDOW);
                        if self.pending_effects.len() < 64 {
                            self.pending_effects.push((t, hit));
                        }
                    }
                    return;
                }
            }
        }
        // Mobs hitting you, your party or each other.
        if self.is_mob(hit.owner) || self.is_mob(hit.attacker) || Some(hit.target) == self.me() || self.names.contains_key(&hit.target) {
            return;
        }
        // Overkill: the killing blow only counts the HP the target had left.
        // A target we haven't seen yet was at full HP (one-shots).
        if hit.target_hp == 0 && hit.target_max_hp > 0 {
            let left = match self.targets.get(&hit.target).filter(|ts| ts.max_hp == hit.target_max_hp) {
                Some(ts) => ts.hp,
                None => hit.target_max_hp,
            };
            hit.damage = hit.damage.min(left.min(u32::MAX as u64) as u32);
            if hit.damage == 0 {
                return; // already dead
            }
        }
        // Pets and summons are credited to their owner.
        let who = hit.owner;
        // A party member of another class can't be you (their hits land right after your casts too).
        let other_class = match (self.my_class, self.classes.get(&who).and_then(|c| c.0)) {
            (Some(mine), Some(theirs)) => mine != theirs,
            _ => false,
        };
        // A summon spawned by a skill you just cast (turrets fire a few seconds after the cast,
        // past CAST_WINDOW): its owner is you.
        let my_summon = hit.attacker != hit.owner
            && self.entities.get(&hit.attacker).and_then(|(tpl, _)| summon_skill(tpl)).zip(self.spawn_times.get(&hit.attacker)).is_some_and(
                |(skill, st)| self.casts.iter().any(|(ct, id)| (0.0..=CAST_WINDOW).contains(&(st - ct)) && skill_name(*id) == skill),
            );
        if let Some(c) = self.last_cast.filter(|_| !other_class && !assumed_mine) {
            if (0.0..=CAST_WINDOW).contains(&(t - c)) || my_summon {
                self.me_votes.push_back(who);
                if self.me_votes.len() > ME_VOTES {
                    self.me_votes.pop_front();
                }
            }
        }
        self.hits_seen += 1;
        let (name, rank) = self.target_label(hit.target);
        let counted = self.counts(&rank);
        let me = self.me();

        // A real id for a target we were tracking under a made-up one: move its state over.
        if hit.target < UNNAMED_TARGET && hit.target_max_hp > 0 {
            let fake = UNNAMED_TARGET | (hit.target_max_hp as u32 & 0x0fff_ffff);
            if !self.targets.contains_key(&hit.target) {
                if let Some(ts) = self.targets.remove(&fake) {
                    self.targets.insert(hit.target, ts);
                }
            }
        }
        // Target HP is tracked for every hit, filtered or not.
        if hit.target_max_hp > 0 {
            let ts = self.targets.entry(hit.target).or_insert(TargetState {
                hp: hit.target_hp,
                max_hp: hit.target_max_hp,
                first_hit: t,
                last_hit: t,
                damage: 0,
                my_damage: 0,
            });
            if t >= ts.last_hit {
                ts.hp = hit.target_hp;
                ts.max_hp = hit.target_max_hp;
                ts.last_hit = t;
            }
            ts.damage += hit.damage as u64;
            if me == Some(who) {
                ts.my_damage += hit.damage as u64;
            }
        }
        self.targets.retain(|_, ts| t - ts.last_hit < TARGET_MEMORY);
        self.recent.push_back(HitView {
            time: t,
            damage: hit.damage,
            crit: hit.crit,
            attacker: hit.attacker,
            owner: hit.owner,
            is_me: me == Some(who),
            target: hit.target,
            target_name: name.clone(),
            target_rank: rank.clone(),
            counted,
            source: String::new(),
        });
        if self.recent.len() > RECENT_HITS {
            self.recent.pop_front();
        }
        if !counted {
            return;
        }
        let new_fight = match &self.encounter {
            None => true,
            Some(e) => match &e.killed {
                Some((kt, _)) => t - kt > AFTER_KILL_GRACE,
                None => t - e.last > self.idle_timeout,
            },
        };
        if new_fight {
            self.finish();
            let mut attackers: HashMap<u32, AttackerStats> = HashMap::new();
            if let Some(me) = me {
                let pre = attackers.entry(me).or_default();
                for (ct, id) in &self.casts {
                    if t - ct <= PRE_FIGHT_CASTS && *ct <= t {
                        *pre.casts.entry(skill_name(*id)).or_default() += 1;
                    }
                }
            }
            for (id, q) in &self.party_casts {
                let pre = attackers.entry(*id).or_default();
                for (ct, skill) in q {
                    if t - ct <= PRE_FIGHT_CASTS && *ct <= t {
                        *pre.casts.entry(skill_name(*skill)).or_default() += 1;
                    }
                }
            }
            let assumed = me.and_then(|m| attackers.get(&m).cloned().map(|a| (m, a))).into_iter().collect();
            self.encounter = Some(Encounter { start: t, last: t, attackers, assumed, targets: HashMap::new(), killed: None, deaths: Vec::new(), saved: false, frozen: None });
        }
        if me == Some(who) && hit.attacker != hit.owner {
            if let Some(m) = self.entities.get(&hit.attacker).and_then(|(tpl, _)| mercenary_name(tpl)) {
                self.my_mercenary = Some(m);
            }
        }
        let source = self.source_name(t, &hit, me == Some(who));
        if let Some(r) = self.recent.back_mut() {
            r.source = source.clone();
        }
        // Direct hits: the element in the hit itself (masteries change a skill's element), else
        // the skill's own, else Physical. Effect records always carry their element.
        let element = hit
            .element
            .as_deref()
            .or_else(|| skill_element(&source))
            .or(if hit.effect { None } else { Some("Physical") });
        if me == Some(who) && !hit.effect && !hit.echo {
            if let Some(el) = element.filter(|e| *e != "Physical") {
                self.element_hits.insert(el.to_string(), (t, source.clone()));
            }
        }
        let enc = self.encounter.as_mut().unwrap();
        enc.last = enc.last.max(t);
        if assumed_mine {
            let a = enc.assumed.entry(who).or_default();
            a.total.add(hit.damage, hit.crit, element);
            a.sources.entry(source.clone()).or_default().add(hit.damage, hit.crit, element);
        }
        let a = enc.attackers.entry(who).or_default();
        a.total.add(hit.damage, hit.crit, element);
        a.sources.entry(source).or_default().add(hit.damage, hit.crit, element);
        let boss_down = hit.target_hp == 0 && matches!(rank.as_str(), "boss" | "worldboss");
        if boss_down && self.stop_on_boss_kill && enc.killed.is_none() {
            enc.killed = Some((t, name.clone()));
        }
        *enc.targets.entry((name, rank)).or_default() += hit.damage as u64;
    }

    fn finish(&mut self) {
        if let Some(mut e) = self.encounter.take() {
            let me = self.me();
            let labels = e
                .attackers
                .keys()
                .chain(e.deaths.iter().map(|d| &d.player))
                .map(|id| {
                    let (class, level) = self.player_class(*id, me == Some(*id));
                    (*id, (self.player_name(*id), class, level))
                })
                .collect();
            e.frozen = Some(Frozen { me, labels });
            if !e.saved && e.attackers.values().any(|a| a.total.hits > 0) {
                self.unsaved.push(self.view(&e, None));
            }
            self.history.push_front(e);
            self.history.truncate(HISTORY);
        }
    }

    /// Fights that ended since the last call (timed out, boss killed, reset or zone change), to save.
    /// A fight that is over but still shown stays on screen; it's only handed out once.
    pub fn take_finished(&mut self, now: f64) -> Vec<EncounterView> {
        let idle = self.idle_timeout;
        let over = self.encounter.as_ref().is_some_and(|e| {
            !e.saved
                && match &e.killed {
                    Some((kt, _)) => now - kt > AFTER_KILL_GRACE,
                    None => now - e.last > idle,
                }
        });
        if over {
            let view = self.view(self.encounter.as_ref().unwrap(), None);
            self.encounter.as_mut().unwrap().saved = true;
            if !view.attackers.is_empty() {
                self.unsaved.push(view);
            }
        }
        std::mem::take(&mut self.unsaved)
    }

    /// End the running fight now (app closing), so it gets saved.
    pub fn end_fight(&mut self) {
        self.finish();
    }

    pub fn reset(&mut self) {
        self.finish();
    }

    pub fn clear_history(&mut self) {
        self.history.clear();
    }

    fn view(&self, e: &Encounter, now: Option<f64>) -> EncounterView {
        let over = e.killed.is_some() || now.is_none_or(|n| n - e.last > self.idle_timeout);
        // Live fights keep ticking between hits; finished ones end at the last hit.
        let duration = match now {
            Some(n) if !over => (n - e.start).max(1.0),
            _ => e.duration(),
        };
        let total: u64 = e.attackers.values().map(|a| a.total.damage).sum();
        let me = e.frozen.as_ref().map_or_else(|| self.me(), |f| f.me);
        let label = |id: u32| match e.frozen.as_ref().and_then(|f| f.labels.get(&id)) {
            Some(l) => l.clone(),
            None => {
                let (class, level) = self.player_class(id, me == Some(id));
                (self.player_name(id), class, level)
            }
        };
        // Players who died get a row even if they dealt no damage.
        let none = AttackerStats::default();
        let mut died: Vec<u32> = e.deaths.iter().map(|d| d.player).filter(|id| !e.attackers.contains_key(id)).collect();
        died.sort();
        died.dedup();
        let mut attackers: Vec<AttackerView> = e
            .attackers
            .iter()
            .filter(|(id, a)| a.total.hits > 0 || e.deaths.iter().any(|d| d.player == **id))
            .chain(died.iter().map(|id| (id, &none)))
            .map(|(id, a)| {
                let empty = Tally::default();
                let mut names: Vec<&String> = a.sources.keys().chain(a.casts.keys()).collect();
                names.sort();
                names.dedup();
                let mut sources: Vec<SourceView> = names
                    .into_iter()
                    .map(|name| {
                        let s = a.sources.get(name).unwrap_or(&empty);
                        SourceView {
                            name: name.clone(),
                            damage: s.damage,
                            dps: s.damage as f64 / duration,
                            hits: s.hits,
                            crits: s.crits,
                            crit_rate: s.crit_rate(),
                            max_hit: s.max_hit,
                            share: if a.total.damage > 0 { s.damage as f64 / a.total.damage as f64 } else { 0.0 },
                            casts: a.casts.get(name).copied().unwrap_or(0),
                            elements: s.element_views(),
                        }
                    })
                    .collect();
                sources.sort_by(|x, y| y.damage.cmp(&x.damage).then(y.casts.cmp(&x.casts)));
                let (name, class, level) = label(*id);
                AttackerView {
                    class,
                    level,
                    id: *id,
                    name,
                    is_me: me == Some(*id),
                    damage: a.total.damage,
                    dps: a.total.damage as f64 / duration,
                    hits: a.total.hits,
                    crits: a.total.crits,
                    crit_rate: a.total.crit_rate(),
                    max_hit: a.total.max_hit,
                    share: if total > 0 { a.total.damage as f64 / total as f64 } else { 0.0 },
                    sources,
                    elements: a.total.element_views(),
                }
            })
            .collect();
        attackers.sort_by(|a, b| b.damage.cmp(&a.damage));
        let mut targets: Vec<TargetView> = e
            .targets
            .iter()
            .map(|((name, rank), dmg)| TargetView { name: name.clone(), rank: rank.clone(), damage: *dmg })
            .collect();
        targets.sort_by(|a, b| b.damage.cmp(&a.damage));
        let deaths = e
            .deaths
            .iter()
            .map(|d| {
                let (name, class, _) = label(d.player);
                let blow = d.blow.as_ref();
                DeathView {
                    time: (d.time - e.start).max(0.0),
                    player: d.player,
                    name,
                    is_me: me == Some(d.player),
                    class,
                    by: blow.and_then(|b| b.by.clone()),
                    damage: blow.map(|b| b.damage),
                    element: blow.and_then(|b| b.element.clone()),
                    down_for: d.revived.map(|r| r - d.time),
                }
            })
            .collect();
        EncounterView { start: e.start, duration, over, killed: e.killed.as_ref().map(|k| k.1.clone()), total, attackers, targets, deaths }
    }

    fn target_view(&self, id: u32, ts: &TargetState, now: f64) -> TargetHpView {
        let (name, rank) = self.target_label(id);
        let fight_time = (ts.last_hit - ts.first_hit).max(1.0);
        let dps = ts.damage as f64 / fight_time;
        let dead = ts.hp == 0;
        let since_last_hit = (now - ts.last_hit).max(0.0);
        TargetHpView {
            id,
            name,
            rank,
            hp: ts.hp,
            max_hp: ts.max_hp,
            pct: if ts.max_hp > 0 { ts.hp as f64 / ts.max_hp as f64 } else { 0.0 },
            dead,
            dps,
            my_damage: ts.my_damage,
            // Only estimate while the fight on it is active.
            time_to_kill: (!dead && dps > 0.0 && since_last_hit < self.idle_timeout).then(|| ts.hp as f64 / dps),
            fight_time,
            since_last_hit,
        }
    }

    fn tracked(&self, now: f64) -> Vec<TargetHpView> {
        let mut v: Vec<TargetHpView> =
            self.targets.iter().map(|(id, ts)| self.target_view(*id, ts, now)).collect();
        // Important first, then alive before dead, then biggest.
        v.sort_by(|a, b| {
            rank_priority(&b.rank)
                .cmp(&rank_priority(&a.rank))
                .then(a.dead.cmp(&b.dead))
                .then(b.max_hp.cmp(&a.max_hp))
                .then(a.since_last_hit.total_cmp(&b.since_last_hit))
        });
        v.truncate(MAX_TRACKED);
        v
    }

    pub fn snapshot(&self, now: f64) -> Snapshot {
        let tracked = self.tracked(now);
        // HP bar: the most important target, if it was hit within the fight timeout
        // (dead bosses stay up until then so you see the kill).
        let focus = tracked
            .iter()
            .find(|t| t.since_last_hit < self.idle_timeout && rank_priority(&t.rank) >= ELITE_PRIORITY)
            .or_else(|| tracked.iter().filter(|t| !t.dead && t.since_last_hit < self.idle_timeout).max_by_key(|t| t.max_hp))
            .cloned();
        Snapshot {
            me: self.me(),
            player: self.player(),
            encounter: self.encounter.as_ref().map(|e| self.view(e, Some(now))),
            focus_target: focus,
            tracked_targets: tracked,
            recent_hits: self.recent.iter().rev().cloned().collect(),
            history: self.history.iter().map(|e| self.view(e, None)).collect(),
            known_entities: self.entities.len(),
        }
    }
}

impl Default for Meter {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DK: u32 = 0x10002;
    const DWARF: u32 = 0x10003;

    fn area(owner: u32, damage: u32, element: &str) -> Hit {
        Hit {
            damage,
            attacker: owner,
            owner,
            target: 0,
            victim: 0,
            crit: false,
            target_hp: 1,
            target_max_hp: 1000,
            at: (0, 0),
            effect: true,
            element: Some(element.into()),
            echo: false,
        }
    }

    /// You (a Dragonknight) cast Fury of the Dragon at 100; the rain aura is up until 109.
    fn raining() -> Meter {
        let mut m = Meter::new();
        m.casts.push_back((100.0, FURY_SKILL));
        for i in 1..10 {
            m.on_effect_marker(100.0 + i as f64, UNLEASHED_DRAGON);
        }
        m
    }

    #[test]
    fn rain_is_the_casters() {
        let m = raining();
        assert_eq!(m.area_source(103.0, &area(DK, 116_941, "Physical"), true), UNLEASHED_DRAGON);
        // Another player's damage during your rain.
        assert_eq!(m.area_source(103.0, &area(0x10009, 5000, "Physical"), false), AREA_SOURCE);
        assert_eq!(m.area_source(103.0, &area(DK, 5000, "Poison"), true), AREA_SOURCE);
        // Someone else's rain: you didn't cast Fury.
        let mut other = raining();
        other.casts.clear();
        assert_eq!(other.area_source(103.0, &area(DK, 5000, "Physical"), true), AREA_SOURCE);
    }

    #[test]
    fn dwarf_mine_and_bomb_keep_their_rows_in_the_rain() {
        let mut m = raining();
        m.party_casts.entry(DWARF).or_default().push_back((101.0, MINE_SKILL));
        assert_eq!(m.area_source(103.0, &area(DWARF, 5000, "Physical"), false), "Mine");
        m.party_casts.entry(DWARF).or_default().push_back((102.0, BOMB_SKILL));
        assert_eq!(m.area_source(103.8, &area(DWARF, 5000, "Physical"), false), "Bomb");
    }

    #[test]
    fn party_dragonknight_rain_and_bleed() {
        let mut m = raining();
        m.casts.clear();
        m.party_casts.entry(DK).or_default().push_back((100.0, FURY_SKILL));
        assert_eq!(m.area_source(103.0, &area(DK, 9000, "Physical"), false), UNLEASHED_DRAGON);
        m.party_casts.entry(DK).or_default().push_back((103.1, BLEED_SKILLS[0]));
        assert_eq!(m.area_source(103.6, &area(DK, 90, "Physical"), false), skill_name(BLEED_SKILLS[0]));
    }

    #[test]
    fn bleed_and_rain_together() {
        let mut m = raining();
        let bleed = skill_name(BLEED_SKILLS[0]);
        m.casts.push_back((101.0, BLEED_SKILLS[0]));
        // No rain tick to compare with yet: by timing.
        assert_eq!(m.area_source(102.35, &area(DK, 1454, "Physical"), true), bleed);
        assert_eq!(m.area_source(102.80, &area(DK, 116_941, "Physical"), true), UNLEASHED_DRAGON);
        // Then by size, whatever the timing, up to a full 50-stack Bleed.
        assert_eq!(m.area_source(103.80, &area(DK, 58_000, "Physical"), true), bleed);
        assert_eq!(m.area_source(104.33, &area(DK, 116_941, "Physical"), true), UNLEASHED_DRAGON);
    }

    #[test]
    fn soulweaver_ticks() {
        let mut m = Meter::new();
        m.casts.push_back((100.0, 0x873e));
        // Too early for its first tick, then in, then over.
        assert_eq!(m.area_source(100.93, &area(DK, 975, "Physical"), true), AREA_SOURCE);
        assert_eq!(m.area_source(102.25, &area(DK, 21_176, "Physical"), true), "Bone Storm");
        assert_eq!(m.area_source(111.0, &area(DK, 21_176, "Physical"), true), AREA_SOURCE);
        // Another player's hits.
        assert_eq!(m.area_source(103.0, &area(DWARF, 500, "Physical"), false), AREA_SOURCE);
    }

    #[test]
    fn soulweaver_ticks_overlapping() {
        let mut m = Meter::new();
        m.casts.push_back((100.0, 0x873e)); // ticks at x.25
        m.casts.push_back((101.2, 0x8744)); // ticks at x.62
        assert_eq!(m.area_source(104.25, &area(DK, 21_176, "Physical"), true), "Bone Storm");
        assert_eq!(m.area_source(104.62, &area(DK, 7_606, "NetherMagic"), true), "Army of the Dead");
        // Late by lag: the damage says which.
        assert_eq!(m.area_source(105.50, &area(DK, 21_176, "Physical"), true), "Bone Storm");
        // Shadow of Mortis ticks every 0.8 s: 106.2, 107.0, ...
        m.casts.push_back((104.0, 0x8748));
        assert_eq!(m.area_source(107.0, &area(DK, 30_424, "NetherMagic"), true), "Shadow of Mortis");
        // Physical damage during Mortis and Army alone is neither of them (reflect, Bone Prison).
        m.casts.pop_front();
        assert_eq!(m.area_source(107.1, &area(DK, 500, "Physical"), true), AREA_SOURCE);
    }

    #[test]
    fn bone_prison_with_bone_cleaver() {
        let mut m = Meter::new();
        m.casts.push_back((100.0, BONE_PRISON));
        // No damage aura (no talent): not its hit.
        assert_eq!(m.area_source(100.89, &area(DK, 21_176, "Physical"), true), AREA_SOURCE);
        m.on_effect_marker(100.82, "Bone Prison");
        assert_eq!(m.area_source(100.89, &area(DK, 21_176, "Physical"), true), "Bone Prison");
        assert_eq!(m.area_source(100.89, &area(DK, 500, "NetherMagic"), true), AREA_SOURCE);
        // Another player's hit at that moment.
        assert_eq!(m.area_source(100.89, &area(DWARF, 500, "Physical"), false), AREA_SOURCE);
        // Bone Storm running, same damage (both 200%): its tick and the prison, by timing.
        m.casts.push_front((98.0, 0x873e)); // ticks at x.25
        m.on_effect_marker(101.0, "Bone Prison");
        assert_eq!(m.area_source(100.89, &area(DK, 21_176, "Physical"), true), "Bone Prison");
        assert_eq!(m.area_source(101.24, &area(DK, 21_176, "Physical"), true), "Bone Storm");
        assert_eq!(m.area_source(102.25, &area(DK, 21_176, "Physical"), true), "Bone Storm");
    }

    #[test]
    fn bone_prison_does_not_hide_the_rain() {
        let mut m = raining();
        m.on_effect_marker(103.0, "Bone Prison");
        m.effect_markers.make_contiguous().sort_by(|a, b| a.0.total_cmp(&b.0));
        assert_eq!(m.area_source(103.1, &area(DK, 116_941, "Physical"), true), UNLEASHED_DRAGON);
    }

    #[test]
    fn bone_shield_strikes_back() {
        let mut m = Meter::new();
        m.casts.push_back((100.0, BONE_REFORGE));
        assert_eq!(m.area_source(103.66, &area(DK, 529, "Physical"), true), BONE_SHIELD);
        assert_eq!(m.area_source(103.66, &area(DK, 529, "NetherMagic"), true), AREA_SOURCE);
        assert_eq!(m.area_source(106.0, &area(DK, 529, "Physical"), true), AREA_SOURCE);
        // Another player's hit.
        assert_eq!(m.area_source(103.66, &area(DWARF, 529, "Physical"), false), AREA_SOURCE);
        // With Bone Storm (ticks at x.25): by timing until there is a tick to compare with, then by
        // size, even on the same beat.
        m.casts.push_back((101.0, BONE_STORM));
        assert_eq!(m.area_source(103.25, &area(DK, 21_176, "Physical"), true), "Bone Storm");
        assert_eq!(m.area_source(103.70, &area(DK, 635, "Physical"), true), BONE_SHIELD);
        assert_eq!(m.area_source(104.25, &area(DK, 529, "Physical"), true), BONE_SHIELD);
        assert_eq!(m.area_source(104.25, &area(DK, 21_176, "Physical"), true), "Bone Storm");
        // A Bone Prison hit while the shield is up.
        m.casts.push_back((103.8, BONE_PRISON));
        m.on_effect_marker(104.62, "Bone Prison");
        assert_eq!(m.area_source(104.685, &area(DK, 24_684, "Physical"), true), "Bone Prison");
    }

    #[test]
    fn anniversary_cross() {
        let mut m = Meter::new();
        m.my_class = Some("Spellweaver");
        let fx = |target: u32, damage: u32| Hit {
            damage,
            attacker: 0,
            owner: 0,
            target,
            victim: target,
            crit: true,
            target_hp: 1_000_000_000,
            target_max_hp: 2_000_000_000,
            at: (0, 0),
            effect: true,
            element: Some("Ice".into()),
            echo: false,
        };
        // Its status effect on the mob, then the damage record in the same message.
        m.on_anniversary_effect(100.0, 2026, 0x10014);
        assert_eq!(m.source_name(100.0, &fx(0x10014, 6_877_484), true), "Riftweaver's Scepter");
        // Same damage on another mob whose status effect came later: still the cross.
        assert_eq!(m.source_name(100.5, &fx(0x10015, 6_877_484), true), "Riftweaver's Scepter");
        // Another value with no status effect: not the cross.
        assert_ne!(m.source_name(100.5, &fx(0x10016, 1_749_983), true), "Riftweaver's Scepter");
        // The value is forgotten after a while.
        assert_ne!(m.source_name(115.0, &fx(0x10016, 6_877_484), true), "Riftweaver's Scepter");
        m.my_class = Some("Ranger");
        m.on_anniversary_effect(120.0, 2025, 0x10020);
        assert_eq!(m.source_name(120.05, &fx(0x10020, 5000), true), "Raging Immortal Dragons");
    }

    #[test]
    fn game_names() {
        use crate::decode::game_name;
        assert_eq!(pretty_name("boss_grimmag"), "Grimmag the Risen");
        assert_eq!(pretty_name("a0301_normal_g_gen_thing_swamp_scale"), "Poisonous Swamp Slime");
        assert_eq!(mercenary_name("mercenary_shadow_stalker").as_deref(), Some("Twilight Wraith"));
        // Not named by the game, or not in the table: readable from the template.
        assert_eq!(game_name("boss_grimmag_add_flametwister"), None);
        assert_eq!(pretty_name("boss_grimmag_add_flametwister"), "boss grimmag add flametwister");
        assert_eq!(pretty_name("a0301_normal_g_gen_brand_new_thing_scale"), "brand new thing");
    }

    #[test]
    fn player_deaths() {
        let mut m = Meter::new();
        m.on_player(PlayerInfo { id: DK, name: "Me".into(), class: None, level: None });
        m.on_player(PlayerInfo { id: DWARF, name: "Friend".into(), class: None, level: None });
        m.on_spawn(99.0, Spawn { id: 0x10077, template: "boss_grimmag".into(), rank: "Rank_boss".into() });
        // Outside a fight: not listed.
        m.on_health(99.5, DK, 0);
        m.on_health(99.8, DK, 500);
        m.on_hit(100.0, Hit { attacker: DK, owner: DK, target: 0x10077, target_hp: 900, ..area(DK, 10, "Fire") });
        let blow = |victim, damage| Hit { attacker: 0x10077, owner: 0x10077, victim, target: victim, target_hp: 0, effect: false, ..area(DK, damage, "Fire") };
        // Saved by Second Chance: no death.
        m.on_hit(101.0, blow(DK, 50));
        m.on_health(101.0, DK, 75);
        // Dies (reported twice), then revived.
        m.on_hit(103.0, blow(DK, 60));
        m.on_health(103.0, DK, 55);
        m.on_health(103.04, DK, 0);
        m.on_health(103.1, DK, 0);
        m.on_health(108.0, DK, 400);
        // Someone else, cause unknown. A monster at 0 is not a player.
        m.on_health(109.0, DWARF, 0);
        m.on_health(109.0, 0x10077, 0);
        // A player we have no name for yet.
        m.on_hit(109.4, blow(0x10099, 70));
        m.on_health(109.5, 0x10099, 0);
        let enc = m.snapshot(110.0).encounter.unwrap();
        let d = enc.deaths;
        assert_eq!(d.len(), 3);
        assert_eq!((d[2].name.as_str(), d[2].damage), ("Player 0099", Some(70)));
        // Both died without dealing damage: a row each, after yours.
        assert_eq!(enc.attackers.iter().map(|a| a.damage).collect::<Vec<_>>(), [10, 0, 0]);
        assert_eq!((enc.attackers[1].dps, enc.attackers[1].share, enc.attackers[1].crit_rate), (0.0, 0.0, 0.0));
        // The name arrives: row and death get it.
        m.on_player(PlayerInfo { id: 0x10099, name: "Late".into(), class: None, level: None });
        let enc = m.snapshot(110.0).encounter.unwrap();
        assert_eq!(enc.deaths[2].name, "Late");
        assert!(enc.attackers.iter().any(|a| a.name == "Late"));
        assert_eq!((d[0].time, d[0].name.as_str(), d[0].damage, d[0].down_for), (3.0, "Me", Some(60), Some(5.0)));
        assert!(d[0].by.as_deref().is_some_and(|b| b.to_lowercase().contains("grimmag")));
        assert_eq!((d[1].name.as_str(), d[1].by.as_deref(), d[1].down_for), ("Friend", None, None));
        // A new zone forgets names; the finished fight keeps them.
        m.on_zone_change();
        assert_eq!(m.snapshot(111.0).history[0].deaths[1].name, "Friend");
    }

    #[test]
    fn unlisted_soulweaver_skill_takes_no_hits() {
        assert!(!skill_deals_damage(0x8739));
        assert!(skill_deals_damage(0x8745)); // Soul Bolt
        assert!(skill_deals_damage(0x0fff)); // unknown, other classes: as before
        let mut m = Meter::new();
        m.casts.push_back((100.0, 0x8745));
        m.casts.push_back((100.2, 0x8739));
        assert_eq!(m.recent_skill(100.4).as_deref(), Some("Soul Bolt"));
    }

    #[test]
    fn soulweaver_ids_stay_apart() {
        use crate::decode::from_game_id;
        let (before, after) = (1_794_555_420.0, 1_796_059_840.0);
        assert_eq!(skill_name(from_game_id(0x073a, after)), "Bone Spikes");
        assert_eq!(skill_name(from_game_id(0x0748, after)), "Shadow of Mortis");
        assert_eq!(skill_name(from_game_id(0x073a, before)), "Banner of War");
        assert_eq!(skill_name(from_game_id(0x075a, after)), "Banner of War");
        assert_eq!(skill_class(from_game_id(0x073a, after)), Some("Soulweaver"));
        assert_eq!(skill_class(from_game_id(0x074e, after)), Some("Dragonknight"));
    }

    #[test]
    fn bleed_is_physical_only() {
        let mut m = Meter::new();
        m.casts.push_back((100.0, BLEED_SKILLS[1]));
        assert_eq!(m.area_source(101.3, &area(DK, 1454, "Physical"), true), skill_name(BLEED_SKILLS[1]));
        assert_eq!(m.area_source(101.3, &area(DK, 1454, "Fire"), true), AREA_SOURCE);
        assert_eq!(m.area_source(107.0, &area(DK, 1454, "Physical"), true), AREA_SOURCE);
    }
}
