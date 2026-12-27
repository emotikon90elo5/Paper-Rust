//! The warden's own ways (`Warden`, `WardenAi`, `AngerManagement`): it comes up out of the
//! ground when a shrieker calls it and digs back down once nothing has disturbed it for a
//! while. It keeps count of how angry it is at whoever makes vibrations, touches it or hurts
//! it, and roars and then attacks only once angry: by hand, or with a sonic boom at what it
//! cannot reach. The wardens of a world are noted
//! (`World::wardens`), so that neither a vibration nor a tick searches all entities.

use super::mobs::SpawnReason;
use super::sculk::{uuid_tag, ListenerData};
use super::survival::{category, Damage};
use super::Server;
use crate::config::GameMode;
use crate::world::entity::{Aabb, Entity, EntityKind, Mob, Vec3};
use paper_data::entity_types::EntityTypeInfo;
use paper_nbt::{Compound, Tag};
use paper_protocol::metadata::{index, pose, Metadata};
use rand::Rng;
use bytes::Bytes;
use paper_protocol::codec::{Encode, VarInt};
use paper_protocol::packets::{encode_packet, play};
use paper_protocol::types::LpVec3;
use uuid::Uuid;

pub const WARDEN: &str = "minecraft:warden";

/// `WardenAi.EMERGE_DURATION` and `DIGGING_DURATION`.
const EMERGE_TICKS: i32 = 134;
const DIG_TICKS: i32 = 100;
/// `WardenAi.DIGGING_COOLDOWN`: how long it has to be left alone before it digs away.
const DIG_COOLDOWN: i32 = 1200;
/// `AngerLevel`: agitated and angry from these on.
pub const AGITATED: i32 = 40;
pub const ANGRY: i32 = 80;
/// `AngerManagement.MAX_ANGER`.
const MAX_ANGER: i32 = 150;
/// `Warden.DEFAULT_ANGER`, `PROJECTILE_ANGER` and `ON_HURT_ANGER_BOOST`, and the roar's.
const DEFAULT_ANGER: i32 = 35;
const PROJECTILE_ANGER: i32 = 10;
const HURT_ANGER: i32 = ANGRY + 20;
const ROAR_ANGER: i32 = 20;
/// `WardenAi.ROAR_DURATION` and `Roar.TICKS_BEFORE_PLAYING_ROAR_SOUND`.
const ROAR_TICKS: i32 = 84;
const ROAR_SOUND_DELAY: i32 = 25;
/// How far it hears (`Warden`'s vibration listener).
const HEARING: f64 = 16.0;
/// `WardenAi.SNIFFING_DURATION`.
const SNIFF_TICKS: i32 = 84;
/// How far off it notices a player to sniff for (its follow range), and how near one must
/// be for the sniff to anger it.
const SNIFF_NOTICE: f64 = 24.0;
const SNIFF_REACH: (f64, f64) = (6.0, 20.0);
/// How long it minds a place it heard something from.
const DISTURBANCE_TICKS: i32 = 100;
/// `SonicBoom`: how long it takes in all and until the boom, how far it reaches (across and
/// up or down), what it does and how hard it throws.
const BOOM_TICKS: i32 = 60;
const BOOM_AT: i32 = 34;
const BOOM_REACH: (f64, f64) = (15.0, 20.0);
const BOOM_DAMAGE: f32 = 10.0;
const BOOM_PUSH: (f64, f64) = (2.5, 0.5);
/// Ticks without a boom after it starts after someone, and after a blow or a boom.
const BOOM_FIRST_COOLDOWN: i32 = 200;
const BOOM_COOLDOWN: i32 = 40;

/// How angry it is at the one it minds most (`AngerLevel`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AngerLevel {
    Calm,
    Agitated,
    Angry,
}

impl AngerLevel {
    pub fn of(anger: i32) -> AngerLevel {
        match anger {
            a if a >= ANGRY => AngerLevel::Angry,
            a if a >= AGITATED => AngerLevel::Agitated,
            _ => AngerLevel::Calm,
        }
    }

    fn ambient_sound(self) -> &'static str {
        match self {
            AngerLevel::Calm => "minecraft:entity.warden.ambient",
            AngerLevel::Agitated => "minecraft:entity.warden.agitated",
            AngerLevel::Angry => "minecraft:entity.warden.angry",
        }
    }

    fn listening_sound(self) -> &'static str {
        match self {
            AngerLevel::Calm => "minecraft:entity.warden.listening",
            _ => "minecraft:entity.warden.listening_angry",
        }
    }
}

/// Someone it is wary of, and how angry it is at them.
#[derive(Clone, Debug)]
pub struct Suspect {
    pub uuid: Uuid,
    /// Their entity id as last seen (not saved).
    id: Option<i32>,
    pub anger: i32,
    player: bool,
}

