package io.papermc.paperrs.host.dialog;

import io.papermc.paper.connection.PlayerCommonConnection;
import io.papermc.paper.dialog.DialogResponseView;
import io.papermc.paper.event.player.PlayerCustomClickEvent;
import net.kyori.adventure.key.Key;
import net.kyori.adventure.nbt.api.BinaryTagHolder;
import org.jetbrains.annotations.Nullable;

/** {@link PlayerCustomClickEvent}, which the API leaves abstract. */
public final class HostCustomClickEvent extends PlayerCustomClickEvent {
    private final @Nullable BinaryTagHolder tag;
    private final @Nullable DialogResponseView response;

    public HostCustomClickEvent(final Key id, final PlayerCommonConnection connection, final @Nullable BinaryTagHolder tag, final @Nullable DialogResponseView response) {
        super(id, connection);
        this.tag = tag;
        this.response = response;
    }

    @Override
    public @Nullable BinaryTagHolder getTag() {
        return this.tag;
    }

    @Override
    public @Nullable DialogResponseView getDialogResponseView() {
        return this.response;
    }
}
