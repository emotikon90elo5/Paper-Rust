package io.papermc.paperrs.host.item;

import io.papermc.paper.datacomponent.item.SwingAnimation;
import io.papermc.paper.potion.SuspiciousEffectEntry;
import io.papermc.paper.registry.RegistryAccess;
import io.papermc.paper.registry.RegistryKey;
import io.papermc.paper.registry.TypedKey;
import io.papermc.paper.registry.set.RegistryKeySet;
import io.papermc.paper.registry.set.RegistrySet;
import io.papermc.paper.registry.tag.Tag;
import io.papermc.paper.registry.tag.TagKey;
import io.papermc.paper.text.Filtered;
import io.papermc.paperrs.host.Components;
import io.papermc.paperrs.host.Unsupported;
import io.papermc.paperrs.host.bridge.Values;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.UncheckedIOException;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.function.Function;
import java.util.zip.GZIPInputStream;
import java.util.zip.GZIPOutputStream;
import net.kyori.adventure.key.Key;
import net.kyori.adventure.text.Component;
import org.bukkit.Bukkit;
import org.bukkit.Color;
import org.bukkit.DyeColor;
import org.bukkit.FireworkEffect;
import org.bukkit.Keyed;
import org.bukkit.NamespacedKey;
import org.bukkit.craftbukkit.CraftServer;
import org.bukkit.inventory.ItemStack;
import org.jetbrains.annotations.Nullable;

/**
 * Data component values to and from their persistent NBT form, which the server converts to
 * and from the network bytes the components are held in.
 */
final class ComponentValues {
    /** A component's value from its NBT and back. */
    private record Form(Function<Object, Object> read, Function<Object, Object> write) {
    }

    private static final Map<String, Form> FORMS = new LinkedHashMap<>();

    private static <T> void form(final String name, final Function<Object, T> read, final Function<T, Object> write) {
        @SuppressWarnings("unchecked")
        final Function<Object, Object> writer = (Function<Object, Object>) write;
        FORMS.put("minecraft:" + name, new Form(read::apply, writer));
    }

    // --- NBT helpers: defaults the persistent form leaves out ---------------------------------

    private static Nbt.Compound compound(final Object... entries) {
        final Nbt.Compound out = new Nbt.Compound();
        for (int i = 0; i < entries.length; i += 2) {
            if (entries[i + 1] != null) {
                out.put((String) entries[i], entries[i + 1]);
            }
        }
        return out;
    }

    private static Nbt.Compound map(final Object tag) {
        return (Nbt.Compound) tag;
    }

    private static List<?> list(final Object tag) {
        if (tag == null) {
            return List.of();
        }
        if (tag instanceof int[] ints) {
            return java.util.Arrays.stream(ints).boxed().toList();
        }
        return (List<?>) tag;
    }

    private static Nbt.NbtList tags(final List<?> items) {
        final Nbt.NbtList out = new Nbt.NbtList(items.isEmpty() ? Nbt.END : Nbt.typeOf(items.getFirst()));
        out.addAll(items);
        return out;
    }

    private static int num(final Nbt.Compound c, final String key, final int fallback) {
        return c.get(key) instanceof Number n ? n.intValue() : fallback;
    }

    private static float real(final Nbt.Compound c, final String key, final float fallback) {
        return c.get(key) instanceof Number n ? n.floatValue() : fallback;
    }

    private static boolean flag(final Nbt.Compound c, final String key, final boolean fallback) {
        return c.get(key) instanceof Number n ? n.intValue() != 0 : fallback;
    }

    private static byte bit(final boolean value) {
        return (byte) (value ? 1 : 0);
    }

    // --- items, registries ------------------------------------------------------------------------

    private static Object call(final String method, final Object... args) {
        return ((CraftServer) Bukkit.getServer()).call(method, Values.of(args));
    }