/// What keeps the warden where it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Activity {
    #[default]
    Idle,
    Emerging,
    Digging,
    Roaring,
    Sniffing,
}

impl Activity {
    fn pose(self) -> i32 {
        match self {
            Activity::Idle => pose::STANDING,
            Activity::Emerging => pose::EMERGING,
            Activity::Digging => pose::DIGGING,
            Activity::Roaring => pose::ROARING,
            Activity::Sniffing => pose::SNIFFING,
        }
    }
}

/// The part of a warden's brain that other mobs do not have.
#[derive(Clone, Debug)]
pub struct WardenBrain {
    pub activity: Activity,
    /// Ticks left of the activity.
    pub activity_ticks: i32,
    /// Ticks until it may dig away (the `dig_cooldown` memory).
    pub dig_cooldown: i32,
    pub suspects: Vec<Suspect>,
    /// Whom it roars at, and then goes after.
    roar_target: Option<i32>,
    pub attack_target: Option<i32>,
    /// What it hears: the vibration on its way to it.
    heard: ListenerData,
    vibration_cooldown: i32,
    touch_cooldown: i32,
    /// Ticks since it heard a projectile are still counting (`recent_projectile`).
    recent_projectile: i32,
    /// The anger the clients were told (for the heartbeat and the tendrils).
    client_anger: i32,
    /// Where it heard something and is going to look, and for how much longer it cares.
    pub disturbance: Option<(Vec3, i32)>,
    /// Ticks until it sniffs again.
    pub sniff_cooldown: i32,
    /// Ticks until it may use its sonic boom, and ticks into one (0 when not).
    pub boom_cooldown: i32,
    boom: i32,
}

impl Default for WardenBrain {
    fn default() -> Self {
        Self { activity: Activity::Idle, activity_ticks: 0, dig_cooldown: DIG_COOLDOWN, suspects: Vec::new(), roar_target: None, attack_target: None, heard: ListenerData::default(), vibration_cooldown: 0, touch_cooldown: 0, recent_projectile: 0, client_anger: 0, disturbance: None, sniff_cooldown: 0, boom_cooldown: 0, boom: 0 }
    }
}

impl WardenBrain {
    fn start(&mut self, activity: Activity, ticks: i32) {
        self.activity = activity;
        self.activity_ticks = ticks;
    }

    fn can_be_disturbed(&self) -> bool {
        !matches!(self.activity, Activity::Emerging | Activity::Digging)
    }

    /// `Warden.setAttackTarget`.
    fn attack(&mut self, target: i32) {
        self.attack_target = Some(target);
        self.roar_target = None;
        self.boom_cooldown = BOOM_FIRST_COOLDOWN;
    }

    /// Keeps it from digging away a while longer (`WardenAi.setDigCooldown`).
    fn stay(&mut self) {
        if self.dig_cooldown > 0 {
            self.dig_cooldown = DIG_COOLDOWN;
        }
    }

    /// The suspect it minds most (`AngerManagement`'s order): the angry before the rest,
    /// players before others, then by anger.
    fn most_suspected(&self) -> Option<&Suspect> {
        self.suspects.iter().filter(|s| s.id.is_some()).max_by_key(|s| (s.anger >= ANGRY, s.player, s.anger))
    }

    /// The anger at the one it attacks, else the highest.
    pub fn anger(&self) -> i32 {
        match self.attack_target.and_then(|t| self.suspects.iter().find(|s| s.id == Some(t))) {
            Some(s) => s.anger,
            None => self.suspects.iter().map(|s| s.anger).max().unwrap_or(0),
        }
    }

    /// The saved `anger` (`AngerManagement`'s codec).
    pub fn save(&self, c: &mut Compound) {
        let suspects = self.suspects.iter().map(|s| Tag::Compound(Compound::new().with("uuid", uuid_tag(s.uuid)).with("anger", Tag::Int(s.anger)))).collect();
        c.insert("anger", Tag::Compound(Compound::new().with("suspects", Tag::List(suspects))));
    }

    pub fn load(c: &Compound) -> WardenBrain {
        let suspects = c
            .compound("anger")
            .and_then(|a| a.list("suspects"))
            .unwrap_or(&[])
            .iter()
            .filter_map(Tag::as_compound)
            .filter_map(|s| Some(Suspect { uuid: crate::world::entity_nbt::uuid_from(s.get("uuid"))?, id: None, anger: s.i32("anger").unwrap_or(0).clamp(0, MAX_ANGER), player: false }))
            .collect();
        WardenBrain { suspects, ..Default::default() }
    }
}

