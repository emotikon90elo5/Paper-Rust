//! Plugins' mob goals (`Bukkit.getMobGoals()`) and `Mob#getPathfinder`.
//!
//! The server's mobs have no list of goals as vanilla's do: each kind's behaviour is written
//! out in [`super::mobs`]. Plugins' goals are kept and selected by the plugin host, which
//! the server asks every other tick, in one call for all mobs that have any (vanilla ticks
//! its goal selector that often). While a goal runs, the control types it claims are taken
//! from the built-in behaviour, and `removeAllGoals` takes them away for good:
//!
//! * `MOVE`: it goes nowhere of its own accord, and does nothing that goes with moving
//!   (attacking, shooting, exploding, breeding, panicking);
//! * `LOOK`: it does not turn to look at things;
//! * `TARGET`: it neither picks nor drops a target;
//! * `JUMP`: nothing built in jumps but to walk a path.
//!
//! With no plugin using any of this, the map is empty and a mob's tick costs one lookup in it.

use crate::server::Server;
use crate::world::entity::{MobBrain, Vec3};
use crate::world::FastMap;
use anyhow::{anyhow, bail, Result};
use paper_bridge::{bmap, Value};

pub const MOVE: u8 = 1;
pub const LOOK: u8 = 2;
pub const TARGET: u8 = 8;

/// What the server knows of a mob plugins steer.
#[derive(Default)]
struct State {
    /// The host has goals for it.
    goals: bool,
    /// Control types its running goals claim.
    held: u8,
    /// Control types `removeAllGoals` took away.
    removed: u8,
    /// The target it keeps while `TARGET` is taken.
    target: Option<i32>,
    /// The speed of a path `moveTo` set, while it follows it.
    navigating: Option<f64>,
    /// The tick the mob last had its turn.
    seen: u64,
}

impl State {
    fn taken(&self) -> u8 {
        self.held | self.removed
    }
}

#[derive(Default)]
pub struct MobGoals {
    mobs: FastMap<i32, State>,
    /// The tick the goals last ran.
    ran: u64,
}

impl MobGoals {
    pub fn is_empty(&self) -> bool {
        self.mobs.is_empty()
    }

    /// Forgets everything (the plugins are gone).
    pub fn clear(&mut self) {
        self.mobs.clear();
    }

    /// Plugin code gave a mob a target, which it keeps if `TARGET` is taken.
    pub fn set_target(&mut self, id: i32, target: Option<i32>) {
        if let Some(state) = self.mobs.get_mut(&id) {
            state.target = target;
        }
    }
}

/// What a mob's brain was before its built-in behaviour had its turn, for what that may not
/// change.
pub(super) struct Restraint {
    pub taken: u8,
    before: MobBrain,
    target: Option<i32>,
    navigating: Option<f64>,
}

impl Restraint {
    /// Undoes what the built-in behaviour did of what it may not.
    pub fn apply(self, brain: &mut MobBrain) {
        if self.taken & TARGET != 0 {
            brain.target = self.target;
        }
        if self.taken & LOOK != 0 {
            brain.look_at = None;
        }
        if self.taken & MOVE != 0 {
            brain.path = self.before.path;
            brain.path_ticks = self.before.path_ticks;
            brain.path_request = None;
            brain.walk_target = None;
            brain.panic_ticks = 0;
            brain.swelling = false;
            brain.swell = 0;
            brain.charge = 0;
            brain.speed_factor = self.navigating.unwrap_or(1.0);
        } else if let Some(speed) = self.navigating {
            // Its own behaviour may have chosen another way since.
            if brain.path_request.is_none() && !brain.path.is_empty() {
                brain.speed_factor = speed;
            }
        }
    }
}

impl Server {
    /// What to hold back from a mob's built-in behaviour this turn, if anything.
    pub(super) fn mob_restraint(&mut self, id: i32, brain: &MobBrain) -> Option<Restraint> {
        let state = self.mob_goals.mobs.get_mut(&id)?;
        if brain.path.is_empty() {
            state.navigating = None;
        }
        let (taken, navigating) = (state.taken(), state.navigating);
        // A target that is gone is let go of even so.
        let target = state.target.filter(|t| self.players.get(t).is_some_and(|p| !p.dead) || self.worlds.iter().any(|w| w.entities.get(t).is_some_and(|e| e.is_alive())));
        Some(Restraint { taken, before: brain.clone(), target, navigating })
    }

