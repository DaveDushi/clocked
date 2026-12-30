import BackgroundTasks
import UIKit

/// Background pushes reach only an app delegate. They carry no data and mean "refresh now".
final class AppDelegate: NSObject, UIApplicationDelegate {
    func application(_ application: UIApplication,
                     didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil) -> Bool {
        // Later, because a request may only be submitted once launch has registered its handler.
        Task { @MainActor in BackgroundRefresh.connected() }
        return true
    }

    func application(_ application: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken deviceToken: Data) {
        let token = deviceToken.hex
        Task { await ClockService.shared.receivedPushToken(token) }
    }

    func application(_ application: UIApplication, didReceiveRemoteNotification userInfo: [AnyHashable: Any],
                     fetchCompletionHandler completionHandler: @escaping (UIBackgroundFetchResult) -> Void) {
        Task {
            // Never throws and stops itself before iOS runs out of patience, so the handler is always called.
            let changed = await ClockService.shared.refreshInBackground()
            completionHandler(changed ? .newData : .noData)
        }
    }
}

/// Lets iOS wake the closed app now and then, for changes no push announced.
enum BackgroundRefresh {
    /// Listed under BGTaskSchedulerPermittedIdentifiers in project.yml.
    static let id = (Bundle.main.bundleIdentifier ?? "") + ".refresh"

    /// Call at launch and after signing in.
    @MainActor
    static func connected() {
        guard SessionStore.isConnected else { return }
        UIApplication.shared.registerForRemoteNotifications()
        schedule()
    }

    /// Replaces the request already waiting. iOS picks the time and may run it much later.
    static func schedule() {
        guard SessionStore.isConnected else { return }
        let request = BGAppRefreshTaskRequest(identifier: id)
        request.earliestBeginDate = Date(timeIntervalSinceNow: 30 * 60)
        try? BGTaskScheduler.shared.submit(request)
    }

    static func run() async {
        schedule()
        await ClockService.shared.refreshInBackground()
    }
}
