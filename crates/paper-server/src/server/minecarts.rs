//! Minecarts (`AbstractMinecart` with vanilla's default movement, `OldMinecartBehavior`):
//! put on rails by hand or by a dispenser, ridden, rolling along rails (slopes, curves,
//! powered, detector and activator rails) and off them, pushed by players, mobs and each
//! other, broken into their item by hits. Chest and hopper minecarts keep a chest, hopper
//! minecarts collect items, furnace minecarts drive themselves on coal and TNT minecarts
//! blow up.
//!
//! What is not here: the experimental movement of the `minecart_improvements` pack, the
//! commands of command block minecarts and the spawning of spawner minecarts (both roll like
//! any other), custom display blocks (kept in the save), comparators reading a minecart's
//! contents on a detector rail, and rails being spared by a TNT minecart's blast.

use super::player::{HOTBAR_START, OFFHAND_SLOT};
use super::survival::{box_in_fluid, category, Damage, Fluid};
use super::Server;
use crate::config::GameMode;
use crate::plugins::events;
use crate::world::block_updates::rails::{self, Shape};
use crate::world::entity::{Aabb, Entity, EntityChest, EntityKind, Vec3};
use crate::world::World;
use paper_data::{blocks, entity_types, items};
use paper_protocol::codec::BlockPos;
use paper_protocol::packets::play;
use paper_protocol::types::{ItemStack, Slot};
use rand::Rng;

/// `VehicleEntity` and what each kind of minecart adds to it.
#[derive(Clone, Debug, Default)]
pub struct Minecart {
    pub damage: f32,
    pub hurt_time: i32,
    pub hurt_dir: i32,
    /// `FlippedRotation`: the cart faces backwards along its way.
    pub flipped: bool,
    /// A chest minecart's (27 slots) or hopper minecart's (5) chest.
    pub chest: Option<EntityChest>,
    /// A furnace minecart's ticks of fuel left and the way it drives (x, z).
    pub fuel: i32,
    pub push: (f64, f64),
    /// A TNT minecart's ticks until it blows up, or -1.
    pub fuse: i32,
    /// Whether a hopper minecart collects (an activator rail stops it).
    pub enabled: bool,
    /// The rider who last pressed movement keys, and which (`ServerboundPlayerInputPacket`).
    pub input: (i32, u8),
    /// How far it has fallen off the rails.
    pub fall: f64,
    /// Where it was after its last tick (x, y, z, yaw, pitch), for `VehicleMoveEvent`.
    pub last: Option<(f64, f64, f64, f32, f32)>,
}

/// Whether an entity (or its item) is a minecart of any kind.
pub fn is_minecart(name: &str) -> bool {
    name == "minecraft:minecart" || name.ends_with("_minecart")
}

/// A new minecart of type `name`.
pub fn minecart_kind(name: &str) -> EntityKind {
    let slots = match name {
        "minecraft:chest_minecart" => 27,
        "minecraft:hopper_minecart" => 5,
        _ => 0,
    };
    let chest = (slots > 0).then(|| EntityChest { items: vec![Slot::EMPTY; slots], ..Default::default() });
    EntityKind::Minecart(Box::new(Minecart { hurt_dir: 1, chest, fuse: -1, enabled: true, ..Default::default() }))
}

fn cart(e: &Entity) -> Option<&Minecart> {
    match &e.kind {
        EntityKind::Minecart(m) => Some(m),
        _ => None,
    }
}

fn cart_mut(e: &mut Entity) -> Option<&mut Minecart> {
    match &mut e.kind {
        EntityKind::Minecart(m) => Some(m),
        _ => None,
    }
}

fn speed_squared(v: Vec3) -> f64 {
    v.x * v.x + v.z * v.z
}

fn block_of(p: Vec3) -> BlockPos {
    BlockPos::new(p.x.floor() as i32, p.y.floor() as i32, p.z.floor() as i32)
}

fn state_at(world: &World, p: BlockPos) -> u32 {
    world.block_at(p.x, p.y, p.z).unwrap_or(blocks::AIR)
}

/// `getCurrentBlockPosOrRailBelow`: the cart's block, or the one below if that is a rail.
fn rail_block(world: &World, pos: Vec3) -> BlockPos {
    let p = block_of(pos);
    let below = p.offset(0, -1, 0);
    if rails::is_rail(state_at(world, below)) {
        below
    } else {
        p
    }
}

