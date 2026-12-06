# bummybend on iOS and iPadOS

The iOS app is the same core as every other platform behind a small Swift shell (`ios/`): camera and
external video devices through AVFoundation, video files, CoreMIDI in and out, and the clean output on
an external display while the controls stay on the device. The controls follow the device in any
orientation.

## Status

Runs on an iPhone 16, sideloaded from the unsigned IPA. The same Swift and Rust code also passes the full
self-test as a Mac build (142 of 142 reference patches on an Apple M4). It has not been run on an iPad, and
these have not each been confirmed on a device yet: USB capture cards, MIDI hardware, and output on an
external display.

## Installing

Releases carry an unsigned `bummybend-<version>-ios-unsigned.ipa`. Sideloading tools (SideStore, AltStore,
Sideloadly) sign it with your own Apple ID when they install it. A free Apple ID signs for 7 days at a
time and allows three sideloaded apps at once.

From source, on a Mac with Xcode and an Apple ID signed in under Xcode > Settings > Accounts:

    rustup target add aarch64-apple-ios
    ios/build.sh            # the unsigned IPA, in dist/
    ios/build.sh install    # sign for the connected device, install and start it
    ios/build.sh selftest   # install, run every reference patch on the device's GPU, print the result

The device must be paired, unlocked and have Developer Mode on.

## What works where

- **Capture cards and webcams over USB** work where iOS lists them as an external camera. USB-C iPads do
  (iPadOS 17 and later). iPhones do not: Apple lists USB video devices on iPad only, and iOS gives apps no
  other way to reach a USB device. On an iPhone, bummybend bends the phone's own cameras and video files.
- **External display:** the output goes fullscreen on it and the controls stay on the device. Installed
  as its own app, bummybend is given the display by iOS as a scene of its own. Run inside another app
  (LiveContainer), iOS only reads the host's settings and offers no such scene; bummybend then puts a window
  on the screen the older way. That fallback has not been confirmed on a device: if the display still
  mirrors the phone, install bummybend as its own app. On iPads with Stage Manager the system may place the
  output differently.
- **MIDI:** USB controllers. There is no Bluetooth MIDI pairing screen.
- **Videos** you pick are copied into the app's Documents folder (visible in the Files app) and listed
  under VIDEOS.
- **Not yet:** snapshots; the sound effects and the second-source effects, as on Android. The camera picture does not rotate with the device, and
  portrait-shot videos play sideways.

## Launch options (debugging)

    xcrun devicectl device process launch --console --terminate-existing --device <udid> org.bummybend.app -- \
      --patch '{"phaser":1.0}' --bindings64 <base64 of a bindings file> --selftest
