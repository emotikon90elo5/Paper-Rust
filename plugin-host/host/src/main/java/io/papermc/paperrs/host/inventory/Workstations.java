package io.papermc.paperrs.host.inventory;

import io.papermc.paperrs.host.bridge.Values;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import org.bukkit.Registry;
import org.bukkit.craftbukkit.CraftServer;
import org.bukkit.enchantments.Enchantment;
import org.bukkit.enchantments.EnchantmentOffer;
import org.bukkit.entity.HumanEntity;
import org.jetbrains.annotations.Nullable;

/** What the server keeps about a player's open anvil or enchanting table. */
public final class Workstations {
    private Workstations() {
    }

    private static Map<String, Object> call(final CraftServer server, final String method, final Object uuid, final Object... entries) {
        final Map<String, Object> args = Values.of(entries);
        args.put("uuid", uuid.toString());
        final Object answer = server.call(method, args);
        if (method.endsWith(".get")) {
            if (answer == null) {
                throw new IllegalStateException("The window is no longer open");
            }
            return Values.map(answer);
        }
        return Map.of();
    }

    static Map<String, Object> anvil(final CraftServer server, final Object uuid) {
        return call(server, "anvil.get", uuid);
    }

    static void setAnvil(final CraftServer server, final Object uuid, final String key, final Object value) {
        call(server, "anvil.set", uuid, key, value);
    }

    static Map<String, Object> enchanting(final CraftServer server, final Object uuid) {
        return call(server, "enchanting.get", uuid);
    }

    static void setEnchanting(final CraftServer server, final Object uuid, final String key, final Object value) {
        call(server, "enchanting.set", uuid, key, value);
    }

    public static @Nullable Enchantment enchantment(final CraftServer server, final int id) {
        final List<String> ids = io.papermc.paperrs.host.data.HostData.get().registry("minecraft:enchantment");
        return id < 0 || id >= ids.size() ? null : Registry.ENCHANTMENT.get(org.bukkit.NamespacedKey.fromString(ids.get(id)));
    }

    public static int enchantmentId(final Enchantment enchantment) {
        final int id = io.papermc.paperrs.host.data.HostData.get().registry("minecraft:enchantment").indexOf(enchantment.getKey().toString());
        if (id < 0) {
            throw new IllegalArgumentException("unknown enchantment " + enchantment.getKey());
        }
        return id;
    }

    /** The server's offers; a slot without one is null, as on Paper. */
    public static EnchantmentOffer[] offers(final CraftServer server, final Object value) {
        final List<Object> list = Values.list(value);
        final EnchantmentOffer[] out = new EnchantmentOffer[3];
        for (int i = 0; i < out.length && i < list.size(); i++) {
            final Map<String, Object> offer = Values.map(list.get(i));
            final Enchantment enchantment = enchantment(server, Values.i32(offer, "enchantment", -1));
            if (Values.i32(offer, "cost", 0) > 0 && enchantment != null) {
                out[i] = new EnchantmentOffer(enchantment, Values.i32(offer, "level", 1), Values.i32(offer, "cost", 1));
            }
        }
        return out;
    }

    public static List<Object> offersValue(final EnchantmentOffer[] offers) {
        if (offers == null || offers.length != 3) {
            throw new IllegalArgumentException("There must be 3 offers given");
        }
        final List<Object> out = new ArrayList<>();
        for (final EnchantmentOffer offer : offers) {
            out.add(offer == null ? Values.of("cost", 0, "enchantment", -1, "level", -1)
                : Values.of("cost", offer.getCost(), "enchantment", enchantmentId(offer.getEnchantment()), "level", offer.getEnchantmentLevel()));
        }
        return out;
    }

    static @Nullable HumanEntity viewer(final List<HumanEntity> viewers) {
        return viewers.isEmpty() ? null : viewers.getFirst();
    }
}
