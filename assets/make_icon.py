"""PhotoSort icon: an amber SD card with an import arrow on a graphite tile."""
import sys
from pathlib import Path
from PIL import Image, ImageDraw, ImageChops

out = Path(sys.argv[1])
out.mkdir(parents=True, exist_ok=True)

TILE_TOP, TILE_BOTTOM = (44, 45, 50), (27, 28, 31)
EDGE = (58, 60, 66)
AMBER_TOP, AMBER_BOTTOM = (247, 180, 78), (232, 146, 44)
INK = (29, 30, 33)


def gradient(size, top, bottom):
    g = Image.new("RGB", (1, size))
    for y in range(size):
        t = y / max(1, size - 1)
        g.putpixel((0, y), tuple(round(a + (b - a) * t) for a, b in zip(top, bottom)))
    return g.resize((size, size))


def render(px):
    k = 4
    S = px * k
    f = lambda v: round(v * S)
    small = px <= 24
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))

    # graphite tile
    inset = 0.03 if small else 0.04
    tile = Image.new("L", (S, S), 0)
    ImageDraw.Draw(tile).rounded_rectangle([f(inset), f(inset), f(1 - inset), f(1 - inset)], radius=f(0.16), fill=255)
    img.paste(gradient(S, TILE_TOP, TILE_BOTTOM), (0, 0), tile)
    if not small:
        ImageDraw.Draw(img).rounded_rectangle(
            [f(inset), f(inset), f(1 - inset), f(1 - inset)], radius=f(0.16), outline=EDGE, width=max(1, f(0.008))
        )

    # SD card: rounded body with the top-right corner cut off
    x0, y0, x1, y1 = 0.27, 0.19, 0.73, 0.81
    if small:
        x0, y0, x1, y1 = 0.24, 0.15, 0.76, 0.85
    cut = 0.13 if not small else 0.16
    card = Image.new("L", (S, S), 0)
    ImageDraw.Draw(card).rounded_rectangle([f(x0), f(y0), f(x1), f(y1)], radius=f(0.03), fill=255)
    corner = Image.new("L", (S, S), 0)
    ImageDraw.Draw(corner).polygon([(f(x1 - cut), f(y0) - 2), (f(x1) + 2, f(y0) - 2), (f(x1) + 2, f(y0 + cut))], fill=255)
    card = ImageChops.subtract(card, corner)
    img.paste(gradient(S, AMBER_TOP, AMBER_BOTTOM), (0, 0), card)

    d = ImageDraw.Draw(img)
    if not small:
        # contacts
        w, h, top = 0.045, 0.10, y0 + 0.05
        for i in range(4):
            cx = x0 + 0.075 + i * 0.075
            d.rounded_rectangle([f(cx), f(top), f(cx + w), f(top + h)], radius=f(0.008), fill=INK)
    # import arrow
    cx = (x0 + x1) / 2
    shaft, head_w = (0.075, 0.25) if not small else (0.11, 0.34)
    s_top, s_bot, h_top, h_bot = (0.43, 0.60, 0.56, 0.72) if not small else (0.33, 0.57, 0.51, 0.74)
    d.rectangle([f(cx - shaft / 2), f(s_top), f(cx + shaft / 2), f(s_bot)], fill=INK)
    d.polygon([(f(cx - head_w / 2), f(h_top)), (f(cx + head_w / 2), f(h_top)), (f(cx), f(h_bot))], fill=INK)
    return img.resize((px, px), Image.LANCZOS)


sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
imgs = {s: render(s) for s in sizes}
imgs[256].save(out / "icon.ico", sizes=[(s, s) for s in sizes], append_images=[imgs[s] for s in sizes[:-1]])
imgs[256].save(out / "icon-256.png")
for s in (32, 64):
    (out / f"icon-{s}.rgba").write_bytes(imgs[s].tobytes())
# preview sheet: every size on dark and light
sheet = Image.new("RGBA", (sum(sizes) + 20 * len(sizes) + 20, 560), (32, 33, 36, 255))
light = Image.new("RGBA", (sheet.width, 280), (238, 238, 236, 255))
sheet.paste(light, (0, 280))
x = 20
for s in sizes:
    sheet.alpha_composite(imgs[s], (x, 140 - s // 2))
    sheet.alpha_composite(imgs[s], (x, 420 - s // 2))
    x += s + 20
sheet.save(out / "icon-sheet.png")
print("ok", (out / "icon.ico").stat().st_size)