    /** An item from its compound: the server reads it as it reads saved item bytes. */
    private static ItemStack item(final Object tag) {
        final Nbt.Compound item = map(tag).copy();
        item.put("DataVersion", io.papermc.paperrs.host.HostVersions.DATA_VERSION);
        item.putIfAbsent("count", 1);
        final byte[] plain = Nbt.writeCompound(item);
        try {
            final ByteArrayOutputStream bytes = new ByteArrayOutputStream();
            try (GZIPOutputStream gzip = new GZIPOutputStream(bytes)) {
                // A file's root tag has a name (empty here) between its type and its content.
                gzip.write(plain, 0, 1);
                gzip.write(new byte[] {0, 0});
                gzip.write(plain, 1, plain.length - 1);
            }
            return ItemSerialization.fromBytes(bytes.toByteArray());
        } catch (IOException e) {
            throw new UncheckedIOException(e);
        }
    }

    private static Nbt.Compound itemTag(final ItemStack stack) {
        try (GZIPInputStream in = new GZIPInputStream(new ByteArrayInputStream(ItemSerialization.toBytes(HostItemStack.copyOf(stack))))) {
            final byte[] named = in.readAllBytes();
            final byte[] plain = new byte[named.length - 2];
            plain[0] = named[0];
            System.arraycopy(named, 3, plain, 1, named.length - 3);
            final Nbt.Compound out = Nbt.readCompound(plain);
            out.remove("DataVersion");
            return out;
        } catch (IOException e) {
            throw new UncheckedIOException(e);
        }
    }

    private static <T extends Keyed> T entry(final RegistryKey<T> registry, final Object tag) {
        if (!(tag instanceof String name)) {
            throw Unsupported.feature("A value of " + registry.key() + " defined inline");
        }
        final T value = RegistryAccess.registryAccess().getRegistry(registry).get(NamespacedKey.fromString(name));
        if (value == null) {
            throw new IllegalStateException("unknown " + name + " in " + registry.key());
        }
        return value;
    }

    private static String id(final Keyed value) {
        return value.getKey().toString();
    }

    private static <T extends Keyed> void registry(final String name, final RegistryKey<T> registry) {
        ComponentValues.<T>form(name, tag -> entry(registry, tag), ComponentValues::id);
    }

    /** A tag or a list of entries. */
    private static <T extends Keyed> RegistryKeySet<T> keys(final RegistryKey<T> registry, final Object tag) {
        if (tag instanceof String s && s.startsWith("#")) {
            return RegistryAccess.registryAccess().getRegistry(registry).getTag(TagKey.create(registry, Key.key(s.substring(1))));
        }
        final List<?> names = tag instanceof String s ? List.of(s) : list(tag);
        return RegistrySet.keySet(registry, names.stream().map(n -> TypedKey.create(registry, Key.key((String) n))).toList());
    }

    private static Object keysTag(final RegistryKeySet<?> set) {
        if (set instanceof Tag<?> tag) {
            return "#" + tag.tagKey().key().asString();
        }
        return tags(set.values().stream().map(k -> k.key().asString()).toList());
    }

    /** The constants of {@code type} by their position in {@code names}, vanilla's names. */
    private static <E> void constants(final String name, final E[] values, final String... names) {
        final List<String> all = List.of(names);
        ComponentValues.<E>form(name, tag -> values[all.indexOf((String) tag)], value -> all.get(java.util.Arrays.asList(values).indexOf(value)));
    }

    private static List<String> lower(final Enum<?>[] values) {
        return java.util.Arrays.stream(values).map(v -> v.name().toLowerCase(java.util.Locale.ROOT)).toList();
    }

    private static <E> void constants(final String name, final E[] values) {
        constants(name, values, lower((Enum<?>[]) values).toArray(String[]::new));
    }

    // --- values with several fields -------------------------------------------------------------

    private static FireworkEffect explosion(final Object tag) {
        final Nbt.Compound c = map(tag);
        final FireworkEffect.Type type = switch ((String) c.get("shape")) {
            case "small_ball" -> FireworkEffect.Type.BALL;
            case "large_ball" -> FireworkEffect.Type.BALL_LARGE;
            case "star" -> FireworkEffect.Type.STAR;
            case "creeper" -> FireworkEffect.Type.CREEPER;
            default -> FireworkEffect.Type.BURST;
        };
        final FireworkEffect.Builder out = FireworkEffect.builder().with(type).trail(flag(c, "has_trail", false)).flicker(flag(c, "has_twinkle", false));
        final List<Color> colors = colors(c.get("colors"));
        // The API refuses an effect without a colour, which vanilla allows.
        if (colors.isEmpty()) {
            throw Unsupported.feature("A firework explosion without colours");
        }
        return out.withColor(colors).withFade(colors(c.get("fade_colors"))).build();
    }

