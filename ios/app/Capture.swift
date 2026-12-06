import AVFoundation

/// Live video through AVFoundation: the device's own cameras, and USB capture cards / webcams wherever iOS
/// lists them as an external camera (USB-C iPads do).
final class Capture: NSObject, AVCaptureVideoDataOutputSampleBufferDelegate {
    struct Source {
        let label: String
        let target: String
        let external: Bool
    }

    private let queue = DispatchQueue(label: "bummybend-camera")
    private var session: AVCaptureSession?
    private var failure: NSObjectProtocol?

    private static func external(_ device: AVCaptureDevice) -> Bool {
        if #available(iOS 17.0, *) {
            return device.deviceType == .external
        }
        return false
    }

    /// Every camera, external (USB) ones first, then the back cameras, then the front.
    func list() -> [Source] {
        var types: [AVCaptureDevice.DeviceType] = [.builtInWideAngleCamera, .builtInUltraWideCamera, .builtInTelephotoCamera]
        if #available(iOS 17.0, *) {
            types.append(.external)
        }
        let found = AVCaptureDevice.DiscoverySession(deviceTypes: types, mediaType: .video, position: .unspecified).devices
        let own = found.filter { !Self.external($0) }
        let ordered = found.filter(Self.external) + own.filter { $0.position != .front } + own.filter { $0.position == .front }
        return ordered.map { Source(label: $0.localizedName, target: "cam:" + $0.uniqueID, external: Self.external($0)) }
    }

    /// The mode to ask a camera for: 1920x1080 if it has it, else the largest smaller one (else the smallest
    /// larger one), at its fastest rate up to 60 a second.
    private static func mode(of device: AVCaptureDevice) -> (format: AVCaptureDevice.Format, frame: CMTime, fps: Double)? {
        var best: (format: AVCaptureDevice.Format, frame: CMTime, fps: Double, score: Double)?
        for format in device.formats {
            let d = CMVideoFormatDescriptionGetDimensions(format.formatDescription)
            let area = Double(d.width) * Double(d.height) / (1920 * 1080)
            let size = d.width == 1920 && d.height == 1080 ? 3 : area <= 1 ? 1 + area : 1 / area
            // the plain 8-bit 4:2:0 mode rather than a 10-bit or full-range variant of the same size
            let plain = CMFormatDescriptionGetMediaSubType(format.formatDescription) == kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
            for range in format.videoSupportedFrameRateRanges where range.minFrameRate <= 60 {
                let fps = min(range.maxFrameRate, 60)
                let score = size * 1000 + fps + (plain ? 0.5 : 0)
                if best == nil || score > best!.score {
                    best = (format, range.maxFrameRate <= 60 ? range.minFrameDuration : CMTime(value: 1, timescale: 60), fps, score)
                }
            }
        }
        return best.map { ($0.format, $0.frame, $0.fps) }
    }

    /// Open a camera. Returns a description ("1920x1080 at 60 fps") or throws with the reason.
    func open(_ id: String) throws -> String {
        close()
        guard let device = AVCaptureDevice(uniqueID: id) else { throw Failure("that camera is not connected") }
        guard let mode = Self.mode(of: device) else { throw Failure("\(device.localizedName) has no video modes") }
        let session = AVCaptureSession()
        let input = try AVCaptureDeviceInput(device: device)
        let output = AVCaptureVideoDataOutput()
        guard session.canAddInput(input), session.canAddOutput(output) else { throw Failure("\(device.localizedName) would not start") }
        try device.lockForConfiguration()
        session.beginConfiguration()
        session.addInput(input)
        session.addOutput(output)
        // the camera's own 4:2:0 bytes where it offers them, so YUV bending gets what the camera made
        let nv12 = kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
        let pixels = output.availableVideoPixelFormatTypes.contains(nv12) ? nv12 : kCVPixelFormatType_32BGRA
        output.videoSettings = [kCVPixelBufferPixelFormatTypeKey as String: pixels]
        output.alwaysDiscardsLateVideoFrames = true
        output.setSampleBufferDelegate(self, queue: queue)
        device.activeFormat = mode.format
        device.activeVideoMinFrameDuration = mode.frame
        device.activeVideoMaxFrameDuration = mode.frame
        session.commitConfiguration()
        device.unlockForConfiguration()
        failure = NotificationCenter.default.addObserver(forName: AVCaptureSession.runtimeErrorNotification, object: session, queue: nil) { note in
            let why = (note.userInfo?[AVCaptureSessionErrorKey] as? NSError)?.localizedDescription ?? "it stopped"
            bummy_info("errors", "camera: \(why)")
        }
        self.session = session
        queue.async { session.startRunning() } // takes a moment: not on the main thread
        let d = CMVideoFormatDescriptionGetDimensions(mode.format.formatDescription)
        return "\(d.width)x\(d.height) at \(Int(mode.fps.rounded())) fps"
    }

    func close() {
        if let failure {
            NotificationCenter.default.removeObserver(failure)
        }
        failure = nil
        if let session {
            queue.async { session.stopRunning() }
        }
        session = nil
    }

    func captureOutput(_ output: AVCaptureOutput, didOutput sample: CMSampleBuffer, from connection: AVCaptureConnection) {
        if let picture = CMSampleBufferGetImageBuffer(sample) {
            Frames.push(picture)
        }
    }
}
