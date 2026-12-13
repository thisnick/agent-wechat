"""Composite the 121-second v4.6.2 side-by-side and solo demo picture stream."""
import json
from pathlib import Path
import subprocess
from PIL import Image, ImageDraw, ImageFont

from config import FFMPEG, OUTPUT
import media as src
import titles

SEG_DIR = OUTPUT / "segments"
SEG_DIR.mkdir(parents=True, exist_ok=True)

W, H, FPS = 1920, 1080, 30
BG = titles.BACKGROUND
WHITE = titles.WHITE
MUTED = titles.MUTED
SUB = (118, 123, 130)
ACCENT = titles.ACCENT
BORDER = (46, 48, 52)

SXS_LX, SXS_LY, SXS_LW, SXS_LH = 44, 96, 416, 928
SXS_RX, SXS_RY, SXS_RW, SXS_RH = 492, 96, 1384, 928

SOLO_C_W, SOLO_C_H = 1540, 902
SOLO_C_X, SOLO_C_Y = (W - SOLO_C_W) // 2, 110

SOLO_C2_W, SOLO_C2_H = 1540, 948
SOLO_C2_X, SOLO_C2_Y = (W - SOLO_C2_W) // 2, 90

BLUR_SXS = (82, 276, 306, 246)
BLUR_CALL_CHAT = (80, 269, 320, 238)
BLUR_FAVORITES = (82, 403, 316, 318)


def build_sxs_overlay(path: Path, show_cli_pill: bool = False) -> None:
    mask = Image.new("L", (W, H), 255)
    mdraw = ImageDraw.Draw(mask)
    mdraw.rounded_rectangle((SXS_LX, SXS_LY, SXS_LX + SXS_LW - 1, SXS_LY + SXS_LH - 1), radius=26, fill=0)
    mdraw.rounded_rectangle((SXS_RX, SXS_RY, SXS_RX + SXS_RW - 1, SXS_RY + SXS_RH - 1), radius=14, fill=0)

    overlay = Image.new("RGBA", (W, H), (*BG, 0))
    overlay.paste(Image.new("RGBA", (W, H), (*BG, 255)), (0, 0), mask)
    draw = ImageDraw.Draw(overlay)

    draw.rounded_rectangle(
        (SXS_LX - 1, SXS_LY - 1, SXS_LX + SXS_LW, SXS_LY + SXS_LH), radius=26, outline=(*BORDER, 255), width=2
    )
    draw.rounded_rectangle(
        (SXS_RX - 1, SXS_RY - 1, SXS_RX + SXS_RW, SXS_RY + SXS_RH), radius=14, outline=(*BORDER, 255), width=2
    )

    f_lbl = titles.font(25, 500)
    f_sub = titles.font(16, 400)
    draw.text((SXS_LX + 4, 50), "Official WeChat", font=f_lbl, fill=(*MUTED, 255), anchor="ls")
    draw.text((SXS_LX + 4, 74), "iPad app", font=f_sub, fill=(*SUB, 255), anchor="ls")

    draw.ellipse((SXS_RX + 2, 36, SXS_RX + 12, 46), fill=(*ACCENT, 255))
    draw.text((SXS_RX + 22, 50), "Agent WeChat", font=f_lbl, fill=(*WHITE, 255), anchor="ls")
    draw.text((SXS_RX + 22, 74), "v4.6.2", font=f_sub, fill=(*SUB, 255), anchor="ls")

    # Illustrative PIL command callout summarizing the live `wx messages send --voice`
    # invocation executed during capture (not captured terminal stdout); retained
    # verbatim so this recipe reproduces the published demo video export.
    if show_cli_pill:
        tx, ty, tw, th = SXS_RX + 435, SXS_RY + SXS_RH - 138, 900, 110
        draw.rounded_rectangle(
            (tx, ty, tx + tw, ty + th), radius=12, fill=(21, 23, 26, 242), outline=(66, 70, 78, 255), width=1
        )
        for i, col in enumerate([(224, 93, 84), (230, 180, 68), (88, 190, 98)]):
            draw.ellipse((tx + 16 + i * 16, ty + 14, tx + 24 + i * 16, ty + 22), fill=(*col, 230))
        draw.text((tx + 72, ty + 23), "wx CLI · live native hub", font=titles.font(13, 500), fill=(138, 144, 154, 255), anchor="ls")
        try:
            f_mono = ImageFont.truetype("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf", 17)
            f_mono_sm = ImageFont.truetype("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf", 14)
        except OSError:
            f_mono = titles.font(17, 500)
            f_mono_sm = titles.font(14, 400)
        draw.text(
            (tx + 18, ty + 60),
            "$ wx messages send haogang --voice voice-reply.wav",
            font=f_mono,
            fill=(242, 244, 248, 255),
            anchor="ls",
        )
        draw.text(
            (tx + 18, ty + 90),
            "✓ accepted · voice note (6s) synced to Agent WeChat & iPad",
            font=f_mono_sm,
            fill=(116, 214, 142, 255),
            anchor="ls",
        )

    overlay.save(path)


