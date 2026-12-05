# bummybend

**Cross-platform live video databending.** A capture card, camera or video file goes in, the
frames' raw bytes get broken for real on the GPU, and the result comes out live at 60 fps,
ready for an HDMI output. A software replacement for circuit-bent glitch hardware, played
with knobs, a touchscreen or a MIDI controller.

![The bummybend controls](docs/img/ui.jpg)

The rule: **nothing is faked.** Every effect operates on the actual data (bytes, bits,
samples, compressed streams, sync and timing), never an image filter that only looks
glitchy. Effect names say literally what happens to the data: `DROP EVERY NTH BYTE`,
`WORDPAD 0A>0D0A`, `XOR WITH OLD FRAME`.

| | |
|---|---|
| ![original](docs/img/original.jpg) Original | ![phaser](docs/img/phaser.jpg) `PHASER` |
| ![wahwah + flip bits](docs/img/wahwah-flip.jpg) `WAHWAH` + `FLIP BITS` | ![wrong line length + echo](docs/img/line-length-echo.jpg) `WRONG LINE LENGTH` + `ECHO` |
| ![error diffusion + palette](docs/img/palette-diffuse.jpg) `ERROR DIFFUSION` + `SHOW BYTES AS PALETTE` | ![composite + hsync](docs/img/composite-hsync.jpg) `COMPOSITE DECODER PHASE ERROR` + `MISSED HSYNC` |
| ![sort samples](docs/img/sort.jpg) `SORT SAMPLES` | ![address bits swapped](docs/img/address-swap.jpg) `ADDRESS BITS SWAPPED` |

## Platforms

| Platform | Package | Status |
|---|---|---|
| Linux, Steam Deck | `bummybend-<version>-x86_64.AppImage` | ✅ tested on hardware (Steam Deck, Vulkan) |
| macOS (Apple silicon) | `bummybend-<version>-macos-arm64.zip` → `bummybend.app` | ✅ tested on hardware (Apple M4, Metal) |
| Windows | `bummybend-<version>-windows-x64.zip` → `bummybend.exe` | 🟡 built and self-tested in CI, not yet tried on hardware |
| Android, iOS | — | 🔭 planned as a separate native app around the same GPU shaders |

Download from [Releases](../../releases). Every package bundles its own Python and ffmpeg; it
uses the system's GPU driver (Vulkan, Metal or DirectX 12). The macOS app is not signed yet:
the first time, right-click it and choose **Open**.

## Run from source

    ./run.sh                              # Linux / macOS
    run.bat                               # Windows

