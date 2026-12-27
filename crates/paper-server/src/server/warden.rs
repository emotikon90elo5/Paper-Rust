//! The warden's own ways (`Warden`, `WardenAi`): it comes up out of the ground when a
//! shrieker calls it and digs back down once nothing has disturbed it for a while.

use super::mobs::SpawnReason;
use super::survival::category;
use super::Server;
use crate::world::entity::{Entity, Mob};
use paper_protocol::metadata::{index, pose, Metadata};

pub const WARDEN: &str = "minecraft:warden";

/// `WardenAi.EMERGE_DURATION` and `DIGGING_DURATION`.
const EMERGE_TICKS: i32 = 134;
const DIG_TICKS: i32 = 100;
/// `WardenAi.DIGGING_COOLDOWN`: how long it has to be left alone before it digs away.
const DIG_COOLDOWN: i32 = 1200;

/// What keeps the warden where it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Activity {
    #[default]
    Idle,
    Emerging,
    Digging,
}

impl Activity {
    fn pose(self) -> i32 {
        match self {
            Activity::Idle => pose::STANDING,
            Activity::Emerging => pose::EMERGING,
            Activity::Digging => pose::DIGGING,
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
}

impl Default for WardenBrain {
    fn default() -> Self {
        Self { activity: Activity::Idle, activity_ticks: 0, dig_cooldown: DIG_COOLDOWN }
    }
}

impl WardenBrain {
    fn start(&mut self, activity: Activity, ticks: i32) {
        self.activity = activity;
        self.activity_ticks = ticks;
    }
}

/// Whether it is coming up or going down, when nothing hurts it (`Warden.isInvulnerableTo`).
pub(super) fn shielded(e: &Entity) -> bool {
    e.mob().and_then(|m| m.warden.as_ref()).is_some_and(|w| matches!(w.activity, Activity::Emerging | Activity::Digging))
}

/// The pose a client animates.
pub(super) fn metadata(mut m: Metadata, w: &WardenBrain, spawning: bool) -> Metadata {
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

    /// A warden's turn, before it moves. Returns whether what it is doing holds it still.
    pub(super) fn tick_warden(&mut self, world: usize, id: i32) -> bool {
        let Some(e) = self.worlds[world].entities.get_mut(&id) else { return false };
        let on_ground = e.on_ground;
        let Some(mob) = e.mob_mut() else { return false };
        let Some(w) = mob.warden.as_deref_mut() else { return false };
        w.dig_cooldown = (w.dig_cooldown - 1).max(0);
        let mut changed = false;
        let mut dig = false;
        let mut gone = false;
        if w.activity != Activity::Idle {
            w.activity_ticks -= 1;
            if w.activity_ticks <= 0 {
                gone = w.activity == Activity::Digging;
                w.start(Activity::Idle, 0);
                changed = true;
            }
        } else if w.dig_cooldown == 0 && on_ground && mob.brain.target.is_none() {
            w.start(Activity::Digging, DIG_TICKS);
            changed = true;
            dig = true;
        }
        let holds = w.activity != Activity::Idle;
        if holds {
            mob.brain.target = None;
            mob.brain.look_at = None;
            mob.brain.walk_target = None;
            mob.brain.path.clear();
            mob.brain.path_request = None;
        }
        e.metadata_dirty |= changed;
        e.removed |= gone;
        if dig {
            self.warden_sound(world, id, "minecraft:entity.warden.dig", 5.0);
        }
        holds || gone
    }
}

/// The warden of a mob that is one.
pub(crate) fn brain_of(name: &str) -> Option<Box<WardenBrain>> {
    (name == WARDEN).then(Default::default)
}

/// Whether the mob is a warden.
pub(super) fn is_warden_mob(mob: &Mob) -> bool {
    mob.warden.is_some()
}
