package io.papermc.paperrs.host.registry;

import com.google.gson.JsonObject;
import io.papermc.paper.dialog.Dialog;
import io.papermc.paper.plugin.bootstrap.BootstrapContext;
import io.papermc.paper.plugin.lifecycle.event.LifecycleEventRunner;
import io.papermc.paper.plugin.lifecycle.event.PaperLifecycleEvent;
import io.papermc.paper.plugin.lifecycle.event.registrar.PaperRegistrar;
import io.papermc.paper.plugin.lifecycle.event.registrar.ReloadableRegistrarEvent;
import io.papermc.paper.plugin.lifecycle.event.types.LifecycleEvents;
import io.papermc.paper.registry.RegistryBuilder;
import io.papermc.paper.registry.RegistryBuilderFactory;
import io.papermc.paper.registry.RegistryKey;
import io.papermc.paper.registry.TypedKey;
import io.papermc.paper.registry.data.EnchantmentRegistryEntry;
import io.papermc.paper.registry.data.dialog.DialogRegistryEntry;
import io.papermc.paper.registry.event.HostRegistryEventTypes;
import io.papermc.paper.registry.event.RegistryComposeEvent;
import io.papermc.paper.registry.event.RegistryEntryAddEvent;
import io.papermc.paper.registry.event.WritableRegistry;
import io.papermc.paper.registry.tag.Tag;
import io.papermc.paper.registry.tag.TagKey;
import io.papermc.paper.tag.PostFlattenTagRegistrar;
import io.papermc.paperrs.host.bridge.Values;
import io.papermc.paperrs.host.data.HostData;
import io.papermc.paperrs.host.dialog.DialogJson;
import io.papermc.paperrs.host.dialog.HostDialogs;
import java.util.ArrayList;
import java.util.Collection;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.function.BiFunction;
import java.util.function.Consumer;
import java.util.logging.Level;
import java.util.logging.Logger;
import net.kyori.adventure.key.Key;
import org.bukkit.Keyed;
import org.bukkit.NamespacedKey;
import org.jetbrains.annotations.Nullable;

/**
 * Runs what plugins' bootstrappers registered for the enchantment and dialog registries and
 * their tags, tells the server, and adds the outcome to the host's own registries.
 */
public final class RegistryAdditions {
    private static final Logger LOGGER = Logger.getLogger("Registry");

    /** The tags of the two registries, as they are being changed: key to entry keys. */
    private final Map<RegistryKey<?>, Map<String, Set<String>>> tags = new LinkedHashMap<>();
    private final Set<RegistryKey<?>> changedRegistries = new LinkedHashSet<>();
    private final Map<RegistryKey<?>, Set<String>> changedTags = new LinkedHashMap<>();
    private final Map<NamespacedKey, EnchantmentBuilder> enchantments = new LinkedHashMap<>();
    private final Map<NamespacedKey, HostDialogs.Inline> dialogs = new LinkedHashMap<>();

    private RegistryAdditions() {
    }

    /** {@code registry.apply} takes the additions and answers with the entries in id order. */
    public static void apply(final BiFunction<String, Map<String, Object>, Object> server) {
        final RegistryAdditions additions = new RegistryAdditions();
        additions.compose(RegistryKey.ENCHANTMENT, additions.enchantments, key -> new EnchantmentBuilder(), builder -> builder);
        additions.compose(RegistryKey.DIALOG, additions.dialogs, key -> new HostDialogs.Builder(), builder -> ((HostDialogs.Builder) builder).toDialog(null));
        additions.flattened(RegistryKey.ENCHANTMENT);
        additions.flattened(RegistryKey.DIALOG);
        additions.publish(server);
    }

    private Map<String, Set<String>> tagsOf(final RegistryKey<?> registry) {
        return this.tags.computeIfAbsent(registry, key -> {
            final Map<String, Set<String>> out = new LinkedHashMap<>();
            HostData.get().tags(key.key().asString()).forEach((tag, entries) -> out.put(tag, new LinkedHashSet<>(entries)));
            return out;
        });
    }