/// Whether it is coming up or going down, when nothing hurts it (`Warden.isInvulnerableTo`).
pub(super) fn shielded(e: &Entity) -> bool {
    e.mob().and_then(|m| m.warden.as_ref()).is_some_and(|w| matches!(w.activity, Activity::Emerging | Activity::Digging))
}

/// The noise it makes now and then, by how angry it is; none while it is busy.
pub(super) fn ambient_sound(mob: &Mob) -> Option<String> {
    let w = mob.warden.as_ref()?;
    (!matches!(w.activity, Activity::Emerging | Activity::Digging | Activity::Roaring)).then(|| AngerLevel::of(w.anger()).ambient_sound().to_owned())
}

/// The pose a client animates, and how angry it is (`CLIENT_ANGER_LEVEL`, by which the
/// client beats its heart).
pub(super) fn metadata(mut m: Metadata, info: &EntityTypeInfo, w: &WardenBrain, spawning: bool) -> Metadata {
    if let Some(i) = info.data_index("CLIENT_ANGER_LEVEL").filter(|_| !spawning || w.client_anger > 0) {
        m = m.varint(i, w.client_anger);
    }
    if w.activity != Activity::Idle || !spawning {
        m = m.pose(index::POSE, w.activity.pose());
    }
    m
}

impl Server {
    fn warden_mut(&mut self, world: usize, id: i32) -> Option<&mut WardenBrain> {
        self.worlds[world].entities.get_mut(&id)?.mob_mut()?.warden.as_deref_mut()
    }

    fn warden_sound(&self, world: usize, id: i32, sound: &str, volume: f32) {
        let Some(e) = self.worlds[world].entities.get(&id).filter(|e| !e.flags.silent) else { return };
        self.play_sound(world, e.pos, sound, category::HOSTILE, volume, 1.0, None);
    }

    /// Calls a warden up out of the ground at `at` (a shrieker's answer).
    pub fn emerge_warden(&mut self, world: usize, at: crate::world::entity::Vec3) -> Option<i32> {
        let id = self.spawn_mob(world, WARDEN, at, SpawnReason::Natural)?;
        if let Some(w) = self.warden_mut(world, id) {
            w.start(Activity::Emerging, EMERGE_TICKS);
        }
        if let Some(e) = self.worlds[world].entities.get_mut(&id) {
            e.metadata_dirty = true;
        }
        self.warden_sound(world, id, "minecraft:entity.warden.agitated", 5.0);
        self.warden_sound(world, id, "minecraft:entity.warden.emerge", 5.0);
        Some(id)
    }

    /// Something to go and look at (`WardenAi.setDisturbanceLocation`), unless it has
    /// someone to be angry with already.
    fn warden_disturbed(&mut self, world: usize, id: i32, at: Vec3) {
        if !self.worlds[world].border.contains(at.x, at.z) {
            return;
        }
        let Some(w) = self.warden_mut(world, id) else { return };
        if w.attack_target.is_some() || w.most_suspected().is_some_and(|s| s.anger >= ANGRY) {
            return;
        }
        w.stay();
        w.sniff_cooldown = DISTURBANCE_TICKS;
        w.disturbance = Some((at, DISTURBANCE_TICKS));
        if let Some(m) = self.worlds[world].entities.get_mut(&id).and_then(|e| e.mob_mut()) {
            m.brain.path.clear();
        }
    }

    /// Whom it can notice (`WardenEntitySensor`, `NEAREST_ATTACKABLE`): the nearest player
    /// it could be angry at, else the nearest other living thing.
    fn warden_notices(&self, world: usize, id: i32, pos: Vec3) -> Option<(i32, Vec3)> {
        let near = |at: Vec3| at.distance_squared(pos) < SNIFF_NOTICE * SNIFF_NOTICE;
        let nearest = |a: &(i32, Vec3), b: &(i32, Vec3)| a.1.distance_squared(pos).total_cmp(&b.1.distance_squared(pos));
        let player = self
            .players
            .values()
            .map(|p| (p.entity_id, Vec3::new(p.loc.x, p.loc.y, p.loc.z)))
            .filter(|(p, at)| near(*at) && self.warden_can_target(world, id, *p))
            .min_by(nearest);
        player.or_else(|| {
            let reach = Vec3::new(SNIFF_NOTICE, SNIFF_NOTICE, SNIFF_NOTICE);
            let w = &self.worlds[world];
            w.entities_in(&Aabb::new(pos.sub(reach), pos.add(reach)))
                .into_iter()
                .filter_map(|o| w.entities.get(&o).map(|e| (o, e.pos)))
                .filter(|(o, at)| near(*at) && self.warden_can_target(world, id, *o))
                .min_by(nearest)
        })
    }

