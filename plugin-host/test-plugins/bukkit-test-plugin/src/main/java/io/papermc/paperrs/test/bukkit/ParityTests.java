package io.papermc.paperrs.test.bukkit;

import java.util.List;
import java.util.UUID;
import net.kyori.adventure.text.Component;
import org.bukkit.Bukkit;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.World;
import org.bukkit.command.Command;
import org.bukkit.command.CommandExecutor;
import org.bukkit.command.CommandSender;
import org.bukkit.entity.ArmorStand;
import org.bukkit.entity.Entity;
import org.bukkit.entity.Item;
import org.bukkit.entity.Player;
import org.bukkit.event.EventHandler;
import org.bukkit.event.EventPriority;
import org.bukkit.event.HandlerList;
import org.bukkit.event.Listener;
import org.bukkit.event.block.BlockBreakEvent;
import org.bukkit.event.block.BlockDropItemEvent;
import org.bukkit.event.block.BlockExplodeEvent;
import org.bukkit.event.entity.PlayerDeathEvent;
import org.bukkit.event.player.PlayerMoveEvent;
import org.bukkit.event.player.PlayerTeleportEvent;
import org.bukkit.inventory.ItemStack;
import org.bukkit.persistence.PersistentDataType;
import org.bukkit.plugin.java.JavaPlugin;

/**
 * {@code /parity <area>}: outcomes of events and other behaviour plugins know from Paper. The
 * listeners are only registered by {@code /parity listen}, so that other tests see a server
 * without them.
 */
final class ParityTests implements CommandExecutor, Listener {
    private final JavaPlugin plugin;
    private final NamespacedKey first;
    private final NamespacedKey second;
    private boolean moveToNether;
    private UUID tagged;
    private Entity taggedBefore;
    private Player watched;
    private int runs;
    private boolean retired;

    ParityTests(final JavaPlugin plugin) {
        this.plugin = plugin;
        this.first = new NamespacedKey(plugin, "first");
        this.second = new NamespacedKey(plugin, "second");
    }

    @Override
    public boolean onCommand(final CommandSender sender, final Command command, final String label, final String[] args) {
        switch (args.length == 0 ? "" : args[0]) {
            case "listen" -> {
                HandlerList.unregisterAll((Listener) this);
                Bukkit.getPluginManager().registerEvents(this, this.plugin);
                sender.sendMessage("listen: ok");
            }
            case "commands" -> ((Player) sender).updateCommands();
            case "nether" -> {
                this.moveToNether = true;
                sender.sendMessage("nether: ok");
            }
            // A mob far from everyone, with data; its chunk is unloaded afterwards.
            case "tag" -> {
                final World world = Bukkit.getWorlds().getFirst();
                world.getChunkAt(100, 100);
                final ArmorStand stand = world.spawn(new Location(world, 1608.5, -60, 1608.5), ArmorStand.class);
                stand.setPersistent(true);
                stand.getPersistentDataContainer().set(this.first, PersistentDataType.INTEGER, 1);
                this.tagged = stand.getUniqueId();
                this.taggedBefore = stand;
                sender.sendMessage("tag: ok");
            }
            // The same mob, loaded again: reads the data and adds to it.
            case "tagged" -> {
                final World world = Bukkit.getWorlds().getFirst();
                world.getChunkAt(100, 100);
                final Entity stand = world.getEntity(this.tagged);
                if (stand == null) {
                    sender.sendMessage("tagged: gone");
                    return true;
                }
                // Data written through the object from before no longer counts.
                this.taggedBefore.getPersistentDataContainer().set(this.first, PersistentDataType.INTEGER, 99);
                final var data = stand.getPersistentDataContainer();
                sender.sendMessage("tagged: " + data.get(this.first, PersistentDataType.INTEGER) + " " + data.get(this.second, PersistentDataType.INTEGER) + " same=" + (stand == this.taggedBefore));
                data.set(this.second, PersistentDataType.INTEGER, 2);
                this.taggedBefore = stand;
            }
            case "watch" -> {
                this.watched = (Player) sender;
                this.watched.addAttachment(this.plugin, "parity.node", true);
                this.watched.getScheduler().runAtFixedRate(this.plugin, task -> this.runs++, () -> this.retired = true, 1, 1);
                sender.sendMessage("watch: " + this.watchedState());
            }
            case "watched" -> {
                sender.sendMessage("watched: " + this.watchedState());
                this.runs = 0;
            }
            case "epoch" -> sender.sendMessage("epoch: " + this.epoch((Player) sender));
            // Hangs the main thread, as a deadlocked plugin does.
            case "hang" -> {
                this.plugin.getLogger().info("hanging");
                while (true) {
                    java.util.concurrent.locks.LockSupport.park();
                }
            }
            default -> {
                return false;
            }
        }
        return true;
    }