/// `getPos`: the point of the rail's line by a position, if there is a rail there.
fn rail_point(world: &World, at: Vec3) -> Option<Vec3> {
    let b = rail_block(world, at);
    let state = state_at(world, b);
    if !rails::is_rail(state) {
        return None;
    }
    let (a, c) = rails::shape(state).exits();
    let end = |e: (i32, i32, i32)| (b.x as f64 + 0.5 + e.0 as f64 * 0.5, b.y as f64 + 0.0625 + e.1 as f64 * 0.5, b.z as f64 + 0.5 + e.2 as f64 * 0.5);
    let (from, to) = (end(a), end(c));
    let (dx, dy, dz) = (to.0 - from.0, (to.1 - from.1) * 2.0, to.2 - from.2);
    let t = if dx == 0.0 {
        at.z - b.z as f64
    } else if dz == 0.0 {
        at.x - b.x as f64
    } else {
        ((at.x - from.0) * dx + (at.z - from.2) * dz) * 2.0
    };
    let mut y = from.1 + dy * t;
    if dy < 0.0 {
        y += 1.0;
    } else if dy > 0.0 {
        y += 0.5;
    }
    Some(Vec3::new(from.0 + dx * t, y, from.2 + dz * t))
}

/// The redstone signal of a chest (`getRedstoneSignalFromContainer`).
fn fill_signal(items: &[Slot]) -> i32 {
    let full: f64 = items.iter().filter_map(|s| s.0.as_ref()).map(|s| s.count as f64 / super::entities::max_stack(s) as f64).sum();
    if full <= 0.0 {
        0
    } else {
        1 + (full / items.len().max(1) as f64 * 14.0).floor() as i32
    }
}

/// `applyNaturalSlowdown`, by the kind of cart.
fn slowdown(m: &mut Minecart, mut v: Vec3, ridden: bool, wet: bool) -> Vec3 {
    if let Some(chest) = &m.chest {
        let mut f = 0.98;
        if chest.loot_table.is_none() {
            f += (15 - fill_signal(&chest.items)) as f64 * 0.001;
        }
        if wet {
            f *= 0.95;
        }
        return Vec3::new(v.x * f, 0.0, v.z * f);
    }
    let (px, pz) = m.push;
    let push = px * px + pz * pz;
    // Only furnace minecarts ever push.
    if push > 1.0e-7 {
        // `calculateNewPushAlong`: along the track it is on, the way it is rolling.
        if push > 1.0e-4 && speed_squared(v) > 0.001 && px * v.x + pz * v.z < 0.0 {
            m.push = (-px, -pz);
        }
        v = Vec3::new(v.x * 0.8 + m.push.0, 0.0, v.z * 0.8 + m.push.1);
        if wet {
            v = v.scale(0.1);
        }
    } else if m.fuel > 0 {
        v = Vec3::new(v.x * 0.98, 0.0, v.z * 0.98);
    }
    let f = if ridden { 0.997 } else { 0.96 };
    v = Vec3::new(v.x * f, 0.0, v.z * f);
    if wet {
        v = v.scale(0.95);
    }
    v
}

/// What a cart's move led to.
#[derive(Default)]
struct Moved {
    /// The rail it moved along: its block and state.
    rail: Option<(BlockPos, u32)>,
    /// The block it ran into.
    bumped: Option<BlockPos>,
    /// How far it fell before landing.
    landed: f64,
}

/// `getMaxSpeed`.
fn max_speed(name: &str, wet: bool) -> f64 {
    let base = if wet { 0.2 } else { 0.4 };
    match name {
        "minecraft:furnace_minecart" => base * if wet { 0.75 } else { 0.5 },
        _ => base,
    }
}

/// One tick's movement (`OldMinecartBehavior.tick`): gravity, then along the rail below or
/// falling and sliding without one. `intent` is where a rider pushes (`(x, z)`).
fn move_cart(world: &World, e: &mut Entity, intent: (f64, f64)) -> Moved {
    let mut out = Moved::default();
    let wet = box_in_fluid(world, &e.bounding_box(), Fluid::Water);
    if !e.no_gravity {
        e.vel.y -= if wet { 0.005 } else { 0.04 };
    }
    let max = max_speed(&e.info.name, wet);
    let at = rail_block(world, e.pos);
    let state = state_at(world, at);
    // It waits at the edge of what is loaded.
    let next = e.pos.add(Vec3::new(e.vel.x.clamp(-max, max), 0.0, e.vel.z.clamp(-max, max)));
    if !world.is_ready(next.chunk()) {
        return out;
    }
    if rails::is_rail(state) {
        if let Some(m) = cart_mut(e) {
            m.fall = 0.0;
        }
        out.rail = Some((at, state));
        move_along(world, e, at, state, intent, wet, max);
    } else {
        // `comeOffTrack`.
        e.vel = Vec3::new(e.vel.x.clamp(-max, max), e.vel.y, e.vel.z.clamp(-max, max));
        if e.on_ground {
            e.vel = e.vel.scale(0.5);
        }
        let (d, before) = (e.vel, e.pos.y);
        e.move_by(world, d, 0.0);
        let fallen = (before - e.pos.y).max(0.0);
        let on_ground = e.on_ground;
        if let Some(m) = cart_mut(e) {
            m.fall += fallen;
            if on_ground {
                out.landed = std::mem::take(&mut m.fall);
            }
        }
        if !e.on_ground {
            e.vel = e.vel.scale(0.95);
        }
    }
    if e.horizontal_collision {
        let toward = |v: f64| if v.abs() < 1.0e-6 { 0.0 } else { 0.6 * v.signum() };
        out.bumped = Some(block_of(e.pos.add(Vec3::new(toward(next.x - e.pos.x), 0.0, toward(next.z - e.pos.z)))));
    }
    out
}

