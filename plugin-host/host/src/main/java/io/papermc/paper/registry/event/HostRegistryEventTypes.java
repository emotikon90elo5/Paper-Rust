package io.papermc.paper.registry.event;

import io.papermc.paper.plugin.bootstrap.BootstrapContext;
import io.papermc.paper.plugin.lifecycle.event.handler.LifecycleEventHandler;
import io.papermc.paper.plugin.lifecycle.event.handler.configuration.AbstractLifecycleEventHandlerConfiguration;
import io.papermc.paper.plugin.lifecycle.event.handler.configuration.PrioritizedLifecycleEventHandlerConfigurationImpl;
import io.papermc.paper.plugin.lifecycle.event.types.LifecycleEventType;
import io.papermc.paper.plugin.lifecycle.event.types.PrioritizableLifecycleEventType;
import io.papermc.paper.registry.RegistryBuilder;
import io.papermc.paper.registry.RegistryKey;
import io.papermc.paper.registry.TypedKey;
import io.papermc.paper.registry.event.type.RegistryEntryAddConfiguration;
import io.papermc.paper.registry.event.type.RegistryEntryAddEventType;
import io.papermc.paperrs.host.Unsupported;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;
import java.util.function.Predicate;

/**
 * The registry events' lifecycle types. Plugins can add entries to the enchantment and
 * dialog registries; a handler for any other registry is refused when it is registered.
 *
 * <p>(In the API's package because the interface it implements is not public. The API finds
 * it through {@code META-INF/services}.)
 */
public final class HostRegistryEventTypes implements RegistryEventTypeProvider {
    private static final Set<RegistryKey<?>> EXTENSIBLE = Set.of(RegistryKey.ENCHANTMENT, RegistryKey.DIALOG);
    private static final Map<RegistryKey<?>, Compose<?, ?>> COMPOSE = new ConcurrentHashMap<>();
    private static final Map<RegistryKey<?>, EntryAdd<?, ?>> ENTRY_ADD = new ConcurrentHashMap<>();

    private static void requireExtensible(final RegistryKey<?> key) {
        if (!EXTENSIBLE.contains(key)) {
            throw Unsupported.feature("Registry events of " + key.key() + " (only enchantments and dialogs can be added)");
        }
    }

    /** {@code RegistryEvents.X.compose()}. */
    public static final class Compose<T, B extends RegistryBuilder<T>> extends PrioritizableLifecycleEventType.Simple<BootstrapContext, RegistryComposeEvent<T, B>> {
        private final RegistryKey<T> registryKey;

        private Compose(final RegistryKey<T> registryKey) {
            super("registry_compose / " + registryKey.key().asString(), BootstrapContext.class);
            this.registryKey = registryKey;
        }

        @Override
        protected void register(final BootstrapContext owner, final AbstractLifecycleEventHandlerConfiguration<BootstrapContext, RegistryComposeEvent<T, B>> config) {
            requireExtensible(this.registryKey);
            super.register(owner, config);
        }
    }

    /** A handler of an entry add event, with its filter. */
    public static final class Configuration<T, B extends RegistryBuilder<T>>
        extends PrioritizedLifecycleEventHandlerConfigurationImpl<BootstrapContext, RegistryEntryAddEvent<T, B>>
        implements RegistryEntryAddConfiguration<T> {
        private Predicate<TypedKey<T>> filter = key -> true;
        private boolean filtered;

        private Configuration(final LifecycleEventHandler<? super RegistryEntryAddEvent<T, B>> handler, final EntryAdd<T, B> type) {
            super(handler, type);
        }

        public boolean matches(final TypedKey<T> key) {
            return this.filter.test(key);
        }

        public boolean filtered() {
            return this.filtered;
        }

        @Override
        public RegistryEntryAddConfiguration<T> filter(final Predicate<TypedKey<T>> filter) {
            this.filter = filter;
            this.filtered = true;
            return this;
        }

        @Override
        public Configuration<T, B> priority(final int priority) {
            super.priority(priority);
            return this;
        }

        @Override
        public Configuration<T, B> monitor() {
            super.monitor();
            return this;
        }
    }

    /** {@code RegistryEvents.X.entryAdd()}. */
    public static final class EntryAdd<T, B extends RegistryBuilder<T>>
        extends PrioritizableLifecycleEventType<BootstrapContext, RegistryEntryAddEvent<T, B>, RegistryEntryAddConfiguration<T>>
        implements RegistryEntryAddEventType<T, B> {
        private final RegistryKey<T> registryKey;

        private EntryAdd(final RegistryKey<T> registryKey) {
            super("registry_entry_add / " + registryKey.key().asString(), BootstrapContext.class);
            this.registryKey = registryKey;
        }

        @Override
        public RegistryEntryAddConfiguration<T> newHandler(final LifecycleEventHandler<? super RegistryEntryAddEvent<T, B>> handler) {
            return new Configuration<>(handler, this);
        }

        @Override
        protected void register(final BootstrapContext owner, final AbstractLifecycleEventHandlerConfiguration<BootstrapContext, RegistryEntryAddEvent<T, B>> config) {
            requireExtensible(this.registryKey);
            super.register(owner, config);
        }
    }

    @SuppressWarnings("unchecked")
    public static <T, B extends RegistryBuilder<T>> Compose<T, B> compose(final RegistryKey<T> key) {
        return (Compose<T, B>) COMPOSE.computeIfAbsent(key, k -> new Compose<T, B>(key));
    }

    @SuppressWarnings("unchecked")
    public static <T, B extends RegistryBuilder<T>> EntryAdd<T, B> entryAdd(final RegistryKey<T> key) {
        return (EntryAdd<T, B>) ENTRY_ADD.computeIfAbsent(key, k -> new EntryAdd<T, B>(key));
    }

    @Override
    public <T, B extends RegistryBuilder<T>> RegistryEntryAddEventType<T, B> registryEntryAdd(final RegistryEventProvider<T, B> provider) {
        return entryAdd(provider.registryKey());
    }

    @Override
    public <T, B extends RegistryBuilder<T>> LifecycleEventType.Prioritizable<BootstrapContext, RegistryComposeEvent<T, B>> registryCompose(final RegistryEventProvider<T, B> provider) {
        return compose(provider.registryKey());
    }
}