    private String watchedState() {
        return "node=" + this.watched.hasPermission("parity.node")
            + " subscribed=" + Bukkit.getPluginManager().getDefaultPermSubscriptions(this.watched.isOp()).contains(this.watched)
            + " runs=" + (this.runs > 0) + " retired=" + this.retired;
    }

    /** Whether what the host caches survives a message, and a change to the player does not. */
    private String epoch(final Player player) {
        try {
            final java.lang.reflect.Method epoch = Bukkit.getServer().getClass().getMethod("epoch");
            final long before = (long) epoch.invoke(Bukkit.getServer());
            player.sendMessage("a message");
            player.playSound(player.getLocation(), org.bukkit.Sound.BLOCK_NOTE_BLOCK_BELL, 1, 1);
            final long afterMessage = (long) epoch.invoke(Bukkit.getServer());
            player.setHealth(player.getHealth());
            final long afterChange = (long) epoch.invoke(Bukkit.getServer());
            return "message=" + (afterMessage != before) + " change=" + (afterChange != afterMessage);
        } catch (final ReflectiveOperationException e) {
            return e.toString();
        }
    }

    // --- events ---------------------------------------------------------------------------------

    @EventHandler
    public void onBreak(final BlockBreakEvent event) {
        event.getPlayer().sendMessage("break " + event.getBlock().getType() + " exp=" + event.getExpToDrop() + " drops=" + event.isDropItems());
        switch (event.getBlock().getType()) {
            case STONE, BARREL -> event.setDropItems(false);
            case SPAWNER -> event.setExpToDrop(1000);
            default -> {
            }
        }
    }

    @EventHandler
    public void onDrops(final BlockDropItemEvent event) {
        final List<String> items = event.getItems().stream().map(item -> item.getItemStack().getType() + "x" + item.getItemStack().getAmount()).sorted().toList();
        final String name = event.getBlockState() instanceof final org.bukkit.block.Container container ? " named " + container.getCustomName() : "";
        event.getPlayer().sendMessage("drops of " + event.getBlockState().getType() + name + ", now " + event.getBlock().getType() + ": " + String.join(" ", items));
        switch (event.getBlockState().getType()) {
            case GOLD_BLOCK -> event.setCancelled(true);
            case CHEST -> {
                event.getItems().removeIf(item -> item.getItemStack().getType() == Material.DIRT);
                for (final Item item : event.getItems()) {
                    if (item.getItemStack().getType() == Material.DIAMOND) {
                        item.setItemStack(new ItemStack(Material.EMERALD, 7));
                    }
                }
            }
            default -> {
            }
        }
    }

    @EventHandler
    public void onExplode(final BlockExplodeEvent event) {
        Bukkit.broadcast(Component.text("yield " + event.getYield()));
        if (event.getYield() < 1) {
            event.setYield(0);
        }
    }

    /** After the listener of {@link ApiTests}, which keeps the whole inventory. */
    @EventHandler(priority = EventPriority.HIGH)
    public void onDeath(final PlayerDeathEvent event) {
        event.setKeepInventory(false);
        for (final ItemStack item : event.getPlayer().getInventory().getContents()) {
            if (item != null && item.getType() == Material.DIAMOND_SWORD) {
                event.getItemsToKeep().add(item);
            }
        }
        event.getItemsToKeep().add(new ItemStack(Material.EMERALD, 3));
        event.setNewLevel(7);
        event.setNewExp(5);
        event.setNewTotalExp(100);
    }

    @EventHandler
    public void onMove(final PlayerMoveEvent event) {
        if (this.moveToNether) {
            this.moveToNether = false;
            event.setTo(new Location(Bukkit.getWorld("world_nether"), 20.5, 100, 20.5));
        }
    }

    @EventHandler
    public void onTeleport(final PlayerTeleportEvent event) {
        event.getPlayer().sendMessage("teleport " + event.getCause() + " to " + event.getTo().getWorld().getName());
    }
}
