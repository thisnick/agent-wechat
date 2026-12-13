"""Input media locations and FFmpeg duration helper for the v4.6.2 demo edit."""
from pathlib import Path
import subprocess

from config import FFMPEG, MEDIA

IPAD_A = MEDIA / "ipad-a.mp4"
AGENT_A = MEDIA / "agent-a.webm"
IPAD_B = MEDIA / "ipad-b.mp4"
AGENT_B = MEDIA / "agent-b.webm"
AGENT_C = MEDIA / "agent-c.webm"
AGENT_C2 = MEDIA / "agent-c2.webm"

VOICE_REPLY = MEDIA / "voice-haogang.wav"
CALL_REMOTE = MEDIA / "call-haogang.wav"
CALL_LOCAL = MEDIA / "call-haobot.wav"

REQUIRED_INPUTS = [
    IPAD_A,
    AGENT_A,
    IPAD_B,
    AGENT_B,
    AGENT_C,
    AGENT_C2,
    VOICE_REPLY,
    CALL_REMOTE,
    CALL_LOCAL,
]


def ffprobe_duration(path: Path) -> float:
    out = subprocess.check_output(
        ["ffprobe", "-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", str(path)],
        text=True,
    )
    return float(out.strip())