def build_solo_overlay(path: Path, x: int, y: int, w: int, h: int, subtitle: str) -> None:
    mask = Image.new("L", (W, H), 255)
    ImageDraw.Draw(mask).rounded_rectangle((x, y, x + w - 1, y + h - 1), radius=14, fill=0)

    overlay = Image.new("RGBA", (W, H), (*BG, 0))
    overlay.paste(Image.new("RGBA", (W, H), (*BG, 255)), (0, 0), mask)
    draw = ImageDraw.Draw(overlay)
    draw.rounded_rectangle((x - 1, y - 1, x + w, y + h), radius=14, outline=(*BORDER, 255), width=2)

    f_lbl = titles.font(25, 500)
    f_sub = titles.font(16, 400)
    draw.ellipse((x + 2, y - 56, x + 12, y - 46), fill=(*ACCENT, 255))
    draw.text((x + 22, y - 42), "Agent WeChat", font=f_lbl, fill=(*WHITE, 255), anchor="ls")
    draw.text((x + 22, y - 18), subtitle, font=f_sub, fill=(*SUB, 255), anchor="ls")
    overlay.save(path)


def render_sxs_segment(
    out_mp4: Path,
    ipad_path: Path,
    agent_path: Path,
    ipad_ss: float,
    agent_ss: float,
    duration: float,
    overlay_png: Path,
    blur_rect: tuple[int, int, int, int],
    blur_enable: str | None = None,
) -> float:
    bx, by, bw, bh = blur_rect
    bg_png = SEG_DIR / "solid-bg.png"
    if not bg_png.exists():
        Image.new("RGB", (W, H), BG).save(bg_png)

    en = f":enable='{blur_enable}'" if blur_enable else ""
    fg = (
        f"[1:v]setpts=PTS-STARTPTS,fps={FPS},crop=320:714:496:3,scale={SXS_LW}:{SXS_LH}:flags=lanczos[left];"
        f"[2:v]setpts=PTS-STARTPTS,fps={FPS},scale={SXS_RW}:{SXS_RH}:flags=lanczos,split=2[rbase][rblursrc];"
        f"[rblursrc]crop={bw}:{bh}:{bx}:{by},gblur=sigma=18[rblurred];"
        f"[rbase][rblurred]overlay={bx}:{by}{en}[right];"
        f"[0:v][left]overlay={SXS_LX}:{SXS_LY}[c1];"
        f"[c1][right]overlay={SXS_RX}:{SXS_RY}[c2];"
        f"[c2][3:v]overlay=0:0,format=yuv420p[out]"
    )
    subprocess.run(
        [
            FFMPEG, "-v", "error", "-y",
            "-loop", "1", "-t", f"{duration:.3f}", "-i", str(bg_png),
            "-ss", f"{ipad_ss:.3f}", "-t", f"{duration:.3f}", "-i", str(ipad_path),
            "-ss", f"{agent_ss:.3f}", "-t", f"{duration:.3f}", "-i", str(agent_path),
            "-loop", "1", "-t", f"{duration:.3f}", "-i", str(overlay_png),
            "-filter_complex", fg, "-map", "[out]", "-r", str(FPS),
            "-c:v", "libx264", "-preset", "fast", "-crf", "18", "-pix_fmt", "yuv420p",
            "-movflags", "+faststart", str(out_mp4),
        ],
        check=True,
    )
    return src.ffprobe_duration(out_mp4)