    /// Sets it on someone (`Warden.setAttackTarget`), unless plugins say not
    /// (`EntityTargetEvent`, `EntityTargetLivingEntityEvent`).
    fn warden_attack(&mut self, world: usize, id: i32, target: i32) {
        let reason = if self.players.contains_key(&target) { "CLOSEST_PLAYER" } else { "CLOSEST_ENTITY" };
        if !crate::plugins::events::on_entity_target(self, world, id, target, reason) {
            return;
        }
        // (A plugin may have done away with either meanwhile.)
        if !self.warden_can_target(world, id, target) {
            return;
        }
        let Some(e) = self.worlds[world].entities.get_mut(&id) else { return };
        if let Some(w) = e.mob_mut().and_then(|m| m.warden.as_deref_mut()) {
            w.attack(target);
            e.metadata_dirty = true;
        }
    }

    /// `TryToSniff`: now and then, with someone about and nothing else to go by.
    fn warden_try_sniff(&mut self, world: usize, id: i32) {
        let Some(e) = self.worlds[world].entities.get(&id) else { return };
        let ready = |w: &WardenBrain| w.activity == Activity::Idle && w.sniff_cooldown == 0 && w.disturbance.is_none() && w.attack_target.is_none();
        if !e.mob().and_then(|m| m.warden.as_deref()).is_some_and(ready) || self.warden_notices(world, id, e.pos).is_none() {
            return;
        }
        let Some(e) = self.worlds[world].entities.get_mut(&id) else { return };
        e.metadata_dirty = true;
        if let Some(w) = e.mob_mut().and_then(|m| m.warden.as_deref_mut()) {
            w.start(Activity::Sniffing, SNIFF_TICKS);
            w.sniff_cooldown = rand::thread_rng().gen_range(100..=200);
        }
        self.warden_sound(world, id, "minecraft:entity.warden.sniff", 5.0);
    }

    /// The end of a sniff (`Sniffing.stop`): it smells out whoever is nearest.
    fn warden_sniffed(&mut self, world: usize, id: i32) {
        let Some(pos) = self.worlds[world].entities.get(&id).map(|e| e.pos) else { return };
        let Some((found, at)) = self.warden_notices(world, id, pos) else { return };
        let (dx, dz) = (at.x - pos.x, at.z - pos.z);
        if dx * dx + dz * dz < SNIFF_REACH.0 * SNIFF_REACH.0 && (at.y - pos.y).abs() < SNIFF_REACH.1 {
            self.warden_anger_at(world, id, found, DEFAULT_ANGER, true);
        }
        if self.warden_mut(world, id).is_some_and(|w| w.disturbance.is_none()) {
            self.warden_disturbed(world, id, at);
        }
    }

    /// A warden's turn, before it moves. Returns whether what it is doing holds it still.
    pub(super) fn tick_warden(&mut self, world: usize, id: i32) -> bool {
        self.worlds[world].wardens.insert(id);
        let Some(e) = self.worlds[world].entities.get(&id) else { return false };
        let (age, pos) = (e.age, e.pos);
        if (age + id) % 120 == 0 {
            self.darkness_around(world, pos, 20.0);
        }
        self.warden_listen(world, id);
        self.warden_touched(world, id);
        if age % 20 == 0 {
            self.warden_calm_down(world, id);
        }
        self.warden_pick_target(world, id);
        self.warden_try_sniff(world, id);
        self.warden_boom(world, id);

        let Some(e) = self.worlds[world].entities.get_mut(&id) else { return false };
        let (on_ground, pos) = (e.on_ground, e.pos);
        let EntityKind::Mob(mob) = &mut e.kind else { return false };
        let Some(w) = mob.warden.as_deref_mut() else { return false };
        w.dig_cooldown = (w.dig_cooldown - 1).max(0);
        w.vibration_cooldown = (w.vibration_cooldown - 1).max(0);
        w.touch_cooldown = (w.touch_cooldown - 1).max(0);
        w.recent_projectile = (w.recent_projectile - 1).max(0);
        let mut changed = false;
        let mut sound = None;
        let mut gone = false;
        let mut sniffed = false;
        let mut roared_at = None;
        w.sniff_cooldown = (w.sniff_cooldown - 1).max(0);
        // Where it heard something is forgotten once there, or after a while.
        if let Some((at, ticks)) = w.disturbance {
            let there = pos.distance_squared(at) <= 4.0;
            w.disturbance = (ticks > 1 && !there && w.attack_target.is_none()).then_some((at, ticks - 1));
            if w.disturbance.is_none() {
                mob.brain.walk_target = None;
                mob.brain.path.clear();
            }
        }
        if w.activity != Activity::Idle {
            w.activity_ticks -= 1;
            if w.activity == Activity::Roaring && w.activity_ticks == ROAR_TICKS - ROAR_SOUND_DELAY {
                sound = Some(("minecraft:entity.warden.roar", 3.0));
            }
            if w.activity_ticks <= 0 {
                gone = w.activity == Activity::Digging;
                sniffed = w.activity == Activity::Sniffing;
                if w.activity == Activity::Roaring {
                    roared_at = w.roar_target.take();
                }
                w.start(Activity::Idle, 0);
                changed = true;
            }
        } else if w.dig_cooldown == 0 && on_ground && w.attack_target.is_none() {
            w.start(Activity::Digging, DIG_TICKS);
            changed = true;
            sound = Some(("minecraft:entity.warden.dig", 5.0));
        }
        let holds = w.activity != Activity::Idle;
        // It goes after whom it is angry at, and nobody else.
        changed |= mob.brain.target.is_some() != w.attack_target.is_some();
        mob.brain.target = w.attack_target;
        // Off to see what it heard.
        if let (Some((at, _)), false) = (w.disturbance, holds) {
            mob.brain.walk_target = Some(at);
            mob.brain.look_at = Some(at);
        }
        if holds {
            mob.brain.look_at = None;
            mob.brain.walk_target = None;
            mob.brain.path.clear();
            mob.brain.path_request = None;
        }
        e.metadata_dirty |= changed;
        e.removed |= gone;
        if let Some((sound, volume)) = sound {
            self.warden_sound(world, id, sound, volume);
        }
        if sniffed {
            self.warden_sniffed(world, id);
        }
        if let Some(t) = roared_at {
            self.warden_attack(world, id, t);
        }
        holds || gone
    }

