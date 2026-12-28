//! Per-player state owned by the main thread.

use crate::config::GameMode;
use crate::net::PlayerConn;
use crate::world::chunk::ChunkPos;
use paper_protocol::packets::common::ClientSettings;
use paper_protocol::packets::play::abilities;
use paper_protocol::text::Component;
use paper_protocol::types::{GameProfile, Slot};
use std::collections::HashSet;
use std::time::Instant;
use uuid::Uuid;

/// Number of slots in the player inventory window: crafting result (0), crafting grid
/// (1-4), armour (5-8), main inventory (9-35), hotbar (36-44), off hand (45).
pub const INVENTORY_SLOTS: usize = 46;
pub const HOTBAR_START: usize = 36;
pub const OFFHAND_SLOT: usize = 45;

/// A position with rotation.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Location {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub yaw: f32,
    pub pitch: f32,
}

impl Location {
    pub fn chunk(&self) -> ChunkPos {
        ChunkPos::new((self.x.floor() as i32) >> 4, (self.z.floor() as i32) >> 4)
    }

    pub fn distance_squared(&self, other: &Location) -> f64 {
        let (dx, dy, dz) = (self.x - other.x, self.y - other.y, self.z - other.z);
        dx * dx + dy * dy + dz * dz
    }
}

/// Which chunks a client has been sent and which it is still waiting for.
#[derive(Debug)]
pub struct ChunkView {
    pub center: ChunkPos,
    pub radius: i32,
    /// Chunks the player holds a ticket for.
    pub tracked: crate::world::FastSet<ChunkPos>,
    /// Chunks already sent to the client.
    pub sent: crate::world::FastSet<ChunkPos>,
    /// Tracked chunks not sent yet, nearest last (so the next one pops off the end).
    pub pending: Vec<ChunkPos>,
    /// Chunks the client says it can take per tick.
    pub desired_per_tick: f32,
    pub batch_quota: f32,
    pub unacknowledged_batches: u32,
    pub max_unacknowledged_batches: u32,
}

impl ChunkView {
    pub fn new(center: ChunkPos, radius: i32) -> Self {
        Self {
            center,
            radius,
            tracked: Default::default(),
            sent: Default::default(),
            pending: Vec::new(),
            // Vanilla's starting values: 9 chunks per tick, one unacknowledged batch.
            desired_per_tick: 9.0,
            batch_quota: 0.0,
            unacknowledged_batches: 0,
            max_unacknowledged_batches: 1,
        }
    }

    /// Vanilla's view shape: a square of `radius` with the corners rounded off.
    pub fn contains(center: ChunkPos, radius: i32, pos: ChunkPos) -> bool {
        let dx = ((pos.x - center.x).abs() - 1).max(0) as i64;
        let dz = ((pos.z - center.z).abs() - 1).max(0) as i64;
        dx * dx + dz * dz < (radius as i64) * (radius as i64)
    }

    /// Every chunk in view around `center`.
    pub fn area(center: ChunkPos, radius: i32) -> impl Iterator<Item = ChunkPos> {
        let r = radius + 1;
        (-r..=r).flat_map(move |dz| (-r..=r).map(move |dx| ChunkPos::new(center.x + dx, center.z + dz))).filter(move |p| Self::contains(center, radius, *p))
    }
}

/// Liveness tracking for one connection.
#[derive(Debug)]
pub struct KeepAlive {
    pub last_sent: Instant,
    /// Id of the probe awaiting an answer.
    pub pending: Option<i64>,
    /// Smoothed round-trip time in milliseconds.
    pub latency: i32,
}

/// How far a client's movement packets may take a player, or the vehicle it steers: vanilla's
/// "moved too quickly" (`ServerGamePacketListenerImpl.handleMovePlayer`).
///
/// Vanilla measures from where the player was at the start of the tick and allows ten blocks
/// (squared, 100 for each of up to five packets a tick). After a lag the packets of many
/// ticks come at once, which vanilla sends back when they add up to more; here, as in Paper,
/// time that passed without packets is credit for them.
#[derive(Debug)]
pub struct MoveCheck {
    /// Where the player was when the tick began, or where the server last put them.
    from: (f64, f64, f64),
    /// Where the last packet left the player; elsewhere now, the server moved them.
    last: (f64, f64, f64),
    /// Packets since the tick began.
    packets: u32,
    /// Ticks the client may still send packets for, as of `credited`.
    credit: f64,
    credited: Instant,
}