/// `moveAlongTrack`.
fn move_along(world: &World, e: &mut Entity, at: BlockPos, state: u32, intent: (f64, f64), wet: bool, max: f64) {
    let before = rail_point(world, e.pos);
    let powered_rail = blocks::block_of_state(state).name == "minecraft:powered_rail";
    let boost = powered_rail && blocks::property(state, "powered") == Some("true");
    let mut brake = powered_rail && !boost;
    let slope = if wet { 0.2 } else { 1.0 } * 0.007_812_5;
    let shape = rails::shape(state);
    let mut v = e.vel;
    let mut y = at.y as f64;
    match shape {
        Shape::AscendingEast => v.x -= slope,
        Shape::AscendingWest => v.x += slope,
        Shape::AscendingNorth => v.z += slope,
        Shape::AscendingSouth => v.z -= slope,
        _ => {}
    }
    if shape.is_slope() {
        y += 1.0;
    }
    let (a, b) = shape.exits();
    let (mut dx, mut dz) = ((b.0 - a.0) as f64, (b.2 - a.2) as f64);
    let length = (dx * dx + dz * dz).sqrt();
    if v.x * dx + v.z * dz < 0.0 {
        (dx, dz) = (-dx, -dz);
    }
    let speed = speed_squared(v).sqrt().min(2.0);
    v = Vec3::new(speed * dx / length, v.y, speed * dz / length);
    // A rider holding a key gets a slow cart going.
    let pushed = (intent.0 * intent.0 + intent.1 * intent.1).sqrt();
    if pushed > 0.0 && speed_squared(v) < 0.01 {
        v = Vec3::new(v.x + intent.0 / pushed * 0.001, v.y, v.z + intent.1 / pushed * 0.001);
        brake = false;
    }
    if brake {
        v = if speed_squared(v).sqrt() < 0.03 { Vec3::ZERO } else { Vec3::new(v.x * 0.5, 0.0, v.z * 0.5) };
    }
    // Onto the line between the rail's ends.
    let end = |o: (i32, i32, i32)| (at.x as f64 + 0.5 + o.0 as f64 * 0.5, at.z as f64 + 0.5 + o.2 as f64 * 0.5);
    let (from, to) = (end(a), end(b));
    let (lx, lz) = (to.0 - from.0, to.1 - from.1);
    let t = if lx == 0.0 {
        e.pos.z - at.z as f64
    } else if lz == 0.0 {
        e.pos.x - at.x as f64
    } else {
        ((e.pos.x - from.0) * lx + (e.pos.z - from.1) * lz) * 2.0
    };
    e.pos = Vec3::new(from.0 + lx * t, y, from.1 + lz * t);
    let ridden = !e.passengers.is_empty();
    let scale = if ridden { 0.75 } else { 1.0 };
    e.vel = v;
    e.move_by(world, Vec3::new((scale * v.x).clamp(-max, max), 0.0, (scale * v.z).clamp(-max, max)), 0.0);
    // Off the low end of a slope.
    let (ex, ez) = (e.pos.x.floor() as i32 - at.x, e.pos.z.floor() as i32 - at.z);
    if a.1 != 0 && ex == a.0 && ez == a.2 {
        e.pos.y += a.1 as f64;
    } else if b.1 != 0 && ex == b.0 && ez == b.2 {
        e.pos.y += b.1 as f64;
    }
    let slowed = e.vel;
    if let Some(m) = cart_mut(e) {
        e.vel = slowdown(m, slowed, ridden, wet);
    }
    if let (Some(was), Some(now)) = (before, rail_point(world, e.pos)) {
        let gain = (was.y - now.y) * 0.05;
        let h = speed_squared(e.vel).sqrt();
        if h > 0.0 {
            e.vel = Vec3::new(e.vel.x * (h + gain) / h, e.vel.y, e.vel.z * (h + gain) / h);
        }
        e.pos.y = now.y;
    }
    // Into the next block it goes that block's way.
    let (fx, fz) = (e.pos.x.floor() as i32, e.pos.z.floor() as i32);
    if fx != at.x || fz != at.z {
        let h = speed_squared(e.vel).sqrt();
        e.vel = Vec3::new(h * (fx - at.x) as f64, e.vel.y, h * (fz - at.z) as f64);
    }
    if boost {
        let h = speed_squared(e.vel).sqrt();
        if h > 0.01 {
            e.vel = Vec3::new(e.vel.x + e.vel.x / h * 0.06, e.vel.y, e.vel.z + e.vel.z / h * 0.06);
        } else {
            // A still cart against a solid block is sent off the other way.
            let solid = |dx: i32, dz: i32| paper_data::physics::is_redstone_conductor(state_at(world, at.offset(dx, 0, dz)));
            match shape {
                Shape::EastWest if solid(-1, 0) => e.vel.x = 0.02,
                Shape::EastWest if solid(1, 0) => e.vel.x = -0.02,
                Shape::NorthSouth if solid(0, -1) => e.vel.z = 0.02,
                Shape::NorthSouth if solid(0, 1) => e.vel.z = -0.02,
                _ => {}
            }
        }
    }
}

