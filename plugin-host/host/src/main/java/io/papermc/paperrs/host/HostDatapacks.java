package io.papermc.paperrs.host;

import io.papermc.paper.datapack.Datapack;
import io.papermc.paper.datapack.DatapackManager;
import io.papermc.paper.datapack.DatapackSource;
import java.util.Collection;
import java.util.List;
import java.util.Set;
import net.kyori.adventure.text.Component;
import net.kyori.adventure.text.event.HoverEvent;
import net.kyori.adventure.text.format.NamedTextColor;
import org.bukkit.FeatureFlag;
import org.jetbrains.annotations.Nullable;

/** The server's data packs: only the game's own data, since the server reads no others. */
public final class HostDatapacks implements DatapackManager {
    private static final Datapack VANILLA = new Vanilla();

    /** The server has nothing to read again. */
    @Override
    public void refreshPacks() {
    }

    @Override
    public @Nullable Datapack getPack(final String name) {
        return VANILLA.getName().equals(name) ? VANILLA : null;
    }

    @Override
    public Collection<Datapack> getPacks() {
        return List.of(VANILLA);
    }

    @Override
    public Collection<Datapack> getEnabledPacks() {
        return List.of(VANILLA);
    }

    private static final class Vanilla implements Datapack {
        @Override
        public String getName() {
            return "vanilla";
        }

        @Override
        public Component getTitle() {
            return Component.translatable("dataPack.vanilla.name");
        }

        @Override
        public Component getDescription() {
            return Component.translatable("dataPack.vanilla.description");
        }

        @Override
        public boolean isRequired() {
            return false;
        }

        @Override
        public Compatibility getCompatibility() {
            return Compatibility.COMPATIBLE;
        }

        @Override
        public Set<FeatureFlag> getRequiredFeatures() {
            return Set.of(FeatureFlag.VANILLA);
        }

        @Override
        public DatapackSource getSource() {
            return DatapackSource.BUILT_IN;
        }

        @Override
        public boolean isEnabled() {
            return true;
        }

        @Override
        public void setEnabled(final boolean enabled) {
            if (!enabled) {
                throw Unsupported.method("Datapack#setEnabled(false)");
            }
        }

        /** {@code Pack.getChatLink}: the name in brackets, its title and description when hovered. */
        @Override
        public Component computeDisplayName() {
            return Component.text("[" + this.getName() + "]", NamedTextColor.GREEN).insertion(this.getName())
                .hoverEvent(HoverEvent.showText(this.getTitle().append(Component.newline()).append(this.getDescription())));
        }
    }
}
