# bummybend

Live databending of a video feed on the GPU. A capture card or a video file goes in, the
frame's raw bytes get broken for real, and the result comes out at 1080p60, ready for an
HDMI output. Built as a software replacement for circuit-bent glitch hardware.

The rule: **nothing is faked.** Every effect operates on the actual data (bytes, bits,
samples, compressed streams, sync and timing), never an image filter that only looks
glitchy. Effect names say literally what happens to the data: `DROP EVERY NTH BYTE`,
`WORDPAD 0A>0D0A`, `XOR WITH OLD FRAME`.

Native Python with wgpu compute shaders (Vulkan), ffmpeg for capture and decode, and a
Dear ImGui knob interface. Developed on a Steam Machine and targeting the Steam Deck (SteamOS);
it should run on any Linux box with a Vulkan GPU.

## Run

    ./run.sh                              # creates .venv on first run, then launches
    ./run.sh --source /dev/video0         # capture card
    ./run.sh --source clip.mp4            # video file, loops in real time
    ./run.sh --res 1280x720 --fps 60 --monitor 1

Two windows open: **OUTPUT** (the clean picture, put it fullscreen on the HDMI out) and
**CONTROLS** (the knobs).

| Key | Action |
|-----|--------|
| F / F11 | output fullscreen |
| Esc | leave fullscreen |
| Space | freeze the input |
| R | random patch |
| K | kill all effects |
| P | snapshot to ~/Pictures/bummybend |

Needs `ffmpeg` and PipeWire/PulseAudio (`parec`, `pacat`) for the audio effects.

## Effects

Each effect has a main knob (0 = off) and one or two character knobs. They are grouped by
the point in the pipeline where they touch the data:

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
  sound samples and run through audio effects.
- **FFT**: a 512-point FFT of the samples, edited and transformed back.
- **Other streams**: another video, an older frame, or live sound mixed into the data.
- **Corrupt compressed video**: frames are really encoded with ffmpeg, the compressed
  bytes are damaged (JPEG scan data, or H.264 keyframes dropped and motion frames
  repeated for datamosh), then decoded.
- **Between frames**: uses the previous output frame.

## Tools

    .venv/bin/python -m bummybend.bench [WxH]   # GPU and CPU cost of every effect on this machine
    .venv/bin/python -m bummybend.lab           # contact sheets of every effect on real clips

## Steam Deck notes

`DECK-SYSTEM-CHANGES.md` lists everything set up outside this folder on the Deck (a udev
rule that keeps the MacroSilicon MS2109 capture card awake, and an optional GPU clock lock
that `run.sh` uses while bummybend runs), with undo steps for each. SteamOS's read-only
system image is never modified.

## Layout

    bummybend/app.py         windows, knob UI, patches
    bummybend/engine.py      wgpu device and per-frame compute passes
    bummybend/shaders.py     the WGSL compute shaders
    bummybend/effects.py     effect list, groups and default state
    bummybend/codecstage.py  real compressed-video corruption via ffmpeg
    bummybend/source.py      capture card / video file input
    bummybend/audio.py       sound in and out
    bummybend/bench.py       per-effect cost measurement
    bummybend/lab.py         effect contact sheets