def render_solo_segment(
    out_mp4: Path,
    agent_path: Path,
    agent_ss: float,
    duration: float,
    overlay_png: Path,
    x: int,
    y: int,
    w: int,
    h: int,
    blur_rect: tuple[int, int, int, int] | None = None,
    blur_enable: str | None = None,
    hold_tail: float = 0.0,
) -> float:
    bg_png = SEG_DIR / "solid-bg.png"
    if not bg_png.exists():
        Image.new("RGB", (W, H), BG).save(bg_png)

    out_dur = duration + hold_tail
    pad_f = f",tpad=stop_mode=clone:stop_duration={hold_tail:.3f}" if hold_tail > 0 else ""
    if blur_rect:
        bx, by, bw, bh = blur_rect
        en = f":enable='{blur_enable}'" if blur_enable else ""
        fg = (
            f"[1:v]setpts=PTS-STARTPTS,fps={FPS},scale={w}:{h}:flags=lanczos{pad_f},split=2[rbase][rblursrc];"
            f"[rblursrc]crop={bw}:{bh}:{bx}:{by},gblur=sigma=18[rblurred];"
            f"[rbase][rblurred]overlay={bx}:{by}{en}[pane];"
            f"[0:v][pane]overlay={x}:{y}[c1];"
            f"[c1][2:v]overlay=0:0,format=yuv420p[out]"
        )
    else:
        fg = (
            f"[1:v]setpts=PTS-STARTPTS,fps={FPS},scale={w}:{h}:flags=lanczos{pad_f}[pane];"
            f"[0:v][pane]overlay={x}:{y}[c1];"
            f"[c1][2:v]overlay=0:0,format=yuv420p[out]"
        )
    subprocess.run(
        [
            FFMPEG, "-v", "error", "-y",
            "-loop", "1", "-t", f"{out_dur:.3f}", "-i", str(bg_png),
            "-ss", f"{agent_ss:.3f}", "-t", f"{duration:.3f}", "-i", str(agent_path),
            "-loop", "1", "-t", f"{out_dur:.3f}", "-i", str(overlay_png),
            "-filter_complex", fg, "-map", "[out]", "-r", str(FPS),
            "-c:v", "libx264", "-preset", "fast", "-crf", "18", "-pix_fmt", "yuv420p",
            "-movflags", "+faststart", str(out_mp4),
        ],
        check=True,
    )
    return src.ffprobe_duration(out_mp4)


