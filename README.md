# bummybend

**Live video databending, on every platform.**

Remember opening a picture in Audacity? You import a bitmap as raw audio, run a phaser or an echo over
the "sound", export it, and the image comes back wrecked in ways no filter would think of, because the
effect never knew it was touching a picture. bummybend does that to live video, sixty times a second: a
capture card, camera or video file goes in, every frame's raw bytes are read as audio samples and
broken for real on the GPU, and the result goes straight out to a screen.

It is a software replacement for circuit-bent video hardware, played with knobs, a touchscreen or a
MIDI controller.

![The controls, with three effects on](docs/img/ui.jpg)

The rule: **nothing is faked.** Every effect operates on the actual data (bytes, bits, samples,
compressed streams, sync and timing), never an image filter that only looks glitchy. Effect names say
literally what happens to the data: `DROP EVERY NTH BYTE`, `WORDPAD 0A>0D0A`, `XOR WITH OLD FRAME`.

## Five favourites

Stills from one frame of the same clip (the first picture is the untouched frame).

| | |
|---|---|
| ![the original frame](docs/img/original.jpg) | **The original.** A frame is just bytes: red, green, blue, red, green, blue. bummybend reads them the way Audacity's raw import does, as U-Law, A-Law or PCM samples, runs effects on the samples, and writes them back as bytes. |
| ![PHASER](docs/img/phaser.jpg) | **`PHASER`** The Audacity classic. The byte stream goes through a chain of all-pass filters swept by a slow oscillator, so parts of the "sound" cancel against delayed copies of themselves. In a picture that turns into drifting bands where rows smear, invert and comb. |
| ![WORDPAD 0A>0D0A](docs/img/wordpad.jpg) | **`WORDPAD 0A>0D0A`** The famous accident: open an image in WordPad and save it. WordPad "fixes" line endings, so every byte with the value `0A` becomes two bytes, `0D 0A`, and everything after it slides along by one. Here it is done to the live stream, with a knob for which byte value gets it. |
| ![SORT SAMPLES](docs/img/sort.jpg) | **`SORT SAMPLES`** Samples above a threshold are sorted into ascending order inside each block, back into the positions they came from. Bright runs comb themselves into smooth ramps while the dark parts stay put: pixel sorting, derived from the data, not drawn. |
| ![ADDRESS BITS SWAPPED](docs/img/address-swap.jpg) | **`ADDRESS BITS SWAPPED`** A hardware fault. A frame store finds each byte through address lines; cross two of them and every read comes from the wrong place in a regular pattern. Blocks of the picture trade places, at a scale set by which two lines you cross. |
| ![COMPOSITE DECODER PHASE ERROR + MISSED HSYNC](docs/img/composite.jpg) | **`COMPOSITE DECODER PHASE ERROR`** + **`MISSED HSYNC`** Two more faults from real video hardware: the colour subcarrier is decoded at the wrong phase, so hue rotates and bleeds; and some lines miss their sync pulse, so the rows after them start late and tear sideways. |

**…and many more:** 71 effects in all. Wrong line and frame lengths, bit flips, rotations and shifts,
add-with-carry, byte inserts and deletes, dithers, wrong pixel formats, stuck and shorted data lines, RAM
that isn't refreshed, HDMI link errors, wavefolding, bitcrush, filters, ring mod, wah, vibrato,
varispeed, echo, reverb, a 512-point FFT you can shift, blur and freeze, a second video XORed or
multiplied in, live sound mixed into the data, JPEG scan-data corruption, H.264 keyframe dropping
(datamosh), and video feedback.

## Platforms

One codebase, one set of shaders, everywhere. Download from [Releases](../../releases).