    /// Whether it may be angry at a player or mob (`Warden.canTargetEntity`).
    fn warden_can_target(&self, world: usize, warden: i32, id: i32) -> bool {
        if let Some(p) = self.players.get(&id) {
            return p.world == world && !p.dead && !p.api.invulnerable && matches!(p.game_mode, GameMode::Survival | GameMode::Adventure) && self.worlds[world].border.contains(p.loc.x, p.loc.z);
        }
        let Some(e) = self.worlds[world].entities.get(&id) else { return false };
        id != warden && !e.removed && !e.flags.invulnerable && e.info.name != WARDEN && e.info.name != "minecraft:armor_stand" && e.mob().is_some_and(|m| !m.living.is_dead()) && self.worlds[world].border.contains(e.pos.x, e.pos.z)
    }

    /// `AngerManagement.increaseAnger` by way of `Warden.increaseAngerAt`.
    fn warden_anger_at(&mut self, world: usize, id: i32, suspect: i32, amount: i32, listen: bool) {
        if !self.warden_can_target(world, id, suspect) || self.worlds[world].entities.get(&id).is_none_or(|e| e.flags.no_ai) {
            return;
        }
        let uuid = match self.players.get(&suspect) {
            Some(p) => p.uuid(),
            None => self.worlds[world].entities[&suspect].uuid,
        };
        let player = self.players.contains_key(&suspect);
        let player_target = self.warden_mut(world, id).and_then(|w| w.attack_target).is_some_and(|t| self.players.contains_key(&t));
        let Some(w) = self.warden_mut(world, id) else { return };
        w.stay();
        let at = w.suspects.iter().position(|s| s.uuid == uuid).unwrap_or_else(|| {
            w.suspects.push(Suspect { uuid, id: None, anger: 0, player });
            w.suspects.len() - 1
        });
        let s = &mut w.suspects[at];
        (s.id, s.player, s.anger) = (Some(suspect), player, (s.anger + amount).min(MAX_ANGER));
        // A player that angers it draws it off whatever else it was after.
        if player && !player_target && s.anger >= ANGRY {
            w.attack_target = None;
        }
        let level = AngerLevel::of(w.anger());
        let roaring = w.activity == Activity::Roaring;
        self.warden_tell_anger(world, id);
        if listen && !roaring {
            self.warden_sound(world, id, level.listening_sound(), 10.0);
        }
    }

    fn warden_tell_anger(&mut self, world: usize, id: i32) {
        let Some(e) = self.worlds[world].entities.get_mut(&id) else { return };
        let Some(w) = e.mob_mut().and_then(|m| m.warden.as_deref_mut()) else { return };
        let anger = w.anger();
        if anger != w.client_anger {
            w.client_anger = anger;
            e.metadata_dirty = true;
        }
    }