    /** {@code getOrCreateTag} of the events: supported items and the like name tags by it. */
    @SuppressWarnings({"unchecked", "rawtypes"})
    private <V extends Keyed> Tag<V> tag(final TagKey<V> key) {
        final RegistryKey<V> registry = key.registryKey();
        final HostRegistry<V> entries = (HostRegistry<V>) HostRegistryAccess.instance().getRegistry(registry);
        if (entries.hasTag(key)) {
            return entries.getTag(key);
        }
        if (registry != (RegistryKey) RegistryKey.ENCHANTMENT && registry != (RegistryKey) RegistryKey.DIALOG) {
            throw io.papermc.paperrs.host.Unsupported.feature("Adding the tag " + key.key() + " to " + registry.key());
        }
        // Empty until a tag event fills it; clients are told of it either way.
        this.tagsOf(registry).computeIfAbsent(key.key().asString(), k -> new LinkedHashSet<>());
        this.changedTags.computeIfAbsent(registry, k -> new LinkedHashSet<>()).add(key.key().asString());
        return new HostTag<>(key, registry, List.of());
    }

    private <T, B extends RegistryBuilder<T>, E> void compose(final RegistryKey<T> registry, final Map<NamespacedKey, E> made,
                                                             final java.util.function.Function<TypedKey<T>, B> newBuilder, final java.util.function.Function<B, E> finish) {
        final Map<NamespacedKey, B> builders = new LinkedHashMap<>();
        final WritableRegistry<T, B> writable = new WritableRegistry<T, B>() {
            @Override
            public void registerWith(final TypedKey<T> key, final Consumer<RegistryBuilderFactory<T, B>> consumer) {
                final NamespacedKey name = new NamespacedKey(key.key().namespace(), key.key().value());
                if (builders.containsKey(name) || HostData.get().registry(registry.key().asString()).contains(name.toString())) {
                    throw new IllegalArgumentException(key.key() + " is already registered");
                }
                final List<B> built = new ArrayList<>(1);
                consumer.accept(new RegistryBuilderFactory<T, B>() {
                    @Override
                    public B empty() {
                        final B builder = newBuilder.apply(key);
                        built.clear();
                        built.add(builder);
                        return builder;
                    }

                    @Override
                    public B copyFrom(final TypedKey<T> from) {
                        throw io.papermc.paperrs.host.Unsupported.method("RegistryBuilderFactory#copyFrom");
                    }
                });
                if (built.isEmpty()) {
                    throw new IllegalStateException("no builder was made for " + key.key());
                }
                builders.put(name, built.get(0));
            }

            @Override
            public void register(final TypedKey<T> key, final Consumer<? super B> consumer) {
                this.registerWith(key, factory -> consumer.accept(factory.empty()));
            }
        };
        final class Compose implements RegistryComposeEvent<T, B>, PaperLifecycleEvent {
            @Override
            public RegistryKey<T> registryKey() {
                return registry;
            }

            @Override
            public WritableRegistry<T, B> registry() {
                return writable;
            }

            @Override
            public <V extends Keyed> Tag<V> getOrCreateTag(final TagKey<V> key) {
                return RegistryAdditions.this.tag(key);
            }
        }
        LifecycleEventRunner.INSTANCE.callEvent(HostRegistryEventTypes.<T, B>compose(registry), new Compose());
        this.entryAdded(registry, builders);
        builders.forEach((key, builder) -> {
            try {
                final E entry = finish.apply(builder);
                if (entry instanceof EnchantmentBuilder enchantment) {
                    enchantment.toData(); // everything required is set
                }
                made.put(key, entry);
            } catch (RuntimeException e) {
                LOGGER.log(Level.SEVERE, "Could not add " + key + " to " + registry.key(), e);
            }
        });
    }