    private static List<Color> colors(final Object tag) {
        return list(tag).stream().map(n -> Color.fromRGB(((Number) n).intValue() & 0xFFFFFF)).toList();
    }

    private static Nbt.Compound explosionTag(final FireworkEffect effect) {
        final String shape = switch (effect.getType()) {
            case BALL -> "small_ball";
            case BALL_LARGE -> "large_ball";
            case STAR -> "star";
            case CREEPER -> "creeper";
            case BURST -> "burst";
        };
        return compound("shape", shape,
            "colors", effect.getColors().isEmpty() ? null : tags(effect.getColors().stream().map(Color::asRGB).toList()),
            "fade_colors", effect.getFadeColors().isEmpty() ? null : tags(effect.getFadeColors().stream().map(Color::asRGB).toList()),
            "has_trail", effect.hasTrail() ? bit(true) : null, "has_twinkle", effect.hasFlicker() ? bit(true) : null);
    }

    private static <T> Filtered<T> filtered(final Object tag, final Function<Object, T> read) {
        if (tag instanceof Nbt.Compound c && c.containsKey("raw")) {
            return Filtered.of(read.apply(c.get("raw")), c.containsKey("filtered") ? read.apply(c.get("filtered")) : null);
        }
        return Filtered.of(read.apply(tag), null);
    }

    private static <T> Nbt.Compound filteredTag(final Filtered<T> value, final Function<T, Object> write) {
        return compound("raw", write.apply(value.raw()), "filtered", value.filtered() == null ? null : write.apply(value.filtered()));
    }