impl MoveCheck {
    /// Blocks a tick, as in vanilla (with an elytra, the square root of 300).
    pub const LIMIT: f64 = 10.0;
    pub const GLIDING_LIMIT: f64 = 17.320508075688775;
    /// Packets a tick that count without credit.
    const BURST: u32 = 5;
    /// The most ticks to catch up on, as in Paper.
    const MAX_CREDIT: f64 = 20.0;

    pub fn new(now: Instant) -> Self {
        Self { from: (0.0, 0.0, 0.0), last: (0.0, 0.0, 0.0), packets: 0, credit: 1.0, credited: now }
    }

    /// A tick begins.
    pub fn tick(&mut self) {
        self.credit = (self.credit - self.packets as f64).max(0.0);
        self.packets = 0;
        self.from = self.last;
    }

    /// Whether a packet may take the player from `at` to `to`, at `limit` blocks a tick.
    pub fn allows(&mut self, now: Instant, at: (f64, f64, f64), to: (f64, f64, f64), limit: f64) -> bool {
        if at != self.last {
            // Teleported, respawned, off a vehicle, ...: movement starts over from there.
            self.from = at;
            self.last = at;
        }
        let passed = now.saturating_duration_since(self.credited).as_secs_f64() / super::TICK.as_secs_f64();
        self.credit = (self.credit + passed).min(Self::MAX_CREDIT);
        self.credited = now;
        self.packets += 1;
        let burst = (self.packets.min(Self::BURST) as f64).sqrt();
        let ticks = (self.packets as f64).min(self.credit).max(burst);
        let (dx, dy, dz) = (to.0 - self.from.0, to.1 - self.from.1, to.2 - self.from.2);
        let allowed = dx * dx + dy * dy + dz * dz <= (limit * ticks).powi(2);
        if allowed {
            self.last = to;
        }
        allowed
    }
}

/// See [`Player::dig_effects`].
#[derive(Clone, Copy, Debug)]
pub struct DigEffects {
    pub pos: paper_protocol::codec::BlockPos,
    pub face: u8,
    pub ticks: i32,
    pub punched: bool,
}

/// Player state only the plugin API changes (Bukkit's player and entity setters), with
/// vanilla's defaults.
#[derive(Clone, Debug)]
pub struct ApiState {
    /// `abilities.walkSpeed` and `flySpeed` (Bukkit's speeds are twice these).
    pub walk_speed: f32,
    pub fly_speed: f32,
    /// `Player.setSleepingIgnored`: not counted when the night is skipped.
    pub sleeping_ignored: bool,
    /// `Player.setPlayerTime`: the time this player sees, as (time, relative): an offset from
    /// the world's time that moves with it, or a fixed time of day.
    pub time: Option<(i64, bool)>,
    /// `Player.setPlayerWeather`: `Some(true)` rain, `Some(false)` clear for this player.
    pub weather: Option<bool>,
    /// `Player.setCompassTarget`: where this player's compass points (world, block, yaw).
    pub compass_target: Option<(usize, paper_protocol::codec::BlockPos, f32)>,
    pub invulnerable: bool,
    pub glowing: bool,
    pub silent: bool,
    pub no_gravity: bool,
    pub invisible: bool,
    pub custom_name: Option<Component>,
    pub custom_name_visible: bool,
    /// Scoreboard tags (`Tags`).
    pub tags: Vec<String>,
    pub max_air: i32,
    /// `LivingEntity.setMaximumNoDamageTicks` (Paper's `invulnerableDuration`).
    pub max_no_damage_ticks: i32,
    pub freeze_ticks: i32,
    pub arrows_in_body: i32,
    pub stingers_in_body: i32,
    /// `Player.setDeathScreenScore` (`DATA_SCORE_ID`).
    pub score: i32,
    /// `Player.hideEntity`/`hidePlayer`: entities (by UUID) this player does not see.
    pub hidden: HashSet<Uuid>,
    /// `Player.setHealthScale` while health is scaled.
    pub health_scale: Option<f64>,
    /// The server tick the player joined at (`Entity.getTicksLived` counts from it).
    pub joined_tick: u64,
    /// The tab list's header and footer as last set by a plugin.
    pub tab_list: Option<(Component, Component)>,
    /// In water, in lava, eyes under water, as of the last tick (`isInWater`, ...).
    pub fluids: (bool, bool, bool),
}