    /** Entry add events, for the entries plugins add: vanilla's cannot be changed. */
    @SuppressWarnings("unchecked")
    private <T, B extends RegistryBuilder<T>> void entryAdded(final RegistryKey<T> registry, final Map<NamespacedKey, B> builders) {
        final HostRegistryEventTypes.EntryAdd<T, B> type = HostRegistryEventTypes.entryAdd(registry);
        if (!type.hasHandlers()) {
            return;
        }
        final List<TypedKey<T>> vanilla = HostData.get().registry(registry.key().asString()).stream()
            .map(id -> TypedKey.create((RegistryKey<Keyed>) registry, Key.key(id)))
            .map(key -> (TypedKey<T>) (TypedKey<?>) key)
            .toList();
        type.forEachHandler(null, handler -> {
            final var config = (HostRegistryEventTypes.Configuration<T, B>) handler.config();
            final String plugin = handler.owner().getPluginMeta().getName();
            if (config.filtered() && vanilla.stream().anyMatch(config::matches)) {
                LOGGER.severe(plugin + " changes vanilla entries of " + registry.key() + " as they are added, which Paper-RS does not support");
            } else if (!config.filtered()) {
                LOGGER.warning(plugin + " listens for entries added to " + registry.key() + ": Paper-RS only fires this for entries plugins add, not vanilla's");
            }
        }, handler -> true);
        builders.forEach((name, builder) -> {
            final TypedKey<T> typed = (TypedKey<T>) (TypedKey<?>) TypedKey.create((RegistryKey<Keyed>) registry, name);
            final class Added implements RegistryEntryAddEvent<T, B>, PaperLifecycleEvent {
                @Override
                public RegistryKey<T> registryKey() {
                    return registry;
                }

                @Override
                public B builder() {
                    return builder;
                }

                @Override
                public TypedKey<T> key() {
                    return typed;
                }

                @Override
                public <V extends Keyed> Tag<V> getOrCreateTag(final TagKey<V> key) {
                    return RegistryAdditions.this.tag(key);
                }
            }
            final Added event = new Added();
            type.forEachHandler(event, handler -> {
                try {
                    handler.lifecycleEventHandler().run(event);
                } catch (Throwable t) {
                    LOGGER.log(Level.SEVERE, "A registry handler of " + handler.owner().getPluginMeta().getName() + " failed", t);
                }
            }, handler -> ((HostRegistryEventTypes.Configuration<T, B>) handler.config()).matches(typed));
        });
    }

    /** The post-flatten tag event of a registry. */
    @SuppressWarnings({"unchecked", "rawtypes"})
    private <T extends Keyed> void flattened(final RegistryKey<T> registry) {
        final String id = registry.key().asString();
        final Set<String> entries = new LinkedHashSet<>(HostData.get().registry(id));
        (registry == (RegistryKey) RegistryKey.ENCHANTMENT ? this.enchantments : this.dialogs).keySet().forEach(key -> entries.add(key.toString()));
        final class Registrar implements PostFlattenTagRegistrar<T>, PaperRegistrar<BootstrapContext> {
            @Override
            public RegistryKey<T> registryKey() {
                return registry;
            }

            @Override
            public Map<TagKey<T>, Collection<TypedKey<T>>> getAllTags() {
                final Map<TagKey<T>, Collection<TypedKey<T>>> out = new LinkedHashMap<>();
                for (final String tag : RegistryAdditions.this.tagsOf(registry).keySet()) {
                    final TagKey<T> key = TagKey.create(registry, Key.key(tag));
                    out.put(key, this.getTag(key));
                }
                return out;
            }

            @Override
            public boolean hasTag(final TagKey<T> key) {
                return RegistryAdditions.this.tagsOf(registry).containsKey(key.key().asString());
            }

            @Override
            public Collection<TypedKey<T>> getTag(final TagKey<T> key) {
                final Set<String> values = RegistryAdditions.this.tagsOf(registry).get(key.key().asString());
                if (values == null) {
                    throw new java.util.NoSuchElementException("No tag " + key.key());
                }
                return values.stream().map(value -> TypedKey.create(registry, Key.key(value))).toList();
            }

            @Override
            public void addToTag(final TagKey<T> key, final Collection<TypedKey<T>> values) {
                final List<TypedKey<T>> all = new ArrayList<>(this.hasTag(key) ? this.getTag(key) : List.of());
                all.addAll(values);
                this.setTag(key, all);
            }

            @Override
            public void setTag(final TagKey<T> key, final Collection<TypedKey<T>> values) {
                final Set<String> names = new LinkedHashSet<>();
                for (final TypedKey<T> value : values) {
                    if (!entries.contains(value.key().asString())) {
                        throw new IllegalArgumentException("No " + value.key() + " in " + id);
                    }
                    names.add(value.key().asString());
                }
                RegistryAdditions.this.tagsOf(registry).put(key.key().asString(), names);
                RegistryAdditions.this.changedTags.computeIfAbsent(registry, k -> new LinkedHashSet<>()).add(key.key().asString());
            }

            @Override
            public void setCurrentContext(final @Nullable BootstrapContext context) {
            }
        }
        LifecycleEventRunner.INSTANCE.callReloadableRegistrarEvent((io.papermc.paper.plugin.lifecycle.event.types.LifecycleEventType) LifecycleEvents.TAGS.postFlatten(registry),
            new Registrar(), BootstrapContext.class, ReloadableRegistrarEvent.Cause.INITIAL);
    }

