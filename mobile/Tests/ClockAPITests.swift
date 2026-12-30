import Foundation

enum ClockAPITests {
    private static let server = URL(string: "https://clock.example")!

    static func run() async throws {
        try await account()
        try await activity()
        try await push()
        try await projects()
        try await sessions()
        try await timesheet()
        try await failures()
        print("Clock API tests passed")
    }

    private static func client(_ status: Int, _ reply: String = "",
                               check: @escaping @Sendable (URLRequest) throws -> Void = { _ in }) -> ClockAPI {
        ClockAPI(server: server) { request in
            try check(request)
            let response = HTTPURLResponse(url: request.url!, statusCode: status, httpVersion: nil, headerFields: nil)!
            return (Data(reply.utf8), response)
        }
    }

    private static func check(_ request: URLRequest, _ method: String, _ path: String, timeout: TimeInterval = 10,
                              token: String? = "device", body: [String: Any]? = nil) throws {
        precondition(request.httpMethod == method && request.timeoutInterval == timeout)
        precondition(request.url?.absoluteString == "https://clock.example/mobile/" + path)
        precondition(request.value(forHTTPHeaderField: "Authorization") == token.map { "Bearer " + $0 })
        precondition(request.value(forHTTPHeaderField: "Content-Type") == (body == nil ? nil : "application/json"))
        precondition((request.allHTTPHeaderFields?.count ?? 0) == (token == nil ? 0 : 1) + (body == nil ? 0 : 1))
        if let body {
            // Foundation does not guarantee the order of JSON object keys.
            let sent = try JSONSerialization.jsonObject(with: request.httpBody!) as! NSDictionary
            precondition(sent == body as NSDictionary)
        } else {
            precondition(request.httpBody == nil)
        }
    }

    private static func account() async throws {
        let login = client(201, #"{"token":"new","email":"test@example.invalid"}"#) {
            try check($0, "POST", "exchange", timeout: 15, token: nil, body: ["code": "one", "verifier": "two"])
        }
        let account = try await login.exchange(code: "one", verifier: "two")
        precondition(account.token == "new" && account.email == "test@example.invalid")
        for status in [200, 204, 401] {
            let logout = client(status) { try check($0, "POST", "disconnect") }
            try await logout.revoke("device")
        }
    }

