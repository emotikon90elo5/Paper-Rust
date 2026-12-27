package io.papermc.paperrs.host;

import com.destroystokyo.paper.profile.PlayerProfile;
import com.destroystokyo.paper.profile.ProfileProperty;
import io.papermc.paperrs.host.stub.AbstractPlayerProfile;
import java.nio.charset.StandardCharsets;
import java.util.Collection;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.Set;
import java.util.UUID;
import java.util.concurrent.CompletableFuture;
import org.bukkit.Bukkit;
import org.bukkit.OfflinePlayer;
import org.bukkit.craftbukkit.CraftServer;
import org.jetbrains.annotations.Nullable;

/** A game profile: name, id and properties (the skin). Profiles are never looked up remotely. */
public final class HostPlayerProfile extends AbstractPlayerProfile {
    private @Nullable UUID id;
    private @Nullable String name;
    private final Map<String, ProfileProperty> properties = new LinkedHashMap<>();

    public HostPlayerProfile(final @Nullable UUID id, final @Nullable String name) {
        this.id = id;
        this.name = name;
    }

    @Override
    public @Nullable UUID getId() {
        return this.id;
    }

    @Override
    public @Nullable UUID getUniqueId() {
        return this.id;
    }

    @Override
    public @Nullable UUID setId(final @Nullable UUID id) {
        final UUID old = this.id;
        this.id = id;
        return old;
    }

    @Override
    public @Nullable String getName() {
        return this.name;
    }

    @Override
    public @Nullable String setName(final @Nullable String name) {
        final String old = this.name;
        this.name = name;
        return old;
    }

    @Override
    public Set<ProfileProperty> getProperties() {
        return Set.copyOf(this.properties.values());
    }

    @Override
    public boolean hasProperty(final String property) {
        return this.properties.containsKey(property);
    }

    @Override
    public void setProperty(final ProfileProperty property) {
        this.properties.put(property.getName(), property);
    }

    @Override
    public void setProperties(final Collection<ProfileProperty> properties) {
        properties.forEach(this::setProperty);
    }

    @Override
    public boolean removeProperty(final String property) {
        return this.properties.remove(property) != null;
    }

    @Override
    public void clearProperties() {
        this.properties.clear();
    }

    @Override
    public boolean isComplete() {
        return this.id != null && this.name != null && !this.name.isBlank();
    }

    private static CraftServer server() {
        return (CraftServer) Bukkit.getServer();
    }

    @Override
    public boolean completeFromCache() {
        return this.completeFromCache(false, server().getServerConfig().isProxyOnlineMode());
    }

    @Override
    public boolean completeFromCache(final boolean onlineMode) {
        return this.completeFromCache(false, onlineMode);
    }

    /**
     * As Paper's {@code CraftPlayerProfile}: a missing id is that of the player the server knows
     * by the name, or without online mode the name's offline id; a missing name is the one the
     * server knows for the id. Mojang is not asked, whatever {@code lookupUUID} says.
     */
    @Override
    public boolean completeFromCache(final boolean lookupUUID, final boolean onlineMode) {
        if (this.id == null && this.name != null && !this.name.isBlank()) {
            if (!onlineMode) {
                this.id = UUID.nameUUIDFromBytes(("OfflinePlayer:" + this.name).getBytes(StandardCharsets.UTF_8));
            } else if (server().getOfflinePlayerIfCached(this.name) instanceof OfflinePlayer known) {
                this.id = known.getUniqueId();
                this.name = known.getName() != null ? known.getName() : this.name;
            }
        }
        if (this.id != null && (this.name == null || this.name.isBlank())) {
            this.name = server().getOfflinePlayer(this.id).getName();
        }
        return this.isComplete();
    }

    @Override
    public boolean complete(final boolean textures) {
        return this.complete(textures, server().getServerConfig().isProxyOnlineMode());
    }

    /** With textures only if the profile has them already: they are not fetched. */
    @Override
    public boolean complete(final boolean textures, final boolean onlineMode) {
        return this.completeFromCache(true, onlineMode) && (!onlineMode || !textures || this.hasTextures());
    }

    @Override
    public CompletableFuture<PlayerProfile> update() {
        return CompletableFuture.completedFuture(this.clone());
    }

    @Override
    public PlayerProfile clone() {
        final HostPlayerProfile copy = new HostPlayerProfile(this.id, this.name);
        copy.properties.putAll(this.properties);
        return copy;
    }

    @Override
    public Map<String, Object> serialize() {
        final Map<String, Object> out = new LinkedHashMap<>();
        if (this.id != null) {
            out.put("uniqueId", this.id.toString());
        }
        if (this.name != null) {
            out.put("name", this.name);
        }
        return out;
    }

    @Override
    public boolean equals(final Object o) {
        return o instanceof HostPlayerProfile p && java.util.Objects.equals(p.id, this.id) && java.util.Objects.equals(p.name, this.name);
    }

    @Override
    public int hashCode() {
        return java.util.Objects.hash(this.id, this.name);
    }

    @Override
    public String toString() {
        return "HostPlayerProfile{id=" + this.id + ", name=" + this.name + "}";
    }
}
