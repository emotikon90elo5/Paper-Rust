package io.papermc.paperrs.host.item;

import com.google.common.base.Preconditions;
import io.papermc.paper.datacomponent.item.AttackRange;
import io.papermc.paper.datacomponent.item.BundleContents;
import io.papermc.paper.datacomponent.item.ChargedProjectiles;
import io.papermc.paper.datacomponent.item.DamageResistant;
import io.papermc.paper.datacomponent.item.DyedItemColor;
import io.papermc.paper.datacomponent.item.Enchantable;
import io.papermc.paper.datacomponent.item.Fireworks;
import io.papermc.paper.datacomponent.item.FoodProperties;
import io.papermc.paper.datacomponent.item.ItemArmorTrim;
import io.papermc.paper.datacomponent.item.ItemContainerContents;
import io.papermc.paper.datacomponent.item.ItemEnchantments;
import io.papermc.paper.datacomponent.item.MapId;
import io.papermc.paper.datacomponent.item.OminousBottleAmplifier;
import io.papermc.paper.datacomponent.item.Repairable;
import io.papermc.paper.datacomponent.item.SulfurCubeContent;
import io.papermc.paper.datacomponent.item.SuspiciousStewEffects;
import io.papermc.paper.datacomponent.item.SwingAnimation;
import io.papermc.paper.datacomponent.item.UseCooldown;
import io.papermc.paper.datacomponent.item.UseEffects;
import io.papermc.paper.datacomponent.item.UseRemainder;
import io.papermc.paper.datacomponent.item.VillagerFood;
import io.papermc.paper.datacomponent.item.Weapon;
import io.papermc.paper.datacomponent.item.WritableBookContent;
import io.papermc.paper.datacomponent.item.WrittenBookContent;
import io.papermc.paper.potion.SuspiciousEffectEntry;
import io.papermc.paper.registry.set.RegistryKeySet;
import io.papermc.paper.text.Filtered;
import java.util.ArrayList;
import java.util.Collection;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import net.kyori.adventure.key.Key;
import net.kyori.adventure.text.Component;
import net.kyori.adventure.text.ComponentLike;
import org.bukkit.Color;
import org.bukkit.FireworkEffect;
import org.bukkit.damage.DamageType;
import org.bukkit.enchantments.Enchantment;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.ItemType;
import org.bukkit.inventory.meta.trim.ArmorTrim;
import org.jetbrains.annotations.Nullable;

/** The values of the data component API and their builders, with vanilla's defaults and limits. */
public final class HostComponentValues {
    private HostComponentValues() {
    }

    static List<ItemStack> copies(final List<ItemStack> items) {
        return items.stream().map(ItemStack::clone).toList();
    }

    private static int positive(final int value, final int min, final String what) {
        Preconditions.checkArgument(value >= min, "%s must be at least %s, was %s", what, min, value);
        return value;
    }

    private static float positive(final float value, final String what) {
        Preconditions.checkArgument(value >= 0, "%s cannot be negative, was %s", what, value);
        return value;
    }

    public record HostMapId(int id) implements MapId {
    }

    public record HostEnchantable(int value) implements Enchantable {
        public HostEnchantable {
            positive(value, 1, "value");
        }
    }

    public record HostOminousAmplifier(int amplifier) implements OminousBottleAmplifier {
        public HostOminousAmplifier {
            Preconditions.checkArgument(amplifier >= 0 && amplifier <= 4, "amplifier must be between 0-4, was %s", amplifier);
        }
    }

    public record HostVillagerFood(int nutrition) implements VillagerFood {
        public HostVillagerFood {
            positive(nutrition, 1, "nutrition");
        }
    }

    public record HostDyedColor(Color color) implements DyedItemColor {
        public static final class Builder implements DyedItemColor.Builder {
            private Color color = Color.WHITE;

            @Override
            public Builder color(final Color color) {
                this.color = color;
                return this;
            }

            @Override
            public DyedItemColor build() {
                return new HostDyedColor(this.color);
            }
        }
    }

    public record HostEnchantments(Map<Enchantment, Integer> enchantments) implements ItemEnchantments {
        public HostEnchantments {
            enchantments = java.util.Collections.unmodifiableMap(new LinkedHashMap<>(enchantments));
        }

        public static final class Builder implements ItemEnchantments.Builder {
            private final Map<Enchantment, Integer> map = new LinkedHashMap<>();

            @Override
            public Builder add(final Enchantment enchantment, final int level) {
                Preconditions.checkArgument(level >= 1 && level <= 255, "level must be between 1 and 255, was %s", level);
                this.map.put(enchantment, level);
                return this;
            }