/// `push` between a cart and a living thing touching it: the unit vector from the cart to it,
/// scaled as `Entity.push` does; `None` when they are on the same spot.
fn push_vector(from: Vec3, to: Vec3) -> Option<(f64, f64)> {
    let (dx, dz) = (to.x - from.x, to.z - from.z);
    let d = dx * dx + dz * dz;
    if d < 1.0e-4 {
        return None;
    }
    let d = d.sqrt();
    let s = (1.0 / d).min(1.0) * 0.05;
    Some((dx / d * s, dz / d * s))
}

impl Server {
    /// `MinecartItem.useOn`: a minecart item used on a rail puts a cart there. Returns
    /// whether the click was used.
    pub(super) fn use_minecart(&mut self, id: i32, use_on: &play::UseItemOn) -> bool {
        let Some(p) = self.players.get(&id) else { return false };
        let hand = use_on.hand.0;
        let slot = if hand == 1 { OFFHAND_SLOT } else { HOTBAR_START + p.held_slot as usize };
        let Some(stack) = p.inventory[slot].0.clone() else { return false };
        let Some(info) = items::get(stack.item as u32).filter(|i| is_minecart(i.name)).and_then(|i| entity_types::by_name(i.name)) else { return false };
        if !matches!(p.game_mode, GameMode::Survival | GameMode::Creative) {
            return false;
        }
        let (world, creative) = (p.world, p.game_mode == GameMode::Creative);
        let pos = use_on.pos;
        let state = state_at(&self.worlds[world], pos);
        if !rails::is_rail(state) {
            return false;
        }
        let lift = if rails::shape(state).is_slope() { 0.5 } else { 0.0 };
        let at = Vec3::new(pos.x as f64 + 0.5, pos.y as f64 + 0.0625 + lift, pos.z as f64 + 0.5);
        let mut e = Entity::new(self.next_entity_id(), info, at, minecart_kind(&info.name));
        e.custom_name = super::workstations::custom_name_of(&stack);
        let cart = self.spawn_entity(world, e);
        // Plugins may take it back (`EntityPlaceEvent`, `VehicleCreateEvent`).
        let allowed = events::on_entity_place(self, world, cart, id, pos, use_on.face.0.clamp(0, 5) as usize, hand) && events::on_vehicle_create(self, world, cart);
        // They may also have taken the item, or the player.
        let held = self.players.get(&id).is_some_and(|p| p.inventory[slot].0.as_ref().is_some_and(|s| s.item == stack.item));
        if !allowed || !creative && !held {
            if let Some(e) = self.worlds[world].entities.get_mut(&cart) {
                e.removed = true;
            }
            self.resync_inventory(id);
            return true;
        }
        self.use_held(id, hand);
        self.award_stat(id, "minecraft:used", &info.name, 1);
        true
    }

    /// A click on a minecart: get in an empty one (unless sneaking), open a chest or hopper
    /// minecart, or put coal in a furnace minecart.
    pub(super) fn interact_minecart(&mut self, id: i32, world: usize, target: i32, hand: i32, held: Option<&ItemStack>) {
        let Some(e) = self.worlds[world].entities.get(&target) else { return };
        let Some(m) = cart(e) else { return };
        let (pos, empty, chest, fuel) = (e.pos, e.passengers.is_empty(), m.chest.is_some(), m.fuel);
        match e.info.name.as_str() {
            "minecraft:minecart" => {
                if empty && self.players.get(&id).is_some_and(|p| !p.sneaking && p.game_mode != GameMode::Spectator) {
                    self.mount(world, id, target);
                }
            }
            "minecraft:furnace_minecart" => {
                let Some(stack) = held else { return };
                let burns = paper_data::synced::tag("minecraft:item", "minecraft:furnace_minecart_fuel").is_some_and(|ids| ids.contains(&stack.item));
                let Some(from) = self.players.get(&id).filter(|p| p.game_mode != GameMode::Spectator).map(|p| (p.loc.x, p.loc.z)) else { return };
                if !burns || fuel + 3600 > 32_000 {
                    return;
                }
                if let Some(e) = self.worlds[world].entities.get_mut(&target) {
                    if let Some(m) = cart_mut(e) {
                        m.fuel += 3600;
                        m.push = (pos.x - from.0, pos.z - from.1);
                        e.metadata_dirty = true;
                    }
                }
                self.use_held(id, hand);
            }
            _ if chest => {
                self.open_boat_chest(id, world, target);
            }
            _ => {}
        }
    }

    /// The movement keys of a player in a minecart.
    pub(super) fn minecart_input(&mut self, player: i32, flags: u8) {
        let Some((world, vehicle)) = self.vehicle_of(player) else { return };
        if let Some(e) = self.worlds[world].entities.get_mut(&vehicle) {
            if e.passengers.first() == Some(&player) {
                if let Some(m) = cart_mut(e) {
                    m.input = (player, flags);
                }
            }
        }
    }

