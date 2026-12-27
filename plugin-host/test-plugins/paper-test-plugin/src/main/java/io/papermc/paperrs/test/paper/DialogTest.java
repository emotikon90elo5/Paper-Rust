package io.papermc.paperrs.test.paper;

import io.papermc.paper.command.brigadier.BasicCommand;
import io.papermc.paper.command.brigadier.CommandSourceStack;
import io.papermc.paper.connection.PlayerGameConnection;
import io.papermc.paper.dialog.Dialog;
import io.papermc.paper.dialog.DialogResponseView;
import io.papermc.paper.event.player.PlayerCustomClickEvent;
import io.papermc.paper.registry.RegistryKey;
import io.papermc.paper.registry.data.dialog.ActionButton;
import io.papermc.paper.registry.data.dialog.DialogBase;
import io.papermc.paper.registry.data.dialog.action.DialogAction;
import io.papermc.paper.registry.data.dialog.body.DialogBody;
import io.papermc.paper.registry.data.dialog.input.DialogInput;
import io.papermc.paper.registry.data.dialog.input.SingleOptionDialogInput;
import io.papermc.paper.registry.data.dialog.type.DialogType;
import io.papermc.paper.registry.set.RegistrySet;
import java.util.List;
import net.kyori.adventure.key.Key;
import net.kyori.adventure.nbt.api.BinaryTagHolder;
import net.kyori.adventure.text.Component;
import net.kyori.adventure.text.event.ClickCallback;
import net.kyori.adventure.text.event.ClickEvent;
import org.bukkit.Material;
import org.bukkit.entity.Player;
import org.bukkit.event.EventHandler;
import org.bukkit.event.Listener;
import org.bukkit.inventory.ItemStack;

/** {@code /dialogtest}: dialogs shown to the player, and what comes back from them. */
public final class DialogTest implements BasicCommand, Listener {
    @Override
    public void execute(final CommandSourceStack source, final String[] args) {
        final Player player = (Player) source.getSender();
        switch (args[0]) {
            case "show" -> player.showDialog(this.form());
            case "registered" -> player.showDialog(Dialog.SERVER_LINKS);
            case "list" -> player.showDialog(Dialog.create(builder -> builder.empty()
                .base(DialogBase.builder(Component.text("List")).build())
                .type(DialogType.dialogList(RegistrySet.valueSet(RegistryKey.DIALOG, List.of(Dialog.SERVER_LINKS, this.form()))).columns(1).build())));
            case "close" -> player.closeDialog();
            case "invalid" -> {
                try {
                    DialogBase.builder(Component.text("x")).afterAction(DialogBase.DialogAfterAction.NONE).build();
                    player.sendMessage("accepted");
                } catch (IllegalArgumentException e) {
                    player.sendMessage("refused");
                }
            }
            default -> player.sendMessage("?");
        }
    }

    private Dialog form() {
        final DialogAction once = DialogAction.customClick((response, audience) -> audience.sendMessage(Component.text("callback " + response.getText("name"))),
            ClickCallback.Options.builder().uses(1).build());
        return Dialog.create(builder -> builder.empty()
            .base(DialogBase.builder(Component.text("Form"))
                .canCloseWithEscape(false)
                .body(List.of(DialogBody.plainMessage(Component.text("Fill it in")), DialogBody.item(new ItemStack(Material.DIAMOND, 2)).build()))
                .inputs(List.of(
                    DialogInput.text("name", Component.text("Name")).initial("Steve").build(),
                    DialogInput.bool("agree", Component.text("Agree")).build(),
                    DialogInput.numberRange("age", Component.text("Age"), 1, 100).step(1f).initial(20f).build(),
                    DialogInput.singleOption("color", Component.text("Color"), List.of(
                        SingleOptionDialogInput.OptionEntry.create("red", null, false),
                        SingleOptionDialogInput.OptionEntry.create("blue", Component.text("Blue"), true))).build()))
                .build())
            .type(DialogType.multiAction(List.of(
                    ActionButton.builder(Component.text("Send")).action(DialogAction.customClick(Key.key("test:form"), BinaryTagHolder.binaryTagHolder("{source:\"form\"}"))).build(),
                    ActionButton.builder(Component.text("Once")).action(once).build(),
                    ActionButton.builder(Component.text("Command")).action(DialogAction.staticAction(ClickEvent.runCommand("/dialogtest close"))).build(),
                    ActionButton.builder(Component.text("Template")).action(DialogAction.commandTemplate("/say $(name)")).build()))
                .exitAction(ActionButton.builder(Component.text("Back")).width(200).build())
                .build()));
    }

    @EventHandler
    public void onClick(final PlayerCustomClickEvent event) {
        if (!(event.getCommonConnection() instanceof PlayerGameConnection connection) || !event.getIdentifier().namespace().equals("test")) {
            return;
        }
        final DialogResponseView view = event.getDialogResponseView();
        connection.getPlayer().sendMessage(Component.text("click " + event.getIdentifier().asString() + (view == null
            ? " without values"
            : " " + view.getText("source") + " " + view.getText("name") + " " + view.getBoolean("agree") + " " + view.getFloat("age"))));
    }
}