            @Override
            public Builder addAll(final Map<Enchantment, Integer> enchantments) {
                enchantments.forEach(this::add);
                return this;
            }

            @Override
            public ItemEnchantments build() {
                return new HostEnchantments(this.map);
            }
        }
    }

    public record HostContainerContents(List<ItemStack> items) implements ItemContainerContents {
        @Override
        public List<ItemStack> contents() {
            return copies(this.items);
        }

        public static final class Builder implements ItemContainerContents.Builder {
            private final List<ItemStack> items = new ArrayList<>();

            @Override
            public Builder add(final ItemStack stack) {
                Preconditions.checkArgument(this.items.size() < 256, "Cannot have more than 256 items");
                this.items.add(stack.clone());
                return this;
            }

            @Override
            public Builder addAll(final List<ItemStack> stacks) {
                stacks.forEach(this::add);
                return this;
            }

            @Override
            public ItemContainerContents build() {
                return new HostContainerContents(List.copyOf(this.items));
            }
        }
    }

    public record HostBundleContents(List<ItemStack> items) implements BundleContents {
        @Override
        public List<ItemStack> contents() {
            return copies(this.items);
        }

        public static final class Builder implements BundleContents.Builder {
            private final List<ItemStack> items = new ArrayList<>();

            @Override
            public Builder add(final ItemStack stack) {
                Preconditions.checkArgument(!stack.isEmpty(), "Cannot add an empty stack");
                this.items.add(stack.clone());
                return this;
            }

            @Override
            public Builder addAll(final List<ItemStack> stacks) {
                stacks.forEach(this::add);
                return this;
            }

            @Override
            public BundleContents build() {
                return new HostBundleContents(List.copyOf(this.items));
            }
        }
    }

    public record HostChargedProjectiles(List<ItemStack> items) implements ChargedProjectiles {
        @Override
        public List<ItemStack> projectiles() {
            return copies(this.items);
        }

        public static final class Builder implements ChargedProjectiles.Builder {
            private final List<ItemStack> items = new ArrayList<>();

            @Override
            public Builder add(final ItemStack stack) {
                Preconditions.checkArgument(!stack.isEmpty(), "Cannot add an empty stack");
                this.items.add(stack.clone());
                return this;
            }

            @Override
            public Builder addAll(final List<ItemStack> stacks) {
                stacks.forEach(this::add);
                return this;
            }

            @Override
            public ChargedProjectiles build() {
                return new HostChargedProjectiles(List.copyOf(this.items));
            }
        }
    }

    public record HostUseRemainder(ItemStack item) implements UseRemainder {
        @Override
        public ItemStack transformInto() {
            return this.item.clone();
        }
    }

    public record HostSulfurCubeContent(ItemStack item) implements SulfurCubeContent {
        @Override
        public ItemStack absorbedItem() {
            return this.item.clone();
        }
    }

    public record HostRepairable(RegistryKeySet<ItemType> types) implements Repairable {
    }

    public record HostDamageResistant(RegistryKeySet<DamageType> types) implements DamageResistant {
    }

    public record HostFood(int nutrition, float saturation, boolean canAlwaysEat) implements FoodProperties {
        @Override
        public FoodProperties.Builder toBuilder() {
            return new Builder().nutrition(this.nutrition).saturation(this.saturation).canAlwaysEat(this.canAlwaysEat);
        }

        public static final class Builder implements FoodProperties.Builder {
            private int nutrition;
            private float saturation;
            private boolean always;

            @Override
            public Builder nutrition(final int nutrition) {
                this.nutrition = positive(nutrition, 0, "nutrition");
                return this;
            }

            @Override
            public Builder saturation(final float saturation) {
                this.saturation = saturation;
                return this;
            }

            @Override
            public Builder canAlwaysEat(final boolean always) {
                this.always = always;
                return this;
            }

            @Override
            public FoodProperties build() {
                return new HostFood(this.nutrition, this.saturation, this.always);
            }
        }
    }

    public record HostUseCooldown(float seconds, @Nullable Key cooldownGroup) implements UseCooldown {
        public HostUseCooldown {
            Preconditions.checkArgument(seconds > 0, "seconds must be positive, was %s", seconds);
        }

        public static final class Builder implements UseCooldown.Builder {
            private final float seconds;
            private @Nullable Key group;

            public Builder(final float seconds) {
                this.seconds = seconds;
            }

            @Override
            public Builder cooldownGroup(final @Nullable Key group) {
                this.group = group;
                return this;
            }

            @Override
            public UseCooldown build() {
                return new HostUseCooldown(this.seconds, this.group);
            }
        }
    }

    public record HostWeapon(int itemDamagePerAttack, float disableBlockingForSeconds) implements Weapon {
        public static final class Builder implements Weapon.Builder {
            private int damage = 1;
            private float disable;