def main() -> None:
    missing = [str(p) for p in src.REQUIRED_INPUTS if not p.is_file()]
    if missing:
        raise SystemExit("Missing local inputs:\n" + "\n".join(missing))

    ov_sxs = SEG_DIR / "ov-sxs.png"
    ov_sxs_cli = SEG_DIR / "ov-sxs-cli.png"
    ov_call = SEG_DIR / "ov-solo-call.png"
    ov_moments = SEG_DIR / "ov-solo-moments.png"
    ov_favorites = SEG_DIR / "ov-solo-favorites.png"
    build_sxs_overlay(ov_sxs, show_cli_pill=False)
    build_sxs_overlay(ov_sxs_cli, show_cli_pill=True)
    build_solo_overlay(ov_call, SOLO_C_X, SOLO_C_Y, SOLO_C_W, SOLO_C_H, "v4.6.2 · AI-generated video & audio feeds")
    build_solo_overlay(ov_moments, SOLO_C2_X, SOLO_C2_Y, SOLO_C2_W, SOLO_C2_H, "v4.6.2 · Moments")
    build_solo_overlay(ov_favorites, SOLO_C2_X, SOLO_C2_Y, SOLO_C2_W, SOLO_C2_H, "v4.6.2 · Favorites")

    cards = {c["id"]: c for c in titles.CARDS}
    segments: list[dict] = []
    seg_paths: list[Path] = []
    cursor = 0.0

    def add_seg(name: str, path: Path, dur: float, sources: list[str]) -> float:
        nonlocal cursor
        start = cursor
        segments.append({"name": name, "start": round(start, 3), "duration": round(dur, 3), "sources": sources})
        seg_paths.append(path)
        cursor += dur
        print(f"{name:24s} start={start:6.2f}s dur={dur:5.2f}s", flush=True)
        return start

    def add_card(card_id: str, seg_name: str) -> None:
        c = cards[card_id]
        p = titles.encode(card_id, c["duration"], lambda t, c=c: titles.render_card(c, t))
        add_seg(seg_name, p, src.ffprobe_duration(p), ["motion design"])

    add_card("01-messaging", "card_01_messaging")
    p = SEG_DIR / "seg-01-text-photos.mp4"
    add_seg("01_text_and_photos", p, render_sxs_segment(p, src.IPAD_A, src.AGENT_A, 37.067, 18.649, 27.256, ov_sxs, BLUR_SXS), ["ipad-a.mp4", "agent-a.webm"])

    add_card("02-voice-cli", "card_02_voice_cli")
    p = SEG_DIR / "seg-02a-cli-voice.mp4"
    add_seg("02a_cli_voice", p, render_sxs_segment(p, src.IPAD_A, src.AGENT_A, 64.131, 45.713, 4.264, ov_sxs_cli, BLUR_SXS), ["ipad-a.mp4", "agent-a.webm"])
    p = SEG_DIR / "seg-02b-voice-play.mp4"
    s2b_start = add_seg("02b_voice_play", p, render_sxs_segment(p, src.IPAD_A, src.AGENT_A, 71.186, 52.768, 6.955, ov_sxs, BLUR_SXS), ["ipad-a.mp4", "agent-a.webm"])

    add_card("03-video-channels", "card_03_video_channels")
    p = SEG_DIR / "seg-03a-video-attach.mp4"
    add_seg("03a_video_attach", p, render_sxs_segment(p, src.IPAD_A, src.AGENT_A, 78.141, 59.723, 3.512, ov_sxs, BLUR_SXS), ["ipad-a.mp4", "agent-a.webm"])
    p = SEG_DIR / "seg-03b-video-stream.mp4"
    add_seg(
        "03b_video_stream", p,
        render_sxs_segment(p, src.IPAD_A, src.AGENT_A, 90.071, 71.653, 7.107, ov_sxs, BLUR_SXS, blur_enable="not(between(t,1.45,5.70))"),
        ["ipad-a.mp4", "agent-a.webm"],
    )
    p = SEG_DIR / "seg-03c-channels.mp4"
    add_seg("03c_channels", p, render_sxs_segment(p, src.IPAD_B, src.AGENT_B, 17.365, 4.744, 10.107, ov_sxs, BLUR_SXS), ["ipad-b.mp4", "agent-b.webm"])

    add_card("04-videocall", "card_04_videocall")
    p = SEG_DIR / "seg-04a-call-dial.mp4"
    add_seg("04a_call_dial", p, render_solo_segment(p, src.AGENT_C, 3.504, 3.834, ov_call, SOLO_C_X, SOLO_C_Y, SOLO_C_W, SOLO_C_H, blur_rect=BLUR_CALL_CHAT), ["agent-c.webm"])
    p = SEG_DIR / "seg-04b-call-live.mp4"
    s4b_start = add_seg(
        "04b_call_live", p,
        render_solo_segment(p, src.AGENT_C, 10.588, 9.108, ov_call, SOLO_C_X, SOLO_C_Y, SOLO_C_W, SOLO_C_H, blur_rect=BLUR_CALL_CHAT, blur_enable="gte(t,7.91)"),
        ["agent-c.webm"],
    )

    add_card("05-moments-favs", "card_05_moments_favs")
    p = SEG_DIR / "seg-05a-moments-post.mp4"
    add_seg("05a_moments_post", p, render_solo_segment(p, src.AGENT_C2, 3.798, 9.591, ov_moments, SOLO_C2_X, SOLO_C2_Y, SOLO_C2_W, SOLO_C2_H), ["agent-c2.webm"])
    p = SEG_DIR / "seg-05b-moments-react.mp4"
    add_seg("05b_moments_react", p, render_solo_segment(p, src.AGENT_C2, 19.549, 3.744, ov_moments, SOLO_C2_X, SOLO_C2_Y, SOLO_C2_W, SOLO_C2_H, hold_tail=0.6), ["agent-c2.webm"])
    p = SEG_DIR / "seg-05c-favorites.mp4"
    add_seg(
        "05c_favorites", p,
        render_solo_segment(p, src.AGENT_C2, 25.585, 19.055, ov_favorites, SOLO_C2_X, SOLO_C2_Y, SOLO_C2_W, SOLO_C2_H, blur_rect=BLUR_FAVORITES, blur_enable="lt(t,16.66)", hold_tail=1.0),
        ["agent-c2.webm"],
    )

    p_end = titles.encode("06-closing", titles.CLOSING_DURATION, titles.render_end)
    closing_start = add_seg("06_closing", p_end, src.ffprobe_duration(p_end), ["motion design"])

    concat_txt = SEG_DIR / "concat.txt"
    concat_txt.write_text("".join(f"file '{sp}'\n" for sp in seg_paths))
    picture_mp4 = OUTPUT / "picture.mp4"
    subprocess.run(
        [
            FFMPEG, "-v", "error", "-y", "-f", "concat", "-safe", "0", "-i", str(concat_txt),
            "-c:v", "libx264", "-preset", "medium", "-crf", "18", "-r", str(FPS),
            "-pix_fmt", "yuv420p", "-movflags", "+faststart", str(picture_mp4),
        ],
        check=True,
    )
    total_dur = src.ffprobe_duration(picture_mp4)

    hg_dur = (5.08 - 0.22) / 1.12
    hb_dur = (4.36 - 0.20) / 1.12
    audio_events = [
        {"source": src.VOICE_REPLY.name, "at": round(s2b_start + 1.502, 3), "dur": round(src.ffprobe_duration(src.VOICE_REPLY), 3)},
        {"source": src.CALL_REMOTE.name, "at": round(s4b_start + 0.08, 3), "dur": round(hg_dur, 3), "trim": [0.22, 5.08], "tempo": 1.12},
        {"source": src.CALL_LOCAL.name, "at": round(s4b_start + 0.08 + hg_dur + 0.14, 3), "dur": round(hb_dur, 3), "trim": [0.20, 4.36], "tempo": 1.12},
    ]

    (OUTPUT / "timeline.json").write_text(json.dumps(segments, indent=2) + "\n")
    (OUTPUT / "manifest-base.json").write_text(
        json.dumps(
            {
                "picture": picture_mp4.name,
                "durationSeconds": round(total_dur, 2),
                "closingStartSeconds": round(closing_start, 2),
                "resolution": [W, H],
                "fps": FPS,
                "segments": segments,
                "audioEvents": audio_events,
            },
            indent=2,
        )
        + "\n"
    )
    print("DONE picture", picture_mp4, round(total_dur, 2), flush=True)


if __name__ == "__main__":
    main()
