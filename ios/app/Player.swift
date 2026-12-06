import AVFoundation

/// A video file, decoded by the system's own decoder and looped in real time.
final class Player {
    private let queue = DispatchQueue(label: "bummybend-video")
    private var player: AVPlayer?
    private var output: AVPlayerItemVideoOutput?
    private var ended: NSObjectProtocol?
    private var status: NSKeyValueObservation?
    private var name = ""
    private var described = false
    private var converting = false

    /// Start a video. Returns its name (the size follows with the first picture) or throws with the reason.
    func open(_ url: URL) throws -> String {
        close()
        guard FileManager.default.isReadableFile(atPath: url.path) else { throw Failure("\(url.lastPathComponent) is no longer on this device") }
        // the video plays without sound: leave other apps' music alone
        try? AVAudioSession.sharedInstance().setCategory(.ambient)
        let item = AVPlayerItem(url: url)
        let output = AVPlayerItemVideoOutput(pixelBufferAttributes: [kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange])
        item.add(output)
        let player = AVPlayer(playerItem: item)
        player.isMuted = true
        player.actionAtItemEnd = .none // stay on the video at its end, which is where the loop starts again
        ended = NotificationCenter.default.addObserver(forName: .AVPlayerItemDidPlayToEndTime, object: item, queue: .main) { [weak player] _ in
            player?.seek(to: .zero)
        }
        status = item.observe(\.status) { item, _ in
            if item.status == .failed {
                bummy_info("errors", "video: \(item.error?.localizedDescription ?? "this device can't play it")")
            }
        }
        player.play()
        (self.player, self.output, name, described) = (player, output, url.lastPathComponent, false)
        return name
    }

    /// Called before every drawn frame: hand the core the picture for this moment, if it is a new one.
    func tick() {
        guard let output, !converting else { return }
        let time = output.itemTime(forHostTime: CACurrentMediaTime())
        guard output.hasNewPixelBuffer(forItemTime: time), let picture = output.copyPixelBuffer(forItemTime: time, itemTimeForDisplay: nil) else { return }
        if !described {
            described = true
            bummy_info("source", "\(name)  \(CVPixelBufferGetWidth(picture))x\(CVPixelBufferGetHeight(picture)) video")
        }
        // converted off the main thread, so a large frame never holds up the controls
        converting = true
        queue.async {
            Frames.push(picture)
            DispatchQueue.main.async { self.converting = false }
        }
    }

    /// iOS pauses video when the app leaves the screen: carry on when it is back.
    func resume() {
        player?.play()
    }

    func close() {
        player?.pause()
        if let ended {
            NotificationCenter.default.removeObserver(ended)
        }
        (player, output, ended, status) = (nil, nil, nil, nil)
    }
}