    static {
        form("minimum_attack_charge", tag -> ((Number) tag).floatValue(), (Float v) -> v);
        form("potion_duration_scale", tag -> ((Number) tag).floatValue(), (Float v) -> v);
        form("map_id", tag -> new HostComponentValues.HostMapId(((Number) tag).intValue()), (io.papermc.paper.datacomponent.item.MapId v) -> v.id());
        form("ominous_bottle_amplifier", tag -> new HostComponentValues.HostOminousAmplifier(((Number) tag).intValue()),
            (io.papermc.paper.datacomponent.item.OminousBottleAmplifier v) -> v.amplifier());
        form("dyed_color", tag -> new HostComponentValues.HostDyedColor(Color.fromRGB(((Number) tag).intValue() & 0xFFFFFF)),
            (io.papermc.paper.datacomponent.item.DyedItemColor v) -> v.color().asRGB());
        form("enchantable", tag -> new HostComponentValues.HostEnchantable(num(map(tag), "value", 1)),
            (io.papermc.paper.datacomponent.item.Enchantable v) -> compound("value", v.value()));
        form("villager_food", tag -> new HostComponentValues.HostVillagerFood(num(map(tag), "nutrition", 1)),
            (io.papermc.paper.datacomponent.item.VillagerFood v) -> compound("nutrition", v.nutrition()));
        for (String name : new String[] {"note_block_sound", "break_sound"}) {
            form(name, tag -> {
                if (!(tag instanceof String s)) {
                    throw Unsupported.feature("A sound defined inline");
                }
                return Key.key(s);
            }, (Key v) -> v.asString());
        }
        form("recipes", tag -> list(tag).stream().map(n -> Key.key((String) n)).toList(), (List<Key> v) -> tags(v.stream().map(Key::asString).toList()));
        for (String name : new String[] {"enchantments", "stored_enchantments"}) {
            form(name, tag -> {
                final Map<org.bukkit.enchantments.Enchantment, Integer> levels = new LinkedHashMap<>();
                map(tag).forEach((key, level) -> levels.put(entry(RegistryKey.ENCHANTMENT, key), ((Number) level).intValue()));
                return new HostComponentValues.HostEnchantments(levels);
            }, (io.papermc.paper.datacomponent.item.ItemEnchantments v) -> {
                final Nbt.Compound out = new Nbt.Compound();
                v.enchantments().forEach((enchantment, level) -> out.put(id(enchantment), level));
                return out;
            });
        }

        registry("damage_type", RegistryKey.DAMAGE_TYPE);
        registry("instrument", RegistryKey.INSTRUMENT);
        registry("provides_trim_material", RegistryKey.TRIM_MATERIAL);
        registry("provides_pottery_pattern", RegistryKey.DECORATED_POT_PATTERN);
        registry("painting/variant", RegistryKey.PAINTING_VARIANT);
        registry("villager/variant", RegistryKey.VILLAGER_TYPE);
        registry("wolf/variant", RegistryKey.WOLF_VARIANT);
        registry("wolf/sound_variant", RegistryKey.WOLF_SOUND_VARIANT);
        registry("cat/variant", RegistryKey.CAT_VARIANT);
        registry("cat/sound_variant", RegistryKey.CAT_SOUND_VARIANT);
        registry("frog/variant", RegistryKey.FROG_VARIANT);
        registry("pig/variant", RegistryKey.PIG_VARIANT);
        registry("pig/sound_variant", RegistryKey.PIG_SOUND_VARIANT);
        registry("cow/variant", RegistryKey.COW_VARIANT);
        registry("cow/sound_variant", RegistryKey.COW_SOUND_VARIANT);
        registry("chicken/variant", RegistryKey.CHICKEN_VARIANT);
        registry("chicken/sound_variant", RegistryKey.CHICKEN_SOUND_VARIANT);
        registry("zombie_nautilus/variant", RegistryKey.ZOMBIE_NAUTILUS_VARIANT);

        for (String name : new String[] {"dye", "base_color", "wolf/collar", "tropical_fish/base_color", "tropical_fish/pattern_color", "cat/collar", "sheep/color", "shulker/color", "cushion/color"}) {
            constants(name, DyeColor.values());
        }
        constants("fox/variant", org.bukkit.entity.Fox.Type.values());
        constants("salmon/size", org.bukkit.entity.Salmon.Variant.values());
        constants("parrot/variant", org.bukkit.entity.Parrot.Variant.values(), "red_blue", "blue", "green", "yellow_blue", "gray");
        constants("tropical_fish/pattern", org.bukkit.entity.TropicalFish.Pattern.values());
        constants("mooshroom/variant", org.bukkit.entity.MushroomCow.Variant.values());
        constants("rabbit/variant", org.bukkit.entity.Rabbit.Type.values(), "brown", "white", "black", "white_splotched", "gold", "salt", "evil");
        constants("horse/variant", org.bukkit.entity.Horse.Color.values());
        constants("llama/variant", org.bukkit.entity.Llama.Color.values());
        constants("axolotl/variant", org.bukkit.entity.Axolotl.Variant.values());

        form("food", tag -> new HostComponentValues.HostFood(num(map(tag), "nutrition", 0), real(map(tag), "saturation", 0), flag(map(tag), "can_always_eat", false)),
            (io.papermc.paper.datacomponent.item.FoodProperties v) -> compound("nutrition", v.nutrition(), "saturation", v.saturation(), "can_always_eat", bit(v.canAlwaysEat())));
        form("use_cooldown", tag -> new HostComponentValues.HostUseCooldown(real(map(tag), "seconds", 0),
                map(tag).get("cooldown_group") instanceof String group ? Key.key(group) : null),
            (io.papermc.paper.datacomponent.item.UseCooldown v) -> compound("seconds", v.seconds(), "cooldown_group", v.cooldownGroup() == null ? null : v.cooldownGroup().asString()));
        form("weapon", tag -> new HostComponentValues.HostWeapon(num(map(tag), "item_damage_per_attack", 1), real(map(tag), "disable_blocking_for_seconds", 0)),
            (io.papermc.paper.datacomponent.item.Weapon v) -> compound("item_damage_per_attack", v.itemDamagePerAttack(), "disable_blocking_for_seconds", v.disableBlockingForSeconds()));
        form("use_effects", tag -> new HostComponentValues.HostUseEffects(flag(map(tag), "can_sprint", false), flag(map(tag), "interact_vibrations", true),
                real(map(tag), "speed_multiplier", 0.2f)),
            (io.papermc.paper.datacomponent.item.UseEffects v) -> compound("can_sprint", bit(v.canSprint()), "interact_vibrations", bit(v.interactVibrations()),
                "speed_multiplier", v.speedMultiplier()));
        for (String name : new String[] {"attack_animation", "interact_animation"}) {
            form(name, tag -> new HostComponentValues.HostSwingAnimation(map(tag).get("type") instanceof String type
                    ? SwingAnimation.Animation.valueOf(type.toUpperCase(java.util.Locale.ROOT)) : SwingAnimation.Animation.WHACK, num(map(tag), "duration", 6)),
                (SwingAnimation v) -> compound("type", v.type().name().toLowerCase(java.util.Locale.ROOT), "duration", v.duration()));
        }
        form("attack_range", tag -> new HostComponentValues.HostAttackRange(real(map(tag), "min_reach", 0), real(map(tag), "max_reach", 3),
                real(map(tag), "min_creative_reach", 0), real(map(tag), "max_creative_reach", 5), real(map(tag), "hitbox_margin", 0.3f), real(map(tag), "mob_factor", 1)),
            (io.papermc.paper.datacomponent.item.AttackRange v) -> compound("min_reach", v.minReach(), "max_reach", v.maxReach(),
                "min_creative_reach", v.minCreativeReach(), "max_creative_reach", v.maxCreativeReach(), "hitbox_margin", v.hitboxMargin(), "mob_factor", v.mobFactor()));
        form("repairable", tag -> new HostComponentValues.HostRepairable(keys(RegistryKey.ITEM, map(tag).get("items"))),
            (io.papermc.paper.datacomponent.item.Repairable v) -> compound("items", keysTag(v.types())));
        form("damage_resistant", tag -> new HostComponentValues.HostDamageResistant(keys(RegistryKey.DAMAGE_TYPE, map(tag).get("types"))),
            (io.papermc.paper.datacomponent.item.DamageResistant v) -> compound("types", keysTag(v.types())));
        form("provides_banner_patterns", tag -> keys(RegistryKey.BANNER_PATTERN, tag), (RegistryKeySet<?> v) -> keysTag(v));
        form("firework_explosion", ComponentValues::explosion, ComponentValues::explosionTag);
        form("fireworks", tag -> new HostComponentValues.HostFireworks(list(map(tag).get("explosions")).stream().map(ComponentValues::explosion).toList(),
                num(map(tag), "flight_duration", 0) & 0xFF),
            (io.papermc.paper.datacomponent.item.Fireworks v) -> compound("flight_duration", (byte) v.flightDuration(),
                "explosions", v.effects().isEmpty() ? null : tags(v.effects().stream().map(ComponentValues::explosionTag).toList())));
        form("trim", tag -> new HostComponentValues.HostArmorTrim(new org.bukkit.inventory.meta.trim.ArmorTrim(
                entry(RegistryKey.TRIM_MATERIAL, map(tag).get("material")), entry(RegistryKey.TRIM_PATTERN, map(tag).get("pattern")))),
            (io.papermc.paper.datacomponent.item.ItemArmorTrim v) -> compound("material", id(v.armorTrim().getMaterial()), "pattern", id(v.armorTrim().getPattern())));
        form("suspicious_stew_effects", tag -> new HostComponentValues.HostStewEffects(list(tag).stream()
                .map(e -> SuspiciousEffectEntry.create(entry(RegistryKey.MOB_EFFECT, map(e).get("id")), num(map(e), "duration", 160))).toList()),
            (io.papermc.paper.datacomponent.item.SuspiciousStewEffects v) -> tags(v.effects().stream()
                .map(e -> compound("id", id(e.effect()), "duration", e.duration())).toList()));
        form("writable_book_content", tag -> new HostComponentValues.HostWritableBook(list(map(tag).get("pages")).stream()
                .map(p -> filtered(p, String.class::cast)).toList()),
            (io.papermc.paper.datacomponent.item.WritableBookContent v) -> v.pages().isEmpty() ? compound()
                : compound("pages", tags(v.pages().stream().map(p -> filteredTag(p, s -> s)).toList())));
        form("use_remainder", tag -> new HostComponentValues.HostUseRemainder(item(tag)),
            (io.papermc.paper.datacomponent.item.UseRemainder v) -> itemTag(v.transformInto()));
        form("sulfur_cube_content", tag -> new HostComponentValues.HostSulfurCubeContent(item(tag)),
            (io.papermc.paper.datacomponent.item.SulfurCubeContent v) -> itemTag(v.absorbedItem()));
    }