    /// Has the host run the plugins' goals, at the first turn of a mob in every other tick.
    pub(super) fn run_mob_goals(&mut self, turn_of: i32) {
        let tick = self.tick;
        if let Some(state) = self.mob_goals.mobs.get_mut(&turn_of) {
            state.seen = tick;
        }
        if tick < self.mob_goals.ran + 2 {
            return;
        }
        self.mob_goals.ran = tick;
        let mut gone = Vec::new();
        let mut run = Vec::new();
        for (&id, state) in &self.mob_goals.mobs {
            match self.worlds.iter().find_map(|w| w.entities.get(&id)).filter(|e| e.is_alive()) {
                None => gone.push(id),
                // Only mobs that are ticking, and aware.
                Some(e) if state.goals && state.seen + 2 >= tick && !e.flags.no_ai && !e.flags.unaware => run.push(id),
                Some(_) => {}
            }
        }
        for id in &gone {
            self.mob_goals.mobs.remove(id);
        }
        let Some(conn) = self.plugins.clone() else { return };
        if run.is_empty() && gone.is_empty() {
            return;
        }
        run.sort_unstable();
        let ids = |list: &[i32]| Value::List(list.iter().map(|&id| Value::Int(id as i64)).collect());
        crate::plugins::events::flush_states(self);
        let answer = match conn.call(self, "mob.goals", bmap! { "run" => ids(&run), "gone" => ids(&gone) }) {
            Ok(answer) => answer,
            Err(e) => {
                log::error!("Running plugins' mob goals failed: {e}");
                return;
            }
        };
        for (id, held) in run.iter().zip(answer.as_list().unwrap_or(&[])) {
            let held = held.as_i64().unwrap_or(0) as u8;
            let Some(state) = self.mob_goals.mobs.get_mut(id) else { continue };
            let newly = held & !state.taken();
            state.held = held;
            let navigating = state.navigating.is_some();
            let Some(mob) = self.worlds.iter_mut().find_map(|w| w.entities.get_mut(id)).and_then(|e| e.mob_mut()) else { continue };
            // Taking over stops what it was doing, unless the goal already sent it somewhere.
            if newly & MOVE != 0 && !navigating {
                mob.brain.path.clear();
                mob.brain.walk_target = None;
            }
            if newly & TARGET != 0 {
                state.target = mob.brain.target;
            }
        }
    }
}

/// `mob.*`: what plugin code asks of a mob's goals and pathfinder.
pub fn api(server: &mut Server, method: &str, args: &Value) -> Result<Value> {
    let id = args.i32("id").ok_or_else(|| anyhow!("missing id"))?;
    let Some(world) = server.worlds.iter().position(|w| w.entities.get(&id).is_some_and(|e| e.mob().is_some())) else { return Ok(Value::Null) };
    let entity = &server.worlds[world].entities[&id];
    let (info, pos) = (entity.info, entity.pos);
    let brain = &entity.mob().expect("found as a mob").brain;
    let (target, path) = (brain.target, brain.path.clone());
    let points = |path: &[(i32, i32, i32)]| Value::List(path.iter().map(|&(x, y, z)| Value::List(vec![Value::Int(x as i64), Value::Int(y as i64), Value::Int(z as i64)])).collect());
    // The way to the block at the given position, and whether it gets there.
    let find = |server: &Server| -> Result<(Vec<(i32, i32, i32)>, bool)> {
        let to = crate::plugins::entity::vec_arg(args, "x", "y", "z").ok_or_else(|| anyhow!("missing position"))?;
        let block = |v: Vec3| (v.x.floor() as i32, (v.y + 0.01).floor() as i32, v.z.floor() as i32);
        let mob = server.worlds[world].entities[&id].mob().expect("a mob");
        let doors = super::doors::path_doors(&info.name, info.width, mob.can_break_doors);
        let budget = (mob.attributes.value("follow_range") * 16.0).clamp(64.0, 600.0) as usize;
        let (from, goal) = (block(pos), block(to));
        let path = super::mobs::find_path(&server.worlds[world], from, goal, (info.height.ceil() as i32).max(1), budget, doors).unwrap_or_default();
        let reaches = from == goal || path.last() == Some(&goal);
        Ok((path, reaches))
    };
    match method {
        "mob.control" => {
            let state = server.mob_goals.mobs.entry(id).or_insert_with(|| State { seen: server.tick, target, ..State::default() });
            if let Some(goals) = args.bool("goals") {
                state.goals = goals;
                if !goals {
                    state.held = 0;
                }
            }
            let removed = args.i32("removed").unwrap_or(0) as u8;
            if removed & !state.taken() & TARGET != 0 {
                state.target = target;
            }
            state.removed |= removed;
            if removed & MOVE != 0 {
                if let Some(mob) = server.worlds[world].entities.get_mut(&id).and_then(|e| e.mob_mut()) {
                    mob.brain.path.clear();
                    mob.brain.walk_target = None;
                }
            }
            Ok(Value::Null)
        }
        "mob.find_path" => {
            let (path, reaches) = find(server)?;
            Ok(bmap! { "points" => points(&path), "reaches" => reaches })
        }
        "mob.move_to" => {
            let (path, reaches) = find(server)?;
            if path.is_empty() && !reaches {
                return Ok(Value::Bool(false));
            }
            let speed = args.f64("speed").unwrap_or(1.0);
            server.mob_goals.mobs.entry(id).or_insert_with(|| State { seen: server.tick, target, ..State::default() }).navigating = Some(speed);
            let mob = server.worlds[world].entities.get_mut(&id).and_then(|e| e.mob_mut()).expect("found as a mob");
            mob.brain.path = path;
            mob.brain.last_node = None;
            mob.brain.path_ticks = 0;
            mob.brain.path_request = None;
            mob.brain.speed_factor = speed;
            Ok(Value::Bool(true))
        }
        "mob.stop" => {
            if let Some(state) = server.mob_goals.mobs.get_mut(&id) {
                state.navigating = None;
            }
            if let Some(mob) = server.worlds[world].entities.get_mut(&id).and_then(|e| e.mob_mut()) {
                mob.brain.path.clear();
                mob.brain.path_request = None;
                mob.brain.walk_target = None;
            }
            Ok(Value::Null)
        }
        "mob.path" => Ok(points(&path)),
        other => bail!("unknown mob method {other}"),
    }
}