    /// Once a second anger falls by one, and those gone or dead are forgotten.
    fn warden_calm_down(&mut self, world: usize, id: i32) {
        let Some(mut suspects) = self.warden_mut(world, id).map(|w| std::mem::take(&mut w.suspects)) else { return };
        let pos = self.worlds[world].entities[&id].pos;
        let mut around = None;
        suspects.retain_mut(|s| {
            if let Some(p) = self.player_by_uuid(s.uuid) {
                (s.id, s.player) = (Some(p.entity_id), true);
            } else if s.player {
                // Away: not to be found until back.
                s.id = None;
            } else if let Some(i) = s.id {
                // Dead or gone, and forgotten.
                if self.worlds[world].entities.get(&i).is_none_or(|e| e.uuid != s.uuid || e.removed) {
                    return false;
                }
            } else {
                // A saved suspect: looked for near by only.
                let around = around.get_or_insert_with(|| self.worlds[world].entities_in(&Aabb::new(pos.sub(Vec3::new(32.0, 32.0, 32.0)), pos.add(Vec3::new(32.0, 32.0, 32.0)))));
                s.id = around.iter().copied().find(|i| self.worlds[world].entities[i].uuid == s.uuid);
            }
            s.anger -= 1;
            s.anger > 0 && s.id.is_none_or(|i| self.warden_can_target(world, id, i))
        });
        if let Some(w) = self.warden_mut(world, id) {
            w.suspects = suspects;
        }
        self.warden_tell_anger(world, id);
    }

    /// Drops a target it is no longer angry at (`StopAttackingIfTargetInvalid`), and roars at
    /// one it has grown angry at (`SetRoarTarget`, `Roar`).
    fn warden_pick_target(&mut self, world: usize, id: i32) {
        let Some(w) = self.worlds[world].entities.get(&id).and_then(|e| e.mob()).and_then(|m| m.warden.as_deref()) else { return };
        let (attack, activity, anger) = (w.attack_target, w.activity, w.anger());
        let suspect = w.most_suspected().filter(|s| s.anger >= ANGRY).and_then(|s| s.id);
        if let Some(t) = attack {
            if anger < ANGRY || !self.warden_can_target(world, id, t) {
                if let Some(w) = self.warden_mut(world, id) {
                    w.attack_target = None;
                }
                if let Some(m) = self.worlds[world].entities.get_mut(&id).and_then(|e| e.mob_mut()) {
                    m.brain.path.clear();
                }
            }
            return;
        }
        let Some(t) = suspect.filter(|t| matches!(activity, Activity::Idle | Activity::Sniffing) && self.warden_can_target(world, id, *t)) else { return };
        if let Some(e) = self.worlds[world].entities.get_mut(&id) {
            e.metadata_dirty = true;
            if let Some(w) = e.mob_mut().and_then(|m| m.warden.as_deref_mut()) {
                w.start(Activity::Roaring, ROAR_TICKS);
                w.roar_target = Some(t);
            }
        }
        self.warden_anger_at(world, id, t, ROAR_ANGER, false);
    }

    /// Whoever runs into it (`Warden.doPush`), at most once a second.
    fn warden_touched(&mut self, world: usize, id: i32) {
        let Some(e) = self.worlds[world].entities.get(&id) else { return };
        if !e.mob().and_then(|m| m.warden.as_deref()).is_some_and(|w| w.touch_cooldown == 0 && w.can_be_disturbed()) {
            return;
        }
        let area = e.bounding_box();
        let player = self.players.values().filter(|p| p.world == world && area.intersects(&Aabb::of_entity(Vec3::new(p.loc.x, p.loc.y, p.loc.z), 0.6, 1.8))).map(|p| p.entity_id).find(|p| self.warden_can_target(world, id, *p));
        let Some(other) = player.or_else(|| self.worlds[world].entities_in(&area).into_iter().find(|o| self.warden_can_target(world, id, *o))) else { return };
        if let Some(w) = self.warden_mut(world, id) {
            w.touch_cooldown = 20;
        }
        self.warden_anger_at(world, id, other, DEFAULT_ANGER, true);
        if let Some(at) = self.entity_position(world, other) {
            self.warden_disturbed(world, id, at);
        }
    }

    /// Whether an entity is near enough for a sonic boom.
    fn in_boom_reach(&self, world: usize, from: Vec3, target: i32) -> bool {
        self.entity_position(world, target).is_some_and(|at| {
            let (dx, dz) = (at.x - from.x, at.z - from.z);
            dx * dx + dz * dz < BOOM_REACH.0 * BOOM_REACH.0 && (at.y - from.y).abs() < BOOM_REACH.1
        })
    }

