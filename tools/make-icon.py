"""Draws the icon of the program: a signal whose falling and rising edge make a V, over a clock.

Writes the picture and the Windows icon into zed/overlay. Below 64 pixels only the V remains: the
clock, the grid and the level of the signal would be noise there. Needs Python with Pillow and NumPy:

    python tools/make-icon.py
"""

from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

REPOSITORY = Path(__file__).resolve().parent.parent
OVERLAY = REPOSITORY / "zed/overlay/crates/zed/resources"
SIZES = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256]
SCALE = 8  # drawn larger and reduced, for smooth edges

NIGHT = ("#141A33", "#0B0F1F")
SIGNAL = ("#22D3EE", "#34D399", "#A3E635")
CLOCK = "#5B6B8C"
GRID = "#FFFFFF"


def rgb(color):
    return tuple(int(color[at:at + 2], 16) for at in (1, 3, 5))


def gradient(size, colors, angle):
    """Colours along a direction, given in degrees."""
    ys, xs = np.mgrid[0:size, 0:size] / (size - 1)
    radians = np.deg2rad(angle)
    along = (xs - 0.5) * np.cos(radians) + (ys - 0.5) * np.sin(radians) + 0.5
    along = np.clip(along, 0, 1) * (len(colors) - 1)
    lower = np.floor(along).astype(int).clip(0, len(colors) - 2)
    share = (along - lower)[..., None]
    table = np.array([rgb(color) for color in colors], dtype=float)
    pixels = table[lower] * (1 - share) + table[lower + 1] * share
    return Image.fromarray(pixels.round().astype(np.uint8), "RGB")


def stroke(size, points, width):
    """A mask of a line with round ends and corners."""
    mask = Image.new("L", (size, size), 0)
    draw = ImageDraw.Draw(mask)
    points = [(x * size, y * size) for x, y in points]
    width = width * size
    draw.line(points, fill=255, width=round(width), joint="curve")
    for x, y in points:
        draw.ellipse((x - width / 2, y - width / 2, x + width / 2, y + width / 2), fill=255)
    return mask


def square_wave(left, right, high, low, periods):
    step = (right - left) / (2 * periods)
    points, level = [(left, low)], low
    for half in range(2 * periods):
        x = left + half * step
        level = high if level == low else low
        points += [(x, level), (x + step, level)]
    return points


def draw(size):
    """The icon at one size, in RGBA."""
    canvas = size * SCALE
    small = size < 64
    margin = 0.0 if small else 0.03
    radius = 0.23
    shape = Image.new("L", (canvas, canvas), 0)
    box = [margin * canvas, margin * canvas, (1 - margin) * canvas - 1, (1 - margin) * canvas - 1]
    ImageDraw.Draw(shape).rounded_rectangle(box, radius * canvas, fill=255)
    icon = gradient(canvas, NIGHT, 60)

    if not small:
        grid = Image.new("L", (canvas, canvas), 0)
        pen = ImageDraw.Draw(grid)
        for column in range(1, 8):
            x = column / 8 * canvas
            pen.line((x, 0, x, canvas), fill=255, width=max(1, round(canvas / 256)))
        icon.paste(Image.new("RGB", icon.size, GRID), mask=grid.point(lambda value: value * 0.07))
        clock = stroke(canvas, square_wave(0.17, 0.83, 0.79, 0.87, 4), 0.02)
        icon.paste(Image.new("RGB", icon.size, CLOCK), mask=clock.point(lambda value: value * 0.85))

    # The signal: high, a V, high again. It comes from the left edge and leaves on the right.
    top, bottom = (0.27, 0.655) if not small else (0.25, 0.75)
    shoulder = 0.215 if not small else 0.19
    ends = (-0.1, 1.1) if not small else (shoulder, 1 - shoulder)
    points = [(ends[0], top), (shoulder, top), (0.5, bottom), (1 - shoulder, top), (ends[1], top)]
    width = 0.11 if not small else 0.16
    signal = stroke(canvas, points, width)
    colors = gradient(canvas, SIGNAL, 0)
    if not small:
        glow = signal.filter(ImageFilter.GaussianBlur(canvas * 0.035)).point(lambda value: value * 0.45)
        icon.paste(colors, mask=glow)
    icon.paste(colors, mask=signal)

    result = Image.new("RGBA", (canvas, canvas), (0, 0, 0, 0))
    result.paste(icon, mask=shape)
    # A light upper edge, as if lit from above.
    if not small:
        rim = Image.new("L", (canvas, canvas), 0)
        ImageDraw.Draw(rim).rounded_rectangle(box, radius * canvas, outline=255, width=max(1, canvas // 180))
        fade = Image.fromarray((np.linspace(0.35, 0, canvas)[:, None] * np.ones((1, canvas)) * 255).astype(np.uint8))
        rim = Image.composite(rim, Image.new("L", rim.size, 0), fade)
        result.paste(Image.new("RGBA", result.size, (255, 255, 255, 255)), mask=Image.fromarray(
            (np.asarray(rim, dtype=float) * np.asarray(fade, dtype=float) / 255).astype(np.uint8)))
    return result.resize((size, size), Image.Resampling.LANCZOS)


def main():
    draw(512).save(OVERLAY / "app-icon.png", optimize=True)
    pictures = {size: draw(size) for size in SIZES}
    largest = pictures[256]
    largest.save(
        OVERLAY / "windows/app-icon.ico",
        sizes=[(size, size) for size in SIZES],
        append_images=[pictures[size] for size in SIZES if size != 256],
    )


if __name__ == "__main__":
    main()