| Platform | Package | Status |
|---|---|---|
| Linux, Steam Deck | `bummybend-<version>-x86_64.AppImage` | Tested on a Steam Deck: USB3 capture card in at 1080p60, HDMI out, MIDI controller, 60 fps. The tests and the AppImage's self-test also pass on stock Ubuntu 22.04 (software Vulkan). |
| macOS | `…-macos-arm64.zip` (Apple silicon), `…-macos-x64.zip` (Intel Macs only) | Apple silicon tested (M4). The Intel build passes the self-test under Rosetta; it has not run on an Intel Mac. Unsigned: the first time, right-click the app and choose **Open**. |
| Windows | `…-windows-x64.zip` | Needs a graphics driver with Vulkan (any current NVIDIA, AMD or Intel driver); there is no DirectX path. Passes the self-test under Wine, with Wine's Vulkan and with the Windows Vulkan loader and Mesa's Windows driver. Not yet run on a real Windows machine. |
| Android | `…-android-arm64.apk` | Tested on a Retroid Pocket 5: capture card read straight over USB, clean output on HDMI, MIDI controller. See [Android notes](#android-notes). |
| iOS / iPadOS | `…-ios-unsigned.ipa` (for sideloading tools) | Runs on an iPhone 16 (sideloaded) with the phone's cameras and video files. iPhones cannot use USB capture cards (iOS only supports them on iPads); HDMI output is not confirmed on a device yet. Not yet run on an iPad. See [docs/ios.md](docs/ios.md). |

The desktop packages bundle ffmpeg (capture, video files, and the H.264 effects' encoder and decoder);
everything else is in the one binary. The phone apps need no ffmpeg: their H.264 codec is built in. Each uses the system's GPU driver: Vulkan on Linux, Windows and Android, Metal on macOS and iOS.

The controls reflow from a desktop window down to a phone held upright:

| Phone, sideways | Phone, upright |
|---|---|
| ![phone layout, sideways](docs/img/ui-phone.jpg) | ![phone layout, upright](docs/img/ui-phone-upright.jpg) |

## Playing it

- **Effect strips:** tap the button for off / full; the knobs set amount and character.
- **SWAP INPUT:** hot-swap capture cards, cameras and videos while the output keeps running.
- **Screens:** with a second screen plugged in, the clean output goes fullscreen on it by itself and the
  controls stay on the device. **SCREENS** moves either one (desktop).
- **MIDI:** right-click or long-press any button or knob, then move a control on your controller.
  On phones, **MIDI LEARN** in the settings stays on until you switch it off: tap a button or knob, move
  a control, tap the next one. Buttons light up when their effect is on. Bindings save by themselves and can be exported and
  imported ([an example](examples/midi/akai-midi-mix.json) for the AKAI MIDI Mix). A fresh install has
  no bindings.
- **KILL ALL** latches: faders and knobs bound to effect amounts do nothing until they are brought back
  to zero (they turn orange), so nothing jumps back on. Every effect also starts at zero when the app
  opens. A controller's "send all" button can be bound like any other button.
- **SCENES:** save every knob plus the MIDI bindings; step through them from MIDI.
- **UI − / +:** zoom the controls. Everything is reachable by touch or MIDI; keys are shortcuts only.
- **GPU bar:** the measured GPU time of the current patch against the 60 fps budget. If the GPU falls
  behind, bummybend never queues work on top of it: the frame rate drops honestly, the controls stay
  responsive, and on phones the bend resolution steps down by itself (and says so).

| Key (desktop) | Action |
|-----|--------|
| F | output fullscreen on the last screen picked |
| Esc | leave fullscreen |
| I | swap input |
| Space | freeze the input |
| R | random patch |
| K | kill all effects |
| P | snapshot to ~/Pictures/bummybend |

## What to expect from your hardware

All the bending happens in compute shaders, so the GPU sets the pace. Measured GPU time for one frame
(`bummybend --bench 1920x1080` prints this for your machine):

| | pipeline only | typical effect | `PHASER` | an FFT effect |
|---|---|---|---|---|
| Apple M4, 1080p | 4 ms | 4–8 ms | 8 ms | 20–30 ms |
| Steam Deck, 720p | 2 ms | 2–4 ms | 4.5 ms | 5 ms |
| Retroid Pocket 5 (Adreno 650), 720p | 7 ms | 7–12 ms | 17 ms | 90 ms |
| Retroid Pocket 5, 1080p | 16 ms | 15–26 ms | 32 ms | 200 ms |

60 fps needs the total under 16.7 ms. Pick **BEND RES** to suit: the output is scaled to the screen either
way. For real 1080p60 in, use a USB 3 capture card on a USB 3 port; the common USB 2 cards send 30 real
frames at 1080p (bummybend picks their 720p60 mode instead).

## Why Rust

Yes, "rewrite it in Rust" is a meme. This started as a Python app, and for trying out effects Python was
the right tool. Two things pushed it over:

- **Phones.** The GPU library the effects run on, [wgpu](https://wgpu.rs), is written in Rust. Python can
  only reach it through a wrapper that does not exist on Android or iOS. In Rust the same engine, UI and
  shader files build for all five platforms.
- **One of everything.** Two languages would have meant two engines to keep identical. Instead there is
  one core crate, checked against 142 reference frames that came from the original Python engine, and a
  thin shell per platform that only owns screens, capture and MIDI.

It did not make the effects faster: they are WGSL compute shaders and cost what they cost on the GPU. It
made everything around them leaner (a 9 MB binary, a few milliseconds less CPU per frame, no interpreter
pauses), and it made the phone versions possible at all.

## Building

    cargo run --release -p desktop                 # run it
    cargo test                                     # unit tests, UI layout tests, every reference patch on the GPU
    cargo run --release -p desktop -- --selftest   # what CI runs on each packaged build
    cargo run --release -p desktop -- --bench 1920x1080

    desktop/package/appimage.sh                    # Linux AppImage   (BUNDLE_FFMPEG=1 to include ffmpeg)
    desktop/package/macos.sh                       # macOS .app
    android/build.sh                               # Android APK (SDK + NDK + JDK; no Gradle)
    ios/build.sh                                   # iOS: unsigned IPA; `ios/build.sh install` signs and installs

Options for the desktop app: `--source /dev/video0 | avfoundation:NAME | dshow:NAME | FILE`,
`--res WxH`, `--scene NAME`, `--fps N`. For docs: `--still OUT.png --source CLIP --patch JSON` renders a
bent frame and `--ui-shot OUT.png --source CLIP --size WxH [--phone]` renders the controls at any screen
size, both without opening a window (the pictures on this page are made that way).

[GitHub Actions](.github/workflows/build.yml) runs the tests on Linux, macOS and Windows for every push,
builds every package, self-tests the desktop ones, and publishes a release for every `v*` tag.

    core/       the shared core: engine, UI, MIDI, scenes, the compressed-video effects, self-test
      shaders/  bend.wgsl: every effect, as WGSL compute passes
      data/     effects.json (the effect list), golden.* (reference fingerprints)
    desktop/    Linux / macOS / Windows shell: windows, ffmpeg capture, MIDI, sound, packaging
    android/    Android shell: Java activity + JNI bridge, build script
    ios/        iOS / iPadOS shell: Swift app + C bridge, Xcode project, build script
    uvc/        USB Video Class capture straight from the USB device (what Android uses for capture cards)
    examples/   an example MIDI bindings file
    docs/       Steam Deck notes, iOS notes, pictures

### Tests

- **Engine:** 142 reference patches (every effect at two settings, plus combinations) run through the real
  GPU pipeline and are compared with stored fingerprints from the original engine. The same test is built
  into every app as `--selftest`; on desktop it also sends pictures through the H.264 effects with the
  packaged ffmpeg, untouched (the picture must come back) and with keyframes dropped and motion repeated.
- **UI:** the controls are laid out headless at twelve screen sizes, from a small phone held upright to
  1080p, at several zoom levels: every control must be on screen, at least 40 points to touch, and never
  on top of another; taps and drags are simulated with real touch events. MIDI learn mode is driven the same
  way: tap a control, send a controller message, check the binding, tap the next one.
- **JPEG BYTE CORRUPTION** has its own JPEG encoder and decoder in the core, so it is the same on every
  platform. Unit tests cover the tables, the transform, clean round trips and hundreds of damaged files; a
  further test (run by hand, it needs ffmpeg) decodes the same damaged files with ffmpeg and checks the
  pictures agree.
- **The H.264 effects** share one rule for which pieces of the stream reach the decoder (tested), with
  ffmpeg as the codec on desktop and OpenH264 built into the phone apps. Tests of the built-in stage
  (`cargo test -p bummycore --features h264`) check that a clean stream decodes to the picture, that
  motion keeps being painted onto the old picture after a keyframe is thrown away, and that repeated
  motion frames are decoded again.
- **MIDI, capture and conversion** have unit tests (learn, latching, "send all" dumps, USB video
  descriptor parsing and frame assembly, pixel format conversion).

## Android notes

- **Capture cards** are read directly over USB (Android has no capture-card driver for apps). Android asks
  for the camera permission first: it requires that before any app may open a USB video device, even on
  a device with no camera.
- **Two screens:** the clean output goes to the external display; the controls stay on the device. Some
  handhelds switch their own screen off while video goes out (on Retroid devices the system setting is
  "turn off the screen when outputting video"): turn that off to see the controls.
- **Performance:** phones start at 1280x720. 1080p is one tap away under BEND RES.
- **The compressed-video effects** run on the CPU beside the GPU work, on their own threads. On a Retroid
  Pocket 5 at 1280x720, JPEG BYTE CORRUPTION takes 8 ms a frame; the H.264 effects take about 33 ms, so the
  moshed picture updates about 30 times a second while the output stays at 60.
- **Not on phones yet:** the sound effects and the second-source effects.

## Steam Deck notes

[docs/steam-deck.md](docs/steam-deck.md): the capture card's USB power setting, and an optional helper that
holds the GPU at full clock while bummybend runs.

## Licence

[MIT](LICENSE). The packaged apps also carry software under its own licences: see Credits.

## Credits

Stills and screenshots: *Stunning 4K Drone Footage of Mountain Landscape* by
[Free Stock Footage](https://www.youtube.com/watch?v=AFikfSl1Xl0), licensed
[CC BY](https://creativecommons.org/licenses/by/3.0/), bent by bummybend.

Bundled software: the desktop packages carry [ffmpeg](https://ffmpeg.org) 6.1.1 (static builds from
[ffmpeg-static](https://github.com/eugeneware/ffmpeg-static), GPL), which bummybend runs as a separate
program; its licence text is inside each package. The phone apps carry
[OpenH264](https://github.com/cisco/openh264) (Cisco, BSD 2-Clause), compiled from source.
