import AppIntents
import Foundation

#if !WIDGET_EXTENSION
private func inApp(_ action: @escaping @Sendable (ClockService) async throws -> Void) async throws {
    try await ClockService.shared.runIntent(action)
}
#endif

struct ClockInIntent: LiveActivityIntent {
    static var title: LocalizedStringResource = "Clock In"
    func perform() async throws -> some IntentResult {
        #if !WIDGET_EXTENSION
        try await inApp { try await $0.start() }
        #endif
        return .result()
    }
}

struct ClockOutIntent: LiveActivityIntent {
    static var title: LocalizedStringResource = "Clock Out"
    @Parameter(title: "Session ID") var sessionID: String?

    init() {}
    init(sessionID: String) { self.sessionID = sessionID }

    func perform() async throws -> some IntentResult {
        #if !WIDGET_EXTENSION
        let id = sessionID
        try await inApp { try await $0.stop(sessionID: id) }
        #endif
        return .result()
    }
}

struct BreakIntent: LiveActivityIntent {
    static var title: LocalizedStringResource = "Pause or Resume"
    @Parameter(title: "Session ID") var sessionID: String?
    @Parameter(title: "Pause") var pause: Bool

    init() {}
    init(_ session: PhoneSession?) {
        sessionID = session?.id
        pause = session?.paused == false
    }

    func perform() async throws -> some IntentResult {
        #if !WIDGET_EXTENSION
        if let id = sessionID {
            let paused = pause
            try await inApp { try await $0.setPaused(paused, sessionID: id) }
        } else {
            try await inApp { try await $0.start() }
        }
        #endif
        return .result()
    }
}

struct SwitchProjectIntent: LiveActivityIntent {
    static var title: LocalizedStringResource = "Switch Project"
    @Parameter(title: "Project ID") var projectId: String
    @Parameter(title: "Project Name") var projectName: String
    @Parameter(title: "Workspace") var scope: String?

    init() {}
    init(projectId: String, projectName: String, scope: String?) {
        self.projectId = projectId
        self.projectName = projectName
        self.scope = scope
    }

    func perform() async throws -> some IntentResult {
        #if !WIDGET_EXTENSION
        let (id, workspace) = (projectId, scope)
        try await inApp { try await $0.switchProject(id: id, scope: workspace) }
        #endif
        return .result()
    }
}

struct ToggleClockIntent: LiveActivityIntent {
    static var title: LocalizedStringResource = "Toggle Clock"
    func perform() async throws -> some IntentResult {
        #if !WIDGET_EXTENSION
        try await inApp { try await $0.toggle() }
        #endif
        return .result()
    }
}

#if !WIDGET_EXTENSION
struct ClockShortcuts: AppShortcutsProvider {
    static var appShortcuts: [AppShortcut] {
        AppShortcut(intent: ToggleClockIntent(), phrases: ["Toggle my timer in \(.applicationName)"],
                    shortTitle: "Toggle Clock", systemImageName: "stopwatch")
        AppShortcut(intent: ClockInIntent(), phrases: ["Clock in with \(.applicationName)"],
                    shortTitle: "Clock In", systemImageName: "play.fill")
        AppShortcut(intent: ClockOutIntent(), phrases: ["Clock out with \(.applicationName)"],
                    shortTitle: "Clock Out", systemImageName: "stop.fill")
    }
}
#endif
