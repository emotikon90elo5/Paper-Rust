package io.papermc.paperrs.test.bukkit;

import io.papermc.paper.event.player.PlayerFlowerPotManipulateEvent;
import org.bukkit.Bukkit;
import org.bukkit.Instrument;
import org.bukkit.Material;
import org.bukkit.Note;
import org.bukkit.block.BlockFace;
import org.bukkit.event.EventHandler;
import org.bukkit.event.Listener;
import org.bukkit.event.block.BellRingEvent;
import org.bukkit.event.block.CauldronLevelChangeEvent;
import org.bukkit.event.block.NotePlayEvent;

/** What plugins hear and decide about note blocks, bells, cauldrons and flower pots. */
final class UsableEvents implements Listener {
    @EventHandler
    void onNote(final NotePlayEvent event) {
        // A note block on emerald plays a banjo's D instead of its own note.
        if (event.getBlock().getRelative(BlockFace.DOWN).getType() == Material.EMERALD_BLOCK) {
            Bukkit.broadcastMessage("usable: note " + event.getInstrument() + " " + event.getNote().getId());
            event.setInstrument(Instrument.BANJO);
            event.setNote(new Note(8));
        }
    }

    @EventHandler
    void onBell(final BellRingEvent event) {
        Bukkit.broadcastMessage("usable: bell " + event.getDirection() + " " + (event.getEntity() == null ? "none" : event.getEntity().getName()));
        if (event.getDirection() == BlockFace.SOUTH) {
            event.setCancelled(true);
        }
    }

    @EventHandler
    void onCauldron(final CauldronLevelChangeEvent event) {
        Bukkit.broadcastMessage("usable: cauldron " + event.getReason() + " " + event.getOldLevel() + " " + event.getNewLevel());
        if (event.getReason() == CauldronLevelChangeEvent.ChangeReason.BOTTLE_FILL) {
            event.setCancelled(true);
        }
    }

    @EventHandler
    void onPot(final PlayerFlowerPotManipulateEvent event) {
        Bukkit.broadcastMessage("usable: pot " + event.getItem().getType() + " " + event.isPlacing());
        if (event.getItem().getType() == Material.DANDELION) {
            event.setCancelled(true);
        }
    }
}
