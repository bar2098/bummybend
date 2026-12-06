import UIKit

/// The clean output picture, fullscreen on an external display (HDMI through a USB-C or Lightning adapter)
/// whenever one is plugged in. Without this scene iOS would only mirror the device's screen, controls and all.
@objc(OutputScene)
final class OutputScene: UIResponder, UIWindowSceneDelegate {
    /// The scene on the external display, while there is one.
    private(set) static weak var shown: OutputScene?

    var window: UIWindow?
    private let metal = MetalView()

    func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options: UIScene.ConnectionOptions) {
        guard let scene = scene as? UIWindowScene else { return }
        scene.screen.overscanCompensation = .none // every pixel of the display: no shrinking for old TVs
        metal.resized = { [weak self] in self?.attach() }
        let controller = UIViewController()
        controller.view = metal
        let window = UIWindow(windowScene: scene)
        window.rootViewController = controller
        window.isHidden = false
        self.window = window
        Self.shown = self
    }

    /// Hand the display's layer to the core. Before the controls have opened the GPU this does nothing, and
    /// the controls call it again once they have.
    func attach() {
        if metal.pixels.w > 0 && metal.pixels.h > 0 {
            bummy_output(metal.layerPointer, UInt32(metal.pixels.w), UInt32(metal.pixels.h))
        }
    }

    func sceneDidDisconnect(_ scene: UIScene) {
        bummy_output(nil, 0, 0)
        window = nil
    }
}