            @Override
            public Builder itemDamagePerAttack(final int damage) {
                this.damage = positive(damage, 0, "damage");
                return this;
            }

            @Override
            public Builder disableBlockingForSeconds(final float seconds) {
                this.disable = positive(seconds, "seconds");
                return this;
            }

            @Override
            public Weapon build() {
                return new HostWeapon(this.damage, this.disable);
            }
        }
    }

    public record HostUseEffects(boolean canSprint, boolean interactVibrations, float speedMultiplier) implements UseEffects {
        public static final class Builder implements UseEffects.Builder {
            private boolean sprint;
            private boolean vibrations = true;
            private float speed = 0.2f;

            @Override
            public Builder canSprint(final boolean sprint) {
                this.sprint = sprint;
                return this;
            }

            @Override
            public Builder interactVibrations(final boolean vibrations) {
                this.vibrations = vibrations;
                return this;
            }

            @Override
            public Builder speedMultiplier(final float speed) {
                Preconditions.checkArgument(speed >= 0 && speed <= 1, "speedMultiplier must be between 0 and 1, was %s", speed);
                this.speed = speed;
                return this;
            }

            @Override
            public UseEffects build() {
                return new HostUseEffects(this.sprint, this.vibrations, this.speed);
            }
        }
    }

    public record HostSwingAnimation(SwingAnimation.Animation type, int duration) implements SwingAnimation {
        public static final class Builder implements SwingAnimation.Builder {
            private SwingAnimation.Animation type = SwingAnimation.Animation.WHACK;
            private int duration = 6;

            @Override
            public Builder type(final SwingAnimation.Animation type) {
                this.type = type;
                return this;
            }

            @Override
            public Builder duration(final int duration) {
                this.duration = positive(duration, 0, "duration");
                return this;
            }

            @Override
            public SwingAnimation build() {
                return new HostSwingAnimation(this.type, this.duration);
            }
        }
    }

    public record HostAttackRange(float minReach, float maxReach, float minCreativeReach, float maxCreativeReach, float hitboxMargin, float mobFactor)
        implements AttackRange {
        public static final class Builder implements AttackRange.Builder {
            private float min;
            private float max = 3.0f;
            private float creativeMin;
            private float creativeMax = 5.0f;
            private float margin = 0.3f;
            private float mob = 1.0f;

            private static float within(final float value, final float limit) {
                Preconditions.checkArgument(value >= 0 && value <= limit, "value must be between 0 and %s, was %s", limit, value);
                return value;
            }

            @Override
            public Builder minReach(final float value) {
                this.min = within(value, 64);
                return this;
            }

            @Override
            public Builder maxReach(final float value) {
                this.max = within(value, 64);
                return this;
            }

            @Override
            public Builder minCreativeReach(final float value) {
                this.creativeMin = within(value, 64);
                return this;
            }

            @Override
            public Builder maxCreativeReach(final float value) {
                this.creativeMax = within(value, 64);
                return this;
            }

            @Override
            public Builder hitboxMargin(final float value) {
                this.margin = within(value, 1);
                return this;
            }

            @Override
            public Builder mobFactor(final float value) {
                this.mob = within(value, 2);
                return this;
            }

            @Override
            public AttackRange build() {
                return new HostAttackRange(this.min, this.max, this.creativeMin, this.creativeMax, this.margin, this.mob);
            }
        }
    }

    public record HostFireworks(List<FireworkEffect> effects, int flightDuration) implements Fireworks {
        public static final class Builder implements Fireworks.Builder {
            private final List<FireworkEffect> effects = new ArrayList<>();
            private int duration;

            @Override
            public Builder flightDuration(final int duration) {
                Preconditions.checkArgument(duration >= 0 && duration <= 255, "duration must be an unsigned byte, was %s", duration);
                this.duration = duration;
                return this;
            }

            @Override
            public Builder addEffect(final FireworkEffect effect) {
                Preconditions.checkArgument(this.effects.size() < 256, "Cannot have more than 256 effects");
                this.effects.add(effect);
                return this;
            }

            @Override
            public Builder addEffects(final List<FireworkEffect> effects) {
                effects.forEach(this::addEffect);
                return this;
            }

            @Override
            public Fireworks build() {
                return new HostFireworks(List.copyOf(this.effects), this.duration);
            }
        }
    }

    public record HostArmorTrim(ArmorTrim armorTrim) implements ItemArmorTrim {
        public static final class Builder implements ItemArmorTrim.Builder {
            private ArmorTrim trim;

            public Builder(final ArmorTrim trim) {
                this.trim = trim;
            }

            @Override
            public Builder armorTrim(final ArmorTrim trim) {
                this.trim = trim;
                return this;
            }

