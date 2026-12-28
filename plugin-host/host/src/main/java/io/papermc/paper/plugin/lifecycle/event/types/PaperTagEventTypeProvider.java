package io.papermc.paper.plugin.lifecycle.event.types;

import io.papermc.paper.plugin.bootstrap.BootstrapContext;
import io.papermc.paper.plugin.lifecycle.event.handler.configuration.AbstractLifecycleEventHandlerConfiguration;
import io.papermc.paper.plugin.lifecycle.event.registrar.ReloadableRegistrarEvent;
import io.papermc.paper.registry.RegistryKey;
import io.papermc.paper.tag.PostFlattenTagRegistrar;
import io.papermc.paper.tag.PreFlattenTagRegistrar;
import io.papermc.paperrs.host.Unsupported;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Tag lifecycle event types, one per registry.
 *
 * <p>Paper-RS replacement for Paper's class of the same name. The post-flatten events of the
 * enchantment and dialog registries fire; a handler for any other is refused when it is
 * registered. The server only has flattened tags (so no pre-flatten events), and reads
 * some of the block and item tags when it starts.
 */
public final class PaperTagEventTypeProvider implements TagEventTypeProvider {
    private final Map<RegistryKey<?>, Object> preFlatten = new ConcurrentHashMap<>();
    private final Map<RegistryKey<?>, Object> postFlatten = new ConcurrentHashMap<>();

    private static final class Type<E extends io.papermc.paper.plugin.lifecycle.event.LifecycleEvent> extends PrioritizableLifecycleEventType.Simple<BootstrapContext, E> {
        private final String unsupported;

        private Type(final String name, final String unsupported) {
            super(name, BootstrapContext.class);
            this.unsupported = unsupported;
        }

        @Override
        protected void register(final BootstrapContext owner, final AbstractLifecycleEventHandlerConfiguration<BootstrapContext, E> config) {
            if (this.unsupported != null) {
                throw Unsupported.feature(this.unsupported);
            }
            super.register(owner, config);
        }
    }

    @Override
    @SuppressWarnings("unchecked")
    public <T> LifecycleEventType.Prioritizable<BootstrapContext, ReloadableRegistrarEvent<PreFlattenTagRegistrar<T>>> preFlatten(final RegistryKey<T> registryKey) {
        return (LifecycleEventType.Prioritizable<BootstrapContext, ReloadableRegistrarEvent<PreFlattenTagRegistrar<T>>>) this.preFlatten.computeIfAbsent(registryKey,
            key -> new Type<ReloadableRegistrarEvent<PreFlattenTagRegistrar<T>>>("tags_pre_flatten / " + key.key().asString(),
                "Pre-flatten tag events (use the post-flatten events)"));
    }

    @Override
    @SuppressWarnings("unchecked")
    public <T> LifecycleEventType.Prioritizable<BootstrapContext, ReloadableRegistrarEvent<PostFlattenTagRegistrar<T>>> postFlatten(final RegistryKey<T> registryKey) {
        final boolean supported = registryKey == RegistryKey.ENCHANTMENT || registryKey == RegistryKey.DIALOG;
        return (LifecycleEventType.Prioritizable<BootstrapContext, ReloadableRegistrarEvent<PostFlattenTagRegistrar<T>>>) this.postFlatten.computeIfAbsent(registryKey,
            key -> new Type<ReloadableRegistrarEvent<PostFlattenTagRegistrar<T>>>("tags_post_flatten / " + key.key().asString(),
                supported ? null : "Changing the tags of " + key.key() + " (only those of enchantments and dialogs can be changed)"));
    }
}
