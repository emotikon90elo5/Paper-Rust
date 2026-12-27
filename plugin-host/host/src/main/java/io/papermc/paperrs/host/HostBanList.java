package io.papermc.paperrs.host;

import com.destroystokyo.paper.profile.PlayerProfile;
import com.google.common.base.Preconditions;
import com.google.common.net.InetAddresses;
import io.papermc.paperrs.host.bridge.Values;
import java.net.InetAddress;
import java.text.ParseException;
import java.text.SimpleDateFormat;
import java.time.Duration;
import java.time.Instant;
import java.util.Date;
import java.util.LinkedHashSet;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.UUID;
import org.bukkit.BanEntry;
import org.bukkit.BanList;
import org.bukkit.ban.IpBanList;
import org.bukkit.ban.ProfileBanList;
import org.bukkit.craftbukkit.CraftServer;
import org.jetbrains.annotations.Nullable;

/**
 * A ban list of the server ({@code banned-players.json} or {@code banned-ips.json}), as
 * CraftProfileBanList and CraftIpBanList: each question asks the server, whose lists commands
 * change too. Banning does not kick (as on Paper).
 */
public abstract class HostBanList<T> implements BanList<T> {
    private static final String FOREVER = "forever";

    protected final CraftServer server;

    protected HostBanList(final CraftServer server) {
        this.server = server;
    }

    /** What the server calls a target ({@code ip}, or {@code uuid} and {@code name}), or null if there is no such target. */
    protected abstract @Nullable Map<String, Object> key(T target);

    protected abstract @Nullable Map<String, Object> keyOf(String target);

    protected abstract T target(Map<String, Object> ban);

    private static SimpleDateFormat format() {
        return new SimpleDateFormat("yyyy-MM-dd HH:mm:ss Z", Locale.ROOT);
    }

    private static @Nullable Date date(final @Nullable String text) {
        if (text == null || text.equalsIgnoreCase(FOREVER)) {
            return null;
        }
        try {
            return format().parse(text);
        } catch (ParseException e) {
            return null;
        }
    }

    private Entry<T> entry(final Map<String, Object> ban) {
        return new Entry<>(this, ban);
    }

    private @Nullable Entry<T> find(final @Nullable Map<String, Object> key) {
        return key != null && this.server.call("server.ban_of", key) instanceof Map<?, ?> ban ? this.entry(Values.map(ban)) : null;
    }

    private @Nullable Entry<T> add(final @Nullable Map<String, Object> key, final @Nullable String reason, final @Nullable Date expires, final @Nullable String source) {
        if (key == null) {
            return null;
        }
        if (reason != null && !reason.isBlank()) {
            key.put("reason", reason);
        }
        if (source != null && !source.isBlank()) {
            key.put("source", source);
        }
        if (expires != null) {
            key.put("expires", format().format(expires));
        }
        return this.entry(Values.map(this.server.call("server.put_ban", key)));
    }

    protected final void remove(final @Nullable Map<String, Object> key) {
        if (key != null) {
            this.server.call("server.pardon", key);
        }
    }

    private static @Nullable Date after(final @Nullable Duration duration) {
        return duration == null ? null : Date.from(Instant.now().plus(duration));
    }

    @Override
    @SuppressWarnings("unchecked")
    public <E extends BanEntry<? super T>> @Nullable E getBanEntry(final String target) {
        Preconditions.checkArgument(target != null, "Target cannot be null");
        return (E) this.find(this.keyOf(target));
    }

    @Override
    public @Nullable BanEntry<T> getBanEntry(final T target) {
        Preconditions.checkArgument(target != null, "Target cannot be null");
        return this.find(this.key(target));
    }

    @Override
    @SuppressWarnings("unchecked")
    public <E extends BanEntry<? super T>> @Nullable E addBan(final String target, final @Nullable String reason, final @Nullable Date expires, final @Nullable String source) {
        Preconditions.checkArgument(target != null, "Ban target cannot be null");
        return (E) this.add(this.keyOf(target), reason, expires, source);
    }