            @Override
            public ItemArmorTrim build() {
                return new HostArmorTrim(this.trim);
            }
        }
    }

    public record HostStewEffects(List<SuspiciousEffectEntry> effects) implements SuspiciousStewEffects {
        public static final class Builder implements SuspiciousStewEffects.Builder {
            private final List<SuspiciousEffectEntry> effects = new ArrayList<>();

            @Override
            public Builder add(final SuspiciousEffectEntry entry) {
                this.effects.add(entry);
                return this;
            }

            @Override
            public Builder addAll(final Collection<SuspiciousEffectEntry> entries) {
                this.effects.addAll(entries);
                return this;
            }

            @Override
            public SuspiciousStewEffects build() {
                return new HostStewEffects(List.copyOf(this.effects));
            }
        }
    }

    private static <T> Filtered<T> unfiltered(final T value) {
        return Filtered.of(value, null);
    }

    public record HostWritableBook(List<Filtered<String>> pages) implements WritableBookContent {
        @Override
        public net.kyori.adventure.inventory.Book asBook() {
            return net.kyori.adventure.inventory.Book.book(Component.empty(), Component.empty(), this.pages.stream().map(p -> (Component) Component.text(p.raw())).toList());
        }

        public static final class Builder implements WritableBookContent.Builder {
            private final List<Filtered<String>> pages = new ArrayList<>();

            @Override
            public Builder addPage(final String page) {
                return this.addFilteredPage(unfiltered(page));
            }

            @Override
            public Builder addPages(final List<String> pages) {
                pages.forEach(this::addPage);
                return this;
            }

            @Override
            public Builder addFilteredPage(final Filtered<String> page) {
                Preconditions.checkArgument(this.pages.size() < 100, "Cannot have more than 100 pages");
                Preconditions.checkArgument(page.raw().length() <= 1024 && (page.filtered() == null || page.filtered().length() <= 1024), "A page is longer than 1024");
                this.pages.add(page);
                return this;
            }

            @Override
            public Builder addFilteredPages(final List<Filtered<String>> pages) {
                pages.forEach(this::addFilteredPage);
                return this;
            }

            @Override
            public WritableBookContent build() {
                return new HostWritableBook(List.copyOf(this.pages));
            }
        }
    }

    public record HostWrittenBook(Filtered<String> title, String author, int generation, List<Filtered<Component>> pages, boolean resolved)
        implements WrittenBookContent {
        @Override
        public net.kyori.adventure.inventory.Book asBook() {
            return net.kyori.adventure.inventory.Book.book(Component.text(this.title.raw()), Component.text(this.author), this.pages.stream().map(Filtered::raw).toList());
        }

        public static final class Builder implements WrittenBookContent.Builder {
            private Filtered<String> title;
            private String author;
            private int generation;
            private boolean resolved;
            private final List<Filtered<Component>> pages = new ArrayList<>();

            public Builder(final Filtered<String> title, final String author) {
                this.filteredTitle(title);
                this.author = author;
            }

            @Override
            public Builder title(final String title) {
                return this.filteredTitle(unfiltered(title));
            }

            @Override
            public Builder filteredTitle(final Filtered<String> title) {
                Preconditions.checkArgument(title.raw().length() <= 32 && (title.filtered() == null || title.filtered().length() <= 32), "title is longer than 32");
                this.title = title;
                return this;
            }

            @Override
            public Builder author(final String author) {
                this.author = author;
                return this;
            }

            @Override
            public Builder generation(final int generation) {
                Preconditions.checkArgument(generation >= 0 && generation <= 3, "generation must be between 0 and 3, was %s", generation);
                this.generation = generation;
                return this;
            }

            @Override
            public Builder resolved(final boolean resolved) {
                this.resolved = resolved;
                return this;
            }

            @Override
            public Builder addPage(final ComponentLike page) {
                this.pages.add(unfiltered(page.asComponent()));
                return this;
            }

            @Override
            public Builder addPages(final List<? extends ComponentLike> pages) {
                pages.forEach(this::addPage);
                return this;
            }

            @Override
            public Builder addFilteredPage(final Filtered<? extends ComponentLike> page) {
                this.pages.add(Filtered.of(page.raw().asComponent(), page.filtered() == null ? null : page.filtered().asComponent()));
                return this;
            }

            @Override
            public Builder addFilteredPages(final List<Filtered<? extends ComponentLike>> pages) {
                pages.forEach(this::addFilteredPage);
                return this;
            }

            @Override
            public WrittenBookContent build() {
                return new HostWrittenBook(this.title, this.author, this.generation, List.copyOf(this.pages), this.resolved);
            }
        }
    }
}