impl Default for ApiState {
    fn default() -> Self {
        ApiState {
            walk_speed: 0.1,
            fly_speed: 0.05,
            sleeping_ignored: false,
            time: None,
            weather: None,
            compass_target: None,
            invulnerable: false,
            glowing: false,
            silent: false,
            no_gravity: false,
            invisible: false,
            custom_name: None,
            custom_name_visible: false,
            tags: Vec::new(),
            max_air: 300,
            max_no_damage_ticks: 20,
            freeze_ticks: 0,
            arrows_in_body: 0,
            stingers_in_body: 0,
            score: 0,
            hidden: HashSet::new(),
            health_scale: None,
            joined_tick: 0,
            tab_list: None,
            fluids: (false, false, false),
        }
    }
}

pub struct Player {
    pub entity_id: i32,
    pub profile: GameProfile,
    pub conn: PlayerConn,
    pub settings: ClientSettings,
    pub brand: Option<String>,
    /// Index of the world the player is in.
    pub world: usize,
    pub loc: Location,
    pub on_ground: bool,
    /// Position and rotation last broadcast to other players.
    pub tracked_loc: Location,
    pub tracked_on_ground: bool,
    /// The next tracker update must send an absolute position.
    pub force_position_sync: bool,
    pub ticks_since_position_sync: u32,
    /// Entity ids of the players this player currently sees.
    pub visible: HashSet<i32>,
    /// Entity ids of the players who currently see this player.
    pub seen_by: HashSet<i32>,
    pub game_mode: GameMode,
    pub previous_game_mode: Option<GameMode>,
    pub flying: bool,
    pub allow_flight: bool,
    pub sneaking: bool,
    pub sprinting: bool,
    /// Metadata changed and must be broadcast.
    pub metadata_dirty: bool,
    pub equipment_dirty: bool,
    pub inventory: Vec<Slot>,
    /// Selected hotbar slot, 0-8.
    pub held_slot: u8,
    /// Item on the cursor while a window is open.
    pub carried: Slot,
    /// Counter for inventory state ids.
    pub inventory_state: i32,
    pub view: ChunkView,
    /// Id and target of a teleport the client has not confirmed yet.
    pub pending_teleport: Option<(i32, Location)>,
    /// Bounds the client's movement, and that of the vehicle it steers.
    pub movement: MoveCheck,
    pub vehicle_movement: MoveCheck,
    /// A velocity a plugin gave the player, in blocks a tick, and when: it may be faster than
    /// anyone moves by themselves.
    pub pushed: Option<(f64, Instant)>,
    pub next_teleport_id: i32,
    pub keep_alive: KeepAlive,
    /// The client finished loading terrain after joining or respawning.
    pub loaded: bool,
    /// Ticks the server still waits for the client to say it has loaded before taking it as
    /// loaded anyway (`clientLoadedTimeoutTimer`).
    pub load_timeout: i32,
    /// A border a plugin shows this player instead of their world's (CraftPlayer's
    /// `clientWorldBorder`, set by `Player#setWorldBorder`); only the client sees it.
    pub own_border: Option<crate::world::Border>,
    /// The fishing bobber this player has out (`Player.fishing`).
    pub fishing: Option<i32>,
    /// Gliding with an elytra (shared flag 7), and for how many ticks (`fallFlyTicks`).
    pub gliding: bool,
    pub glide_ticks: i32,
    /// Swimming (shared flag 4); see [`Player::is_swimming`].
    pub swimming: bool,
    pub op_level: u8,
    pub display_name: Option<Component>,
    pub list_name: Option<Component>,
    pub health: f32,
    pub food: i32,
    pub saturation: f32,
    pub joined_at: Instant,
    pub last_action: Instant,
    /// The address the client connected to (as it claims).
    pub virtual_host: String,
    /// Where the last `PlayerMoveEvent` left the player (Paper only fires the event once the
    /// player moved a pixel or turned ten degrees from there).
    pub last_move_event: Location,
    /// The player is being removed; events and kicks must not start a second removal.
    pub leaving: bool,
    // --- windows ---
    /// The window open besides the player's own inventory.
    pub open_menu: Option<super::containers::OpenMenu>,
    pub drag: super::menu::Drag,
    pub ender_items: Vec<Slot>,
    pub next_window_id: i32,
    // --- survival ---
    pub exhaustion: f32,
    /// Ticks towards the next regeneration or starvation step.
    pub food_timer: i32,
    pub fall_distance: f64,
    /// Thrown up by a wind charge: the height it burst at the player and the tick. Falling
    /// back hurts only from there down (`ignoreFallDamageFromCurrentImpulse`).
    pub wind_impulse: Option<(f64, u64)>,
    pub fire_ticks: i32,
    /// Breath in ticks (300 when full).
    pub air: i32,
    pub invulnerable_time: i32,
    pub last_hurt: f32,
    pub dead: bool,
    /// Eating or drinking: (hand, ticks left).
    pub using_item: Option<(u8, i32)>,
    /// The item picked in a bundle (see `server::bundles`).
    pub bundle_selection: Option<super::bundles::Selection>,
    /// Tick of the last attack swing (for the attack cooldown).
    pub last_swing: u64,
    pub xp_level: i32,
    pub xp_progress: f32,
    pub xp_total: i32,
    /// Where the player respawns, if not at the world spawn: (world, block position).
    pub respawn: Option<(usize, paper_protocol::codec::BlockPos)>,
    /// The respawn point holds without a bed there (`setRespawnLocation(location, true)`).
    pub respawn_forced: bool,
    /// Which way the player faces there (a forced point's location's yaw and pitch).
    pub respawn_yaw: f32,
    pub respawn_pitch: f32,
    /// Where the player last died (world, block), for the recovery compass.
    pub last_death: Option<(usize, paper_protocol::codec::BlockPos)>,
    /// Who hurt this player last and when (tick), for death messages.
    pub last_attacker: Option<(i32, u64)>,
    /// The last damage taken, for death messages.
    pub last_damage: Option<super::survival::Damage>,
    /// Fall distance of the last landing.
    pub last_fall: f64,
    /// Whether a movement packet moved the player since the last tick.
    pub moved_this_tick: bool,
    /// Health, food and "saturation is zero" as last sent.
    pub sent_health: Option<(f32, i32, bool)>,
    /// Ticks until the next experience orb can be picked up.
    pub xp_pickup_delay: i32,
    /// Ticks spent in a Nether portal.
    pub portal_time: i32,
    /// After arriving through a portal: ticks out of portals until one works again.
    pub portal_cooldown: i32,
    /// A portal trip waiting for the destination to load.
    pub travel: Option<super::portals::Travel>,
    /// Has seen the end credits (vanilla's `seenCredits`).
    pub seen_credits: bool,
    /// Left the End and waits for the client to ask to respawn.
    pub won_game: bool,
    /// Status effects.
    pub effects: Vec<super::effects::ActiveEffect>,
    /// Extra hearts from the absorption effect.
    pub absorption: f32,
    /// The block being broken and the tick it was started.
    pub digging: Option<(paper_protocol::codec::BlockPos, u64)>,
    /// The block whose breaking particles the client is shown (26.3 clients leave them to
    /// the server), the face being hit, the ticks so far, and whether the client punched
    /// it this tick.
    pub dig_effects: Option<DigEffects>,
    /// The sign (world, block, front side) the player was given to write on.
    pub editing_sign: Option<(usize, paper_protocol::codec::BlockPos, bool)>,
    /// A block reported broken early, broken when its time is up.
    pub delayed_break: Option<(paper_protocol::codec::BlockPos, u64)>,
    /// Crack stage last shown to others (-1 none).
    pub crack_stage: i32,
    /// Parrots sitting on the shoulders.
    pub shoulders: super::parrots::Shoulders,
    /// The head of the bed the player sleeps in.
    pub sleeping: Option<paper_protocol::codec::BlockPos>,
    /// The entity the player rides (in the player's world).
    pub vehicle: Option<i32>,
    /// Item cooldown groups (`minecraft:ender_pearl`) and the tick they end.
    pub cooldowns: std::collections::HashMap<String, u64>,
    /// Plugins' persistent data (Bukkit's `BukkitValues`).
    pub pdc: Option<paper_nbt::Compound>,
    /// Statistics (`stats/<uuid>.json`).
    pub stats: super::stats::Stats,
    /// The mob the player last hit, and when (wolves join in).
    pub last_hurt_mob: Option<(i32, u64)>,
    pub sleep_ticks: i32,
    /// Seed of the enchanting table offers (`XpSeed`); changes with every enchantment.
    pub enchantment_seed: i32,
    /// Max health, speed, armour, reach, ... with the modifiers of equipment and effects.
    pub attributes: crate::world::attributes::Attributes,
    /// The client's last answer to a resource pack offer (0 loaded ... 7 discarded).
    pub resource_pack_status: Option<i32>,
    /// How far the player has walked (`moveDist`) and where the next step falls: each step is
    /// a vibration.
    pub move_dist: f32,
    pub next_step: f32,
    /// How close the player is to calling the warden (`warden_spawn_tracker`).
    pub warden: super::sculk::WardenTracker,
    /// What only plugins change (see [`ApiState`]).
    pub api: ApiState,
}

