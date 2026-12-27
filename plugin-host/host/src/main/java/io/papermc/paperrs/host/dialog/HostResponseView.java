package io.papermc.paperrs.host.dialog;

import io.papermc.paper.dialog.DialogResponseView;
import java.util.Map;
import net.kyori.adventure.nbt.api.BinaryTagHolder;
import org.jetbrains.annotations.Nullable;

/** What a dialog's inputs held when its button was clicked: the tag the client sent. */
public record HostResponseView(BinaryTagHolder payload, Map<String, Object> fields) implements DialogResponseView {
    static final HostResponseView EMPTY = new HostResponseView(BinaryTagHolder.binaryTagHolder("{}"), Map.of());

    @Override
    public @Nullable String getText(final String key) {
        return this.fields.get(key) instanceof String text ? text : null;
    }

    @Override
    public @Nullable Boolean getBoolean(final String key) {
        return this.fields.get(key) instanceof Number number ? number.longValue() != 0 : null;
    }

    @Override
    public @Nullable Float getFloat(final String key) {
        return this.fields.get(key) instanceof Number number ? number.floatValue() : null;
    }
}
