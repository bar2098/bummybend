import UIKit

/// A view the core draws into: its layer is a CAMetalLayer, measured in the screen's real pixels.
final class MetalView: UIView {
    override class var layerClass: AnyClass { CAMetalLayer.self }

    /// Called when the size in pixels changes.
    var resized: (() -> Void)?
    /// Width and height in pixels (0 before the first layout).
    private(set) var pixels = (w: 0, h: 0)

    /// The layer as the core takes it.
    var layerPointer: UnsafeMutableRawPointer { Unmanaged.passUnretained(layer).toOpaque() }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        setNeedsLayout()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        guard let screen = window?.windowScene?.screen ?? window?.screen else { return }
        contentScaleFactor = screen.nativeScale
        let now = (w: Int(bounds.width * screen.nativeScale), h: Int(bounds.height * screen.nativeScale))
        if now != pixels {
            pixels = now
            resized?()
        }
    }
}