impl Player {
    pub fn name(&self) -> &str {
        &self.profile.name
    }

    pub fn uuid(&self) -> Uuid {
        self.profile.uuid
    }

    /// The name as shown in chat: the display name if set, the profile name otherwise.
    pub fn chat_name(&self) -> Component {
        self.display_name.clone().unwrap_or_else(|| Component::text(self.profile.name.clone()))
    }

    /// Effective view distance: the server's, capped by what the client asked for.
    pub fn view_distance(&self, server: i32) -> i32 {
        let client = self.settings.view_distance as i32;
        if client < 2 {
            server
        } else {
            server.min(client)
        }
    }

    /// The flags byte of the abilities packet for the current game mode and state.
    pub fn ability_flags(&self) -> i8 {
        let mut flags = 0;
        if matches!(self.game_mode, GameMode::Creative | GameMode::Spectator) {
            flags |= abilities::INVULNERABLE;
        }
        if self.flying {
            flags |= abilities::FLYING;
        }
        if self.allow_flight {
            flags |= abilities::ALLOW_FLYING;
        }
        if self.game_mode == GameMode::Creative {
            flags |= abilities::INSTANT_BREAK;
        }
        flags
    }

    /// The abilities packet: flags, and the flying and walking speeds.
    pub fn abilities_packet(&self) -> paper_protocol::packets::play::PlayerAbilities {
        paper_protocol::packets::play::PlayerAbilities { flags: self.ability_flags(), flying_speed: self.api.fly_speed, fov_modifier: self.api.walk_speed }
    }

