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

/// The same picture where iOS never offers that scene: when bummybend runs inside another app (LiveContainer
/// and the like), iOS only reads the host app's settings, which do not claim the external display, and
/// mirrors the device instead. UIKit's older way of using a second screen still applies there: a window
/// given to the screen directly. It steps in only when no `OutputScene` has appeared.
final class ScreenOutput {
    static let shared = ScreenOutput()
    private var window: UIWindow?
    private var metal: MetalView?
    private var watching: [NSObjectProtocol] = []

    func start() {
        let center = NotificationCenter.default
        watching.append(center.addObserver(forName: UIScreen.didConnectNotification, object: nil, queue: .main) { [weak self] note in
            self?.consider(note.object as? UIScreen)
        })
        watching.append(center.addObserver(forName: UIScreen.didDisconnectNotification, object: nil, queue: .main) { [weak self] note in
            self?.gone(note.object as? UIScreen)
        })
        consider(UIScreen.screens.first { $0 !== UIScreen.main }) // already plugged in when the app starts
    }

    /// Give iOS a moment to connect the scene; take the screen only if it did not.
    private func consider(_ screen: UIScreen?) {
        guard let screen else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.0) { [weak self] in
            guard let self, self.window == nil, OutputScene.shown == nil, UIScreen.screens.contains(screen) else { return }
            screen.overscanCompensation = .none
            let metal = MetalView()
            metal.resized = { [weak self] in self?.attach() }
            let controller = UIViewController()
            controller.view = metal
            let window = UIWindow(frame: screen.bounds)
            window.screen = screen
            window.rootViewController = controller
            window.isHidden = false
            self.window = window
            self.metal = metal
        }
    }

    /// Hand the display's layer to the core (also called by the controls once they have opened the GPU).
    func attach() {
        if let metal, metal.pixels.w > 0 && metal.pixels.h > 0 {
            bummy_output(metal.layerPointer, UInt32(metal.pixels.w), UInt32(metal.pixels.h))
        }
    }

    private func gone(_ screen: UIScreen?) {
        guard let window, window.screen === screen else { return }
        bummy_output(nil, 0, 0)
        self.window = nil
        metal = nil
    }
}