    /// Where the player in a cart pushes it (`getLastClientMoveIntent`).
    fn rider_intent(&self, e: &Entity) -> (f64, f64) {
        let (Some(m), Some(p)) = (cart(e), e.passengers.first().and_then(|p| self.players.get(p))) else { return (0.0, 0.0) };
        if m.input.0 != p.entity_id {
            return (0.0, 0.0);
        }
        let key = |f: u8| if m.input.1 & f != 0 { 1.0 } else { 0.0 };
        let side: f64 = key(play::input_flags::LEFT) - key(play::input_flags::RIGHT);
        let ahead: f64 = key(play::input_flags::FORWARD) - key(play::input_flags::BACKWARD);
        let (sin, cos) = (p.loc.yaw as f64).to_radians().sin_cos();
        (side * cos - ahead * sin, ahead * cos + side * sin)
    }

    /// `AbstractMinecart.tick`.
    pub(super) fn tick_minecart(&mut self, world: usize, id: i32) {
        let Some(mut e) = self.worlds[world].entities.remove(&id) else { return };
        let mut wobbled = false;
        if let Some(m) = cart_mut(&mut e) {
            if m.hurt_time > 0 {
                m.hurt_time -= 1;
                wobbled = true;
            }
            if m.damage > 0.0 {
                m.damage = (m.damage - 1.0).max(0.0);
                wobbled = true;
            }
        }
        e.metadata_dirty |= wobbled;
        let old = e.pos;
        let intent = self.rider_intent(&e);
        let moved = move_cart(&self.worlds[world], &mut e, intent);
        turn(&mut e, old);
        let now = (e.pos.x, e.pos.y, e.pos.z, e.yaw, e.pitch);
        let last = cart_mut(&mut e).and_then(|m| m.last.replace(now));
        let gone = e.pos.y < (self.worlds[world].min_y - 64) as f64;
        e.removed |= gone;
        let speed = speed_squared(e.vel);
        let (bumped_wall, name) = (e.horizontal_collision, e.info.name.clone());
        self.worlds[world].entities.insert(id, e);
        self.worlds[world].reindex_entity(id);
        if gone {
            return;
        }

        // Plugins hear of the tick (`VehicleUpdateEvent`), the move and what it ran into.
        events::on_vehicle_update(self, world, id);
        if let Some(from) = last.filter(|l| *l != now) {
            events::on_vehicle_move(self, world, id, from);
        }
        if let Some(block) = moved.bumped {
            events::on_vehicle_block_collision(self, world, id, block);
        }
        if let Some((at, state)) = moved.rail {
            if blocks::block_of_state(state).name == "minecraft:activator_rail" {
                self.activate_minecart(world, id, blocks::property(state, "powered") == Some("true"));
            }
            self.press_detector(world, id, at);
        }
        self.push_around_minecart(world, id);

        match name.as_str() {
            "minecraft:furnace_minecart" => self.tick_furnace_minecart(world, id),
            "minecraft:hopper_minecart" => self.tick_hopper_minecart(world, id),
            "minecraft:tnt_minecart" => {
                // A fall of three blocks or a crash sets it off at once.
                if moved.landed >= 3.0 {
                    self.explode_minecart(world, id, (moved.landed / 10.0).powi(2));
                    return;
                }
                let Some(m) = self.worlds[world].entities.get_mut(&id).filter(|e| !e.removed).and_then(cart_mut) else { return };
                let fuse = m.fuse;
                if fuse > 0 {
                    m.fuse -= 1;
                }
                if fuse == 0 || bumped_wall && speed >= 0.01 {
                    self.explode_minecart(world, id, speed);
                }
            }
            _ => {}
        }
        // Lava burns it (`lavaHurt`).
        let burning = self.worlds[world].entities.get(&id).filter(|e| !e.removed).is_some_and(|e| box_in_fluid(&self.worlds[world], &e.bounding_box(), Fluid::Lava));
        if burning {
            self.hurt_minecart(world, id, &Damage::new("minecraft:lava"), 4.0);
        }
    }

    /// A detector rail under a cart is pressed (`DetectorRailBlock.entityInside`).
    fn press_detector(&mut self, world: usize, id: i32, at: BlockPos) {
        let Some(e) = self.worlds[world].entities.get(&id).filter(|e| !e.removed) else { return };
        for pos in [rail_block(&self.worlds[world], e.pos), at] {
            let state = state_at(&self.worlds[world], pos);
            if blocks::block_of_state(state).name == "minecraft:detector_rail" && blocks::property(state, "powered") == Some("false") {
                self.check_detector_rail(world, pos);
            }
        }
    }