    /// Applies the flight rules of the current game mode.
    pub fn apply_game_mode_abilities(&mut self) {
        match self.game_mode {
            GameMode::Creative => self.allow_flight = true,
            GameMode::Spectator => {
                self.allow_flight = true;
                self.flying = true;
            }
            GameMode::Survival | GameMode::Adventure => {
                self.allow_flight = false;
                self.flying = false;
            }
        }
    }

    /// Whether the client's movement is bounded at all (`shouldCheckPlayerMovement`).
    pub fn move_checked(&self, rules: &crate::world::rules::GameRules) -> bool {
        rules.bool("player_movement_check") && (!self.gliding || rules.bool("elytra_movement_check"))
    }

    /// The most blocks a tick the client may move the player: vanilla's limit, or more for
    /// speeds effects, attributes or plugins gave that go beyond it.
    pub fn move_limit(&self, now: Instant) -> f64 {
        /// How long a push may carry a player.
        const PUSH: std::time::Duration = std::time::Duration::from_secs(5);
        let limit = if self.gliding { MoveCheck::GLIDING_LIMIT } else { MoveCheck::LIMIT };
        // Walking covers about 2.2 times the speed a tick and flying about 11 times (22 when
        // sprinting), of which there is a multiple left for jumps, ice and the like.
        let walking = self.attributes.value("movement_speed") * 10.0;
        let flying = if self.allow_flight { self.api.fly_speed as f64 * 40.0 } else { 0.0 };
        let pushed = self.pushed.filter(|(speed, at)| speed.is_finite() && now.saturating_duration_since(*at) < PUSH).map_or(0.0, |(speed, _)| speed);
        limit.max(walking).max(flying) + pushed
    }

    /// The item in the main hand.
    pub fn held_item(&self) -> &Slot {
        &self.inventory[HOTBAR_START + self.held_slot as usize]
    }

