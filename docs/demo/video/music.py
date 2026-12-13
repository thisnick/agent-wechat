"""Original, locally synthesized D-major instrumental for the v4.6.2 demo.

No samples or existing recordings: electric-piano-like FM chords, soft
four-on-the-floor kick, sine bass, filtered hats, restrained rim, and a
composed tonic Dmaj7 ending section landing on the closing card.
"""
import json
import math
from pathlib import Path
import subprocess
import wave
import numpy as np

from config import FFMPEG, OUTPUT

MUSIC_DIR = OUTPUT / "music"
MUSIC_DIR.mkdir(parents=True, exist_ok=True)
SR = 48000
DEFAULT_DURATION = 121.00
DEFAULT_CLOSING_AT = 116.80
DEFAULT_SPEECH_WINDOWS = [(37.20, 42.34), (71.51, 79.71)]


def hz(m: int) -> float:
    return 440.0 * 2.0 ** ((m - 69) / 12.0)


def synthesize(
    duration: float = DEFAULT_DURATION,
    closing_at: float = DEFAULT_CLOSING_AT,
    speech_windows: list[tuple[float, float]] | None = None,
) -> tuple[Path, Path, dict]:
    if speech_windows is None:
        speech_windows = list(DEFAULT_SPEECH_WINDOWS)
    n_samples = round(duration * SR)
    rng = np.random.default_rng(281026)
    mix = np.zeros((n_samples, 2), dtype=np.float32)

    def add(at: float, signal: np.ndarray, amp: float = 1.0, pan: float = 0.0) -> None:
        start = round(at * SR)
        if start >= n_samples or start < 0:
            return
        sig = signal[: n_samples - start]
        left = math.cos((pan + 1.0) * math.pi / 4.0)
        right = math.sin((pan + 1.0) * math.pi / 4.0)
        mix[start : start + len(sig), 0] += sig * amp * left
        mix[start : start + len(sig), 1] += sig * amp * right

    def times(length: float) -> np.ndarray:
        return np.arange(round(length * SR), dtype=np.float32) / SR

    def finish_env(t: np.ndarray, length: float, attack: float = 0.01, release: float = 0.08) -> np.ndarray:
        return np.minimum(1.0, t / attack) * np.minimum(1.0, np.maximum(0.0, (length - t) / release))

    def noise_band(length: float, lo: float, hi: float) -> np.ndarray:
        n = round(length * SR)
        x = rng.standard_normal(n)
        freqs = np.fft.rfftfreq(n, 1.0 / SR)
        shape = (1.0 - np.exp(-((freqs / lo) ** 4))) * np.exp(-((freqs / hi) ** 6))
        x = np.fft.irfft(np.fft.rfft(x) * shape, n)
        return (x / (np.std(x) + 1e-8)).astype(np.float32)

    def kick() -> np.ndarray:
        t = times(0.34)
        phase = 2 * np.pi * (48 * t + 62 * 0.018 * (1 - np.exp(-t / 0.018)))
        return (
            0.8 * np.sin(phase) * np.exp(-t / 0.085)
            + 0.035 * noise_band(0.34, 700, 2200) * np.exp(-t / 0.009)
        ) * finish_env(t, 0.34, 0.002, 0.04)

    def hat(opened: bool = False) -> np.ndarray:
        length = 0.16 if opened else 0.065
        t = times(length)
        return (
            noise_band(length, 2700, 7200)
            * np.exp(-t / (0.036 if opened else 0.014))
            * finish_env(t, length, 0.001, 0.02)
        )

    def rim() -> np.ndarray:
        t = times(0.11)
        return (
            np.sin(2 * np.pi * 820 * t)
            + 0.35 * np.sin(2 * np.pi * 1540 * t)
            + 0.22 * noise_band(0.11, 850, 3500)
        ) * np.exp(-t / 0.014) * finish_env(t, 0.11, 0.001, 0.02)

    def bass(m: int, length: float = 0.46) -> np.ndarray:
        t = times(length)
        f = hz(m)
        w = np.sin(2 * np.pi * f * t) + 0.12 * np.sin(2 * np.pi * f * 2 * t) + 0.025 * np.sin(2 * np.pi * f * 3 * t)
        return w * np.exp(-t / (0.23 if length < 1.0 else 1.4)) * finish_env(t, length, 0.012, min(0.35, length * 0.25))

    def keys(m: int, length: float = 4.4) -> np.ndarray:
        t = times(length)
        f = hz(m)
        phase = 2 * np.pi * f * t + 0.52 * np.exp(-t / 0.9) * np.sin(2 * np.pi * f * 2 * t)
        tone = np.sin(phase) + 0.12 * np.sin(2 * np.pi * f * 2.003 * t) + 0.04 * np.sin(2 * np.pi * f * 3 * t)
        return tone * np.exp(-t / 1.65) * finish_env(t, length, 0.014, 0.4)

    def pad(m: int, length: float = 5.3) -> np.ndarray:
        t = times(length)
        f = hz(m)
        tone = (np.sin(2 * np.pi * f * 0.999 * t) + np.sin(2 * np.pi * f * 1.001 * t)) * 0.5
        return tone * finish_env(t, length, 0.7, 0.9)

    # Fit an exact integer number of 4-chord cycles (32 beats each) up to closing_at
    # so the V chord (Aadd9) resolves cleanly onto the Dmaj7 ending section at closing_at.
    start_at = 0.08
    groove_span = closing_at - start_at
    cycles = max(1, round((groove_span * 96.0 / 60.0) / 32.0))
    total_beats = cycles * 32
    beat_sec = groove_span / total_beats
    bpm = 60.0 / beat_sec
    chord_sec = 8.0 * beat_sec

    # Two bars per chord: Dmaj7, Bm7, Gmaj7, Aadd9
    chords = [
        ([50, 57, 61, 66], 38),
        ([47, 54, 57, 62], 35),
        ([43, 54, 59, 62], 31),
        ([45, 52, 59, 61], 33),
    ]
    k = kick()
    r = rim()

    for beat in range(total_beats):
        at = start_at + beat * beat_sec
        add(at, k, 0.19 * (1.0 if beat % 4 == 0 else 0.85))
        if beat % 4 in (1, 3):
            add(at + 0.009, r, 0.035, pan=0.15)
        for sub in range(2):
            tick = at + sub * beat_sec / 2.0 + 0.012
            add(
                tick,
                hat(opened=(beat % 8 == 7 and sub == 1)),
                0.014 * (0.72 if sub == 0 else 1.0),
                pan=(-0.18 if sub == 0 else 0.22),
            )
        _, root = chords[(beat // 8) % 4]
        if beat % 2 == 0:
            add(at + 0.025, bass(root), 0.10)
        if beat % 8 == 6:
            add(at + beat_sec * 0.75, bass(root + 7), 0.045)

    total_blocks = cycles * 4
    for block in range(total_blocks):
        at = start_at + block * chord_sec
        notes, _ = chords[block % 4]
        pad_len = chord_sec + 0.12 if block == total_blocks - 1 else 5.3
        for i, m in enumerate(notes):
            add(at + i * 0.009, keys(m, 4.4), 0.037, pan=-0.4 + i * 0.27)
            add(at, pad(m, pad_len), 0.009, pan=0.35 - i * 0.23)
        for i, m in enumerate(notes[1:]):
            add(at + 5.0 * beat_sec + i * 0.006, keys(m, 1.8), 0.012, pan=0.25 - i * 0.25)

    # Composed tonic resolution on the closing card (percussion drops cleanly at closing_at)
    end_len = max(2.5, duration - closing_at)
    for i, m in enumerate([50, 57, 61, 66]):
        add(closing_at + i * 0.014, keys(m, end_len), 0.038, pan=-0.35 + i * 0.23)
        add(closing_at, pad(m, end_len), 0.007, pan=0.30 - i * 0.20)
    add(closing_at, bass(38, min(end_len, 2.8)), 0.08)

    # Small diffuse echoes soften the synthetic keys/percussion without a heavy reverb tail
    dry = mix.copy()
    for delay, gain in [(0.093, 0.07), (0.151, 0.045), (0.227, 0.025)]:
        d_n = round(delay * SR)
        mix[d_n:] += dry[:-d_n, ::-1] * gain
    del dry

    t = np.arange(n_samples, dtype=np.float32) / SR
    fade = np.minimum(1.0, t / 0.9) * np.minimum(1.0, np.maximum(0.0, (duration - t) / 2.6))
    mix *= fade[:, None]
    peak = float(np.max(np.abs(mix)))
    mix *= 0.65 / max(peak, 1e-9)

    raw_wav = MUSIC_DIR / "original-instrumental.wav"
    levelled_wav = MUSIC_DIR / "music-levelled.wav"
    ducked_wav = MUSIC_DIR / "music-ducked.wav"
    mp3_out = OUTPUT / "demo-background-music.mp3"

    pcm = (np.clip(mix, -1.0, 1.0) * 32767).astype("<i2")
    with wave.open(str(raw_wav), "wb") as w:
        w.setnchannels(2)
        w.setsampwidth(2)
        w.setframerate(SR)
        w.writeframes(pcm.tobytes())

    subprocess.run(
        [
            FFMPEG, "-v", "error", "-y", "-i", str(raw_wav),
            "-af", "loudnorm=I=-26:TP=-6:LRA=6,aresample=48000",
            "-c:a", "pcm_s16le", str(levelled_wav),
        ],
        check=True,
    )

    with wave.open(str(levelled_wav), "rb") as w:
        music = np.frombuffer(w.readframes(w.getnframes()), dtype="<i2").reshape(-1, 2).astype(np.float32) / 32768.0
    music = music[:n_samples]
    tt = np.arange(len(music), dtype=np.float32) / SR
    envelope = np.ones(len(music), dtype=np.float32)
    for ws, we in speech_windows:
        attack = np.clip((tt - (ws - 0.40)) / 0.40, 0.0, 1.0)
        attack = attack * attack * (3.0 - 2.0 * attack)
        release = np.clip((tt - (we + 0.10)) / 0.85, 0.0, 1.0)
        release = release * release * (3.0 - 2.0 * release)
        envelope = np.minimum(envelope, 1.0 - 0.70 * attack * (1.0 - release))
    music *= envelope[:, None]

    with wave.open(str(ducked_wav), "wb") as w:
        w.setnchannels(2)
        w.setsampwidth(2)
        w.setframerate(SR)
        w.writeframes((np.clip(music, -1.0, 1.0) * 32767).astype("<i2").tobytes())

    subprocess.run(
        [FFMPEG, "-v", "error", "-y", "-i", str(levelled_wav), "-c:a", "libmp3lame", "-b:a", "192k", str(mp3_out)],
        check=True,
    )

    meta = {
        "bpm": round(bpm, 2),
        "key": "D major",
        "cycles": cycles,
        "groove_end_seconds": round(closing_at, 3),
        "duration_seconds": round(duration, 3),
        "instruments": ["soft kick", "filtered hats", "rim", "sine bass", "FM electric piano", "quiet pad"],
        "origin": "Locally synthesized original composition; no sampled recordings",
        "music_loudness_target_lufs": -26,
        "speech_duck_db": round(20.0 * math.log10(0.30), 2),
        "speech_windows": [[round(a, 2), round(b, 2)] for a, b in speech_windows],
    }
    (MUSIC_DIR / "music.json").write_text(json.dumps(meta, indent=2) + "\n")
    return ducked_wav, mp3_out, meta


if __name__ == "__main__":
    _, mp3_path, info = synthesize()
    print("DONE music", info["duration_seconds"], mp3_path, flush=True)