    /// `activateMinecart`: a powered activator rail throws riders out and lights TNT; a
    /// hopper minecart stops collecting while on one.
    fn activate_minecart(&mut self, world: usize, id: i32, powered: bool) {
        let Some(e) = self.worlds[world].entities.get_mut(&id).filter(|e| !e.removed) else { return };
        let riders = e.passengers.clone();
        match e.info.name.clone().as_str() {
            "minecraft:minecart" if powered => {
                if let Some(m) = cart_mut(e).filter(|m| m.hurt_time == 0) {
                    m.hurt_dir = -m.hurt_dir;
                    m.hurt_time = 10;
                    m.damage = 50.0;
                    e.metadata_dirty = true;
                }
                for rider in riders {
                    self.dismount(rider);
                }
            }
            "minecraft:tnt_minecart" if powered => {
                if cart(e).is_some_and(|m| m.fuse < 0) {
                    self.prime_minecart(world, id);
                }
            }
            "minecraft:hopper_minecart" => {
                if let Some(m) = cart_mut(e) {
                    m.enabled = !powered;
                }
            }
            _ => {}
        }
    }

    /// `MinecartTNT.primeFuse`: four seconds, unless TNT does not explode here.
    fn prime_minecart(&mut self, world: usize, id: i32) {
        if !self.worlds[world].rules.bool("tnt_explodes") {
            return;
        }
        let Some(e) = self.worlds[world].entities.get_mut(&id) else { return };
        let pos = e.pos;
        let Some(m) = cart_mut(e) else { return };
        m.fuse = 80;
        self.entity_event(world, id, 70);
        self.play_sound(world, pos, "minecraft:entity.tnt.primed", category::BLOCKS, 1.0, 1.0, None);
    }

    /// `MinecartTNT.explode`: the faster it goes, the bigger the blast.
    fn explode_minecart(&mut self, world: usize, id: i32, speed_squared: f64) {
        let explodes = self.worlds[world].rules.bool("tnt_explodes");
        let Some(e) = self.worlds[world].entities.get_mut(&id).filter(|e| !e.removed) else { return };
        if !explodes {
            if cart(e).is_some_and(|m| m.fuse >= 0) {
                e.removed = true;
            }
            return;
        }
        let pos = e.pos;
        let power = 4.0 + rand::thread_rng().gen::<f32>() * 1.5 * speed_squared.sqrt().min(5.0) as f32;
        // Plugins may stop it, or change its power (`ExplosionPrimeEvent`).
        let Some((power, fire)) = events::on_explosion_prime(self, world, id, power, false) else {
            // It is no longer lit, or it would ask again every tick.
            if let Some(m) = self.worlds[world].entities.get_mut(&id).and_then(cart_mut) {
                m.fuse = -1;
            }
            return;
        };
        let Some(e) = self.worlds[world].entities.get_mut(&id) else { return };
        e.removed = true;
        let riders = e.passengers.clone();
        for rider in riders {
            self.dismount(rider);
        }
        self.explode_with(world, pos, power, true, fire, Some(id));
    }

    /// Fuel burns, and smokes (`MinecartFurnace.tick`).
    fn tick_furnace_minecart(&mut self, world: usize, id: i32) {
        let Some(e) = self.worlds[world].entities.get_mut(&id).filter(|e| !e.removed) else { return };
        let Some(m) = cart_mut(e) else { return };
        if m.fuel <= 0 {
            m.push = (0.0, 0.0);
            return;
        }
        m.fuel -= 1;
        if m.fuel == 0 {
            m.push = (0.0, 0.0);
            e.metadata_dirty = true;
        }
    }

    /// A hopper minecart takes an item a tick from the container above, or from the ground
    /// around it (`MinecartHopper.suckInItems`).
    fn tick_hopper_minecart(&mut self, world: usize, id: i32) {
        let Some(e) = self.worlds[world].entities.get(&id).filter(|e| !e.removed) else { return };
        if !cart(e).is_some_and(|m| m.enabled) {
            return;
        }
        let at = block_of(e.pos);
        self.unpack_entity_loot(world, id);
        if self.minecart_hopper_suck(world, at, id) {
            return;
        }
        let Some(e) = self.worlds[world].entities.get(&id).filter(|e| !e.removed) else { return };
        let area = e.bounding_box().inflate(0.25, 0.0, 0.25);
        let Some(mut items) = e.chest().map(|c| c.items.clone()) else { return };
        for other in self.worlds[world].entities_in(&area) {
            let Some(item) = self.worlds[world].entities.get_mut(&other).filter(|o| !o.removed) else { continue };
            let EntityKind::Item { stack, .. } = &mut item.kind else { continue };
            let Some(mut left) = stack.0.clone() else { continue };
            let count = left.count;
            // Into matching stacks and empty slots, as hoppers fill.
            for slot in items.iter_mut() {
                let n = match &slot.0 {
                    None => left.count.min(super::entities::max_stack(&left)),
                    Some(s) if super::entities::same_item(s, &left) => left.count.min(super::entities::max_stack(s) - s.count),
                    Some(_) => 0,
                };
                if n > 0 {
                    let had = slot.0.as_ref().map_or(0, |s| s.count);
                    *slot = Slot(Some(left.with_count(had + n)));
                    left.count -= n;
                }
            }
            if left.count == count {
                continue;
            }
            if left.count <= 0 {
                item.removed = true;
            } else {
                *stack = Slot(Some(left));
                item.metadata_dirty = true;
            }
            self.set_entity_chest_items(world, id, &items);
            return;
        }
    }