The first run fetches a private Python 3.12 with [uv](https://docs.astral.sh/uv/) and builds
`.venv`; nothing is installed system-wide. Options:

    --source /dev/video0                  # capture card (Linux)
    --source "avfoundation:USB3 Video"    # capture card (macOS)
    --source "dshow:USB3 Video"           # capture card (Windows)
    --source clip.mp4                     # a video file, looped in real time
    --scene NAME                          # start with a saved scene
    --res 1280x720 --fps 60

Two windows open: **OUTPUT** (the clean picture) and **CONTROLS**. With a second screen
plugged in, the output goes fullscreen on it by itself and the controls stay in a window.

## Playing it

- **Effect strips:** tap the button for off / full, turn the knobs for amount and character.
- **SWAP INPUT:** hot-swap capture cards and videos for the main input or the 2nd source,
  or open any video file. The output keeps running.
- **SCREENS:** choose which screen the output (or the controls) goes fullscreen on.
- **MIDI:** right-click any button or knob, then move a control on your controller to bind
  it. Buttons light up when their effect is on. Bindings save by themselves and can be
  exported and imported. An AKAI MIDI Mix gets the bundled bindings
  (`bindings/akai-midi-mix.json`) the first time it's plugged in.
- **KILL ALL** latches: faders bound to effects do nothing until they are brought back to
  zero, so nothing jumps back on. Every effect also starts at zero when bummybend opens.
- **SCENES:** save every knob plus the MIDI bindings; step through them from MIDI.
- **UI - / +:** zoom the controls for small screens.

Everything is reachable by touch or MIDI; the keys are shortcuts only.

| Key | Action |
|-----|--------|
| F | output fullscreen on the last screen picked |
| Esc | leave fullscreen |
| I | swap input |
| Space | freeze the input |
| R | random patch |
| K | kill all effects |
| P | snapshot to ~/Pictures/bummybend |

## Effects

71 effects. Each has a main knob (0 = off) and one or two character knobs, grouped by the
point in the pipeline where they touch the data:

- **Read the bytes wrong**: wrong line length, wrong frame length, skipped or extra bytes,
  random line shifts, RGB offsets, bit plane delay.
- **Edit the written bytes**: like a hex editor. Flip, rotate or shift bits, add with
  carry, replace or insert or delete bytes, swap nibbles, Gray code, XOR with a byte
  counter, drop or double every Nth byte, WordPad `0A>0D0A`.
- **Dither**: Bayer, random and error-diffusion dithering.
- **Show the bytes wrong**: decode with the wrong pixel format, show bytes as a palette.
- **Hardware faults**: the ways real video hardware breaks, including frame-store address
  and data lines, RAM that isn't refreshed, HDMI link bit errors, lost sync, scaler
  buffers, interlacing and composite colour decoding.
- **Audio** (distort and filter, modulate, time and buffer): the picture is treated as
  sound samples and run through audio effects, as in Audacity raw-data databending.
- **FFT**: a 512-point FFT of the samples, edited and transformed back.
- **Other streams**: another video, an older frame, or live sound mixed into the data.
- **Corrupt compressed video**: frames are really encoded with ffmpeg, the compressed
  bytes are damaged (JPEG scan data, or H.264 keyframes dropped and motion frames
  repeated for datamosh), then decoded.
- **Between frames**: uses the previous output frame.

## Development

    .venv/bin/python -m unittest discover tests     # every effect on this GPU + MIDI logic
    .venv/bin/python -m bummybend --selftest        # what CI runs on each packaged build
    .venv/bin/python -m bummybend.bench [WxH]       # GPU and CPU cost of every effect here
    .venv/bin/python -m bummybend.lab OUTDIR        # contact sheets of effects on real clips
    .venv/bin/python packaging/readme-stills.py CLIP docs/img   # the README stills

[GitHub Actions](.github/workflows/release.yml) runs the tests on Linux, macOS and Windows on
every push, builds the AppImage, the `.app` and the `.exe`, self-tests each package, and on a
`v*` tag publishes them as a release. To build locally:

    packaging/linux/build-appimage.sh                          # Linux AppImage
    python packaging/build-desktop.py VERSION                  # macOS .app / Windows .exe

    bummybend/app.py         windows, knob UI, menus, scenes
    bummybend/engine.py      wgpu device and per-frame compute passes
    bummybend/shaders.py     the WGSL compute shaders (all the effects)
    bummybend/effects.py     effect list, groups and default state
    bummybend/midi.py        MIDI learn, lights, latching, bindings files
    bummybend/codecstage.py  real compressed-video corruption via ffmpeg
    bummybend/source.py      capture card / video file input (V4L2, AVFoundation, DirectShow)
    bummybend/audio.py       sound in and out (PipeWire/PulseAudio, or PortAudio)
    bummybend/selftest.py    headless check of a build

## Steam Deck notes

`DECK-SYSTEM-CHANGES.md` lists everything set up outside this folder on the Deck (a udev
rule that keeps the MacroSilicon MS2109 capture card awake, and an optional GPU clock lock
that `run.sh` uses while bummybend runs), with undo steps for each. SteamOS's read-only
system image is never modified.

## Credits

README stills: *Stunning 4K Drone Footage of Mountain Landscape* by
[Free Stock Footage](https://www.youtube.com/watch?v=AFikfSl1Xl0), licensed
[CC BY](https://creativecommons.org/licenses/by/3.0/), bent by bummybend.
