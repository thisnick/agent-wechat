# Demo and launch gallery

The approved README and gallery image assets live in [`docs/public/demo`](../../public/demo).
The finished 2-minute demo video plays inline in the root README via a [GitHub attachment](https://github.com/user-attachments/assets/62a60a63-18c3-40c0-a450-31c80e4d6070) and is not committed to Git.
This directory preserves the inputs and scripts used to make the README images
and seven Product Hunt launch cards. It has no production account configuration.

## Rebuild images

From the repository root, with Python 3.10+:

```sh
python3 -m venv work/demo-gallery/venv
. work/demo-gallery/venv/bin/activate
python -m pip install -r docs/demo/gallery/requirements.txt
python docs/demo/gallery/render.py
python docs/demo/gallery/readme_images.py
```

`render.py` writes seven 1270 × 760 PNGs, a review sheet (`preview.jpg`), and
`cards.json` under `docs/public/demo/gallery`. `readme_images.py` writes the README
poster, desktop screenshot, and terminal screenshot under `docs/public/demo`.
Both accept `--output-dir`; the gallery also accepts `--captures-dir`. They only
read local files. Outputs are overwritten; no WeChat messages are sent.

The gallery uses Inter Medium (the font and SIL OFL are in
[`../video/fonts`](../video/fonts)), white text, charcoal `#171819`, and
orange `#bd5721` dividers between the title and body. The archived screenshots
are inputs, so rendering cards does not require a running application or browser.

## What is included

| Asset | Source |
| --- | --- |
| Inline demo video (GitHub attachment) | Approved v4.6.2 side-by-side & solo export: 1920 × 1080, 30 fps, 3,630 frames, 121.00 seconds (`< 10 MB` 2-pass H.264; not committed to Git) |
| Desktop screenshot (`desktop.jpg`, `poster.jpg`) | Privacy-blurred Agent WeChat v4.6.2 desktop pane from the approved demo (`captures/desktop-window.png`) |
| Phone reply & terminal crops | Archived crops used by the seven historical Product Hunt launch cards |
| Other gallery screenshots | Synthetic Design team, Jin Wu, and Mei Chen conversations in the React client |
| `fixtures/conversations.json` | Human-readable synthetic scene manifest, not an API import format |
| `fixtures/media/*` | Synthetic illustration, short clip, and text attachment used by the launch cards |

Raw iPad and browser captures and rendered MP4 binaries are deliberately excluded
from Git. The full video edit recipe, section title cards, and re-synthesized
121-second instrumental live in [`../video`](../video/README.md).

To extract an updated desktop frame from an already privacy-masked demo master:

```sh
ffmpeg -ss 19.0 -i /path/to/agent-wechat-demo-master.mp4 -frames:v 1 \
  -vf 'crop=1380:924:494:98' docs/demo/gallery/captures/desktop-window.png
```

Review any replacement screenshots for other chats, notifications, access keys,
and private hostnames before publishing them.

## Synthetic demo material

Generate fresh compressed image and short still-video samples with FFmpeg:

```sh
python docs/demo/gallery/prepare_media.py
```

For an interactive environment without connecting to WeChat, use the built-in
simulator:

```sh
pnpm install --frozen-lockfile
pnpm client:dev
```

See the [client preview](../../../packages/client-ui/README.md) and
[simulator](../../../packages/native-client-rust/crates/wechat-simulator/README.md)
guides.

## Validation status

These are presentation assets for the recorded demo, not an additional capability
guarantee. Current platform packaging and acceptance status lives in the
[platform acceptance checklist](../../../RELEASING.md#platform-release-candidate-acceptance).
