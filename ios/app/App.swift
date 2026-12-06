import UIKit

/// bummybend on iOS. Swift owns the screens, the cameras, files and MIDI, and calls into the shared Rust core
/// (ios/src/lib.rs, declared in ios/bummy.h). Info.plist gives the device's own screen to `ControlsScene` and an
/// external display to `OutputScene`.
@main
final class AppDelegate: UIResponder, UIApplicationDelegate {
    func application(_ app: UIApplication, didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]? = nil) -> Bool {
        app.isIdleTimerDisabled = true // a show must not dim or lock the screen
        ScreenOutput.shared.start()
        return true
    }
}

/// The device's own screen: the controls.
@objc(ControlsScene)
final class ControlsScene: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?
    private let controls = Controls()

    func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options: UIScene.ConnectionOptions) {
        guard let scene = scene as? UIWindowScene else { return }
        let window = UIWindow(windowScene: scene)
        window.rootViewController = controls
        window.makeKeyAndVisible()
        self.window = window
    }

    func sceneWillEnterForeground(_ scene: UIScene) {
        controls.resume()
    }

    func sceneDidEnterBackground(_ scene: UIScene) {
        controls.pause()
    }
}

/// A reason to show the user.
struct Failure: LocalizedError {
    let errorDescription: String?

    init(_ why: String) {
        errorDescription = why
    }
}

/// A string from the core: copied, then given back.
func take(_ text: UnsafeMutablePointer<CChar>?) -> String? {
    guard let text else { return nil }
    defer { bummy_free(text) }
    return String(cString: text)
}
