package io.papermc.paperrs.host.registry;

import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import io.papermc.paper.registry.TypedKey;
import io.papermc.paper.registry.data.EnchantmentRegistryEntry;
import io.papermc.paper.registry.set.RegistryKeySet;
import io.papermc.paper.registry.tag.Tag;
import java.util.ArrayList;
import java.util.List;
import net.kyori.adventure.text.Component;
import net.kyori.adventure.text.serializer.gson.GsonComponentSerializer;
import org.bukkit.enchantments.Enchantment;
import org.bukkit.inventory.EquipmentSlotGroup;
import org.bukkit.inventory.ItemType;
import org.jetbrains.annotations.Nullable;

/** A plugin's enchantment being made. Its effects are what the plugin does in events. */
final class EnchantmentBuilder implements EnchantmentRegistryEntry.Builder {
    private @Nullable Component description;
    private @Nullable RegistryKeySet<ItemType> supportedItems;
    private @Nullable RegistryKeySet<ItemType> primaryItems;
    private @Nullable RegistryKeySet<Enchantment> exclusiveWith;
    private @Nullable Integer weight;
    private @Nullable Integer maxLevel;
    private @Nullable Integer anvilCost;
    private EnchantmentRegistryEntry.@Nullable EnchantmentCost minimumCost;
    private EnchantmentRegistryEntry.@Nullable EnchantmentCost maximumCost;
    private @Nullable List<EquipmentSlotGroup> activeSlots;

    private static <T> T required(final @Nullable T value, final String what) {
        if (value == null) {
            throw new IllegalStateException("the enchantment's " + what + " is not set");
        }
        return value;
    }

    private static int range(final int value, final int min, final int max, final String what) {
        if (value < min || value > max) {
            throw new IllegalArgumentException(what + " must be between " + min + " and " + max + ", not " + value);
        }
        return value;
    }

    @Override
    public Component description() {
        return required(this.description, "description");
    }

    @Override
    public RegistryKeySet<ItemType> supportedItems() {
        return required(this.supportedItems, "supportedItems");
    }

    @Override
    public @Nullable RegistryKeySet<ItemType> primaryItems() {
        return this.primaryItems;
    }

    @Override
    public int weight() {
        return required(this.weight, "weight");
    }

    @Override
    public int maxLevel() {
        return required(this.maxLevel, "maxLevel");
    }

    @Override
    public EnchantmentRegistryEntry.EnchantmentCost minimumCost() {
        return required(this.minimumCost, "minimumCost");
    }

    @Override
    public EnchantmentRegistryEntry.EnchantmentCost maximumCost() {
        return required(this.maximumCost, "maximumCost");
    }

    @Override
    public int anvilCost() {
        return required(this.anvilCost, "anvilCost");
    }

    @Override
    public List<EquipmentSlotGroup> activeSlots() {
        return required(this.activeSlots, "activeSlots");
    }

    @Override
    public RegistryKeySet<Enchantment> exclusiveWith() {
        return this.exclusiveWith != null ? this.exclusiveWith
            : io.papermc.paper.registry.set.RegistrySet.keySet(io.papermc.paper.registry.RegistryKey.ENCHANTMENT, List.<TypedKey<Enchantment>>of());
    }

    @Override
    public EnchantmentBuilder description(final Component value) {
        this.description = value;
        return this;
    }

    @Override
    public EnchantmentBuilder supportedItems(final RegistryKeySet<ItemType> value) {
        this.supportedItems = value;
        return this;
    }

    @Override
    public EnchantmentBuilder primaryItems(final @Nullable RegistryKeySet<ItemType> value) {
        this.primaryItems = value;
        return this;
    }

    @Override
    public EnchantmentBuilder weight(final int value) {
        this.weight = range(value, 1, 1024, "weight");
        return this;
    }

    @Override
    public EnchantmentBuilder maxLevel(final int value) {
        this.maxLevel = range(value, 1, 255, "maxLevel");
        return this;
    }

    @Override
    public EnchantmentBuilder minimumCost(final EnchantmentRegistryEntry.EnchantmentCost value) {
        this.minimumCost = value;
        return this;
    }

    @Override
    public EnchantmentBuilder maximumCost(final EnchantmentRegistryEntry.EnchantmentCost value) {
        this.maximumCost = value;
        return this;
    }

    @Override
    public EnchantmentBuilder anvilCost(final int value) {
        this.anvilCost = range(value, 0, Integer.MAX_VALUE, "anvilCost");
        return this;
    }

    @Override
    public EnchantmentBuilder activeSlots(final Iterable<EquipmentSlotGroup> value) {
        final List<EquipmentSlotGroup> slots = new ArrayList<>();
        value.forEach(slots::add);
        this.activeSlots = List.copyOf(slots);
        return this;
    }

    @Override
    public EnchantmentBuilder exclusiveWith(final RegistryKeySet<Enchantment> value) {
        this.exclusiveWith = value;
        return this;
    }

    private static com.google.gson.JsonElement set(final RegistryKeySet<?> set) {
        if (set instanceof Tag<?> tag) {
            return new com.google.gson.JsonPrimitive("#" + tag.tagKey().key().asString());
        }
        final JsonArray out = new JsonArray();
        for (final Object key : set.values()) {
            out.add(((TypedKey<?>) key).key().asString());
        }
        return out;
    }

    private static JsonObject cost(final EnchantmentRegistryEntry.EnchantmentCost cost) {
        final JsonObject out = new JsonObject();
        out.addProperty("base", cost.baseCost());
        out.addProperty("per_level_above_first", cost.additionalPerLevelCost());
        return out;
    }

    /** The enchantment in the form of an enchantment data file. */
    JsonObject toData() {
        final JsonObject out = new JsonObject();
        out.add("description", GsonComponentSerializer.gson().serializeToTree(this.description()));
        out.add("supported_items", set(this.supportedItems()));
        if (this.primaryItems != null) {
            out.add("primary_items", set(this.primaryItems));
        }
        out.addProperty("weight", this.weight());
        out.addProperty("max_level", this.maxLevel());
        out.add("min_cost", cost(this.minimumCost()));
        out.add("max_cost", cost(this.maximumCost()));
        out.addProperty("anvil_cost", this.anvilCost());
        final JsonArray slots = new JsonArray();
        this.activeSlots().forEach(slot -> slots.add(slot.toString()));
        out.add("slots", slots);
        if (this.exclusiveWith != null) {
            out.add("exclusive_set", set(this.exclusiveWith));
        }
        return out;
    }
}
