import Foundation

struct ClockAPI: Sendable {
    let server: URL
    let send: ClockService.Send

    private func call(_ path: String, method: String = "GET", token: String? = nil,
                      query: [URLQueryItem]? = nil, body: Data? = nil, timeout: TimeInterval = 10)
        async throws -> (Data, Int) {
        var url = server.appending(path: "mobile/" + path)
        if let query { url.append(queryItems: query) }
        var request = URLRequest(url: url, timeoutInterval: timeout)
        request.httpMethod = method
        if let token { request.setValue("Bearer " + token, forHTTPHeaderField: "Authorization") }
        if let body {
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.httpBody = body
        }
        let (data, response) = try await send(request)
        return (data, (response as? HTTPURLResponse)?.statusCode ?? 0)
    }

    struct Credentials: Decodable, Sendable {
        let token: String
        let email: String
    }

    func exchange(code: String, verifier: String) async throws -> Credentials {
        let body = try JSONEncoder().encode(["code": code, "verifier": verifier])
        let (data, status) = try await call("exchange", method: "POST", body: body, timeout: 15)
        switch status {
        case 200, 201: return try JSONDecoder().decode(Credentials.self, from: data)
        case 409: throw ClockError.deviceLimit
        case 429: throw ClockError.rateLimited
        default: throw ClockError.signIn
        }
    }

    func revoke(_ token: String) async throws {
        let (_, status) = try await call("disconnect", method: "POST", token: token)
        guard [200, 204, 401].contains(status) else { throw ClockError.signOut }
    }

    private static var pushEnvironment: String {
        Bundle.main.object(forInfoDictionaryKey: "ClockedPushEnvironment") as? String == "production"
            ? "production" : "sandbox"
    }

    func register(_ upload: ActivityTokens.Upload, credential: String) async throws {
        var body = ["shiftId": upload.shiftId]
        if let token = upload.token {
            body["token"] = token
            body["environment"] = Self.pushEnvironment
        }
        let method = upload.token == nil ? "DELETE" : "POST"
        let (_, status) = try await call("activity", method: method, token: credential, body: JSONEncoder().encode(body))
        // A server without this row, or without push at all, has nothing left to delete.
        guard (200..<300).contains(status) || (upload.token == nil && status == 404) else {
            throw ClockError.unavailable
        }
    }

    /// Where background pushes reach this phone. A nil token removes the server's row.
    func registerPush(_ token: String?, credential: String) async throws {
        let body = try token.map { try JSONEncoder().encode(["token": $0, "environment": Self.pushEnvironment]) }
        let (_, status) = try await call("push", method: token == nil ? "DELETE" : "POST", token: credential,
                                         body: body, timeout: token == nil ? 5 : 10)
        guard (200..<300).contains(status) else { throw ClockError.unavailable }
    }

    enum ProjectChange: Sendable {
        case pick(ProjectSwitch)
        case create(name: String, scope: String, activate: Bool)
        case archive(id: String)
    }

    struct ProjectReply: Decodable, Sendable {
        let project: ClockProject?
        let activeProjectId: String?
    }

    func projects(token: String, timeout: TimeInterval) async throws -> ProjectSnapshot {
        try await projectRequest(token: token, timeout: timeout)
    }

    func updateProject(_ change: ProjectChange, token: String) async throws -> ProjectReply {
        switch change {
        case .pick(let pick):
            let body = try JSONEncoder().encode(pick)
            return try await projectRequest("/switch", method: "POST", body: body, token: token)
        case .create(let name, let scope, let activate):
            let body = try JSONSerialization.data(withJSONObject: ["name": name, "scope": scope, "activate": activate])
            return try await projectRequest(method: "POST", body: body, token: token)
        case .archive(let id):
            let body = try JSONEncoder().encode(["archived": true])
            return try await projectRequest("/" + id, method: "PATCH", body: body, token: token)
        }
    }

    private func projectRequest<Reply: Decodable>(_ path: String = "", method: String = "GET", body: Data? = nil,
                                                  token: String, timeout: TimeInterval = 10) async throws -> Reply {
        let (data, status) = try await call("projects" + path, method: method, token: token, body: body, timeout: timeout)
        switch status {
        case 200, 201: return try JSONDecoder().decode(Reply.self, from: data)
        case 401: throw ClockError.unauthorized
        case 409 where path.isEmpty: throw ClockError.duplicateProject
        case 429: throw ClockError.rateLimited
        default: throw ClockError.project
        }
    }

    func hours(period: String?, work: String?, token: String) async throws -> Hours {
        let query = [period.map { URLQueryItem(name: "period", value: $0) },
                     work.map { URLQueryItem(name: "work", value: $0) }].compactMap { $0 }
        guard let (data, status) = try? await call("hours", token: token, query: query, timeout: 15)
        else { throw ClockError.hours }
        switch status {
        case 200:
            guard let hours = try? JSONDecoder().decode(Hours.self, from: data) else { throw ClockError.hours }
            return hours
        case 401: throw ClockError.unauthorized
        case 403: throw ClockError.pending
        case 429: throw ClockError.rateLimited
        default: throw ClockError.hours
        }
    }

    func saveEntry(id: String?, date: String, start: String, end: String, overnight: Bool, work: String,
                   token: String) async throws {
        struct Entry: Encodable {
            let id: String?
            let date, start, end: String
            let overnight: Bool
            let timezone: String
        }
        let entry = Entry(id: id, date: date, start: start, end: end, overnight: overnight,
                          timezone: TimeZone.current.identifier)
        try await mutateEntry(method: id == nil ? "POST" : "PATCH", work: work, body: JSONEncoder().encode(entry),
                              token: token)
    }

    func deleteEntry(id: String, work: String, token: String) async throws {
        try await mutateEntry(method: "DELETE", work: work, body: JSONEncoder().encode(["id": id]), token: token)
    }

    private func mutateEntry(method: String, work: String, body: Data, token: String) async throws {
        struct Reply: Decodable {
            let ok: Bool?
            let error: String?
        }
        struct Rejection: LocalizedError {
            let errorDescription: String?
        }
        let query = [URLQueryItem(name: "work", value: work)]
        guard let (data, status) = try? await call("manual-session", method: method, token: token, query: query,
                                                  body: body, timeout: 15) else { throw ClockError.unavailable }
        let reply = try? JSONDecoder().decode(Reply.self, from: data)
        switch status {
        case 200 where reply?.ok == true: return
        case 401: throw ClockError.unauthorized
        case 400, 403:
            guard let error = reply?.error else { throw ClockError.unavailable }
            throw Rejection(errorDescription: error)
        case 404, 409: throw ClockError.conflict
        case 429: throw ClockError.rateLimited
        default: throw ClockError.unavailable
        }
    }

    struct Change: Encodable, Sendable {
        let action: String
        var id: String
        var endMs: Int64?
        var timezone: String?
    }

    func sessions(token: String, change: Change? = nil, timeout: TimeInterval = 10) async throws -> SessionList {
        // Naming this phone's midnight asks for the day's time on every device as well.
        let midnight = Int64(Calendar.current.startOfDay(for: .now).timeIntervalSince1970 * 1000)
        let query = [URLQueryItem(name: "since", value: String(midnight))]
        let body = try change.map { try JSONEncoder().encode($0) }
        let (data, status) = try await call("sessions", method: change == nil ? "GET" : "POST", token: token,
                                            query: query, body: body, timeout: timeout)
        switch status {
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
}