    /// Carts get into mobs and push what they touch (`pushAndPickupEntities`), and are pushed
    /// by the players and mobs touching them.
    fn push_around_minecart(&mut self, world: usize, id: i32) {
        let Some(e) = self.worlds[world].entities.get(&id).filter(|e| !e.removed) else { return };
        let body = e.bounding_box();
        let wide = body.inflate(0.2, 0.0, 0.2);
        let picks_up = e.info.name == "minecraft:minecart" && speed_squared(e.vel) >= 0.01;
        let riders = e.passengers.clone();
        let players: Vec<i32> = self
            .players
            .values()
            .filter(|p| p.world == world && !p.dead && p.game_mode != GameMode::Spectator && p.vehicle.is_none())
            .filter(|p| Aabb::of_entity(Vec3::new(p.loc.x, p.loc.y, p.loc.z), 0.6, 1.8).intersects(&body))
            .map(|p| p.entity_id)
            .collect();
        for player in players {
            if !events::on_vehicle_entity_collision(self, world, id, player) {
                continue;
            }
            let Some(at) = self.players.get(&player).map(|p| Vec3::new(p.loc.x, p.loc.y, p.loc.z)) else { continue };
            let Some(e) = self.worlds[world].entities.get_mut(&id) else { return };
            if let Some((x, z)) = push_vector(e.pos, at) {
                e.vel = e.vel.add(Vec3::new(-x, 0.0, -z));
            }
        }
        for other in self.worlds[world].entities_in(&wide) {
            let w = &self.worlds[world];
            let (Some(cart_e), Some(o)) = (w.entities.get(&id), w.entities.get(&other)) else { continue };
            if other == id || cart_e.removed || !o.is_alive() || riders.contains(&other) || o.vehicle == Some(id) {
                continue;
            }
            if cart(o).is_some() {
                if events::on_vehicle_entity_collision(self, world, id, other) {
                    self.push_minecarts(world, other, id);
                }
                continue;
            }
            if o.mob().is_none() {
                continue;
            }
            let boards = picks_up && cart_e.passengers.is_empty() && o.vehicle.is_none() && o.passengers.is_empty() && o.info.name != "minecraft:iron_golem";
            if !boards && !o.bounding_box().intersects(&body) {
                continue;
            }
            if !events::on_vehicle_entity_collision(self, world, id, other) {
                continue;
            }
            if boards {
                self.mount(world, other, id);
                continue;
            }
            let Some(at) = self.worlds[world].entities.get(&other).map(|o| o.pos) else { continue };
            let Some(e) = self.worlds[world].entities.get_mut(&id) else { return };
            let Some((x, z)) = push_vector(e.pos, at) else { continue };
            e.vel = e.vel.add(Vec3::new(-x, 0.0, -z));
            if let Some(o) = self.worlds[world].entities.get_mut(&other) {
                o.vel = o.vel.add(Vec3::new(x / 4.0, 0.0, z / 4.0));
            }
        }
    }

    /// `AbstractMinecart.push` of one cart by another (`pushOtherMinecart`): they must face
    /// along the line between them, share their speed, and a furnace minecart shoves.
    fn push_minecarts(&mut self, world: usize, this: i32, that: i32) {
        let w = &self.worlds[world];
        let (Some(a), Some(b)) = (w.entities.get(&this), w.entities.get(&that)) else { return };
        let Some((x, z)) = push_vector(a.pos, b.pos) else { return };
        let length = (x * x + z * z).sqrt();
        let (sin, cos) = (a.yaw as f64).to_radians().sin_cos();
        if ((x * cos + z * sin) / length).abs() < 0.8 {
            return;
        }
        let furnace = |e: &Entity| e.info.name == "minecraft:furnace_minecart";
        let (va, vb) = (a.vel, b.vel);
        let damp = |v: Vec3, f: f64| Vec3::new(v.x * f, v.y, v.z * f);
        let (na, nb) = if furnace(b) && !furnace(a) {
            (damp(va, 0.2).add(Vec3::new(vb.x - x, 0.0, vb.z - z)), damp(vb, 0.95))
        } else if furnace(a) && !furnace(b) {
            (damp(va, 0.95), damp(vb, 0.2).add(Vec3::new(va.x + x, 0.0, va.z + z)))
        } else {
            let (mx, mz) = ((va.x + vb.x) / 2.0, (va.z + vb.z) / 2.0);
            (damp(va, 0.2).add(Vec3::new(mx - x, 0.0, mz - z)), damp(vb, 0.2).add(Vec3::new(mx + x, 0.0, mz + z)))
        };
        for (id, v) in [(this, na), (that, nb)] {
            if let Some(e) = self.worlds[world].entities.get_mut(&id) {
                e.vel = v;
            }
        }
    }

