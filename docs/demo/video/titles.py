"""Section title cards and closing card for the v4.6.2 side-by-side demo."""
from functools import lru_cache
import json
import math
from pathlib import Path
import subprocess
import sys
from PIL import Image, ImageDraw, ImageFont

from config import FFMPEG, OUTPUT

OUT = OUTPUT / "motion-titles"
OUT.mkdir(parents=True, exist_ok=True)
FONT = Path(__file__).parent / "fonts/Inter.ttf"

W, H, FPS = 1920, 1080, 30
BACKGROUND = (23, 24, 25)   # #171819
WHITE = (244, 245, 247)
MUTED = (168, 173, 180)
ACCENT = (189, 87, 33)      # #bd5721

CARDS = [
    {
        "id": "01-messaging",
        "duration": 2.1,
        "headline": "Messages, replies & photos",
        "underline": "photos",
        "subline": "Live sync alongside official WeChat",
    },
    {
        "id": "02-voice-cli",
        "duration": 2.0,
        "headline": "Voice notes & CLI",
        "underline": "CLI",
        "subline": "Send from wx CLI and play live in app",
    },
    {
        "id": "03-video-channels",
        "duration": 2.0,
        "headline": "Video & Channels",
        "underline": "Channels",
        "subline": "Send videos and stream WeChat Channels inline",
    },
    {
        "id": "04-videocall",
        "duration": 2.0,
        "headline": "Video calls",
        "underline": "Video calls",
        "subline": "End-to-end WeChat calls right in the app",
    },
    {
        "id": "05-moments-favs",
        "duration": 2.1,
        "headline": "Moments & Favorites",
        "underline": "Moments",
        "subline": "Post with privacy controls, react live, and organize notes",
    },
]

CLOSING_DURATION = 4.2
CLOSING_SUBLINES = [
    "Desktop  ·  CLI  ·  AI Agents",
    "Messages · Media · Channels · Video Calls · Moments · Favorites",
]
CLOSING_FOOTER = "Open source · github.com/thisnick/agent-wechat"


@lru_cache(None)
def font(size: int, weight: int = 500) -> ImageFont.FreeTypeFont:
    f = ImageFont.truetype(str(FONT), size)
    f.set_variation_by_axes([32, weight])
    return f


def ease(p: float) -> float:
    p = max(0.0, min(1.0, p))
    return p * p * (3.0 - 2.0 * p)


def draw_squiggle(im: Image.Image, x: float, y: float, width: float, p: float) -> None:
    if p <= 0:
        return
    z = 3
    pad = 10
    layer = Image.new("RGBA", (round(width + 2 * pad) * z, 40 * z))
    d = ImageDraw.Draw(layer)
    count = max(2, round(width * min(p, 1.0) * 2))
    waves = max(1.25, width / 112)
    pts = []
    for i in range(count):
        u = min(p, 1.0) * i / (count - 1)
        yy = 18 + 3.7 * math.sin(u * waves * math.tau) + 1.2 * math.sin(u * math.pi)
        pts.append(((pad + u * width) * z, yy * z))
    d.line(pts, fill=(*ACCENT, 255), width=5 * z, joint="curve")
    for xx, yy in (pts[0], pts[-1]):
        r = 2.5 * z
        d.ellipse((xx - r, yy - r, xx + r, yy + r), fill=(*ACCENT, 255))
    layer = layer.resize((round(width + 2 * pad), 40), Image.Resampling.LANCZOS)
    im.alpha_composite(layer, (round(x - pad), round(y - 18)))


def render_card(card: dict, t: float) -> Image.Image:
    duration = card["duration"]
    headline = card["headline"]
    underline = card["underline"]
    subline = card["subline"]

    f_head = font(92, 500)
    f_sub = font(30, 420)
    im = Image.new("RGBA", (W, H), (*BACKGROUND, 255))
    fade_out = 1.0 - ease((t - (duration - 0.22)) / 0.22) if t > duration - 0.22 else 1.0

    a_head = ease(t / 0.24) * fade_out
    hw = f_head.getlength(headline)
    hx = (W - hw) / 2
    hy = 528
    if a_head > 0:
        layer = Image.new("RGBA", (W, H))
        ImageDraw.Draw(layer).text((hx, hy), headline, font=f_head, fill=(*WHITE, round(255 * a_head)), anchor="ls")
        im.alpha_composite(layer)

    if underline and underline in headline:
        up = ease((t - 0.22) / 0.45)
        if up > 0:
            prefix = headline[: headline.index(underline)]
            ux = hx + f_head.getlength(prefix)
            uw = f_head.getlength(underline)
            ul_layer = Image.new("RGBA", (W, H))
            draw_squiggle(ul_layer, ux, hy + 20, uw, up)
            if fade_out < 1.0:
                alpha = ul_layer.getchannel("A").point(lambda v: round(v * fade_out))
                ul_layer.putalpha(alpha)
            im.alpha_composite(ul_layer)

    if subline:
        a_sub = ease((t - 0.32) / 0.28) * fade_out
        if a_sub > 0:
            sw = f_sub.getlength(subline)
            layer = Image.new("RGBA", (W, H))
            ImageDraw.Draw(layer).text(
                ((W - sw) / 2, 616), subline, font=f_sub, fill=(*MUTED, round(255 * a_sub)), anchor="ls"
            )
            im.alpha_composite(layer)

    return im.convert("RGB")


