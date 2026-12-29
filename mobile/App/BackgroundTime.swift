import UIKit

/// Asks iOS to keep the app running after it leaves the screen, until `end` or the system's limit.
@MainActor
private final class BackgroundTime {
    private var id = UIBackgroundTaskIdentifier.invalid
    var granted: Bool { id != .invalid }

    init() {
        id = UIApplication.shared.beginBackgroundTask(withName: "Pause or resume") { [weak self] in
            MainActor.assumeIsolated { self?.end() }
        }
    }

    func end() {
        guard granted else { return }
        UIApplication.shared.endBackgroundTask(id)
        id = .invalid
    }
}

extension ClockService {
    /// Returns as soon as the change is drawn. Widgets redraw only after their intent returns, so
    /// waiting for the server there would make the tap look ignored.
    @discardableResult
    static func changeBreak(paused: Bool, sessionID: String) async throws -> Task<Void, Error> {
        let time = await BackgroundTime()
        let change: BreakChange
        do { change = try await shared.drawBreak(paused: paused, sessionID: sessionID) }
        catch {
            await time.end()
            throw error
        }
        let sending = Task {
            do { try await shared.runIntent { try await $0.sendBreak(change) } }
            catch {
                await time.end()
                throw error
            }
            await time.end()
        }
        if await !time.granted { try await sending.value }
        return sending
    }
}