    /// `SonicBoom`: with its target in reach it charges, booms and recovers.
    fn warden_boom(&mut self, world: usize, id: i32) {
        let Some(e) = self.worlds[world].entities.get(&id) else { return };
        let pos = e.pos;
        let Some(w) = e.mob().and_then(|m| m.warden.as_deref()) else { return };
        let (boom, cooldown, target) = (w.boom, w.boom_cooldown, w.attack_target);
        let in_reach = target.is_some_and(|t| self.in_boom_reach(world, pos, t));
        let start = boom == 0 && cooldown == 0 && in_reach && w.activity == Activity::Idle;
        let next = if start || boom > 0 { boom + 1 } else { 0 };
        let Some(w) = self.warden_mut(world, id) else { return };
        w.boom = if next > BOOM_TICKS { 0 } else { next };
        w.boom_cooldown = if next > BOOM_TICKS { BOOM_COOLDOWN } else { (cooldown - 1).max(0) };
        if start {
            self.entity_event(world, id, 62);
            self.warden_sound(world, id, "minecraft:entity.warden.sonic_charge", 3.0);
        }
        if let Some(t) = target.filter(|_| next == BOOM_AT && in_reach) {
            self.sonic_boom(world, id, t);
        }
    }

    /// The boom itself: a line of it from the chest to the target's eyes and beyond, damage
    /// that armour and shields do not stop, and a throw.
    fn sonic_boom(&mut self, world: usize, id: i32, target: i32) {
        let Some(e) = self.worlds[world].entities.get(&id) else { return };
        let pos = e.pos;
        let from = Vec3::new(pos.x, pos.y + 1.6, pos.z);
        let (eye, resistance) = match self.players.get(&target) {
            Some(p) => (Vec3::new(p.loc.x, p.loc.y + p.eye_height(), p.loc.z), p.attributes.value("knockback_resistance")),
            None => match self.worlds[world].entities.get(&target) {
                Some(t) => (t.eye_pos(), t.mob().map_or(0.0, |m| m.attributes.value("knockback_resistance"))),
                None => return,
            },
        };
        let line = eye.sub(from);
        let direction = line.normalize();
        if let Some(particle) = paper_data::registries::id("minecraft:particle_type", "minecraft:sonic_boom") {
            let mut bytes = Vec::new();
            VarInt(particle as i32).encode(&mut bytes);
            for i in 1..line.length_squared().sqrt().floor() as i32 + 7 {
                let at = from.add(direction.scale(i as f64));
                let packet = play::LevelParticles { particle: bytes.clone(), override_limiter: false, always_show: false, x: at.x, y: at.y, z: at.z, offset: (0.0, 0.0, 0.0), max_speed: (0.0, 0.0, 0.0), count: 1, randomization: 0 };
                self.broadcast_near(world, at, 32.0, Bytes::from(encode_packet(&packet)));
            }
        }
        self.warden_sound(world, id, "minecraft:entity.warden.sonic_boom", 3.0);
        if !self.hurt_entity(world, target, Damage::by("minecraft:sonic_boom", id, pos), BOOM_DAMAGE) {
            return;
        }
        let keep = (1.0 - resistance).max(0.0);
        let push = Vec3::new(direction.x * BOOM_PUSH.0 * keep, direction.y * BOOM_PUSH.1 * keep, direction.z * BOOM_PUSH.0 * keep);
        if self.players.contains_key(&target) {
            // The client moves itself: one motion with the hit's own knockback in it.
            let away = Vec3::new(direction.x, 0.0, direction.z).normalize().scale(0.4 * keep);
            let motion = push.add(away).add(Vec3::new(0.0, 0.4 * keep, 0.0));
            self.send(target, &play::SetEntityMotion { entity_id: VarInt(target), velocity: LpVec3(motion.x, motion.y, motion.z) });
        } else if let Some(t) = self.worlds[world].entities.get_mut(&target) {
            t.vel = t.vel.add(push);
            t.force_sync = true;
        }
    }

    /// The swing of its arms as it hits (`Warden.doHurtTarget`).
    pub(super) fn warden_strikes(&mut self, world: usize, id: i32) {
        if let Some(w) = self.warden_mut(world, id) {
            w.boom_cooldown = BOOM_COOLDOWN;
        }
        self.entity_event(world, id, 4);
        self.warden_sound(world, id, "minecraft:entity.warden.attack_impact", 10.0);
    }

    /// It was hurt (`Warden.hurtServer`): furious at whoever did it, and after them at once
    /// if they are near.
    pub(super) fn warden_hurt(&mut self, world: usize, id: i32, damage: &Damage) {
        let Some(attacker) = damage.attacker.filter(|a| self.warden_can_target(world, id, *a)) else { return };
        let Some(at) = self.entity_position(world, attacker) else { return };
        let Some(e) = self.worlds[world].entities.get(&id) else { return };
        if e.flags.no_ai || !e.mob().and_then(|m| m.warden.as_deref()).is_some_and(WardenBrain::can_be_disturbed) {
            return;
        }
        let near = damage.direct == Some(attacker) || e.pos.distance_squared(at) < 25.0;
        self.warden_anger_at(world, id, attacker, HURT_ANGER, false);
        let Some(e) = self.worlds[world].entities.get_mut(&id) else { return };
        let Some(w) = e.mob_mut().and_then(|m| m.warden.as_deref_mut()) else { return };
        if w.attack_target.is_none() && near {
            if matches!(w.activity, Activity::Roaring | Activity::Sniffing) {
                w.start(Activity::Idle, 0);
                e.metadata_dirty = true;
            }
            self.warden_attack(world, id, attacker);
        }
    }

