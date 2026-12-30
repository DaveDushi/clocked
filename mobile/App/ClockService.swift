import Foundation

enum ClockError: LocalizedError {
    case project, duplicateProject
    case signIn, deviceLimit, signOut, hours
    case unauthorized, keychain, conflict, unavailable, invalidEdit, restricted, pending, paused, rateLimited

    var errorDescription: String? {
        switch self {
        case .project: "Couldn’t update projects. Refresh and try again."
        case .duplicateProject: "A project with this name already exists."
        case .signIn: "Sign-in expired or was interrupted. Please sign in again."
        case .deviceLimit: "Remove an unused device in Clocked web settings, then sign in again."
        case .signOut: "Couldn’t revoke this device. Check your connection and try again."
        case .hours: "Couldn’t load your timesheet. Check your connection and try again."
        case .unauthorized: "This device is no longer connected. Sign in again."
        case .keychain: "Unlock your iPhone to access the device token."
        case .conflict: "The session changed. Check the latest times in Clocked."
        case .unavailable: "Couldn’t confirm with Clocked. Refresh to check your session."
        case .invalidEdit: "Choose a clock-out after the start, within eight hours and no later than now."
        case .restricted: "Your team manager controls timesheet adjustments."
        case .pending: "Your Clocked account is waiting for approval."
        case .paused: "Resume tracking in your Clocked dashboard before clocking in."
        case .rateLimited: "Too many requests. Try again in a minute."
        }
    }
}

/// A pause or resume that is on screen but not yet confirmed by the server.
struct BreakChange: Sendable {
    let id = UUID()
    let sessionID: String
    let paused: Bool
    let atMs = Int64(Date().timeIntervalSince1970 * 1000)
}

private struct Change: Encodable {
    let action: String
    var id: String
    var endMs: Int64?
    var timezone: String?
}