    private ComponentValues() {
    }

    // --- access ---------------------------------------------------------------------------------

    static boolean supports(final String name) {
        return FORMS.containsKey(name) || switch (name) {
            case ItemComponents.BUNDLE_CONTENTS, ItemComponents.CHARGED_PROJECTILES, ItemComponents.CONTAINER, ItemComponents.WRITTEN_BOOK -> true;
            default -> false;
        };
    }

    /** The value a stack's patch sets, or null. */
    static @Nullable Object get(final ItemComponents components, final String name) {
        if (!components.has(name)) {
            return null;
        }
        return switch (name) {
            case ItemComponents.BUNDLE_CONTENTS -> new HostComponentValues.HostBundleContents(List.copyOf(components.nestedItems(name)));
            case ItemComponents.CHARGED_PROJECTILES -> new HostComponentValues.HostChargedProjectiles(List.copyOf(components.nestedItems(name)));
            case ItemComponents.CONTAINER -> new HostComponentValues.HostContainerContents(List.copyOf(components.nestedItems(name)));
            case ItemComponents.WRITTEN_BOOK -> writtenBook(components);
            default -> {
                final byte[] nbt = (byte[]) call("item.component_to_nbt", "type", name, "data", components.raw(name));
                yield FORMS.get(name).read().apply(Nbt.readTag(nbt));
            }
        };
    }

