# Demo video source

This directory holds the reproducible edit recipe for the Agent WeChat v4.6.2
demo: Official WeChat on iPad alongside Agent WeChat for text, quoted replies,
photos, `wx` CLI voice-note sending, incoming voice playback, video sending, and
inline WeChat Channels streaming, followed by solo Agent WeChat views for
end-to-end video calling (using synthetic AI-generated video and spoken audio
feeds), Moments publishing and live reactions, and tagged Favorites notes.

The final cut is **1920 × 1080, 30 fps, 3,630 frames (121.00 seconds)**.
The `< 10 MB` 2-pass H.264 export (`9,399,677` bytes) plays inline in the root
README via a GitHub user-attachment URL and is not committed to Git. Private
raw captures, credentials, and intermediate renders also stay outside Git. Both
the section title cards and the synthesized instrumental can be generated
without any private recordings. README and launch-gallery images have their own
[rebuild guide](../gallery/README.md).

## Run

Requires Python 3.10+, FFmpeg with H.264/AAC/MP3 encoders, and the Python
packages in `requirements.txt`. Run from the repository root:

```sh
python3 -m venv work/demo-video/venv
. work/demo-video/venv/bin/activate
python -m pip install -r docs/demo/video/requirements.txt

# Independent previews; no recordings required.
python docs/demo/video/titles.py --frames
python docs/demo/video/titles.py
python docs/demo/video/music.py

# Full edit, with the local inputs listed below in DEMO_MEDIA_DIR.
python docs/demo/video/render.py
python docs/demo/video/finish.py
```

Outputs go to `work/demo-video/render/` (override with `DEMO_OUTPUT_DIR`;
override inputs with `DEMO_MEDIA_DIR` and the FFmpeg binary with `FFMPEG`).
`finish.py` writes both `agent-wechat-demo-master.mp4` (`CRF 18`, `256 kbps`
AAC) and `agent-wechat-demo.mp4` (`2-pass 475 kbps` video + `128 kbps` AAC,
`< 10 MB` for GitHub inline video). `demo-background-music.mp3` is the
standalone 121-second instrumental without dialogue ducking, and
`motion-preview.mp4` previews all five preceding section cards and the closing
card. None of these scripts contact a daemon or send messages.

## Local inputs

Place these files in `work/demo-video/input/` when rebuilding the full video:

| Filename | Recording |
| --- | --- |
| `ipad-a.mp4` | iPad capture (1280 × 720) for messaging, photos, voice notes, and video |
| `agent-a.webm` | Synchronized Agent WeChat capture (1348 × 902) for Takes 1–3a/3b |
| `ipad-b.mp4` | iPad capture (1280 × 720) for forwarded WeChat Channels post |
| `agent-b.webm` | Synchronized Agent WeChat capture (1348 × 902) for Channels inline stream |
| `agent-c.webm` | Solo Agent WeChat capture (1540 × 902) for live synthetic video call & split chat |
| `agent-c2.webm` | Solo Agent WeChat capture (1540 × 948) for Moments post/reaction & Favorites note/tags |
| `voice-haogang.wav` | Spoken voice-note reply audio (5.14 s) |
| `call-haogang.wav` | Remote call participant spoken line (5.35 s) |
| `call-haobot.wav` | Local call participant spoken line (4.66 s) |

Time-gated Gaussian blur masks in `render.py` obscure unrelated sidebar
conversations and pre-existing Favorites rows while disabling the sidebar mask
during the full-bleed 16:9 video lightbox and after the Favorites `Travel` tag
filters the list down to the newly created note. Review any replacement footage
for unrelated chats, notifications, or account identifiers before exporting.

## Edit and motion direction

- **Real-time `1.0x` pacing** across every recorded beat, trimming only idle
  upload or backend waits between actions.
- **Preceding section title cards** instead of persistent bottom captions,
  leaving maximum canvas area for the side-by-side (`416 × 928` iPad +
  `1384 × 928` Agent WeChat) and solo (`1540 × 902` / `1540 × 948`) panes.
- **Typography**: Inter Medium (optical size 32), white `#F4F5F7` and muted
  `#A8ADB4` on `#171819` charcoal, with `#BD5721` drawn orange underlines.
- **Illustrative CLI command banner**: during `02a_cli_voice`, `render.py`
  draws a PIL command overlay naming the `wx messages send --voice` invocation
  executed during capture and summarizing its effect; it is an editorial
  annotation rather than captured terminal stdout, kept verbatim so `render.py`
  reproduces the published export.

The approved segment timing is recorded in `approved-timeline.json`.

## Audio

`music.py` synthesizes a continuous 121.00-second instrumental in D major using
NumPy—no loop seams or sampled recordings: soft four-on-the-floor kick, filtered
hats, rim, sine bass, FM electric-piano chords, and a quiet pad. Six complete
four-chord cycles (`Dmaj7 → Bm7 → Gmaj7 → Aadd9`, 192 beats at `98.7 BPM`) run
from `0.08 s` to `116.80 s`, where percussion drops out on the downbeat of the
closing card and resolves onto a sustained `Dmaj7` tonic ending chord that fades
to silence over the final `2.6 s`. FFmpeg levels the instrumental bed to
`−26 LUFS`, and a smooth S-curve envelope lowers it by `10.46 dB` across the
two speech windows (`37.20–42.34 s` and `71.51–79.71 s`).

## Verify an export

```sh
ffprobe -v error -show_entries format=duration,size:stream=codec_name,width,height,r_frame_rate,nb_frames \
  -of json work/demo-video/render/agent-wechat-demo.mp4
ffmpeg -v error -i work/demo-video/render/agent-wechat-demo.mp4 -f null -
```

The bundled, unmodified Inter font is licensed under the SIL Open Font License;
see `fonts/OFL.txt`.
