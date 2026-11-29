"""Draws the runnerdeck brand images.

Outputs:
  assets/icon.png                 1024x1024 app icon (source for `tauri icon`)
  assets/social-preview.png       1280x640 GitHub social preview
  assets/logo-256.png             256x256 logo for the README
  app/src-tauri/installer/*.bmp   WiX and NSIS installer art

Run from the repository root:
  python assets/make_brand.py
  cd app/src-tauri && npx @tauri-apps/cli icon ../../assets/icon.png

The mark is a play/pause glyph on a green tile: runnerdeck turns CI on
when you work and pauses it when you play.
"""
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter, ImageFont

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "assets"
INSTALLER = ROOT / "app" / "src-tauri" / "installer"
FONTS = Path("C:/Windows/Fonts")

GREEN_TOP = (52, 199, 89)
GREEN_BOTTOM = (22, 128, 61)
INK = (13, 17, 23)
INK_2 = (22, 27, 34)
LINE = (48, 54, 61)
TEXT = (230, 237, 243)
MUTED = (145, 152, 161)
AMBER = (210, 153, 34)
SLATE = (110, 118, 129)


def font(name: str, size: int) -> ImageFont.FreeTypeFont:
    for candidate in (name, "segoeuib.ttf", "arialbd.ttf"):
        p = FONTS / candidate
        if p.exists():
            return ImageFont.truetype(str(p), size)
    return ImageFont.load_default(size)


def gradient(size: int, top, bottom) -> Image.Image:
    g = Image.new("RGB", (1, size))
    for y in range(size):
        t = y / max(1, size - 1)
        g.putpixel((0, y), tuple(round(a + (b - a) * t) for a, b in zip(top, bottom)))
    return g.resize((size, size))


def mark(size: int) -> Image.Image:
    """The app tile, drawn at 4x and scaled down for smooth edges."""
    s = size * 4
    tile = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    mask = Image.new("L", (s, s), 0)
    pad = round(s * 0.04)
    ImageDraw.Draw(mask).rounded_rectangle(
        [pad, pad, s - pad, s - pad], radius=round(s * 0.22), fill=255
    )
    tile.paste(gradient(s, GREEN_TOP, GREEN_BOTTOM), (0, 0), mask)

    glyph = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    d = ImageDraw.Draw(glyph)
    # play triangle
    cx, cy = s * 0.40, s * 0.50
    h = s * 0.42
    d.polygon(
        [(cx - h * 0.42, cy - h / 2), (cx - h * 0.42, cy + h / 2), (cx + h * 0.48, cy)],
        fill=(255, 255, 255, 255),
    )
    # pause bars
    bw, bh = s * 0.075, h
    for x in (s * 0.665, s * 0.785):
        d.rounded_rectangle(
            [x - bw / 2, cy - bh / 2, x + bw / 2, cy + bh / 2],
            radius=bw * 0.35,
            fill=(255, 255, 255, 255),
        )
    shadow = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    shadow.paste((0, 60, 20, 90), (0, round(s * 0.012)), glyph)
    shadow = shadow.filter(ImageFilter.GaussianBlur(s * 0.012))
    tile = Image.alpha_composite(tile, shadow)
    tile = Image.alpha_composite(tile, glyph)
    return tile.resize((size, size), Image.LANCZOS)


def wordmark(draw: ImageDraw.ImageDraw, xy, size: int, fill=TEXT):
    f = font("segoeuib.ttf", size)
    draw.text(xy, "runnerdeck", font=f, fill=fill)
    return f


def social_preview():
    W, H = 1280, 640
    img = Image.new("RGB", (W, H), INK)
    d = ImageDraw.Draw(img)
    # soft green glow behind the mark
    glow = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    ImageDraw.Draw(glow).ellipse([-120, 40, 520, 680], fill=(46, 160, 67, 70))
    glow = glow.filter(ImageFilter.GaussianBlur(120))
    img.paste(glow, (0, 0), glow)
    d = ImageDraw.Draw(img)
    m = mark(150)
    img.paste(m, (80, 92), m)
    wordmark(d, (80, 262), 84)
    tag = font("segoeui.ttf", 32)
    d.text((84, 370), "Self-hosted GitHub Actions runners", font=tag, fill=TEXT)
    d.text((84, 412), "that step aside when you game.", font=tag, fill=TEXT)
    small = font("segoeui.ttf", 24)
    chips = [("Work", GREEN_TOP), ("Game", AMBER), ("Paused", SLATE)]
    x = 84
    for label, color in chips:
        w = d.textlength(label, font=small) + 52
        d.rounded_rectangle([x, 488, x + w, 532], radius=22, fill=INK_2, outline=LINE)
        d.ellipse([x + 16, 503, x + 30, 517], fill=color)
        d.text((x + 38, 492), label, font=small, fill=TEXT)
        x += w + 12
    d.text((84, 566), "Windows tray app · Docker Desktop · Rust", font=small, fill=MUTED)

    shot_path = ROOT / "docs" / "dashboard.png"
    if shot_path.exists():
        shot = Image.open(shot_path).convert("RGB")
        tw = 600
        shot = shot.resize((tw, round(shot.height * tw / shot.width)), Image.LANCZOS)
        frame = Image.new("RGB", (shot.width + 2, shot.height + 2), LINE)
        frame.paste(shot, (1, 1))
        crop_h = min(frame.height, 470)
        frame = frame.crop((0, 0, frame.width, crop_h))
        img.paste(frame, (W - frame.width - 60, (H - crop_h) // 2))
    img.save(ASSETS / "social-preview.png", optimize=True)


def bmp(img: Image.Image, name: str):
    INSTALLER.mkdir(parents=True, exist_ok=True)
    img.convert("RGB").save(INSTALLER / name, "BMP")


def installer_art():
    white = (255, 255, 255)
    # WiX top banner 493x58: white, mark on the right (text is on the left).
    b = Image.new("RGB", (493, 58), white)
    m = mark(44)
    b.paste(m, (493 - 44 - 10, 7), m)
    bmp(b, "wix-banner.bmp")
    # WiX dialog 493x312: brand panel on the left 164 px, white on the right.
    dlg = Image.new("RGB", (493, 312), white)
    panel = gradient(312, GREEN_TOP, GREEN_BOTTOM).resize((164, 312))
    dlg.paste(panel, (0, 0))
    m = mark(96)
    # white tile behind the mark so it reads on green
    dd = ImageDraw.Draw(dlg)
    dlg.paste(m, (34, 60), m)
    f = font("segoeuib.ttf", 22)
    dd.text((82 - dd.textlength("runnerdeck", font=f) / 2, 176), "runnerdeck", font=f, fill=white)
    bmp(dlg, "wix-dialog.bmp")
    # NSIS header 150x57 and sidebar 164x314.
    h = Image.new("RGB", (150, 57), white)
    m = mark(41)
    h.paste(m, (150 - 41 - 8, 8), m)
    bmp(h, "nsis-header.bmp")
    side = gradient(314, GREEN_TOP, GREEN_BOTTOM).resize((164, 314))
    sd = ImageDraw.Draw(side)
    m = mark(96)
    side.paste(m, (34, 70), m)
    sd.text((82 - sd.textlength("runnerdeck", font=f) / 2, 184), "runnerdeck", font=f, fill=white)
    bmp(side, "nsis-sidebar.bmp")


def main():
    mark(1024).save(ASSETS / "icon.png")
    mark(256).save(ASSETS / "logo-256.png")
    social_preview()
    installer_art()


if __name__ == "__main__":
    main()