    static void set(final ItemComponents components, final String name, final Object value) {
        switch (name) {
            case ItemComponents.BUNDLE_CONTENTS -> setItems(components, name, ((io.papermc.paper.datacomponent.item.BundleContents) value).contents());
            case ItemComponents.CHARGED_PROJECTILES -> setItems(components, name, ((io.papermc.paper.datacomponent.item.ChargedProjectiles) value).projectiles());
            case ItemComponents.CONTAINER -> setItems(components, name, ((io.papermc.paper.datacomponent.item.ItemContainerContents) value).contents());
            case ItemComponents.WRITTEN_BOOK -> setWrittenBook(components, (io.papermc.paper.datacomponent.item.WrittenBookContent) value);
            default -> components.setRaw(name, (byte[]) call("item.component_from_nbt", "type", name, "nbt", Nbt.writeTag(FORMS.get(name).write().apply(value))));
        }
    }

    /** An empty list is still a value of the component: {@code 0} items. */
    private static void setItems(final ItemComponents components, final String name, final List<ItemStack> items) {
        final List<HostItemStack> stacks = new ArrayList<>();
        items.forEach(item -> stacks.add(HostItemStack.copyOf(item)));
        if (name.equals(ItemComponents.CONTAINER)) {
            components.setContainerSlots(stacks);
        } else {
            components.setNestedItems(name, stacks);
        }
        if (!components.has(name)) {
            components.setRaw(name, new byte[] {0});
        }
    }

    // Written books cross the bridge as JSON text, without the filtered variants.
    private static Object writtenBook(final ItemComponents components) {
        final ItemComponents.WrittenBook book = components.writtenBook();
        if (book == null) {
            throw Unsupported.feature("Reading this written book's content");
        }
        return new HostComponentValues.HostWrittenBook(Filtered.of(book.title(), null), book.author(), book.generation(),
            book.pages().stream().map(page -> Filtered.<Component>of(Components.fromJson(page), null)).toList(), book.resolved());
    }

    private static void setWrittenBook(final ItemComponents components, final io.papermc.paper.datacomponent.item.WrittenBookContent book) {
        if (book.title().filtered() != null || book.pages().stream().anyMatch(p -> p.filtered() != null)) {
            throw Unsupported.feature("Filtered text in written books");
        }
        components.setWrittenBook(new ItemComponents.WrittenBook(book.title().raw(), book.author(), book.generation(),
            book.pages().stream().map(p -> Components.toJson(p.raw())).toList(), book.resolved()));
    }
}
