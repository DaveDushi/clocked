import ActivityKit
import Foundation
import WidgetKit

actor PhoneLockScreen: LockScreen {
    private var watching: Set<String> = []

    private var live: [Activity<ClockAttributes>] {
        Activity<ClockAttributes>.activities.filter { $0.activityState == .active || $0.activityState == .stale }
    }

    func shown() -> [ShownActivity] {
        live.map { ShownActivity(id: $0.id, sessionID: $0.attributes.sessionID, state: $0.content.state) }
    }

    func update(_ id: String, to state: ClockAttributes.ContentState, staleDate: Date) async {
        guard let activity = live.first(where: { $0.id == id }) else { return }
        await activity.update(ActivityContent(state: state, staleDate: staleDate))
    }

    func end(_ id: String, with state: ClockAttributes.ContentState) async {
        guard let activity = live.first(where: { $0.id == id }) else { return }
        await activity.end(ActivityContent(state: state, staleDate: nil), dismissalPolicy: .immediate)
    }

    func start(_ attributes: ClockAttributes, state: ClockAttributes.ContentState) throws -> Bool {
        guard ActivityAuthorizationInfo().areActivitiesEnabled else { return false }
        _ = try Activity.request(attributes: attributes,
                                 content: ActivityContent(state: state, staleDate: attributes.deadline),
                                 pushType: .token)
        return true
    }

    func watch(_ tokens: ActivityTokens) {
        for activity in live where watching.insert(activity.id).inserted {
            Task {
                await Self.follow(activity, tokens)
                self.watching.remove(activity.id)
            }
        }
    }

    /// An activity left running by an app version without push has no token and never reports one.
    /// It keeps running and only the app updates it.
    private static func follow(_ activity: Activity<ClockAttributes>, _ tokens: ActivityTokens) async {
        await tokens.began(activity.id, shift: activity.attributes.sessionID)
        let updates = Task {
            // The first token can arrive before this starts listening.
            if let token = activity.pushToken { await tokens.received(hex(token), for: activity.id) }
            for await token in activity.pushTokenUpdates {
                await tokens.received(hex(token), for: activity.id)
            }
        }
        for await state in activity.activityStateUpdates where state == .ended || state == .dismissed { break }
        updates.cancel()
        await tokens.ended(activity.id)
    }

    private static func hex(_ token: Data) -> String {
        token.map { String(format: "%02x", $0) }.joined()
    }

    func reloadWidgets() {
        WidgetCenter.shared.reloadAllTimelines()
        ControlCenter.shared.reloadControls(ofKind: "ClockedControl")
        ControlCenter.shared.reloadControls(ofKind: "BreakControl")
    }
}
