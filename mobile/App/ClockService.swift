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
    private var reloadedAt: ContinuousClock.Instant?
    private let api: ClockAPI
    private let openSocket: @Sendable (URLRequest) -> any LiveSocket
    private var tokens: ActivityTokens?
    private var push: PushToken?
    /// What iOS last reported as this phone's own push token.
    private var pushToken: String?
    private var listener: Task<Void, Never>?
    private var listeningID: UUID?
    private var connection: LiveConnection?
    private let refreshes = RefreshQueue()
    /// Set by a foreground request and taken by the next run to start. That can be a run a
    /// background request queued, which then must not keep the limits of a background run.
    private var frontWaiting = false
    private var reportWaiting = false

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
    /// The refresh a write started because its own refetch failed or was superseded.
    private var followUp: Task<Void, Never>?

    init(screen: any LockScreen, send: @escaping Send = { try await ClockService.client.data(for: $0) },
         openSocket: @escaping @Sendable (URLRequest) -> any LiveSocket = { WebSocket($0) }) {
        self.screen = screen
        api = ClockAPI(server: Self.serverURL, send: send)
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
        let account = try await api.exchange(code: code, verifier: verifier)
        do {
            try await signIn(token: account.token, email: account.email)
        } catch {
            try? await api.revoke(account.token)
            throw error
        }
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
        reloadedAt = nil
        try await publish(list, try? latest.projects.get())
        Task { await self.uploadPushToken() }
    }

    func disconnect() async throws {
        await enter()
        defer { leave() }
        revision += 1
        fetching?.cancel()
        await push?.remove()
        push = nil
        if SessionStore.accountEmail != nil {
            do { try await api.revoke(DeviceToken.read()) }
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
    /// it started needs its push token on the server first. The intent must also leave no
    /// follow-up refresh in flight that could delay the next foreground refresh.
    func runIntent(_ action: @Sendable (ClockService) async throws -> Void,
                   within limit: Duration = .seconds(3)) async throws {
        await (try await perform(action, within: limit))?.value
    }

    /// Runs `action` and returns what is still on its way to the server: the push token of a Live
    /// Activity it started and any follow-up refresh. The caller keeps the app running until that
    /// ends, which `limit` bounds.
    func perform(_ action: @Sendable (ClockService) async throws -> Void,
                 within limit: Duration = .seconds(3)) async throws -> Task<Void, Never>? {
        try await action(self)
        let deadline = ContinuousClock.now + limit
        var upload: (shift: String, tokens: ActivityTokens)?
        if let shift = unregistered, let tokens {
            unregistered = nil
            upload = (shift, tokens)
        }
        let retry = followUp
        followUp = nil
        guard upload != nil || retry != nil else { return nil }
        return Task { [upload] in
            if let upload { _ = await upload.tokens.uploaded(upload.shift, within: limit) }
            guard let retry else { return }
            let timer = Task {
                try? await Task.sleep(until: deadline, clock: .continuous)
                if !Task.isCancelled { await self.cancelRefresh() }
            }
            await retry.value
            timer.cancel()
        }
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
            tokens = ActivityTokens { [api] upload in
                try await api.register(upload, credential: credential)
            }
        }
        if let tokens { await screen.watch(tokens) }
    }

    /// iOS reports the token at launch and whenever it changes.
    func receivedPushToken(_ token: String) async {
        pushToken = token
        await uploadPushToken()
    }

    private func uploadPushToken() async {
        guard SessionStore.isConnected, let pushToken, let credential = try? DeviceToken.read() else { return }
        if push?.credential != credential {
            push = PushToken(credential: credential) { [api] in try await api.registerPush($0, credential: credential) }
        }
        await push?.received(pushToken)
    }

    /// Call when the app comes to the front. Its next refresh then reloads the widgets even if
    /// nothing changed, which is free for an open app and repairs one that missed a reload.
    func cameToFront() { reloadedAt = nil }

    /// Returns whether both projects and sessions are now up to date. A request made during another
    /// refresh runs once more after it.
    @discardableResult
    func refresh() async throws -> Bool {
        try await refresh(reporting: true)
    }

    /// Without reporting, a failed read is thrown but not shown. A revoked token still signs out.
    private func refresh(reporting: Bool) async throws -> Bool {
        guard SessionStore.isConnected else { return false }
        frontWaiting = true
        if reporting { reportWaiting = true }
        return try await refreshes.run { try await self.performRefresh(reporting: reporting) }
    }

    /// For a push or app refresh with the app closed, which iOS gives about 30 seconds. Returns
    /// whether anything changed. A failure is not shown and is left for the next run.
    @discardableResult
    func refreshInBackground(within limit: Duration = .seconds(25)) async -> Bool {
        guard SessionStore.isConnected else { return false }
        let before = (SessionStore.list, SessionStore.projects)
        let timer = Task {
            try await Task.sleep(for: limit)
            await self.cancelRefresh()
        }
        defer { timer.cancel() }
        await withTaskCancellationHandler {
            _ = try? await refreshes.run { try await self.performRefresh(reporting: false, background: true) }
        } onCancel: {
            Task { await self.cancelRefresh() }
        }
        return before != (SessionStore.list, SessionStore.projects)
    }

    /// Requests in flight when iOS suspends the app would only delay the refresh made on return.
    func cancelRefresh() async {
        fetching?.cancel()
        await refreshes.cancel()
    }

    private func performRefresh(reporting: Bool, background: Bool = false) async throws -> Bool {
        let reporting = reporting || reportWaiting
        let background = background && !frontWaiting
        frontWaiting = false
        reportWaiting = false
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
            var failure: ClockError?
            if case .failure(let error) = latest.sessions { failure = error as? ClockError ?? .unavailable }
            let recording = failure != nil && (reporting || failure == .unauthorized)
            try await publish(list, projects, willRecordError: recording, background: background)
            if let failure {
                guard recording else { throw failure }
                throw try await record(failure)
            }
            Task { [tokens] in await tokens?.retry() }
            Task { await self.uploadPushToken() }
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
        do { return .success(try await api.sessions(token: token, timeout: timeout)) }
        catch { return .failure(error) }
    }

    private func fetchProjects(token: String, timeout: TimeInterval) async -> Result<ProjectSnapshot, Error> {
        do { return .success(try await api.projects(token: token, timeout: timeout)) }
        catch { return .failure(error) }
    }

    func switchProject(id: String?, scope: String? = nil, atMs: Int64? = nil) async throws {
        let change = ProjectSwitch(projectId: id, scope: scope, atMs: atMs ?? Int64(Date().timeIntervalSince1970 * 1000),
                                   afterId: lastSwitch)
        lastSwitch = change.id
        try await act(.project(.pick(change), scope: scope))
    }

    func createProject(name: String, scope: String, activate: Bool) async throws {
        try await act(.project(.create(name: name, scope: scope, activate: activate), scope: scope))
    }

    func archiveProject(id: String) async throws {
        let scope = SessionStore.projects?.scopes.first { $0.projects.contains { $0.id == id } }?.scope
        try await act(.project(.archive(id: id), scope: scope))
    }

    /// The account's timesheet, computers included. Never cached on the phone.
    func hours(period: String?, work: String?) async throws -> Hours {
        try await timesheet { try await api.hours(period: period, work: work, token: $0) }
    }

    func saveEntry(id: String?, date: String, start: String, end: String, overnight: Bool, work: String) async throws {
        try await timesheet { token in
            try await api.saveEntry(id: id, date: date, start: start, end: end, overnight: overnight,
                                    work: work, token: token)
        }
    }

    func deleteEntry(id: String, work: String) async throws {
        try await timesheet { try await api.deleteEntry(id: id, work: work, token: $0) }
    }

    private func timesheet<T: Sendable>(_ request: (String) async throws -> T) async throws -> T {
        let token = try DeviceToken.read()
        do { return try await request(token) }
        catch ClockError.unauthorized {
            // A session refresh signs this phone out when its token was revoked.
            _ = try? await refresh()
            throw ClockError.unauthorized
        }
    }

    func start() async throws {
        try await act(.session(.init(action: "start", id: UUID().uuidString.lowercased(),
                                     timezone: TimeZone.current.identifier)))
    }

    func stop(sessionID: String?) async throws {
        guard let id = sessionID ?? SessionStore.active(at: Date())?.id else {
            try await refresh()
            return
        }
        try await act(.session(.init(action: "stop", id: id)))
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
        await reloadWidgets()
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
        try await act(.session(.init(action: change.paused ? "pause" : "resume", id: change.sessionID)),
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
        try await act(.session(.init(action: "edit", id: sessionID,
                                     endMs: Int64((end.timeIntervalSince1970 * 1000).rounded()))))
    }

    private enum Action {
        case session(ClockAPI.Change)
        case project(ClockAPI.ProjectChange, scope: String?)
    }

    /// Sends one change and draws the reply, then draws what the server holds rather than what this phone last saw.
    /// Once the change itself succeeded, a failed refetch does not undo it.
    private func act(_ action: Action, settling drawn: BreakChange? = nil) async throws {
        await enter()
        defer { leave() }
        revision += 1
        fetching?.cancel()
        let token = Result { try DeviceToken.read() }
        var list: SessionList?
        var reply: ClockAPI.ProjectReply?
        var workspace: String?
        let before = await screen.shown()
        switch action {
        case .session(var change):
            do {
                change.id = currentID(of: change)
                let reply = try await api.sessions(token: token.get(), change: change)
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
        case .project(let change, let scope):
            reply = try await api.updateProject(change, token: token.get())
            workspace = scope
        }
        // Draw the reply without waiting for the refetch, unless a push redrew the activity during
        // the request. That push can be newer than the reply.
        if await screen.shown() == before {
            try await publish(list, nil, confirmed: reply, in: workspace)
        }
        await connection?.refreshed()
        let latest = await fetchLatest(token: try token.get(), timeout: 5)
        let sessions = try? latest.sessions.get()
        let projects = try? latest.projects.get()
        if latest.superseded || sessions == nil || projects == nil {
            // The socket may never announce this phone's own change.
            followUp = Task.detached { _ = try? await self.refresh(reporting: false) }
        }
        guard !latest.superseded else { return }
        try await publish(sessions ?? list, projects, confirmed: reply, in: workspace)
        Task { [tokens] in await tokens?.retry() }
    }

    /// Resuming gives the session a new id, so a button drawn before that still names the old one.
    private func currentID(of change: ClockAPI.Change) -> String {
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
            try await signedOut(reporting: failure)
        } else {
            SessionStore.setError(failure.localizedDescription)
            await reloadWidgets()
        }
        return failure
    }

    private func signedOut(reporting failure: ClockError? = nil) async throws {
        unregistered = nil
        listeningID = nil
        listener?.cancel()
        connection = nil
        listener = nil
        await tokens?.reset()
        tokens = nil
        push = nil
        breaks = []
        confirmed = nil
        try SessionStore.save(nil)
        if let failure { SessionStore.setError(failure.localizedDescription) }
        await reloadWidgets()
        for activity in await screen.shown() { await end(activity, in: nil) }
    }

    private func reloadWidgets() async {
        reloadedAt = .now
        await screen.reloadWidgets()
    }

    /// Saves and draws what a request returned. Nil means that part could not be loaded.
    /// With the app closed, WidgetKit counts every reload and iOS refuses to start a Live Activity,
    /// so `background` leaves the repair reload and a missing activity to the next foreground refresh.
    private func publish(_ list: SessionList?, _ projects: ProjectSnapshot?,
                         confirmed: ClockAPI.ProjectReply? = nil, in workspace: String? = nil,
                         willRecordError: Bool = false, background: Bool = false) async throws {
        var changed = false
        if let projects {
            if projects != SessionStore.projects {
                try SessionStore.saveProjects(projects)
                changed = true
            }
        } else if let confirmed, var cached = SessionStore.projects {
            // The response is authoritative even when an older atMs loses to a newer change.
            cached.apply(scope: workspace ?? cached.activeScope, project: confirmed.project,
                         activeId: confirmed.activeProjectId)
            try SessionStore.saveProjects(cached)
            changed = true
        }
        if let list {
            let next = drawn(list)
            changed = changed || next != SessionStore.list || SessionStore.lastError != nil
            self.confirmed = list
            try SessionStore.save(next)
        }
        // Periodically repair widgets that missed a reload, even if the cache is unchanged.
        let overdue = !background && reloadedAt.map { ContinuousClock.now - $0 > .seconds(600) } ?? true
        if !willRecordError && (changed || overdue) { await reloadWidgets() }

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
        if let active, list != nil, !running, !background {
            let shift = active.shiftId ?? active.id
            let attributes = ClockAttributes(sessionID: shift, start: active.shiftStart, deadline: active.deadline)
            do {
                if try await screen.start(attributes, state: .running(active, scope: projects?.current)) {
                    unregistered = shift
                }
            } catch {
                SessionStore.setError("Clocked in. Live Activity unavailable. Open Clocked to retry.")
                await reloadWidgets()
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