    @Override
    public @Nullable BanEntry<T> addBan(final T target, final @Nullable String reason, final @Nullable Date expires, final @Nullable String source) {
        Preconditions.checkArgument(target != null, "Ban target cannot be null");
        return this.add(this.key(target), reason, expires, source);
    }

    @Override
    public @Nullable BanEntry<T> addBan(final T target, final @Nullable String reason, final @Nullable Instant expires, final @Nullable String source) {
        return this.addBan(target, reason, expires == null ? null : Date.from(expires), source);
    }

    @Override
    public @Nullable BanEntry<T> addBan(final T target, final @Nullable String reason, final @Nullable Duration duration, final @Nullable String source) {
        return this.addBan(target, reason, after(duration), source);
    }

    private Set<Entry<T>> all() {
        final Set<Entry<T>> out = new LinkedHashSet<>();
        for (final Object ban : Values.list(this.server.call("server.bans", Values.of("ips", this instanceof Ip)))) {
            out.add(this.entry(Values.map(ban)));
        }
        return out;
    }

    @Override
    @SuppressWarnings("rawtypes")
    public Set<BanEntry> getBanEntries() {
        return Set.copyOf(this.all());
    }

    @Override
    @SuppressWarnings("unchecked")
    public <E extends BanEntry<? super T>> Set<E> getEntries() {
        return (Set<E>) Set.copyOf(this.all());
    }

    @Override
    public boolean isBanned(final T target) {
        return this.getBanEntry(target) != null;
    }

    @Override
    public boolean isBanned(final String target) {
        Preconditions.checkArgument(target != null, "Target cannot be null");
        return this.find(this.keyOf(target)) != null;
    }

    @Override
    public void pardon(final T target) {
        Preconditions.checkArgument(target != null, "Target cannot be null");
        this.remove(this.key(target));
    }

    @Override
    public void pardon(final String target) {
        Preconditions.checkArgument(target != null, "Target cannot be null");
        this.remove(this.keyOf(target));
    }

    /** Banned players. */
    public static final class Profiles extends HostBanList<PlayerProfile> implements ProfileBanList {
        public Profiles(final CraftServer server) {
            super(server);
        }

        /** A profile without an id is looked up by its name. */
        private @Nullable Map<String, Object> profileKey(final org.bukkit.profile.PlayerProfile profile) {
            Preconditions.checkArgument(profile != null, "Target cannot be null");
            final UUID id = profile.getUniqueId();
            if (id == null) {
                return profile.getName() == null ? null : this.keyOf(profile.getName());
            }
            return Values.of("uuid", id.toString(), "name", profile.getName());
        }

        @Override
        protected @Nullable Map<String, Object> key(final PlayerProfile target) {
            return this.profileKey(target);
        }

        /** An id, or a name: of a player the server knows, or on an offline-mode server anyone. */
        @Override
        protected @Nullable Map<String, Object> keyOf(final String target) {
            try {
                return Values.of("uuid", UUID.fromString(target).toString());
            } catch (IllegalArgumentException e) {
                final Object info = this.server.call("offline.get", Values.of("name", target, "cached_only", this.server.getOnlineMode()));
                return info instanceof Map<?, ?> known ? Values.of("uuid", known.get("uuid"), "name", known.get("name")) : null;
            }
        }

        @Override
        protected PlayerProfile target(final Map<String, Object> ban) {
            return new HostPlayerProfile(Values.uuid(ban, "uuid"), Values.str(ban, "name", null));
        }

        @SuppressWarnings("unchecked")
        private <E extends BanEntry<? super PlayerProfile>> @Nullable E ban(final org.bukkit.profile.PlayerProfile target, final @Nullable String reason, final @Nullable Date expires, final @Nullable String source) {
            return (E) super.add(this.profileKey(target), reason, expires, source);
        }

        @Override
        public <E extends BanEntry<? super PlayerProfile>> @Nullable E addBan(final org.bukkit.profile.PlayerProfile target, final @Nullable String reason, final @Nullable Date expires, final @Nullable String source) {
            return this.ban(target, reason, expires, source);
        }

