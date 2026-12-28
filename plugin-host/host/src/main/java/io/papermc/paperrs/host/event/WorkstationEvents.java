package io.papermc.paperrs.host.event;

import io.papermc.paperrs.host.bridge.Values;
import io.papermc.paperrs.host.entity.HostPlayer;
import io.papermc.paperrs.host.inventory.Workstations;
import io.papermc.paperrs.host.item.HostItemStack;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import org.bukkit.block.Block;
import org.bukkit.craftbukkit.CraftServer;
import org.bukkit.enchantments.Enchantment;
import org.bukkit.enchantments.EnchantmentOffer;
import org.bukkit.event.enchantment.EnchantItemEvent;
import org.bukkit.event.enchantment.PrepareItemEnchantEvent;
import org.bukkit.event.inventory.PrepareAnvilEvent;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.view.AnvilView;
import org.bukkit.inventory.view.EnchantmentView;

/** The anvil's and the enchanting table's events. */
final class WorkstationEvents {
    private final CraftServer server;

    WorkstationEvents(final CraftServer server) {
        this.server = server;
    }

    private Block block(final Object value) {
        final Map<String, Object> at = Values.map(value);
        return this.server.getWorld(Values.str(at, "world", "world")).getBlockAt(Values.i32(at, "x", 0), Values.i32(at, "y", 0), Values.i32(at, "z", 0));
    }

    Object prepareAnvil(final HostPlayer player, final Map<String, Object> args) {
        if (!(player.getOpenInventory() instanceof AnvilView view)) {
            return Values.of("result", args.get("result"));
        }
        final PrepareAnvilEvent event = new PrepareAnvilEvent(view, HostItemStack.fromValue(args.get("result")));
        event.callEvent();
        return Values.of("result", HostItemStack.toValue(event.getResult()));
    }

    Object prepareEnchant(final HostPlayer player, final Map<String, Object> args) {
        if (!(player.getOpenInventory() instanceof EnchantmentView view)) {
            return Values.of();
        }
        final EnchantmentOffer[] offers = Workstations.offers(this.server, args.get("offers"));
        final PrepareItemEnchantEvent event = new PrepareItemEnchantEvent(player, view, this.block(args.get("block")),
            HostItemStack.fromValue(args.get("item")), offers, Values.i32(args, "bonus", 0));
        event.setCancelled(Values.bool(args, "cancelled", false));
        event.callEvent();
        return Values.of("cancelled", event.isCancelled(), "offers", Workstations.offersValue(event.getOffers()));
    }

    Object enchant(final HostPlayer player, final Map<String, Object> args) {
        final Map<Enchantment, Integer> enchantments = new LinkedHashMap<>();
        for (final Object entry : Values.list(args.get("enchantments"))) {
            final List<Object> pair = Values.list(entry);
            enchantments.put(Workstations.enchantment(this.server, ((Number) pair.get(0)).intValue()), ((Number) pair.get(1)).intValue());
        }
        final ItemStack item = HostItemStack.fromValue(args.get("item"));
        final EnchantItemEvent event = new EnchantItemEvent(player, player.getOpenInventory(), this.block(args.get("block")), item,
            Values.i32(args, "cost", 0), enchantments, Workstations.enchantment(this.server, Values.i32(args, "hint", -1)),
            Values.i32(args, "hint_level", 0), Values.i32(args, "button", 0));
        event.callEvent();
        final List<Object> chosen = new ArrayList<>();
        event.getEnchantsToAdd().forEach((enchantment, level) -> chosen.add(List.of(Workstations.enchantmentId(enchantment), level)));
        return Values.of("cancelled", event.isCancelled(), "cost", event.getExpLevelCost(), "enchantments", chosen, "item", HostItemStack.toValue(event.getItem()));
    }
}
