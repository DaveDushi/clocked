import ActivityKit
import Foundation

struct ClockAttributes: ActivityAttributes {
    let sessionID: String
    let start: Date
    let deadline: Date

    struct ContentState: Codable, Hashable {
        let endedAt: Date?
        var current: PhoneSession?
    }
}

extension Notification.Name {
    static let clockedChanged = Notification.Name("clockedChanged")
}

enum SessionStore {
    private static var defaults: UserDefaults {
        let group = Bundle.main.object(forInfoDictionaryKey: "ClockedGroup") as! String
        return UserDefaults(suiteName: group)!
    }

    static var isConnected: Bool { defaults.data(forKey: "sessions") != nil }
    static var lastError: String? { defaults.string(forKey: "lastError") }
    static var accountEmail: String? {
        get { UserDefaults.standard.string(forKey: "accountEmail") }
        set { UserDefaults.standard.set(newValue, forKey: "accountEmail") }
    }

    static func sessions(at date: Date) -> [PhoneSession] {
        guard let data = defaults.data(forKey: "sessions"),
              let list = try? JSONDecoder().decode(SessionList.self, from: data) else { return [] }
        return list.resolved(at: date)
    }

    static func active(at date: Date) -> PhoneSession? {
        sessions(at: date).first { $0.end == nil }
    }

    static func save(_ list: SessionList?) throws {
        if list == nil { accountEmail = nil }
        defaults.set(try list.map { try JSONEncoder().encode($0) }, forKey: "sessions")
        setError(nil)
    }

    static func setError(_ message: String?) {
        defaults.set(message, forKey: "lastError")
        DispatchQueue.main.async {
            NotificationCenter.default.post(name: .clockedChanged, object: nil)
        }
    }
}