def render_end(t: float) -> Image.Image:
    f_title = font(108, 500)
    f_sub = font(34, 450)
    f_url = font(24, 400)
    title_str = "Agent WeChat"

    im = Image.new("RGBA", (W, H), (*BACKGROUND, 255))
    tw = f_title.getlength(title_str)
    tx = (W - tw) / 2
    ty = 470

    a1 = ease(t / 0.35)
    if a1 > 0:
        layer = Image.new("RGBA", (W, H))
        ImageDraw.Draw(layer).text((tx, ty), title_str, font=f_title, fill=(*WHITE, round(255 * a1)), anchor="ls")
        im.alpha_composite(layer)

    up = ease((t - 0.35) / 0.55)
    if up > 0:
        draw_squiggle(im, tx, ty + 21, tw, up)

    for idx, s in enumerate(CLOSING_SUBLINES):
        aa = ease((t - 0.9 - idx * 0.25) / 0.35)
        if aa > 0:
            layer = Image.new("RGBA", (W, H))
            sx = (W - f_sub.getlength(s)) / 2
            col = WHITE if idx == 0 else MUTED
            ImageDraw.Draw(layer).text(
                (sx, 575 + idx * 54), s, font=f_sub, fill=(*col, round(255 * aa)), anchor="ls"
            )
            im.alpha_composite(layer)

    a_open = ease((t - 1.55) / 0.35)
    if a_open > 0:
        layer = Image.new("RGBA", (W, H))
        ImageDraw.Draw(layer).text(
            ((W - f_url.getlength(CLOSING_FOOTER)) / 2, 712),
            CLOSING_FOOTER,
            font=f_url,
            fill=(*ACCENT, round(255 * a_open)),
            anchor="ls",
        )
        im.alpha_composite(layer)

    return im.convert("RGB")


def encode(name: str, duration: float, renderer) -> Path:
    path = OUT / f"{name}.mp4"
    p = subprocess.Popen(
        [
            FFMPEG, "-v", "error", "-y",
            "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{W}x{H}", "-r", str(FPS), "-i", "pipe:0",
            "-an", "-c:v", "libx264", "-preset", "fast", "-crf", "18", "-pix_fmt", "yuv420p",
            "-movflags", "+faststart", str(path),
        ],
        stdin=subprocess.PIPE,
    )
    for n in range(round(duration * FPS)):
        p.stdin.write(renderer(n / FPS).tobytes())
    p.stdin.close()
    assert p.wait() == 0
    return path


def styleframes() -> None:
    frames = []
    for c in CARDS:
        im = render_card(c, 1.2)
        im.save(OUT / f"{c['id']}.png")
        frames.append(im)
    im = render_end(2.6)
    im.save(OUT / "06-closing.png")
    frames.append(im)

    board = Image.new("RGB", (1600, 1480), (24, 24, 24))
    ImageDraw.Draw(board).text((32, 22), "Section title cards / Inter + orange", font=font(28, 500), fill=WHITE)
    for n, frame in enumerate(frames):
        board.paste(frame.resize((768, 432), Image.Resampling.LANCZOS), (24 + (n % 2) * 792, 76 + (n // 2) * 460))
    board.save(OUTPUT / "motion-board.jpg", quality=95)


if __name__ == "__main__":
    styleframes()
    if "--frames" in sys.argv:
        sys.exit(0)
    paths = [encode(c["id"], c["duration"], lambda t, c=c: render_card(c, t)) for c in CARDS]
    paths.append(encode("06-closing", CLOSING_DURATION, render_end))
    listing = OUT / "concat.txt"
    listing.write_text("".join(f"file '{p}'\n" for p in paths))
    subprocess.run(
        [
            FFMPEG, "-v", "error", "-y", "-f", "concat", "-safe", "0", "-i", str(listing),
            "-c", "copy", "-movflags", "+faststart", str(OUTPUT / "motion-preview.mp4"),
        ],
        check=True,
    )
    (OUT / "design.json").write_text(
        json.dumps(
            {
                "cards": CARDS,
                "closing": CLOSING_SUBLINES,
                "closingFooter": CLOSING_FOOTER,
                "closingDuration": CLOSING_DURATION,
                "font": "Inter Medium, optical size 32",
                "accent": "#bd5721",
                "background": "#171819",
                "fps": FPS,
                "resolution": [W, H],
            },
            indent=2,
        )
        + "\n"
    )
    print("DONE", OUTPUT / "motion-preview.mp4", flush=True)