    /// A minecart is hit (`VehicleEntity.hurtServer`): it wobbles and takes ten times the
    /// damage, breaking into its item past 40 (at once, and without the item, for a player in
    /// creative). Fire and blasts set TNT minecarts off.
    pub(super) fn hurt_minecart(&mut self, world: usize, id: i32, damage: &Damage, amount: f32) -> bool {
        let creative = damage.attacker.and_then(|a| self.players.get(&a)).is_some_and(|p| p.game_mode == GameMode::Creative);
        if self.worlds[world].entities.get(&id).is_none_or(|e| e.removed) {
            return false;
        }
        // Plugins may stop it, or change it (`VehicleDamageEvent`).
        let Some(amount) = events::on_vehicle_damage(self, world, id, damage, amount) else { return false };
        let Some(e) = self.worlds[world].entities.get_mut(&id).filter(|e| !e.removed) else { return false };
        let tnt = e.info.name == "minecraft:tnt_minecart";
        let ignites = tnt && (damage.is("is_fire") || damage.is("is_explosion"));
        let Some(m) = cart_mut(e) else { return false };
        m.hurt_dir = -m.hurt_dir;
        m.hurt_time = 10;
        m.damage += amount * 10.0;
        let broken = !creative && m.damage > 40.0 || ignites;
        e.metadata_dirty = true;
        if !broken && !creative {
            return true;
        }
        // Plugins may keep it whole (`VehicleDestroyEvent`).
        if !events::on_vehicle_destroy(self, world, id, damage) {
            if let Some(m) = self.worlds[world].entities.get_mut(&id).and_then(cart_mut) {
                m.damage = m.damage.min(40.0);
            }
            return true;
        }
        let Some(e) = self.worlds[world].entities.get(&id).filter(|e| !e.removed) else { return true };
        // A moving or burnt TNT minecart is lit instead, and goes off within two seconds.
        if broken && tnt && (ignites || speed_squared(e.vel) >= 0.01) {
            if cart(e).is_some_and(|m| m.fuse < 0) {
                self.prime_minecart(world, id);
                let mut rng = rand::thread_rng();
                let short = rng.gen_range(0..20) + rng.gen_range(0..20);
                if let Some(m) = self.worlds[world].entities.get_mut(&id).and_then(cart_mut).filter(|m| m.fuse >= 0) {
                    m.fuse = short;
                }
            }
            return true;
        }
        self.destroy_minecart(world, id, !creative);
        true
    }

    /// The cart is gone: riders get off, its item (named as the cart was) drops if `item`,
    /// and a chest spills.
    fn destroy_minecart(&mut self, world: usize, id: i32, item: bool) {
        // Windows into it close first, so nothing is put into what is about to spill.
        let looking: Vec<i32> = self
            .players
            .values()
            .filter(|p| p.open_menu.as_ref().is_some_and(|m| m.kind == super::containers::MenuKind::EntityChest { world, id }))
            .map(|p| p.entity_id)
            .collect();
        for player in looking {
            self.close_menu(player, true);
        }
        let Some(e) = self.worlds[world].entities.get_mut(&id).filter(|e| !e.removed) else { return };
        e.removed = true;
        let (name, pos, riders, label) = (e.info.name.clone(), e.pos, e.passengers.clone(), e.custom_name.clone());
        for rider in riders {
            self.dismount(rider);
        }
        if item && self.worlds[world].rules.bool("entity_drops") {
            if let Some(item) = items::id(&name) {
                let mut stack = ItemStack::new(item as i32, 1);
                if let Some(label) = label {
                    let mut bytes = Vec::new();
                    paper_nbt::write_network(&mut bytes, &label.to_nbt());
                    super::enchanting::set_component(&mut stack, "minecraft:custom_name", bytes);
                }
                let mut rng = rand::thread_rng();
                let vel = Vec3::new(rng.gen::<f64>() * 0.2 - 0.1, 0.2, rng.gen::<f64>() * 0.2 - 0.1);
                self.spawn_item(world, pos, Slot(Some(stack)), vel, 10);
            }
        }
        self.spill_entity_chest(world, id);
    }
}

/// The cart faces along its last move, without turning right round (`OldMinecartBehavior`).
fn turn(e: &mut Entity, old: Vec3) {
    let (dx, dz) = (old.x - e.pos.x, old.z - e.pos.z);
    let was = e.yaw;
    e.pitch = 0.0;
    if dx * dx + dz * dz <= 0.001 {
        return;
    }
    let mut yaw = dz.atan2(dx).to_degrees() as f32;
    let Some(m) = cart_mut(e) else { return };
    if m.flipped {
        yaw += 180.0;
    }
    let change = (yaw - was + 180.0).rem_euclid(360.0) - 180.0;
    if !(-170.0..170.0).contains(&change) {
        yaw += 180.0;
        m.flipped = !m.flipped;
    }
    e.yaw = yaw % 360.0;
}
