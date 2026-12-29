import ActivityKit
import Foundation
import WidgetKit

enum ClockError: LocalizedError {
    case signIn, deviceLimit, signOut, hours
    case unauthorized, keychain, conflict, unavailable, invalidEdit, busy, restricted, pending, paused, rateLimited

    var errorDescription: String? {
        switch self {
        case .signIn: "Sign-in expired or was interrupted. Please sign in again."
        case .deviceLimit: "Remove an unused device in Clocked web settings, then sign in again."
        case .signOut: "Couldn’t revoke this device. Check your connection and try again."
        case .hours: "Couldn’t load your timesheet. Check your connection and try again."
        case .unauthorized: "This device is no longer connected. Sign in again."
        case .keychain: "Unlock your iPhone to access the device token."
        case .conflict: "The session changed. Check the latest times in Clocked."
        case .unavailable: "Couldn’t confirm with Clocked. Refresh to check your session."
        case .invalidEdit: "Choose a clock-out after the start, within eight hours and no later than now."
        case .busy: "Clocked is syncing. Try again in a moment."
        case .restricted: "Your team manager controls timesheet adjustments."
        case .pending: "Your Clocked account is waiting for approval."
        case .paused: "Resume tracking in your Clocked dashboard before clocking in."
        case .rateLimited: "Too many requests. Try again in a minute."
        }
    }
}

private struct Change: Encodable {
    let action: String
    let id: String
    var endMs: Int64?
    var timezone: String?
}