    /// The `max_health` attribute.
    pub fn max_health(&self) -> f32 {
        self.attributes.value("max_health") as f32
    }

    /// `Player.isSwimming`: flying players and spectators do not, whatever the flag says.
    pub fn is_swimming(&self) -> bool {
        self.swimming && !self.flying && self.game_mode != GameMode::Spectator
    }

    /// How tall the player is in their pose: lying flat to swim or glide, sneaking, standing.
    pub fn height(&self) -> f64 {
        if self.is_swimming() || self.gliding {
            0.6
        } else if self.sneaking {
            1.5
        } else {
            1.8
        }
    }

    pub fn eye_height(&self) -> f64 {
        if self.is_swimming() || self.gliding {
            0.4
        } else if self.sneaking {
            1.27
        } else {
            1.62
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_shape_matches_vanilla() {
        let c = ChunkPos::new(0, 0);
        // Radius 2: a 5x5 square plus one more ring with the far corners cut.
        assert!(ChunkView::contains(c, 2, ChunkPos::new(2, 2)));
        assert!(ChunkView::contains(c, 2, ChunkPos::new(2, -2)));
        assert!(!ChunkView::contains(c, 2, ChunkPos::new(3, 0)));
        assert!(!ChunkView::contains(c, 2, ChunkPos::new(3, 3)));
        assert!(ChunkView::contains(c, 3, ChunkPos::new(3, 3)));
        assert!(!ChunkView::contains(c, 3, ChunkPos::new(4, 4)));
        let count = ChunkView::area(c, 10).count();
        // Vanilla loads a rounded square of roughly (2r+1)^2 chunks.
        assert!(count > 380 && count <= 441, "{count}");
        assert!(ChunkView::area(ChunkPos::new(5, -7), 4).all(|p| ChunkView::contains(ChunkPos::new(5, -7), 4, p)));
    }

    #[test]
    fn movement_limits() {
        use std::time::Duration;
        let start = Instant::now();
        let at = |ticks: u64| start + Duration::from_millis(50 * ticks);
        let x = |x: f64| (x, 64.0, 0.0);
        let fresh = || {
            let mut m = MoveCheck::new(start);
            assert!(m.allows(start, x(0.0), x(0.0), MoveCheck::LIMIT));
            m.tick();
            m
        };
        // One packet: ten blocks.
        assert!(fresh().allows(at(1), x(0.0), x(9.9), MoveCheck::LIMIT));
        assert!(!fresh().allows(at(1), x(0.0), x(10.1), MoveCheck::LIMIT));
        assert!(fresh().allows(at(1), x(0.0), x(17.0), MoveCheck::GLIDING_LIMIT));
        // Waiting does not make one packet go further.
        assert!(!fresh().allows(at(100), x(0.0), x(10.1), MoveCheck::LIMIT));

        // Many packets in one tick do not add up beyond vanilla's five.
        let mut m = fresh();
        let mut reached = 0.0;
        for _ in 0..100 {
            if m.allows(at(1), x(reached), x(reached + 5.0), MoveCheck::LIMIT) {
                reached += 5.0;
            }
        }
        assert_eq!(reached, 20.0, "less than the square root of 500");

        // After a lag of a second a glider's packets come at once, in one tick or in several
        // the server is behind with.
        for ticks_between in [false, true] {
            let mut m = fresh();
            for i in 0..20 {
                if ticks_between {
                    m.tick();
                }
                assert!(m.allows(at(20), x(i as f64 * 3.5), x((i + 1) as f64 * 3.5), MoveCheck::GLIDING_LIMIT), "packet {i}");
            }
        }

        // The server moved the player: it goes on from there.
        let mut m = fresh();
        assert!(m.allows(at(1), x(0.0), x(1.0), MoveCheck::LIMIT));
        assert!(m.allows(at(1), x(500.0), x(501.0), MoveCheck::LIMIT));
        assert!(!m.allows(at(1), x(501.0), x(1.0), MoveCheck::LIMIT));
    }

    #[test]
    fn location_chunks() {
        let loc = Location { x: -0.5, y: 64.0, z: 31.9, yaw: 0.0, pitch: 0.0 };
        assert_eq!(loc.chunk(), ChunkPos::new(-1, 1));
    }
}
