import AVFoundation
import UIKit
import UniformTypeIdentifiers

/// The controls, on the device's own screen. The picture goes to the preview and, when one is plugged in, to an
/// external display (Output.swift).
final class Controls: UIViewController, UIDocumentPickerDelegate {
    /// What the open file picker is for.
    private enum Picking {
        case video, bindings, export
    }

    private let metal = MetalView()
    private let capture = Capture()
    private let player = Player()
    private let midi = Midi()
    private var link: CADisplayLink?
    private var target = ""
    private var picking = Picking.video
    private var foreground = false
    private var started = false
    private var unusable = false

    /// Saved state and scenes.
    private static let dataDir = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0].path
    /// Videos live in the app's Documents folder, which the Files app shows too.
    private static let videos = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]

    override var prefersStatusBarHidden: Bool { true }
    // the controls follow the device, whichever way up it is held
    override var supportedInterfaceOrientations: UIInterfaceOrientationMask { .all }
    // one stray swipe from an edge must not leave the app in the middle of a show
    override var preferredScreenEdgesDeferringSystemGestures: UIRectEdge { .all }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .black
        view.isMultipleTouchEnabled = true
        metal.isMultipleTouchEnabled = true
        // a new size (the first layout, or the device was turned): the core lays the controls out again
        metal.resized = { [weak self] in self?.attach() }
        // inside the safe area: clear of the camera island, the rounded corners and the home bar
        metal.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(metal)
        let safe = view.safeAreaLayoutGuide
        NSLayoutConstraint.activate([
            metal.topAnchor.constraint(equalTo: safe.topAnchor), metal.bottomAnchor.constraint(equalTo: safe.bottomAnchor),
            metal.leadingAnchor.constraint(equalTo: safe.leadingAnchor), metal.trailingAnchor.constraint(equalTo: safe.trailingAnchor),
        ])
    }

    // ---- the controls surface and the display link ----------------------------------------------

    /// The app came to the front.
    func resume() {
        foreground = true
        player.resume()
        attach()
    }

    /// The app left the screen, where iOS allows no drawing.
    func pause() {
        foreground = false
        link?.invalidate()
        link = nil
        _ = bummy_surface(nil, 0, 0, 1, "")
    }

    private func attach() {
        guard foreground, !unusable, metal.pixels.w > 0, metal.pixels.h > 0 else { return }
        if let why = take(bummy_surface(metal.layerPointer, UInt32(metal.pixels.w), UInt32(metal.pixels.h), Float(metal.contentScaleFactor), Self.dataDir)) {
            // no usable GPU: say so instead of a black screen
            unusable = true
            let alert = UIAlertController(title: "bummybend can't run on this device", message: why, preferredStyle: .alert)
            DispatchQueue.main.async { self.present(alert, animated: true) }
            return
        }
        if link == nil {
            let link = CADisplayLink(target: self, selector: #selector(frame))
            link.preferredFrameRateRange = CAFrameRateRange(minimum: 30, maximum: 60, preferred: 60) // 60 a second at most
            link.add(to: .main, forMode: .common)
            self.link = link
        }
        if !started {
            started = true
            start()
        }
    }

    @objc private func frame() {
        player.tick()
        bummy_render()
        while let action = take(bummy_poll()) {
            handle(action)
        }
    }

    private func start() {
        midi.start()
        OutputScene.shown?.attach()
        ScreenOutput.shared.attach()
        let center = NotificationCenter.default
        center.addObserver(forName: AVCaptureDevice.wasConnectedNotification, object: nil, queue: .main) { [weak self] note in
            self?.plugged(note.object as? AVCaptureDevice, attached: true)
        }
        center.addObserver(forName: AVCaptureDevice.wasDisconnectedNotification, object: nil, queue: .main) { [weak self] note in
            self?.plugged(note.object as? AVCaptureDevice, attached: false)
        }
        sendSources()
        applyOptions()
        // a USB capture card if one is plugged in; else what was open last time; else a camera
        let saved = take(bummy_saved_target()) ?? ""
        let cameras = capture.list()
        if let card = cameras.first(where: { $0.external }) {
            open(card.target)
        } else if !saved.isEmpty, !saved.hasPrefix("cam:") || cameras.contains(where: { $0.target == saved }) {
            open(saved)
        } else if let camera = cameras.first {
            open(camera.target)
        }
    }

    /// Launch options, for automated tests and for setting a device up from a Mac
    /// (`xcrun devicectl device process launch --device <id> org.bummybend.app -- <options>`):
    ///   --patch '{"phaser":1.0,"res":"1280x720"}'   knobs and settings to apply
    ///   --bindings64 BASE64                          a MIDI bindings file (base64 of its text)
    ///   --selftest                                   run the self-test and log its result
    private func applyOptions() {
        let args = CommandLine.arguments
        let value = { (name: String) in args.firstIndex(of: name).flatMap { $0 + 1 < args.count ? args[$0 + 1] : nil } }
        if let patch = value("--patch") {
            bummy_info("patch", patch)
        }
        if let bindings = value("--bindings64") {
            if let text = Data(base64Encoded: bindings).flatMap({ String(data: $0, encoding: .utf8) }) {
                bummy_info("bindings", text)
            } else {
                bummy_info("status", "bindings64 is not valid base64")
            }
        }
        if args.contains("--selftest") {
            Thread.detachNewThread { bummy_info("status", take(bummy_selftest()) ?? "") }
        }
    }

    // ---- touch ----------------------------------------------------------------------------------

    private func send(_ touches: Set<UITouch>, _ phase: UInt32) {
        let scale = metal.contentScaleFactor
        for touch in touches {
            let at = touch.location(in: metal)
            // a finger is the same UITouch object from down to up
            let id = UInt64(UInt(bitPattern: Unmanaged.passUnretained(touch).toOpaque()))
            bummy_touch(id, phase, Float(at.x * scale), Float(at.y * scale))
        }
    }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        send(touches, 0)
    }

    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
        send(touches, 1)
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
        send(touches, 2)
    }

    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
        send(touches, 3)
    }

    // ---- what the core asks for -----------------------------------------------------------------

    private func handle(_ action: String) {
        let p = action.components(separatedBy: "\t")
        switch p[0] {
        case "open":
            open(p.count > 1 ? p[1] : "")
        case "pick":
            choose(UIDocumentPickerViewController(forOpeningContentTypes: [.movie], asCopy: true), for: .video)
        case "rescan":
            sendSources()
        case "import":
            choose(UIDocumentPickerViewController(forOpeningContentTypes: [.json], asCopy: true), for: .bindings)
        case "export":
            let file = FileManager.default.temporaryDirectory.appendingPathComponent("bummybend-midi.json")
            do {
                try (take(bummy_bindings()) ?? "").write(to: file, atomically: true, encoding: .utf8)
                choose(UIDocumentPickerViewController(forExporting: [file], asCopy: true), for: .export)
            } catch {
                bummy_info("status", "could not write that file: \(error.localizedDescription)")
            }
        case "midi":
            if p.count == 4, let a = UInt8(p[1]), let b = UInt8(p[2]), let c = UInt8(p[3]) {
                midi.send([a, b, c])
            }
        default:
            break
        }
    }

    private func choose(_ picker: UIDocumentPickerViewController, for what: Picking) {
        picking = what
        picker.delegate = self
        present(picker, animated: true)
    }

    private func sendSources() {
        bummy_info("sources", capture.list().map { "\($0.label)\t\($0.target)\n" }.joined())
        let names = (try? FileManager.default.contentsOfDirectory(atPath: Self.videos.path)) ?? []
        let videos = names.filter { UTType(filenameExtension: ($0 as NSString).pathExtension)?.conforms(to: .movie) == true }.sorted()
        bummy_info("files", videos.map { "\($0)\t\($0)\n" }.joined())
    }

    /// `target`: "cam:<id>" for a camera or capture card, else the name of a video in Documents.
    private func open(_ target: String) {
        self.target = target
        capture.close()
        player.close()
        bummy_info("errors", "")
        bummy_info("source", "")
        bummy_info("target", target)
        if target.isEmpty { return }
        do {
            if !target.hasPrefix("cam:") {
                bummy_info("source", try player.open(Self.videos.appendingPathComponent(target)))
                return
            }
            // iOS only hands over frames from a camera or a capture card once the user allows it
            switch AVCaptureDevice.authorizationStatus(for: .video) {
            case .authorized:
                bummy_info("source", try capture.open(String(target.dropFirst(4))))
            case .notDetermined:
                bummy_info("source", "waiting for permission")
                AVCaptureDevice.requestAccess(for: .video) { _ in
                    DispatchQueue.main.async {
                        if self.target == target { self.open(target) }
                    }
                }
            default:
                bummy_info("errors", "iOS needs the camera permission for cameras and capture cards. Allow it in Settings > Privacy & Security > Camera.")
            }
        } catch {
            bummy_info("errors", error.localizedDescription)
        }
    }

    private func plugged(_ device: AVCaptureDevice?, attached: Bool) {
        sendSources()
        guard let device, device.hasMediaType(.video) else { return }
        let target = "cam:" + device.uniqueID
        // a capture card that was just plugged in (or re-plugged) becomes the input by itself
        if attached {
            open(target)
        } else if target == self.target {
            bummy_info("errors", "the capture device was unplugged")
        }
    }

    func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
        guard let picked = urls.first else { return }
        switch picking {
        case .video:
            // the picker hands over a temporary copy: keep it in Documents, so the video is still there next time
            let kept = Self.videos.appendingPathComponent(picked.lastPathComponent)
            do {
                try? FileManager.default.removeItem(at: kept)
                try FileManager.default.moveItem(at: picked, to: kept)
            } catch {
                bummy_info("errors", "could not keep the video: \(error.localizedDescription)")
                return
            }
            sendSources()
            open(kept.lastPathComponent)
        case .bindings:
            defer { try? FileManager.default.removeItem(at: picked) }
            do {
                // a bindings file is a few kilobytes: read no more than could be one
                let text = try FileHandle(forReadingFrom: picked).read(upToCount: 1 << 20) ?? Data()
                bummy_info("bindings", String(decoding: text, as: UTF8.self))
            } catch {
                bummy_info("status", "could not read that file: \(error.localizedDescription)")
            }
        case .export:
            bummy_info("status", "exported the MIDI bindings")
        }
    }
}