    /// A game event near wardens (`Warden.VibrationUser`): each that can hear it takes the
    /// nearest of the tick.
    pub(super) fn wardens_hear(&mut self, world: usize, event: &str, at: Vec3, source: Option<i32>, affected: Option<u32>) {
        if !self.can_vibrate(world, "minecraft:warden_can_listen", event, source, affected) {
            return;
        }
        let entities = &self.worlds[world].entities;
        let mut stale = Vec::new();
        let mut near = Vec::new();
        for &id in &self.worlds[world].wardens {
            match entities.get(&id).and_then(|e| Some((e, e.mob()?.warden.as_deref()?))) {
                Some((e, w)) => {
                    let ear = e.eye_pos();
                    if !e.flags.no_ai && w.can_be_disturbed() && w.vibration_cooldown == 0 && !w.heard.in_flight() && ear.distance_squared(at) <= HEARING * HEARING {
                        near.push((id, ear));
                    }
                }
                None => stale.push(id),
            }
        }
        for id in stale {
            self.worlds[world].wardens.remove(&id);
        }
        for (id, ear) in near {
            // What a creature does that it may not be angry at goes unheard.
            let living = source.filter(|s| self.players.contains_key(s) || self.worlds[world].entities.get(s).is_some_and(|e| e.mob().is_some()));
            if living.is_some_and(|s| !self.warden_can_target(world, id, s)) || self.vibration_blocked(world, at, ear) {
                continue;
            }
            let vibration = self.vibration(world, event, at, ear.distance_squared(at).sqrt() as f32, source);
            let now = self.worlds[world].age;
            if let Some(w) = self.warden_mut(world, id) {
                w.heard.offer(vibration, now);
            }
        }
    }

    /// The vibration it chose sets off, and arrives (`VibrationSystem.Ticker`,
    /// `Warden.VibrationUser.onReceiveVibration`).
    fn warden_listen(&mut self, world: usize, id: i32) {
        let now = self.worlds[world].age;
        let Some(w) = self.warden_mut(world, id) else { return };
        let started = w.heard.set_off(now);
        let arrived = w.heard.step();
        if let Some((from, ticks)) = started {
            self.vibration_particle_to(world, from, id, ticks);
        }
        let Some(v) = arrived else { return };
        let Some(e) = self.worlds[world].entities.get(&id) else { return };
        let (pos, dead) = (e.pos, e.mob().is_none_or(|m| m.living.is_dead()));
        if dead {
            return;
        }
        self.entity_event(world, id, 61);
        self.warden_sound(world, id, "minecraft:entity.warden.tendril_clicks", 5.0);
        let source = self.vibration_source(world, &v);
        let owner = self.vibration_owner(world, &v);
        let Some(w) = self.warden_mut(world, id) else { return };
        w.vibration_cooldown = 40;
        w.stay();
        let recent = w.recent_projectile > 0;
        if let Some(owner) = owner {
            if self.entity_position(world, owner).is_some_and(|at| at.distance_squared(pos) < 30.0 * 30.0) {
                self.warden_anger_at(world, id, owner, if recent { DEFAULT_ANGER } else { PROJECTILE_ANGER }, true);
            }
            if let Some(w) = self.warden_mut(world, id) {
                w.recent_projectile = 100;
            }
        } else if let Some(source) = source {
            self.warden_anger_at(world, id, source, DEFAULT_ANGER, true);
        }
        // It goes to look where it came from (or, for a second shot in a row, to the one
        // who shot), unless it was not the one it minds most.
        let minds = self.warden_mut(world, id).and_then(|w| w.most_suspected().and_then(|s| s.id));
        if owner.is_some() || minds.is_none() || minds == source {
            let shooter = owner.filter(|o| recent && self.warden_can_target(world, id, *o)).and_then(|o| self.entity_position(world, o));
            self.warden_disturbed(world, id, shooter.unwrap_or(v.pos));
        }
    }
}

/// Whether it is charging a sonic boom, and so does not hit.
pub(super) fn charging(mob: &Mob) -> bool {
    mob.warden.as_ref().is_some_and(|w| w.boom > 0)
}

/// The brain of a mob that is a warden.
pub(crate) fn brain_of(name: &str) -> Option<Box<WardenBrain>> {
    (name == WARDEN).then(Default::default)
}

/// Whether the mob is a warden.
pub(super) fn is_warden_mob(mob: &Mob) -> bool {
    mob.warden.is_some()
}
