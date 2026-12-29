#if os(iOS)
import ActivityKit
#endif
import Foundation

struct ClockAttributes {
    let sessionID: String
    let start: Date
    let deadline: Date

    struct ContentState: Codable, Hashable {
        let endedAt: Date?
        var current: PhoneSession?
        var projectName: String?
        var projectColor: String?
        var alternateProjectId: String?
        var alternateProjectName: String?
        /// The workspace the projects belong to. Missing on activities drawn by earlier versions.
        var scope: String?

        static func running(_ session: PhoneSession, scope: ProjectScope?) -> Self {
            let project = scope?.selected
            let alternate = scope?.alternate
            return Self(endedAt: nil, current: session, projectName: project?.name,
                        projectColor: project?.color, alternateProjectId: alternate?.id,
                        alternateProjectName: alternate?.name, scope: scope?.scope)
        }
    }
}

#if os(iOS)
extension ClockAttributes: ActivityAttributes {}
#endif

extension Notification.Name {
    static let clockedChanged = Notification.Name("clockedChanged")
    static let clockedTimesheetChanged = Notification.Name("clockedTimesheetChanged")
}

enum SessionStore {
    private static var defaults: UserDefaults {
        #if SESSION_TESTS
        return testDefaults
        #else
        let group = Bundle.main.object(forInfoDictionaryKey: "ClockedGroup") as! String
        return UserDefaults(suiteName: group)!
        #endif
    }

    #if SESSION_TESTS
    static let testGroup = "ClockedTests." + UUID().uuidString
    private static let testDefaults = UserDefaults(suiteName: testGroup)!
    #endif

    static var projects: ProjectSnapshot? {
        guard let data = defaults.data(forKey: "projects") else { return nil }
        return try? JSONDecoder().decode(ProjectSnapshot.self, from: data)
    }

    static func saveProjects(_ snapshot: ProjectSnapshot?) throws {
        defaults.set(try snapshot.map { try JSONEncoder().encode($0) }, forKey: "projects")
        notify()
    }

    static var isConnected: Bool { defaults.data(forKey: "sessions") != nil }
    static var lastError: String? { defaults.string(forKey: "lastError") }
    static var accountEmail: String? {
        get { UserDefaults.standard.string(forKey: "accountEmail") }
        set { UserDefaults.standard.set(newValue, forKey: "accountEmail") }
    }

    static var list: SessionList? {
        guard let data = defaults.data(forKey: "sessions") else { return nil }
        return try? JSONDecoder().decode(SessionList.self, from: data)
    }

    static func sessions(at date: Date) -> [PhoneSession] {
        list?.resolved(at: date) ?? []
    }

    static func active(at date: Date) -> PhoneSession? {
        sessions(at: date).first { $0.end == nil }
    }

    static func save(_ list: SessionList?) throws {
        if list == nil {
            accountEmail = nil
            defaults.removeObject(forKey: "projects")
        }
        defaults.set(try list.map { try JSONEncoder().encode($0) }, forKey: "sessions")
        setError(nil)
    }

    static func setError(_ message: String?) {
        defaults.set(message, forKey: "lastError")
        notify()
    }

    private static func notify() {
        DispatchQueue.main.async {
            NotificationCenter.default.post(name: .clockedChanged, object: nil)
        }
    }
}
