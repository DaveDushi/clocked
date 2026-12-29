import Foundation

struct ShownActivity: Equatable, Sendable {
    let id: String
    let sessionID: String
    var state: ClockAttributes.ContentState
}

/// The Live Activity and widgets. `ClockService` decides what they show; the tests replace this.
protocol LockScreen: Sendable {
    func shown() async -> [ShownActivity]
    func update(_ id: String, to state: ClockAttributes.ContentState, staleDate: Date) async
    func end(_ id: String, with state: ClockAttributes.ContentState) async
    /// False when Live Activities are turned off.
    func start(_ attributes: ClockAttributes, state: ClockAttributes.ContentState) async throws -> Bool
    /// Reports every running activity's push tokens and its end to `tokens`.
    func watch(_ tokens: ActivityTokens) async
    func reloadWidgets() async
}

extension ClockAttributes.ContentState {
    /// The switch the server just confirmed, drawn without a fresh project list.
    func switched(to id: String?, in cached: ProjectScope?) -> Self {
        var state = self
        if let project = cached?.available.first(where: { $0.id == id }) {
            state.projectName = project.name
            state.projectColor = project.color
        } else {
            // The button's own project can be newer than the cache.
            state.projectName = id != nil && id == alternateProjectId ? alternateProjectName : nil
            state.projectColor = nil
        }
        let alternate = cached?.available.first { $0.id != id }
        state.alternateProjectId = alternate?.id
        state.alternateProjectName = alternate?.name
        return state
    }
}
