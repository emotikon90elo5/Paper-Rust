//! Swimming (vanilla's shared flag 4): a player who sprints under water lies flat, 0.6 blocks
//! high, until they stop sprinting or leave the water. Plugins hear of each start and stop
//! (`EntityToggleSwimEvent`).

use super::survival::{fluid_of, Fluid};
use super::Server;
use crate::plugins::events;

impl Server {
    /// `Player.updateSwimming`, once a tick with where the player is now: starting takes water
    /// over the eyes and at the feet, going on only water. A change plugins cancel is asked
    /// again the next tick, as on Paper.
    pub(super) fn update_swimming(&mut self, id: i32, in_water: bool, eye_in_water: bool) {
        let Some(p) = self.players.get(&id) else { return };
        let can = !p.flying && p.sprinting && in_water && p.vehicle.is_none();
        let swims = can && (p.swimming || {
            let feet = self.worlds[p.world].block_at(p.loc.x.floor() as i32, p.loc.y.floor() as i32, p.loc.z.floor() as i32);
            eye_in_water && feet.and_then(fluid_of).is_some_and(|(f, _)| f == Fluid::Water)
        });
        if swims == p.swimming || !events::on_player_toggle(self, id, "EntityToggleSwimEvent", "event.toggle_swim", paper_bridge::bmap! { "swimming" => swims }) {
            return;
        }
        if let Some(p) = self.players.get_mut(&id) {
            p.swimming = swims;
            p.metadata_dirty = true;
        }
    }
}
