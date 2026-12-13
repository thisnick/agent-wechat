"""Synthesize the continuous score, mix speech, and export master + <10 MB MP4."""
import hashlib
import json
import subprocess

from config import FFMPEG, MEDIA, OUTPUT
import music


def merge_speech_windows(audio_events: list[dict], gap_merge: float = 0.75) -> list[tuple[float, float]]:
    if not audio_events:
        return []
    spans = sorted((ev["at"], ev["at"] + ev["dur"]) for ev in audio_events)
    merged = [list(spans[0])]
    for s, e in spans[1:]:
        if s <= merged[-1][1] + gap_merge:
            merged[-1][1] = max(merged[-1][1], e)
        else:
            merged.append([s, e])
    return [(a, b) for a, b in merged]


def main() -> None:
    base = json.loads((OUTPUT / "manifest-base.json").read_text())
    picture_mp4 = OUTPUT / base["picture"]
    total_dur = float(base["durationSeconds"])
    closing_at = float(base["closingStartSeconds"])
    audio_events = base["audioEvents"]
    speech_windows = merge_speech_windows(audio_events)

    ducked_wav, _, music_meta = music.synthesize(
        duration=total_dur, closing_at=closing_at, speech_windows=speech_windows
    )

    inputs = ["-i", str(picture_mp4), "-i", str(ducked_wav)]
    filter_parts = ["[1:a]aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo[music]"]
    mix_labels = ["[music]"]
    for idx, ev in enumerate(audio_events):
        in_i = idx + 2
        wav_path = MEDIA / ev["source"]
        inputs.extend(["-i", str(wav_path)])
        delay_ms = max(0, round(ev["at"] * 1000))
        t0, t1 = ev.get("trim", [0.0, ev["dur"]])
        tempo_f = f",atempo={ev['tempo']:.3f}" if ev.get("tempo") else ""
        filter_parts.append(
            f"[{in_i}:a]atrim={t0:.3f}:{t1:.3f},asetpts=PTS-STARTPTS{tempo_f},loudnorm=I=-17:TP=-2:LRA=7,"
            f"aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo,adelay={delay_ms}|{delay_ms}[sp{idx}]"
        )
        mix_labels.append(f"[sp{idx}]")

    filter_parts.append(
        f"{''.join(mix_labels)}amix=inputs={len(mix_labels)}:duration=first:normalize=0,"
        "alimiter=limit=0.95:level=0:latency=1[aout]"
    )

    master_mp4 = OUTPUT / "agent-wechat-demo-master.mp4"
    subprocess.run(
        [
            FFMPEG, "-v", "error", "-y", *inputs,
            "-filter_complex", ";".join(filter_parts),
            "-map", "0:v:0", "-map", "[aout]", "-t", f"{total_dur:.3f}",
            "-c:v", "copy", "-c:a", "aac", "-b:a", "256k", "-ar", "48000",
            "-movflags", "+faststart", str(master_mp4),
        ],
        check=True,
    )

    # 2-pass 1080p encode (<10 MB) for GitHub inline video upload
    final_mp4 = OUTPUT / "agent-wechat-demo.mp4"
    passlog = OUTPUT / "ffmpeg2pass"
    common_v = [
        "-c:v", "libx264", "-preset", "slow", "-b:v", "475k", "-maxrate", "1500k", "-bufsize", "3000k",
        "-pix_fmt", "yuv420p", "-profile:v", "high", "-level", "4.1", "-g", "60",
    ]
    subprocess.run(
        [
            FFMPEG, "-v", "error", "-y", "-i", str(master_mp4), *common_v,
            "-pass", "1", "-passlogfile", str(passlog), "-an", "-f", "mp4", "/dev/null",
        ],
        check=True,
    )
    subprocess.run(
        [
            FFMPEG, "-v", "error", "-y", "-i", str(master_mp4), *common_v,
            "-pass", "2", "-passlogfile", str(passlog),
            "-c:a", "aac", "-b:a", "128k", "-ar", "48000", "-movflags", "+faststart",
            str(final_mp4),
        ],
        check=True,
    )
    for p in OUTPUT.glob("ffmpeg2pass*"):
        p.unlink(missing_ok=True)

    manifest = {
        "output": final_mp4.name,
        "masterOutput": master_mp4.name,
        "durationSeconds": total_dur,
        "bytes": final_mp4.stat().st_size,
        "sha256": hashlib.sha256(final_mp4.read_bytes()).hexdigest(),
        "music": music_meta,
        "segments": base["segments"],
        "audioEvents": audio_events,
    }
    (OUTPUT / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    print("DONE", final_mp4, final_mp4.stat().st_size, flush=True)


if __name__ == "__main__":
    main()
