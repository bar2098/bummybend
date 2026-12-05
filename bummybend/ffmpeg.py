"""Which ffmpeg to run.

Packaged builds (PyInstaller) use the ffmpeg they ship (imageio-ffmpeg). Otherwise the system's comes first
(it may have hardware decoding), then the bundled one. The current folder is never searched: on Windows a
stray ffmpeg.exe there would otherwise win.
"""
import os
import shutil
import sys


def _bundled():
    try:
        import imageio_ffmpeg
        return imageio_ffmpeg.get_ffmpeg_exe()
    except Exception:
        return None


def _find():
    if getattr(sys, "frozen", False):
        exe = _bundled()
        if exe:
            return exe
    if sys.platform == "win32":
        os.environ["NoDefaultCurrentDirectoryInExePath"] = "1"   # which() then skips the current folder
    path = os.pathsep.join(p for p in os.environ.get("PATH", "").split(os.pathsep) if p not in ("", "."))
    return shutil.which("ffmpeg", path=path) or _bundled() or "ffmpeg"


FFMPEG = _find()
