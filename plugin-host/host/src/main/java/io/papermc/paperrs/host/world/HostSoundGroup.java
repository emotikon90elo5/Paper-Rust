package io.papermc.paperrs.host.world;

import io.papermc.paperrs.host.data.HostData;
import java.util.Map;
import java.util.Objects;
import java.util.concurrent.ConcurrentHashMap;
import org.bukkit.NamespacedKey;
import org.bukkit.Registry;
import org.bukkit.Sound;
import org.bukkit.SoundGroup;

/** {@code BlockData#getSoundGroup} ({@code CraftSoundGroup}): one object per sound type. */
final class HostSoundGroup implements SoundGroup {
    private static final Map<HostData.SoundInfo, HostSoundGroup> GROUPS = new ConcurrentHashMap<>();

    private final HostData.SoundInfo info;

    private HostSoundGroup(final HostData.SoundInfo info) {
        this.info = info;
    }

    static SoundGroup of(final HostData.SoundInfo info) {
        return GROUPS.computeIfAbsent(info, HostSoundGroup::new);
    }

    private static Sound sound(final String key) {
        return Objects.requireNonNull(Registry.SOUNDS.get(Objects.requireNonNull(NamespacedKey.fromString(key))), key);
    }

    @Override
    public float getVolume() {
        return this.info.volume();
    }

    @Override
    public float getPitch() {
        return this.info.pitch();
    }

    @Override
    public Sound getBreakSound() {
        return sound(this.info.breakSound());
    }

    @Override
    public Sound getStepSound() {
        return sound(this.info.stepSound());
    }

    @Override
    public Sound getPlaceSound() {
        return sound(this.info.placeSound());
    }

    @Override
    public Sound getHitSound() {
        return sound(this.info.hitSound());
    }

    @Override
    public Sound getFallSound() {
        return sound(this.info.fallSound());
    }
}