actor ClockService {
    typealias Send = @Sendable (URLRequest) async throws -> (Data, URLResponse)

    #if !SESSION_TESTS
    static let shared = ClockService(screen: PhoneLockScreen())
    #endif
    #if SESSION_TESTS || (DEBUG && targetEnvironment(simulator))
    static let serverURL = URL(string: "http://127.0.0.1:8788")!
    #else
    static let serverURL = URL(string: Bundle.main.object(forInfoDictionaryKey: "ClockedServer") as! String)!
    #endif
    private static let client = URLSession(configuration: .ephemeral)

    private let screen: any LockScreen
    private let send: Send
    private let openSocket: @Sendable (URLRequest) -> any LiveSocket
    private var tokens: ActivityTokens?
    private var listener: Task<Void, Never>?
    private var listeningID: UUID?
    private var connection: LiveConnection?
    private let refreshes = RefreshQueue()

    // Held by an action from its request until the redraw, and by a refresh only while it publishes.
    private var changing = false
    private var waiting: [CheckedContinuation<Void, Never>] = []
    /// Goes up with every action. A refresh that was reading at the time starts over.
    private var revision = 0
    private var fetching: Task<Latest, Never>?
    /// The shift whose Live Activity was started here and may not have reached the server yet.
    private var unregistered: String?
    /// Breaks still on their way to the server. They are drawn over whatever it last returned.
    private var breaks: [BreakChange] = []
    /// What the server last returned, without `breaks`.
    private var confirmed: SessionList?

    private var lastSwitch: String?

    init(screen: any LockScreen, send: @escaping Send = { try await ClockService.client.data(for: $0) },
         openSocket: @escaping @Sendable (URLRequest) -> any LiveSocket = { WebSocket($0) }) {
        self.screen = screen
        self.send = send
        self.openSocket = openSocket
    }

    private func enter() async {
        guard changing else {
            changing = true
            return
        }
        await withCheckedContinuation { waiting.append($0) }
    }

    /// Hands over directly, so nothing can slip in ahead of the next in line.
    private func leave() {
        if waiting.isEmpty { changing = false } else { waiting.removeFirst().resume() }
    }

    #if DEBUG && targetEnvironment(simulator)
    func connect(token: String) async throws {
        let value = token.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !value.isEmpty, !value.contains(where: { $0.isWhitespace || $0.isNewline })
        else { throw ClockError.unauthorized }
        try await signIn(token: value, email: nil)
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
        let (data, response) = try await send(request)
        switch (response as? HTTPURLResponse)?.statusCode {
        case 200, 201: break
        case 409: throw ClockError.deviceLimit
        case 429: throw ClockError.rateLimited
        default: throw ClockError.signIn
        }
        let account = try JSONDecoder().decode(Credentials.self, from: data)
        do {
            try await signIn(token: account.token, email: account.email)
        } catch {
            try? await revoke(account.token)
            throw error
        }
    }

    private func revoke(_ token: String) async throws {
        var request = URLRequest(url: Self.serverURL.appending(path: "mobile/disconnect"), timeoutInterval: 10)
        request.httpMethod = "POST"
        request.setValue("Bearer " + token, forHTTPHeaderField: "Authorization")
        let (_, response) = try await send(request)
        guard let status = (response as? HTTPURLResponse)?.statusCode,
              [200, 204, 401].contains(status) else { throw ClockError.signOut }
    }

    private func signIn(token: String, email: String?) async throws {
        await enter()
        defer { leave() }
        revision += 1
        fetching?.cancel()
        let latest = await fetchLatest(token: token, timeout: 10)
        let list: SessionList
        do { list = try latest.sessions.get() } catch { throw error as? ClockError ?? .unavailable }
        let replacing = SessionStore.isConnected
        try DeviceToken.save(token)
        breaks = []
        if replacing {
            listener?.cancel()
            unregistered = nil
            await tokens?.reset()
            tokens = nil
            for activity in await screen.shown() { await end(activity, in: nil) }
        }
        try SessionStore.saveProjects(nil)
        SessionStore.accountEmail = email
        try await publish(list, try? latest.projects.get())
    }

    func disconnect() async throws {
        await enter()
        defer { leave() }
        revision += 1
        fetching?.cancel()
        if SessionStore.accountEmail != nil {
            do { try await revoke(DeviceToken.read()) }
            catch ClockError.unauthorized { /* Already signed out locally. */ }
            catch { throw ClockError.signOut }
        }
        try DeviceToken.remove()
        try await signedOut()
    }

    /// Follows changes made on other devices until the calling task is cancelled.
    func listen() async {
        guard !Task.isCancelled else { return }
        let id = UUID()
        listeningID = id
        listener?.cancel()
        while listeningID == id, SessionStore.isConnected, !Task.isCancelled {
            let live = LiveConnection(dial: { [openSocket] in
                var request = URLRequest(url: ClockService.liveURL, timeoutInterval: WebSocket.timeout)
                request.setValue("Bearer " + (try DeviceToken.read()), forHTTPHeaderField: "Authorization")
                return openSocket(request)
            }, changed: { hint in
                await self.apply(hint)
            })
            connection = live
            let task = Task { await live.run() }
            listener = task
            await withTaskCancellationHandler { await task.value } onCancel: { task.cancel() }
            // A replacement sign-in cancels the old socket while the scene remains active.
        }
        if listeningID == id {
            listener = nil
            connection = nil
        }
    }

    private static var liveURL: URL {
        var parts = URLComponents(url: serverURL.appending(path: "mobile/live"), resolvingAgainstBaseURL: false)!
        parts.scheme = parts.scheme == "http" ? "ws" : "wss"
        return parts.url!
    }

    private func apply(_ hint: LiveHint) async -> Bool {
        await MainActor.run {
            NotificationCenter.default.post(name: .clockedTimesheetChanged, object: nil)
        }
        guard !hint.isDisjoint(with: [.projects, .sessions]) else { return true }
        return (try? await refresh()) ?? false
    }

    /// iOS may suspend the app as soon as a Lock Screen button's intent returns, so a Live Activity
    /// it started needs its push token on the server first.
    func runIntent(_ action: @Sendable (ClockService) async throws -> Void) async throws {
        try await action(self)
        guard let shift = unregistered, let tokens else { return }
        unregistered = nil
        _ = await tokens.uploaded(shift, within: .seconds(3))
    }

    /// iOS wakes the app in the background when an activity gets a new push token.
    func watchActivities() async {
        await enter()
        defer { leave() }
        guard SessionStore.isConnected else { return }
        await observeTokens()
    }

    private func observeTokens() async {
        // Bind callbacks to the account that owns the activity, even across a Keychain change.
        if tokens == nil, let credential = try? DeviceToken.read() {
            tokens = ActivityTokens { [send] upload in
                try await ClockService.register(upload, credential: credential, send: send)
            }
        }
        if let tokens { await screen.watch(tokens) }
    }

    private static var pushEnvironment: String {
        Bundle.main.object(forInfoDictionaryKey: "ClockedPushEnvironment") as? String == "production"
            ? "production" : "sandbox"
    }

    private static func register(_ upload: ActivityTokens.Upload, credential: String, send: Send) async throws {
        var request = URLRequest(url: serverURL.appending(path: "mobile/activity"), timeoutInterval: 10)
        request.httpMethod = upload.token == nil ? "DELETE" : "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("Bearer " + credential, forHTTPHeaderField: "Authorization")
        var body = ["shiftId": upload.shiftId]
        if let token = upload.token {
            body["token"] = token
            body["environment"] = pushEnvironment
        }
        request.httpBody = try JSONEncoder().encode(body)
        let (_, response) = try await send(request)
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        // A server without this row, or without push at all, has nothing left to delete.
        guard (200..<300).contains(status) || (upload.token == nil && status == 404) else {
            throw ClockError.unavailable
        }
    }

    /// Returns whether both projects and sessions are now up to date. A request made during another
    /// refresh runs once more after it.
    @discardableResult
    func refresh() async throws -> Bool {
        guard SessionStore.isConnected else { return false }
        return try await refreshes.run { try await self.performRefresh() }
    }

    /// Requests in flight when iOS suspends the app would only delay the refresh made on return.
    func cancelRefresh() async {
        fetching?.cancel()
        await refreshes.cancel()
    }

    private func performRefresh() async throws -> Bool {
        while !Task.isCancelled {
            await enter()
            let version = revision
            let connected = SessionStore.isConnected
            let token = Result { try DeviceToken.read() }
            leave()
            guard connected, !Task.isCancelled else { return false }

            let fetch = Task { () -> Latest in
                switch token {
                case .success(let token): return await self.fetchLatest(token: token, timeout: 10)
                case .failure(let error): return Latest(sessions: .failure(error), projects: .failure(error))
                }
            }
            fetching = fetch
            let latest = await fetch.value

            await enter()
            defer { leave() }
            guard !Task.isCancelled else { return false }
            // An action began meanwhile. These replies may be older than what it published.
            guard version == revision else { continue }
            guard !latest.superseded else { return false }
            let list = try? latest.sessions.get()
            let projects = try? latest.projects.get()
            try await publish(list, projects)
            if case .failure(let error) = latest.sessions { throw try await record(error) }
            Task { [tokens] in await tokens?.retry() }
            if projects != nil { await connection?.refreshed() }
            return projects != nil
        }
        return false
    }

    private struct Latest: Sendable {
        let sessions: Result<SessionList, Error>
        let projects: Result<ProjectSnapshot, Error>
        var superseded = false
    }

    private func fetchLatest(token: String, timeout: TimeInterval) async -> Latest {
        let before = await screen.shown()
        let latest = await fetchBoth(token: token, timeout: timeout)
        let after = await screen.shown()
        guard before != after, !Task.isCancelled else { return latest }
        // The server redrew the activity meanwhile, so these replies may be older than what it shows.
        let retry = await fetchBoth(token: token, timeout: timeout)
        guard await screen.shown() == after else {
            // A second push won the race. Keep its state and let the next refresh retry.
            return Latest(sessions: .failure(ClockError.unavailable), projects: .failure(ClockError.unavailable),
                          superseded: true)
        }
        return retry
    }

    private func fetchBoth(token: String, timeout: TimeInterval) async -> Latest {
        async let sessions = fetchSessions(token: token, timeout: timeout)
        async let projects = fetchProjects(token: token, timeout: timeout)
        return await Latest(sessions: sessions, projects: projects)
    }

    private func fetchSessions(token: String, timeout: TimeInterval) async -> Result<SessionList, Error> {
        do { return .success(try await request(token: token, change: nil, timeout: timeout)) }
        catch { return .failure(error) }
    }

    private func fetchProjects(token: String, timeout: TimeInterval) async -> Result<ProjectSnapshot, Error> {
        do {
            let data = try await projectRequest(token: token, timeout: timeout)
            return .success(try JSONDecoder().decode(ProjectSnapshot.self, from: data))
        } catch { return .failure(error) }
    }

    private func projectRequest(_ path: String = "", method: String = "GET", body: Data? = nil,
                                token: String, timeout: TimeInterval = 10) async throws -> Data {
        var request = URLRequest(url: Self.serverURL.appending(path: "mobile/projects" + path), timeoutInterval: timeout)
        request.setValue("Bearer " + token, forHTTPHeaderField: "Authorization")
        request.httpMethod = method
        if let body {
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.httpBody = body
        }
        let (data, response) = try await send(request)
        switch (response as? HTTPURLResponse)?.statusCode {
        case 200, 201: return data
        case 401: throw ClockError.unauthorized
        case 409 where path.isEmpty: throw ClockError.duplicateProject
        case 429: throw ClockError.rateLimited
        default: throw ClockError.project
        }
    }

    func switchProject(id: String?, scope: String? = nil, atMs: Int64? = nil) async throws {
        let change = ProjectSwitch(projectId: id, scope: scope, atMs: atMs ?? Int64(Date().timeIntervalSince1970 * 1000),
                                   afterId: lastSwitch)
        lastSwitch = change.id
        try await act(.project(path: "/switch", method: "POST", body: { try JSONEncoder().encode(change) }, scope: scope))
    }

    func createProject(name: String, scope: String, activate: Bool) async throws {
        let body = try JSONSerialization.data(withJSONObject: ["name": name, "scope": scope, "activate": activate])
        try await act(.project(path: "", method: "POST", body: { body }, scope: scope))
    }

    func archiveProject(id: String) async throws {
        let scope = SessionStore.projects?.scopes.first { $0.projects.contains { $0.id == id } }?.scope
        try await act(.project(path: "/" + id, method: "PATCH",
                               body: { try JSONEncoder().encode(["archived": true]) }, scope: scope))
    }

    /// The account's timesheet, computers included. Never cached on the phone.
    func hours(period: String?, work: String?) async throws -> Hours {
        var url = Self.serverURL.appending(path: "mobile/hours")
        url.append(queryItems: [period.map { URLQueryItem(name: "period", value: $0) },
                                work.map { URLQueryItem(name: "work", value: $0) }].compactMap { $0 })
        var request = URLRequest(url: url, timeoutInterval: 15)
        request.setValue("Bearer " + (try DeviceToken.read()), forHTTPHeaderField: "Authorization")
        guard let (data, response) = try? await send(request) else { throw ClockError.hours }
        switch (response as? HTTPURLResponse)?.statusCode {
        case 200:
            guard let hours = try? JSONDecoder().decode(Hours.self, from: data) else { throw ClockError.hours }
            return hours
        case 401:
            // A session refresh signs this phone out when its token was revoked.
            _ = try? await refresh()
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
        guard let (data, response) = try? await send(request) else { throw ClockError.unavailable }
        let reply = try? JSONDecoder().decode(Reply.self, from: data)
        switch (response as? HTTPURLResponse)?.statusCode {
        case 200 where reply?.ok == true: return
        case 401:
            _ = try? await refresh()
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
        try await act(.session(Change(action: "start", id: UUID().uuidString.lowercased(),
                                      timezone: TimeZone.current.identifier)))
    }

    func stop(sessionID: String?) async throws {
        guard let id = sessionID ?? SessionStore.active(at: Date())?.id else {
            try await refresh()
            return
        }
        try await act(.session(Change(action: "stop", id: id)))
    }

    func setPaused(_ paused: Bool, sessionID: String) async throws {
        try await sendBreak(drawBreak(paused: paused, sessionID: sessionID))
    }

    /// Shows the break at once, even while another change is waiting for the server.
    /// Follow it with `sendBreak`.
    func drawBreak(paused: Bool, sessionID: String) async throws -> BreakChange {
        let change = BreakChange(sessionID: sessionID, paused: paused)
        if confirmed == nil { confirmed = SessionStore.list }
        breaks.append(change)
        guard let confirmed else { return change }
        try SessionStore.save(drawn(confirmed))
        await screen.reloadWidgets()
        for activity in await screen.shown() {
            guard let active = SessionStore.active(at: .now),
                  (active.shiftId ?? active.id) == activity.sessionID else { continue }
            var state = activity.state
            state.current = active
            await screen.update(activity.id, to: state, staleDate: active.deadline)
        }
        return change
    }

    func sendBreak(_ change: BreakChange) async throws {
        try await act(.session(Change(action: change.paused ? "pause" : "resume", id: change.sessionID)),
                      settling: change)
    }

    private func drawn(_ list: SessionList) -> SessionList {
        breaks.reduce(list) { $0.onBreak($1.paused, atMs: $1.atMs) }
    }

    func toggle() async throws {
        if let active = SessionStore.active(at: Date()) {
            try await stop(sessionID: active.id)
        } else {
            try await start()
        }
    }

    func edit(sessionID: String, end: Date) async throws {
        try await act(.session(Change(action: "edit", id: sessionID,
                                      endMs: Int64((end.timeIntervalSince1970 * 1000).rounded()))))
    }

    private enum Action {
        case session(Change)
        case project(path: String, method: String, body: () throws -> Data, scope: String?)
    }

    private struct ProjectReply: Decodable {
        let project: ClockProject?
        let activeProjectId: String?
    }

    /// Sends one change, then draws what the server holds rather than what this phone last saw.
    /// Once the change itself succeeded, a failed refetch does not undo it.
    private func act(_ action: Action, settling drawn: BreakChange? = nil) async throws {
        await enter()
        defer { leave() }
        revision += 1
        fetching?.cancel()
        let token = Result { try DeviceToken.read() }
        var list: SessionList?
        var reply: ProjectReply?
        var workspace: String?
        switch action {
        case .session(var change):
            do {
                change.id = currentID(of: change)
                let reply = try await request(token: token.get(), change: change)
                breaks.removeAll { $0.id == drawn?.id }
                confirmed = reply
                list = reply
            } catch {
                breaks.removeAll { $0.id == drawn?.id }
                let failure = error as? ClockError
                if failure == .conflict || (drawn != nil && failure != .unauthorized), let token = try? token.get() {
                    // A break that timed out may still have reached the server.
                    let latest = await fetchLatest(token: token, timeout: 5)
                    try await publish((try? latest.sessions.get()) ?? (drawn == nil ? nil : confirmed),
                                      try? latest.projects.get())
                }
                throw try await record(error)
            }
        case .project(let path, let method, let body, let scope):
            let data = try await projectRequest(path, method: method, body: body(), token: token.get())
            reply = try JSONDecoder().decode(ProjectReply.self, from: data)
            workspace = scope
        }
        await connection?.refreshed()
        let latest = await fetchLatest(token: try token.get(), timeout: 5)
        guard !latest.superseded else { return }
        try await publish((try? latest.sessions.get()) ?? list, try? latest.projects.get(),
                          confirmed: reply, in: workspace)
        Task { [tokens] in await tokens?.retry() }
    }

    /// Resuming gives the session a new id, so a button drawn before that still names the old one.
    private func currentID(of change: Change) -> String {
        guard ["stop", "pause", "resume"].contains(change.action) else { return change.id }
        let sessions = SessionStore.sessions(at: .now)
        guard let named = sessions.first(where: { $0.id == change.id }), named.end != nil,
              let active = sessions.first(where: { $0.end == nil }),
              (named.shiftId ?? named.id) == (active.shiftId ?? active.id) else { return change.id }
        return active.id
    }

    private func record(_ error: Error) async throws -> ClockError {
        let failure = error as? ClockError ?? .unavailable
        if failure == .unauthorized {
            try DeviceToken.remove()
            try await signedOut()
        }
        SessionStore.setError(failure.localizedDescription)
        await screen.reloadWidgets()
        return failure
    }

    private func signedOut() async throws {
        unregistered = nil
        listeningID = nil
        listener?.cancel()
        connection = nil
        listener = nil
        await tokens?.reset()
        tokens = nil
        breaks = []
        confirmed = nil
        try SessionStore.save(nil)
        await screen.reloadWidgets()
        for activity in await screen.shown() { await end(activity, in: nil) }
    }

    private func request(token: String, change: Change?, timeout: TimeInterval = 10) async throws -> SessionList {
        // Naming this phone's midnight asks for the day's time on every device as well.
        var url = Self.serverURL.appending(path: "mobile/sessions")
        let midnight = Int64(Calendar.current.startOfDay(for: .now).timeIntervalSince1970 * 1000)
        url.append(queryItems: [URLQueryItem(name: "since", value: String(midnight))])
        var request = URLRequest(url: url, timeoutInterval: timeout)
        request.setValue("Bearer " + token, forHTTPHeaderField: "Authorization")
        if let change {
            request.httpMethod = "POST"
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.httpBody = try JSONEncoder().encode(change)
        }
        let (data, response) = try await send(request)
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

    /// Saves and draws what a request returned. Nil means that part could not be loaded.
    private func publish(_ list: SessionList?, _ projects: ProjectSnapshot?,
                         confirmed: ProjectReply? = nil, in workspace: String? = nil) async throws {
        if let projects {
            if projects != SessionStore.projects { try SessionStore.saveProjects(projects) }
        } else if let confirmed, var cached = SessionStore.projects {
            // The response is authoritative even when an older atMs loses to a newer change.
            cached.apply(scope: workspace ?? cached.activeScope, project: confirmed.project,
                         activeId: confirmed.activeProjectId)
            try SessionStore.saveProjects(cached)
        }
        if let list {
            self.confirmed = list
            try SessionStore.save(drawn(list))
        }
        await screen.reloadWidgets()

        let cached = SessionStore.projects
        let shown = await screen.shown()
        // Read last, so a break drawn meanwhile is not overwritten.
        let active = SessionStore.active(at: Date())
        var running = false
        for activity in shown {
            let isActive = active.map { ($0.shiftId ?? $0.id) == activity.sessionID } ?? false
            if let list, !isActive || running {
                await end(activity, in: list)
                continue
            }
            let kept = activity.state.current ?? (isActive ? active : nil)
            guard let session = list == nil ? kept : active else { continue }
            running = true
            var state = activity.state
            if let projects {
                state = .running(session, scope: projects.current)
            } else if let confirmed, state.scope == nil || workspace == nil || state.scope == workspace {
                let scope = state.scope ?? workspace ?? cached?.activeScope
                state = state.switched(to: confirmed.activeProjectId, in: cached?.scopes.first { $0.scope == scope })
            }
            // Without fresh projects the activity keeps its own. A push can have made them newer than the cache.
            state.current = session
            await screen.update(activity.id, to: state, staleDate: session.deadline)
        }
        if let active, list != nil, !running {
            let shift = active.shiftId ?? active.id
            let attributes = ClockAttributes(sessionID: shift, start: active.shiftStart, deadline: active.deadline)
            do {
                if try await screen.start(attributes, state: .running(active, scope: projects?.current)) {
                    unregistered = shift
                }
            } catch {
                SessionStore.setError("Clocked in. Live Activity unavailable. Open Clocked to retry.")
                await screen.reloadWidgets()
            }
        }
        await observeTokens()
    }

    private func end(_ activity: ShownActivity, in list: SessionList?) async {
        let previous = activity.state.current
        let ended = list?.sessions.first { $0.id == (previous?.id ?? activity.sessionID) }?.end ?? Date()
        await screen.end(activity.id, with: .init(endedAt: ended, current: previous))
    }
}
