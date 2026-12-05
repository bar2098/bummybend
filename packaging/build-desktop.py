"""Build the packaged desktop app with PyInstaller: bummybend.app (macOS) or bummybend\\bummybend.exe (Windows).

    python packaging/build-desktop.py [version]

Run it with the Python that has bummybend's requirements plus: pyinstaller pillow imageio-ffmpeg
(imageio-ffmpeg bundles an ffmpeg, used when the system has none). Output goes to dist/, zipped.
Linux uses packaging/linux/build-appimage.sh instead.
"""
import platform
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
version = sys.argv[1] if len(sys.argv) > 1 else "dev"
system = {"darwin": "macos", "win32": "windows"}.get(sys.platform, sys.platform)
arch = {"x86_64": "x64", "AMD64": "x64", "arm64": "arm64", "aarch64": "arm64"}.get(platform.machine(), platform.machine())

cmd = [sys.executable, "-m", "PyInstaller", "--noconfirm", "--clean", "--windowed", "--name", "bummybend",
       "--icon", str(ROOT / "packaging" / "bummybend.png"),
       "--distpath", str(ROOT / "dist"), "--workpath", str(ROOT / "build" / "pyinstaller"),
       "--specpath", str(ROOT / "build" / "pyinstaller"),
       "--paths", str(ROOT), "--collect-submodules", "bummybend",
       "--add-data", f"{ROOT / 'bindings'}{';' if sys.platform == 'win32' else ':'}bindings"]
for pkg in ["wgpu", "imgui_bundle", "glfw", "rendercanvas", "rtmidi", "imageio_ffmpeg", "_sounddevice_data"]:
    cmd += ["--collect-all", pkg]
if sys.platform == "darwin":
    cmd += ["--osx-bundle-identifier", "org.bummybend.bummybend"]
cmd.append(str(ROOT / "packaging" / "entry.py"))
print(" ".join(cmd))
subprocess.run(cmd, check=True)

dist = ROOT / "dist"
name = f"bummybend-{version}-{system}-{arch}"
if sys.platform == "darwin":
    # macOS kills apps that open a camera / capture card / microphone without saying why in Info.plist
    plist = dist / "bummybend.app" / "Contents" / "Info.plist"
    for key, why in [("NSCameraUsageDescription", "bummybend bends the video from your capture card or camera."),
                     ("NSMicrophoneUsageDescription", "bummybend can mix live sound into the video data."),
                     ("CFBundleShortVersionString", version.lstrip("v"))]:
        subprocess.run(["plutil", "-remove", key, str(plist)], capture_output=True)
        subprocess.run(["plutil", "-insert", key, "-string", why, str(plist)], check=True)
    subprocess.run(["codesign", "--force", "--deep", "--sign", "-", str(dist / "bummybend.app")], check=True)
    # ditto keeps the .app's symlinks and signature intact (zipfile would not)
    subprocess.run(["ditto", "-c", "-k", "--keepParent", str(dist / "bummybend.app"), str(dist / f"{name}.zip")],
                   check=True)
else:
    shutil.make_archive(str(dist / name), "zip", dist, "bummybend")
print("built", dist / f"{name}.zip")
