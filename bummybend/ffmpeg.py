"""Which ffmpeg to run: the system's if there is one (it may have hardware decoding), else the one bundled
with packaged builds (imageio-ffmpeg ships a static ffmpeg for Windows, macOS and Linux)."""
import shutil


def _find():
    exe = shutil.which("ffmpeg")
    if exe:
        return exe
    try:
        import imageio_ffmpeg
        return imageio_ffmpeg.get_ffmpeg_exe()
    except Exception:
        return "ffmpeg"                # not found: the error shows up when a source is opened


FFMPEG = _find()