actor ClockService {
    static let shared = ClockService()
    #if DEBUG && targetEnvironment(simulator)
    static let serverURL = URL(string: "http://127.0.0.1:8788")!
    #else
    static let serverURL = URL(string: Bundle.main.object(forInfoDictionaryKey: "ClockedServer") as! String)!
    #endif
    private let client = URLSession(configuration: .ephemeral)
    private var changing = false
    private var revision = 0

    #if DEBUG && targetEnvironment(simulator)
    func connect(token: String) async throws {
        let value = token.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !value.isEmpty, !value.contains(where: { $0.isWhitespace || $0.isNewline })
        else { throw ClockError.unauthorized }
        try await sync(token: value)
    }
    #endif

    func exchange(code: String, verifier: String) async throws {
        struct Credentials: Decodable {
            let token: String
            let email: String
        }
        var request = URLRequest(url: Self.serverURL.appending(path: "mobile/exchange"), timeoutInterval: 15)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.httpBody = try JSONEncoder().encode(["code": code, "verifier": verifier])
        let (data, response) = try await client.data(for: request)
        switch (response as? HTTPURLResponse)?.statusCode {
        case 200, 201: break
        case 409: throw ClockError.deviceLimit
        case 429: throw ClockError.rateLimited
        default: throw ClockError.signIn
        }
        let account = try JSONDecoder().decode(Credentials.self, from: data)
        do {
            try await sync(token: account.token, email: account.email)
        } catch {
            try? await revoke(account.token)
            throw error
        }
    }

    private func revoke(_ token: String) async throws {
        var request = URLRequest(url: Self.serverURL.appending(path: "mobile/disconnect"), timeoutInterval: 10)
        request.httpMethod = "POST"
        request.setValue("Bearer " + token, forHTTPHeaderField: "Authorization")
        let (_, response) = try await client.data(for: request)
        guard let status = (response as? HTTPURLResponse)?.statusCode,
              [200, 204, 401].contains(status) else { throw ClockError.signOut }
    }

    func disconnect() async throws {
        guard !changing else { throw ClockError.busy }
        changing = true
        defer { changing = false }
        revision += 1
        if SessionStore.accountEmail != nil {
            do { try await revoke(DeviceToken.read()) }
            catch ClockError.unauthorized { /* Already signed out locally. */ }
            catch { throw ClockError.signOut }
        }
        try DeviceToken.remove()
        try await publish(nil)
    }

    func refresh() async throws {
        guard SessionStore.isConnected, !changing else { return }
        try await sync()
    }

    /// The account's timesheet, computers included. Never cached on the phone.
    func hours(period: String?, work: String?) async throws -> Hours {
        var url = Self.serverURL.appending(path: "mobile/hours")
        url.append(queryItems: [period.map { URLQueryItem(name: "period", value: $0) },
                                work.map { URLQueryItem(name: "work", value: $0) }].compactMap { $0 })
        var request = URLRequest(url: url, timeoutInterval: 15)
        request.setValue("Bearer " + (try DeviceToken.read()), forHTTPHeaderField: "Authorization")
        guard let (data, response) = try? await client.data(for: request) else { throw ClockError.hours }
        switch (response as? HTTPURLResponse)?.statusCode {
        case 200:
            guard let hours = try? JSONDecoder().decode(Hours.self, from: data) else { throw ClockError.hours }
            return hours
        case 401:
            // A session refresh signs this phone out when its token was revoked.
            try? await refresh()
            throw ClockError.unauthorized
        case 403: throw ClockError.pending
        case 429: throw ClockError.rateLimited
        default: throw ClockError.hours
        }
    }

    func saveEntry(id: String?, date: String, start: String, end: String, overnight: Bool, work: String) async throws {
        struct Entry: Encodable {
            let id: String?
            let date, start, end: String
            let overnight: Bool
            let timezone: String
        }
        let entry = Entry(id: id, date: date, start: start, end: end, overnight: overnight,
                          timezone: TimeZone.current.identifier)
        try await mutateEntry(method: id == nil ? "POST" : "PATCH", work: work, body: JSONEncoder().encode(entry))
    }

    func deleteEntry(id: String, work: String) async throws {
        try await mutateEntry(method: "DELETE", work: work, body: JSONEncoder().encode(["id": id]))
    }

    private func mutateEntry(method: String, work: String, body: Data) async throws {
        struct Reply: Decodable {
            let ok: Bool?
            let error: String?
        }
        struct Rejection: LocalizedError {
            let errorDescription: String?
        }
        var url = Self.serverURL.appending(path: "mobile/manual-session")
        url.append(queryItems: [URLQueryItem(name: "work", value: work)])
        var request = URLRequest(url: url, timeoutInterval: 15)
        request.httpMethod = method
        request.httpBody = body
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("Bearer " + (try DeviceToken.read()), forHTTPHeaderField: "Authorization")
        guard let (data, response) = try? await client.data(for: request) else { throw ClockError.unavailable }
        let reply = try? JSONDecoder().decode(Reply.self, from: data)
        switch (response as? HTTPURLResponse)?.statusCode {
        case 200 where reply?.ok == true: return
        case 401:
            try? await refresh()
            throw ClockError.unauthorized
        case 400, 403:
            guard let error = reply?.error else { throw ClockError.unavailable }
            throw Rejection(errorDescription: error)
        case 404, 409: throw ClockError.conflict
        case 429: throw ClockError.rateLimited
        default: throw ClockError.unavailable
        }
    }

    func start() async throws {
        try await sync(change: Change(action: "start", id: UUID().uuidString.lowercased(),
                                      timezone: TimeZone.current.identifier))
    }

    func stop(sessionID: String?) async throws {
        guard let id = sessionID ?? SessionStore.active(at: Date())?.id else {
            try await refresh()
            return
        }
        try await sync(change: Change(action: "stop", id: id))
    }

    func setPaused(_ paused: Bool, sessionID: String) async throws {
        try await sync(change: Change(action: paused ? "pause" : "resume", id: sessionID))
    }

    func toggle() async throws {
        if let active = SessionStore.active(at: Date()) {
            try await stop(sessionID: active.id)
        } else {
            try await start()
        }
    }

    func edit(sessionID: String, end: Date) async throws {
        try await sync(change: Change(action: "edit", id: sessionID,
                                      endMs: Int64((end.timeIntervalSince1970 * 1000).rounded())))
    }

    // A foreground refresh may finish after a widget action. Only the latest
    // request can publish, and two writes must never race each other.
    private func sync(token newToken: String? = nil, email: String? = nil, change: Change? = nil) async throws {
        guard !changing else { throw ClockError.busy }
        changing = change != nil || newToken != nil
        revision += 1
        let version = revision
        defer { if revision == version { changing = false } }
        do {
            let token = try newToken ?? DeviceToken.read()
            let list = try await request(token: token, change: change)
            guard version == revision else { return }
            changing = true
            if newToken != nil {
                try DeviceToken.save(token)
                SessionStore.accountEmail = email
            }
            try await publish(list)
        } catch {
            guard version == revision else { return }
            changing = true
            if Task.isCancelled && change == nil && newToken == nil { return }
            let failure = error as? ClockError ?? .unavailable
            if newToken == nil {
                if failure == .unauthorized {
                    try DeviceToken.remove()
                    try await publish(nil)
                } else if failure == .conflict, let token = try? DeviceToken.read(),
                          let latest = try? await request(token: token, change: nil) {
                    try await publish(latest)
                }
                SessionStore.setError(failure.localizedDescription)
                reloadWidgets()
            }
            throw failure
        }
    }

    private func request(token: String, change: Change?) async throws -> SessionList {
        var request = URLRequest(url: Self.serverURL.appending(path: "mobile/sessions"), timeoutInterval: 10)
        request.setValue("Bearer " + token, forHTTPHeaderField: "Authorization")
        if let change {
            request.httpMethod = "POST"
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.httpBody = try JSONEncoder().encode(change)
        }
        let (data, response) = try await client.data(for: request)
        switch (response as? HTTPURLResponse)?.statusCode {
        case 200, 201: return try JSONDecoder().decode(SessionList.self, from: data)
        case 401: throw ClockError.unauthorized
        case 403: throw change?.action == "edit" ? ClockError.restricted : ClockError.pending
        case 409 where change?.action == "start" || change?.action == "resume": throw ClockError.paused
        case 409: throw ClockError.conflict
        case 429: throw ClockError.rateLimited
        case 400 where change?.action == "edit": throw ClockError.invalidEdit
        default: throw ClockError.unavailable
        }
    }

    private func reloadWidgets() {
        WidgetCenter.shared.reloadAllTimelines()
        ControlCenter.shared.reloadControls(ofKind: "ClockedControl")
        ControlCenter.shared.reloadControls(ofKind: "BreakControl")
    }

    private func publish(_ list: SessionList?) async throws {
        try SessionStore.save(list)
        reloadWidgets()
        let active = SessionStore.active(at: Date())
        var running = false
        for activity in Activity<ClockAttributes>.activities {
            if let active, activity.attributes.sessionID == (active.shiftId ?? active.id), !running {
                await activity.update(ActivityContent(state: .init(endedAt: nil, current: active),
                                                      staleDate: active.deadline))
                running = true
                continue
            }
            let previous = activity.content.state.current
            let ended = list?.sessions.first { $0.id == (previous?.id ?? activity.attributes.sessionID) }?.end ?? Date()
            await activity.end(ActivityContent(state: .init(endedAt: ended, current: previous), staleDate: nil),
                               dismissalPolicy: .immediate)
        }
        guard let active, !running, ActivityAuthorizationInfo().areActivitiesEnabled else { return }
        let attributes = ClockAttributes(sessionID: active.shiftId ?? active.id, start: active.shiftStart, deadline: active.deadline)
        do {
            _ = try Activity.request(attributes: attributes,
                                     content: ActivityContent(state: .init(endedAt: nil, current: active), staleDate: active.deadline),
                                     pushType: nil)
        } catch {
            SessionStore.setError("Clocked in. Live Activity unavailable. Open Clocked to retry.")
            reloadWidgets()
        }
    }
}