        @Override
        public @Nullable BanEntry<PlayerProfile> addBan(final PlayerProfile target, final @Nullable String reason, final @Nullable Date expires, final @Nullable String source) {
            return super.addBan(target, reason, expires, source);
        }

        @Override
        public <E extends BanEntry<? super PlayerProfile>> @Nullable E addBan(final org.bukkit.profile.PlayerProfile target, final @Nullable String reason, final @Nullable Instant expires, final @Nullable String source) {
            return this.ban(target, reason, expires == null ? null : Date.from(expires), source);
        }

        @Override
        public <E extends BanEntry<? super PlayerProfile>> @Nullable E addBan(final org.bukkit.profile.PlayerProfile target, final @Nullable String reason, final @Nullable Duration duration, final @Nullable String source) {
            return this.ban(target, reason, after(duration), source);
        }

        @Override
        @SuppressWarnings("unchecked")
        public <E extends BanEntry<? super PlayerProfile>> @Nullable E getBanEntry(final org.bukkit.profile.PlayerProfile target) {
            return (E) super.find(this.profileKey(target));
        }

        @Override
        public boolean isBanned(final org.bukkit.profile.PlayerProfile target) {
            return super.find(this.profileKey(target)) != null;
        }

        @Override
        public void pardon(final org.bukkit.profile.PlayerProfile target) {
            this.remove(this.profileKey(target));
        }
    }

    /** Banned addresses. */
    public static final class Ip extends HostBanList<InetAddress> implements IpBanList {
        public Ip(final CraftServer server) {
            super(server);
        }

        @Override
        protected Map<String, Object> key(final InetAddress target) {
            return Values.of("ip", InetAddresses.toAddrString(target));
        }

        @Override
        protected Map<String, Object> keyOf(final String target) {
            Preconditions.checkArgument(InetAddresses.isInetAddress(target), "%s is not an IP address", target);
            return this.key(InetAddresses.forString(target));
        }

        @Override
        protected InetAddress target(final Map<String, Object> ban) {
            return InetAddresses.forString(Values.str(ban, "ip"));
        }
    }

    /** A ban as it was when asked for; changes to it go to the server with {@link #save}. */
    private static final class Entry<T> implements BanEntry<T> {
        private final HostBanList<T> list;
        private final Map<String, Object> ban;

        Entry(final HostBanList<T> list, final Map<String, Object> ban) {
            this.list = list;
            this.ban = ban;
        }

        @Override
        public String getTarget() {
            return Values.str(this.ban, this.list instanceof Ip ? "ip" : "name", "");
        }

        @Override
        public T getBanTarget() {
            return this.list.target(this.ban);
        }

        @Override
        public Date getCreated() {
            final Date created = date(Values.str(this.ban, "created", null));
            return created == null ? new Date() : created;
        }

        @Override
        public void setCreated(final Date created) {
            this.ban.put("created", format().format(created));
        }

        @Override
        public String getSource() {
            return Values.str(this.ban, "source", "");
        }

        @Override
        public void setSource(final String source) {
            this.ban.put("source", source);
        }

        @Override
        public @Nullable Date getExpiration() {
            return date(Values.str(this.ban, "expires", null));
        }

        @Override
        public void setExpiration(final @Nullable Date expiration) {
            this.ban.put("expires", expiration == null ? FOREVER : format().format(expiration));
        }

        @Override
        public @Nullable String getReason() {
            return Values.str(this.ban, "reason", null);
        }

        @Override
        public void setReason(final @Nullable String reason) {
            this.ban.put("reason", reason);
        }

        @Override
        public void save() {
            this.list.server.call("server.put_ban", this.ban);
        }

        @Override
        public void remove() {
            this.list.remove(this.ban);
        }

        @Override
        public boolean equals(final Object other) {
            return other instanceof Entry<?> entry && this.ban.equals(entry.ban);
        }

        @Override
        public int hashCode() {
            return this.ban.hashCode();
        }
    }
}