    private static func activity() async throws {
        let upload = client(202) {
            try check($0, "POST", "activity", token: "original",
                      body: ["shiftId": "s", "token": "c0ffee", "environment": "sandbox"])
        }
        try await upload.register(.init(shiftId: "s", token: "c0ffee"), credential: "original")
        let remove = client(404) {
            try check($0, "DELETE", "activity", token: "original", body: ["shiftId": "s"])
            precondition($0.httpBody == Data(#"{"shiftId":"s"}"#.utf8))
        }
        try await remove.register(.init(shiftId: "s", token: nil), credential: "original")
    }

    private static func push() async throws {
        let upload = client(200, #"{"ok":true}"#) {
            try check($0, "POST", "push", token: "original", body: ["token": "c0ffee", "environment": "sandbox"])
        }
        try await upload.registerPush("c0ffee", credential: "original")
        let remove = client(200, #"{"ok":true}"#) { try check($0, "DELETE", "push", timeout: 5, token: "original") }
        try await remove.registerPush(nil, credential: "original")
    }

    private static func projects() async throws {
        let read = client(200, #"{"enabled":true,"activeScope":"work","activeProjectId":"a","scopes":[]}"#) {
            try check($0, "GET", "projects", timeout: 5)
        }
        let snapshot = try await read.projects(token: "device", timeout: 5)
        precondition(snapshot.activeScope == "work" && snapshot.activeProjectId == "a")
        let create = client(201, ##"{"activeProjectId":"a","project":{"id":"a","name":"UI","color":"#123456"}}"##) {
            try check($0, "POST", "projects", body: ["name": "UI", "scope": "", "activate": true])
        }
        let reply = try await create.updateProject(.create(name: "UI", scope: "", activate: true), token: "device")
        precondition(reply.project?.name == "UI" && reply.activeProjectId == "a")
        let pick = ProjectSwitch(projectId: nil, scope: "work", atMs: 123, afterId: "before")
        let clear = client(200, #"{"activeProjectId":null}"#) { request in
            let sent = try JSONSerialization.jsonObject(with: request.httpBody!) as! [String: Any]
            let time = sent["sentAtMs"] as! Int64
            precondition(time > 123)
            try check(request, "POST", "projects/switch",
                      body: ["id": pick.id, "projectId": NSNull(), "scope": "work", "atMs": 123,
                             "afterId": "before", "sentAtMs": time])
        }
        let cleared = try await clear.updateProject(.pick(pick), token: "device")
        precondition(cleared.project == nil && cleared.activeProjectId == nil)
        let archive = client(200, "{}") {
            try check($0, "PATCH", "projects/a", body: ["archived": true])
            precondition($0.httpBody == Data(#"{"archived":true}"#.utf8))
        }
        _ = try await archive.updateProject(.archive(id: "a"), token: "device")
    }

    private static func sessions() async throws {
        let midnight = Int64(Calendar.current.startOfDay(for: .now).timeIntervalSince1970 * 1000)
        let path = "sessions?since=\(midnight)"
        let read = client(200, #"{"sessions":[],"today":[[1,2]]}"#) {
            try check($0, "GET", path, timeout: 5)
        }
        let list = try await read.sessions(token: "device", timeout: 5)
        precondition(list.sessions.isEmpty && list.today == [[1, 2]])
        let start = client(201, #"{"sessions":[{"id":"s","startMs":100,"needsReview":false}]}"#) {
            try check($0, "POST", path, body: ["action": "start", "id": "s", "timezone": "Asia/Jerusalem"])
        }
        let started = try await start.sessions(token: "device",
                                              change: .init(action: "start", id: "s", timezone: "Asia/Jerusalem"))
        precondition(started.sessions.first?.startMs == 100 && started.today == nil)
        let edit = client(200, #"{"sessions":[]}"#) {
            try check($0, "POST", path, body: ["action": "edit", "id": "s", "endMs": 500])
        }
        _ = try await edit.sessions(token: "device", change: .init(action: "edit", id: "s", endMs: 500))
    }

    private static func timesheet() async throws {
        let read = client(200, """
        {"period":"2026-09","today":"2026-09-01","totalMinutes":45,"vacation":[],
         "recordedDays":[],"sessions":[],"teams":[]}
        """) {
            try check($0, "GET", "hours?period=2026-09&work=a%26b", timeout: 15)
        }
        let sheet = try await read.hours(period: "2026-09", work: "a&b", token: "device")
        precondition(sheet.period == "2026-09" && sheet.totalMinutes == 45)
        for id in [nil, "x"] {
            let save = client(200, #"{"ok":true}"#) {
                var entry: [String: Any] = ["date": "2026-09-01", "start": "23:00", "end": "01:00",
                                            "overnight": true, "timezone": TimeZone.current.identifier]
                entry["id"] = id
                try check($0, id == nil ? "POST" : "PATCH", "manual-session?work=", timeout: 15, body: entry)
            }
            try await save.saveEntry(id: id, date: "2026-09-01", start: "23:00", end: "01:00",
                                     overnight: true, work: "", token: "device")
        }
        let remove = client(200, #"{"ok":true}"#) {
            try check($0, "DELETE", "manual-session?work=team", timeout: 15, body: ["id": "x"])
            precondition($0.httpBody == Data(#"{"id":"x"}"#.utf8))
        }
        try await remove.deleteEntry(id: "x", work: "team", token: "device")
    }

    private static func expect<T>(_ expected: ClockError, _ call: () async throws -> T) async throws {
        do {
            _ = try await call()
            fatalError("Expected \(expected)")
        } catch let error as ClockError {
            precondition(error == expected)
        }
    }

    private static func failures() async throws {
        for (status, expected) in [(409, ClockError.deviceLimit), (429, .rateLimited), (401, .signIn)] {
            try await expect(expected) { try await client(status).exchange(code: "c", verifier: "v") }
        }
        try await expect(.signOut) { try await client(201).revoke("device") }
        try await expect(.unavailable) {
            try await client(404).register(.init(shiftId: "s", token: "c0ffee"), credential: "device")
        }
        try await expect(.unavailable) { try await client(404).registerPush("c0ffee", credential: "device") }
        try await expect(.duplicateProject) {
            try await client(409).updateProject(.create(name: "UI", scope: "", activate: false), token: "device")
        }
        for (status, expected) in [(409, ClockError.project), (401, .unauthorized), (429, .rateLimited)] {
            try await expect(expected) { try await client(status).updateProject(.archive(id: "a"), token: "device") }
        }
        for (status, action, expected) in [(409, "start", ClockError.paused), (409, "resume", .paused),
                                           (409, "pause", .conflict), (400, "edit", .invalidEdit),
                                           (400, "stop", .unavailable), (403, "edit", .restricted),
                                           (403, "start", .pending), (401, "stop", .unauthorized),
                                           (429, "stop", .rateLimited)] {
            try await expect(expected) {
                try await client(status).sessions(token: "device", change: .init(action: action, id: "s"))
            }
        }
        for (status, expected) in [(401, ClockError.unauthorized), (403, .pending), (429, .rateLimited), (200, .hours)] {
            try await expect(expected) { try await client(status).hours(period: nil, work: nil, token: "device") }
        }
        for (status, expected) in [(401, ClockError.unauthorized), (404, .conflict), (409, .conflict),
                                   (429, .rateLimited), (200, .unavailable), (403, .unavailable)] {
            try await expect(expected) {
                try await client(status, #"{"ok":false}"#).deleteEntry(id: "x", work: "", token: "device")
            }
        }
        for status in [400, 403] {
            let rejected = client(status, #"{"error":"Cannot change this entry"}"#)
            do {
                try await rejected.deleteEntry(id: "x", work: "", token: "device")
                fatalError("Expected the server's rejection")
            } catch {
                precondition(error.localizedDescription == "Cannot change this entry")
            }
        }
        let offline = ClockAPI(server: server) { _ in throw URLError(.timedOut) }
        try await expect(.hours) { try await offline.hours(period: nil, work: nil, token: "device") }
        try await expect(.unavailable) { try await offline.deleteEntry(id: "x", work: "", token: "device") }
        do {
            _ = try await offline.sessions(token: "device")
            fatalError("Expected a transport error")
        } catch let error as URLError { precondition(error.code == .timedOut) }
        do {
            _ = try await client(200, "{}").projects(token: "device", timeout: 10)
            fatalError("Expected a decoding error")
        } catch is DecodingError {}
    }
}