    private static List<Object> expand(final Object holders, final Map<String, ? extends Collection<String>> tags) {
        final List<Object> out = new ArrayList<>();
        if (holders instanceof com.google.gson.JsonPrimitive text && text.getAsString().startsWith("#")) {
            final Collection<String> named = tags.get(text.getAsString().substring(1));
            if (named != null) {
                out.addAll(named);
            }
        } else if (holders instanceof com.google.gson.JsonArray list) {
            list.forEach(e -> out.add(e.getAsString()));
        }
        return out;
    }

    private void publish(final BiFunction<String, Map<String, Object>, Object> server) {
        final List<Object> enchantmentData = new ArrayList<>();
        this.enchantments.forEach((key, builder) -> enchantmentData.add(List.of(key.toString(), builder.toData().toString())));
        final List<Object> dialogData = new ArrayList<>();
        this.dialogs.forEach((key, dialog) -> {
            final HostDialogs.Inline registered = new HostDialogs.Inline(key, dialog.base(), dialog.type());
            this.dialogs.put(key, registered);
            dialogData.add(List.of(key.toString(), DialogJson.of(registered).toString()));
        });
        final Map<String, Object> changed = new LinkedHashMap<>();
        this.changedTags.forEach((registry, names) -> {
            final Map<String, Object> of = new LinkedHashMap<>();
            names.forEach(name -> of.put(name, new ArrayList<Object>(this.tagsOf(registry).get(name))));
            changed.put(registry.key().asString(), of);
        });
        final Map<String, Object> answer = Values.map(server.apply("registry.apply", Values.of("enchantment", enchantmentData, "dialog", dialogData, "tags", changed)));

        final HostRegistryAccess access = HostRegistryAccess.instance();
        final HostData data = HostData.get();
        final List<String> enchantmentKeys = Values.list(answer.get("enchantment")).stream().map(String::valueOf).toList();
        final List<String> dialogKeys = Values.list(answer.get("dialog")).stream().map(String::valueOf).toList();
        // The registries read HostData's lists when they are made: make them first.
        final HostRegistry<?> enchantmentRegistry = (HostRegistry<?>) access.getRegistry(RegistryKey.ENCHANTMENT);
        final HostRegistry<Dialog> dialogRegistry = (HostRegistry<Dialog>) access.getRegistry(RegistryKey.DIALOG);
        data.add(RegistryKey.ENCHANTMENT.key().asString(), enchantmentKeys);
        data.add(RegistryKey.DIALOG.key().asString(), dialogKeys);
        enchantmentRegistry.add(enchantmentKeys);
        dialogRegistry.add(dialogKeys);
        this.changedTags.forEach((registry, names) -> {
            for (final String name : names) {
                final List<String> values = List.copyOf(this.tagsOf(registry).get(name));
                data.setTag(registry.key().asString(), name, values);
                ((HostRegistry<?>) access.getRegistry((RegistryKey<Keyed>) registry)).setTag(name, values);
            }
        });
        this.dialogs.forEach((key, dialog) -> {
            if (dialogKeys.contains(key.toString())) {
                dialogRegistry.put(key, dialog);
            }
        });

        HostEnchantment.setInfo(Values.map(answer.get("enchantments")));
        final Map<String, Set<String>> enchantmentTags = this.tagsOf(RegistryKey.ENCHANTMENT);
        final Map<String, List<String>> itemTags = data.tags("minecraft:item");
        for (final String key : enchantmentKeys) {
            final NamespacedKey name = NamespacedKey.fromString(key);
            final EnchantmentBuilder builder = this.enchantments.get(name);
            final JsonObject json = builder == null ? null : builder.toData();
            HostEnchantment.addInfo(key, Values.of(
                "max_level", builder == null ? 255 : builder.maxLevel(),
                "curse", enchantmentTags.getOrDefault("minecraft:curse", Set.of()).contains(key),
                "treasure", enchantmentTags.getOrDefault("minecraft:treasure", Set.of()).contains(key),
                "exclusive_set", json == null ? List.of() : expand(json.get("exclusive_set"), enchantmentTags),
                "supported_items", json == null ? List.of() : expand(json.get("supported_items"), itemTags)),
                builder == null ? net.kyori.adventure.text.Component.text(key) : builder.description());
        }
    }
}
