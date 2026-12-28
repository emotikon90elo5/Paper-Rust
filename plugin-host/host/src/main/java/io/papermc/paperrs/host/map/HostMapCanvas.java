package io.papermc.paperrs.host.map;

import io.papermc.paperrs.host.Components;
import io.papermc.paperrs.host.bridge.Values;
import java.awt.Color;
import java.awt.Image;
import java.util.List;
import org.bukkit.map.MapCanvas;
import org.bukkit.map.MapCursor;
import org.bukkit.map.MapCursorCollection;
import org.bukkit.map.MapFont;
import org.bukkit.map.MapPalette;
import org.bukkit.map.MapView;
import org.jetbrains.annotations.NotNull;
import org.jetbrains.annotations.Nullable;

/** What one renderer draws on ({@code CraftMapCanvas}); it keeps its pixels between calls. */
final class HostMapCanvas implements MapCanvas {
    static final int PIXELS = 128 * 128;
    /** A pixel the renderer left alone: what is under it shows. */
    static final byte UNSET = -1;

    private final HostMapView view;
    private final byte[] pixels = new byte[PIXELS];
    private MapCursorCollection cursors = new MapCursorCollection();
    private byte @Nullable [] base;

    HostMapCanvas(final HostMapView view) {
        this.view = view;
        java.util.Arrays.fill(this.pixels, UNSET);
    }

    /** The picture under the plugins' may have changed since the last drawing. */
    void newDrawing() {
        this.base = null;
    }

    void paint(final byte[] onto, final List<Object> cursorValues) {
        for (int i = 0; i < PIXELS; i++) {
            if (this.pixels[i] != UNSET) {
                onto[i] = this.pixels[i];
            }
        }
        for (int i = 0; i < this.cursors.size(); i++) {
            final MapCursor c = this.cursors.getCursor(i);
            if (c.isVisible()) {
                cursorValues.add(Values.of("type", c.getType().getKey().asString(), "x", (int) c.getX(), "y", (int) c.getY(),
                    "rot", (int) c.getDirection(), "name", c.caption() == null ? null : Components.toJson(c.caption())));
            }
        }
    }

    private static int index(final int x, final int y) {
        return x >= 0 && y >= 0 && x < 128 && y < 128 ? y * 128 + x : -1;
    }

    @Override
    public @NotNull MapView getMapView() {
        return this.view;
    }

    @Override
    public @NotNull MapCursorCollection getCursors() {
        return this.cursors;
    }

    @Override
    public void setCursors(final @NotNull MapCursorCollection cursors) {
        this.cursors = cursors;
    }

    @Override
    public void setPixelColor(final int x, final int y, final @Nullable Color color) {
        this.setPixel(x, y, color == null ? UNSET : MapPalette.matchColor(color));
    }

    @Override
    public @Nullable Color getPixelColor(final int x, final int y) {
        final byte pixel = this.getPixel(x, y);
        return pixel == UNSET ? null : MapPalette.getColor(pixel);
    }

    @Override
    public @NotNull Color getBasePixelColor(final int x, final int y) {
        return MapPalette.getColor(this.getBasePixel(x, y));
    }

    @Override
    public void setPixel(final int x, final int y, final byte color) {
        final int i = index(x, y);
        if (i >= 0) {
            this.pixels[i] = color;
        }
    }

    @Override
    public byte getPixel(final int x, final int y) {
        final int i = index(x, y);
        return i < 0 ? 0 : this.pixels[i];
    }

    @Override
    public byte getBasePixel(final int x, final int y) {
        final int i = index(x, y);
        if (i < 0) {
            return 0;
        }
        if (this.base == null) {
            this.base = this.view.base();
        }
        return this.base[i];
    }

    @Override
    public void drawImage(final int x, final int y, final @NotNull Image image) {
        final int width = image.getWidth(null);
        final int height = image.getHeight(null);
        if (width < 0 || height < 0) {
            return;
        }
        final byte[] bytes = MapPalette.imageToBytes(image);
        for (int x2 = 0; x2 < width; ++x2) {
            for (int y2 = 0; y2 < height; ++y2) {
                this.setPixel(x + x2, y + y2, bytes[y2 * width + x2]);
            }
        }
    }

    @Override
    public void drawText(int x, int y, final @NotNull MapFont font, final @NotNull String text) {
        final int start = x;
        byte color = MapPalette.DARK_GRAY;
        if (!font.isValid(text)) {
            throw new IllegalArgumentException("text contains invalid characters");
        }
        for (int i = 0; i < text.length(); i++) {
            final char ch = text.charAt(i);
            if (ch == '\n') {
                x = start;
                y += font.getHeight() + 1;
                continue;
            }
            if (ch == '\u00A7') {
                // A colour: the section sign, a palette index and a semicolon.
                final int end = text.indexOf(';', i);
                if (end >= 0) {
                    try {
                        color = Byte.parseByte(text.substring(i + 1, end));
                        i = end;
                        continue;
                    } catch (final NumberFormatException ignored) {
                        // Not a colour code.
                    }
                }
                throw new IllegalArgumentException("Text contains unterminated color string");
            }
            final MapFont.CharacterSprite sprite = font.getChar(ch);
            if (sprite == null) {
                continue;
            }
            for (int row = 0; row < font.getHeight(); ++row) {
                for (int col = 0; col < sprite.getWidth(); ++col) {
                    if (sprite.get(row, col)) {
                        this.setPixel(x + col, y + row, color);
                    }
                }
            }
            x += sprite.getWidth() + 1;
        }
    }
}
