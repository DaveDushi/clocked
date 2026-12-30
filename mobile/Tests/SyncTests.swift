import Foundation

/// Stands in for the Keychain.
enum DeviceToken {
    nonisolated(unsafe) private static var stored: String?
    private static let lock = NSLock()

    static func read() throws -> String {
        guard let token = lock.withLock({ stored }) else { throw ClockError.unauthorized }
        return token
    }
    static func save(_ value: String) throws { lock.withLock { stored = value } }
    static func remove() throws { lock.withLock { stored = nil } }
}

enum SyncTests {
    private static let scope = "team"

    static func run() async throws {
        defer { UserDefaults.standard.removePersistentDomain(forName: SessionStore.testGroup) }
        try await actionsDrawTheServersProject()
        try await repliesDrawBeforeTheRefetch()
        try await breaksDrawBeforeTheServerAnswers()
        try await failedBreakIsUndone()
        try await failedRefetchKeepsWhatIsShown()
        try await failedSwapRefetchDrawsTheSwap()
        try await revokedFollowUpSignsOut()
        try await partialRefetchRetriesWithoutAHint()
        try await supersededRefetchRetriesWithoutAHint()
        try await intentWaitsForItsFollowUp()
        try await intentLeavesNoRefreshInFlight()
        try await startUploadsItsToken()
        try await startReturnsBeforeItsTokenUpload()
        try await refreshesOverlap()
        try await widgetReloads()
        try await backgroundRefreshes()
        try await failedFirstPollReloadsOnce()
        try await actionOvertakesRefresh()
        try await hintsRefresh()
        try await startWithoutProjects()
        try await repeatedPick()
        try await quickPicksKeepTheirOrder()
        try await secondPushWins()
        try await switchAccounts()
        try await pushTokenFollowsTheAccount()
        try await pushTokenRetries()
        try await unauthorizedWritesAndHours()
        try await revokedTokenSignsOut()
        print("Sync tests passed")
    }

    private static func snapshot(_ active: String?, names: [String] = ["design", "research", "writing"]) -> ProjectSnapshot {
        let projects = names.map { ClockProject(id: $0, name: $0.capitalized, color: "#66b7d4", archivedAt: nil) }
        return ProjectSnapshot(enabled: true, activeScope: scope, activeProjectId: active, scopes: [
            ProjectScope(scope: scope, name: "Studio", canCreate: true, canArchive: true,
                         activeProjectId: active, projects: projects)
        ])
    }

    private static func session(_ id: String = "s", paused: Bool = false) -> PhoneSession {
        let start = Int64(Date().timeIntervalSince1970 * 1000) - 3_600_000
        return PhoneSession(id: id, startMs: start, endMs: nil, needsReview: false, pausedMs: paused ? start + 60_000 : nil)
    }

    /// The phone last saw Design. The laptop has since switched to `active`.
    private static func setUp(server active: String, shown: String? = nil, running: Bool = true, paused: Bool = false)
        async throws -> (ClockService, FakeServer, FakeLockScreen, Sockets) {
        let current = session(paused: paused)
        let list = SessionList(sessions: running ? [current] : [])
        try DeviceToken.save("clk_test")
        try SessionStore.save(list)
        try SessionStore.saveProjects(snapshot("design"))
        let server = FakeServer(sessions: list.sessions, projects: snapshot(active))
        let screen = FakeLockScreen(running ? [ShownActivity(
            id: "activity", sessionID: "s",
            state: .running(current, scope: snapshot(shown ?? "design").current))] : [])
        let sockets = Sockets()
        let service = ClockService(screen: screen, send: { try await server.reply(to: $0) },
                                   openSocket: { _ in sockets.open() })
        return (service, server, screen, sockets)
    }

    private static func actionsDrawTheServersProject() async throws {
        var (service, server, screen, _) = try await setUp(server: "research")
        try await service.runIntent { try await $0.setPaused(true, sessionID: "s") }
        var state = await screen.state
        precondition(state.projectName == "Research" && state.current?.paused == true && state.scope == scope)
        precondition(SessionStore.projects?.activeProjectId == "research")
        let log = await server.log
        precondition(log.first == "POST /mobile/sessions" && log.count == 3)
        precondition(Set(log.dropFirst()) == ["GET /mobile/sessions", "GET /mobile/projects"])

        (service, server, screen, _) = try await setUp(server: "research", paused: true)
        try await service.runIntent { try await $0.setPaused(false, sessionID: "s") }
        state = await screen.state
        precondition(state.projectName == "Research" && state.current?.id == "resumed" && state.current?.paused == false)
        // The button may still name the session from before the break.
        try await service.runIntent { try await $0.stop(sessionID: "s") }
        let shown = await screen.shown()
        precondition(shown.isEmpty && SessionStore.active(at: .now) == nil)

        // The laptop switches again just after this swap. The newest one is drawn.
        (service, server, screen, _) = try await setUp(server: "research")
        await server.edit { $0.laterSwitch = "writing" }
        try await service.runIntent { try await $0.switchProject(id: "research", scope: scope) }
        state = await screen.state
        let sent = await server.switches
        precondition(state.projectName == "Writing" && sent == ["team/research"])
    }

    private static func repliesDrawBeforeTheRefetch() async throws {
        // Clock in. The phone last saw Design and the laptop has moved to Research.
        do {
            let (service, server, screen, _) = try await setUp(server: "research", running: false)
            await server.edit { $0.delay = .milliseconds(400) }
            let tap = Task { try await service.start() }
            try await until { await screen.shown().count == 1 }
            let early = await screen.state
            // Drawn from the reply alone, without a project from the old cache.
            precondition(early.current != nil && early.projectName == nil && SessionStore.active(at: .now) != nil)
            precondition(SessionStore.projects?.activeProjectId == "design")
            try await tap.value
            let state = await screen.state
            precondition(state.projectName == "Research" && SessionStore.projects?.activeProjectId == "research")
        }
        // Clock out.
        do {
            let (service, server, screen, _) = try await setUp(server: "research")
            await server.edit { $0.delay = .milliseconds(400) }
            let tap = Task { try await service.stop(sessionID: "s") }
            try await until { await screen.shown().isEmpty }
            precondition(SessionStore.active(at: .now) == nil && SessionStore.projects?.activeProjectId == "design")
            try await tap.value
            precondition(SessionStore.projects?.activeProjectId == "research")
        }
        // A swap shows the project the reply names, then whatever the server holds.
        do {
            let (service, server, screen, _) = try await setUp(server: "design")
            await server.edit {
                $0.delay = .milliseconds(400)
                $0.laterSwitch = "writing"
            }
            let tap = Task { try await service.switchProject(id: "research", scope: scope) }
            try await until { await screen.state.projectName == "Research" }
            precondition(SessionStore.projects?.activeProjectId == "research")
            try await tap.value
            let state = await screen.state
            let log = await server.log
            precondition(state.projectName == "Writing" && SessionStore.projects?.activeProjectId == "writing")
            precondition(log.count == 3)
        }
        // A failed refetch does not hide a change the server confirmed.
        do {
            let (service, server, _, _) = try await setUp(server: "design", running: false)
            await server.edit { $0.failReads = true }
            try await service.start()
            precondition(SessionStore.active(at: .now) != nil && SessionStore.lastError == nil)
        }
        // A push that lands during the request may be newer than the reply, so only the refetch is drawn.
        do {
            let (service, server, screen, _) = try await setUp(server: "design")
            await server.edit { $0.writeDelay = .milliseconds(200) }
            let tap = Task { try await service.setPaused(true, sessionID: "s") }
            try await until { await server.log.count == 1 }
            await screen.update("activity", to: .running(session(), scope: snapshot("writing").current), staleDate: .now)
            try await tap.value
            let history = await screen.history
            // The break drawn at the tap, the push, then the refetch.
            precondition(history == ["Design", "Writing", "Design"])
        }
    }

    private static func breaksDrawBeforeTheServerAnswers() async throws {
        let (service, server, screen, _) = try await setUp(server: "design", paused: true)
        await server.edit { $0.writeDelay = .milliseconds(200) }
        // Three quick taps, all naming the session that was on screen at first.
        var sending: [Task<Void, Error>] = []
        for paused in [false, true, false] {
            let change = try await service.drawBreak(paused: paused, sessionID: "s")
            let state = await screen.state
            let active = SessionStore.active(at: .now)
            precondition(state.current?.paused == paused && active?.paused == paused)
            // One minute worked before the first break.
            precondition((60..<62).contains(active!.elapsed(at: .now)))
            sending.append(Task { try await service.sendBreak(change) })
            try await Task.sleep(for: .milliseconds(20))
        }
        // An earlier reply must not undo a later tap.
        try await sending[0].value
        precondition(SessionStore.active(at: .now)?.paused == false)
        for task in sending { try await task.value }
        let state = await screen.state
        let sessions = await server.sessions
        precondition(sessions.last?.paused == false && sessions.last?.endMs == nil && sessions.count == 3)
        precondition(state.current == sessions.last && SessionStore.active(at: .now) == sessions.last)
    }

    private static func failedBreakIsUndone() async throws {
        let (service, server, screen, _) = try await setUp(server: "design")
        await server.edit {
            $0.failWrites = true
            $0.failReads = true
        }
        do {
            try await service.setPaused(true, sessionID: "s")
            fatalError("Expected the break to fail")
        } catch ClockError.unavailable {}
        let state = await screen.state
        precondition(state.current?.paused == false && SessionStore.active(at: .now)?.paused == false)
        precondition(SessionStore.lastError != nil)
    }

    /// A refresh queues behind the follow-up, so the follow-up has finished when this one returns.
    private static func followUpWasQuiet(_ service: ClockService, _ server: FakeServer,
                                         _ screen: FakeLockScreen) async throws {
        await server.edit { $0.failReads = false }
        try await service.refresh()
        let flagged = await screen.errorReloads
        precondition(flagged == 0 && SessionStore.lastError == nil)
    }

    private static func failedRefetchKeepsWhatIsShown() async throws {
        // A push has drawn Research, but the cache still says Design.
        let (service, server, screen, _) = try await setUp(server: "research", shown: "research")
        await server.edit { $0.failReads = true }
        try await service.runIntent { try await $0.setPaused(true, sessionID: "s") }
        let state = await screen.state
        precondition(state.projectName == "Research" && state.alternateProjectId == "design")
        precondition(state.current?.paused == true && SessionStore.active(at: .now)?.paused == true)
        try await until { await server.log.count == 5 }
        let log = await server.log
        precondition(log.count == 5 && log.filter { $0 == "POST /mobile/sessions" }.count == 1)
        try await followUpWasQuiet(service, server, screen)
    }

    private static func failedSwapRefetchDrawsTheSwap() async throws {
        let (service, server, screen, _) = try await setUp(server: "design")
        await server.edit { $0.failReads = true }
        try await service.runIntent { try await $0.switchProject(id: "research", scope: scope) }
        let state = await screen.state
        precondition(state.projectName == "Research" && state.alternateProjectId == "design")
        precondition(SessionStore.projects?.activeProjectId == "research")
        // The button can offer a project this phone has not cached.
        var unknown = state
        unknown.alternateProjectId = "new"
        unknown.alternateProjectName = "New"
        let drawn = unknown.switched(to: "new", in: nil)
        precondition(drawn.projectName == "New" && drawn.projectColor == nil && drawn.alternateProjectId == nil)
        try await until { await server.log.count == 5 }
        try await followUpWasQuiet(service, server, screen)
    }

    private static func revokedFollowUpSignsOut() async throws {
        let (service, server, _, _) = try await setUp(server: "design")
        await server.edit { $0.revokeAfterWrite = true }
        try await service.runIntent { try await $0.setPaused(true, sessionID: "s") }
        try await until { !SessionStore.isConnected }
        precondition(SessionStore.lastError == ClockError.unauthorized.localizedDescription)
    }

    private static func partialRefetchRetriesWithoutAHint() async throws {
        for path in ["/mobile/projects", "/mobile/sessions"] {
            let (service, server, screen, sockets) = try await setUp(server: "design")
            await server.edit {
                $0.failNextRead = path
                $0.laterSwitch = "writing"
                $0.sessions[0].pausedMs = $0.sessions[0].startMs + 60_000
            }
            try await service.switchProject(id: "research", scope: scope)
            try await until {
                let state = await screen.state
                return state.projectName == "Writing" && state.current?.paused == true
            }
            let log = await server.log
            precondition(sockets.count == 0 && log.count == 5 && log.first == "POST /mobile/projects/switch")
            precondition(Set(log.suffix(2)) == ["GET /mobile/sessions", "GET /mobile/projects"])
            precondition(SessionStore.projects?.activeProjectId == "writing" && SessionStore.lastError == nil)
        }
    }

    private static func supersededRefetchRetriesWithoutAHint() async throws {
        let (service, server, screen, _) = try await setUp(server: "design")
        let pushes = ["research", "writing"]
        await server.edit {
            $0.afterProjectRead = { server in
                // The reply to the swap is drawn first, before any read.
                let index = await screen.history.count - 1
                guard index >= 0, index < pushes.count else { return }
                server.projects = snapshot(pushes[index])
                let state = ClockAttributes.ContentState.running(session(), scope: server.projects.current)
                await screen.update("activity", to: state, staleDate: .now)
            }
        }
        try await service.switchProject(id: "design", scope: scope)
        try await until { await screen.history.count >= 4 }
        let history = await screen.history
        let log = await server.log
        precondition(history == ["Design", "Research", "Writing", "Writing"] && SessionStore.projects?.activeProjectId == "writing")
        precondition(log.count == 7 && log.first == "POST /mobile/projects/switch")
        precondition(Set(log.suffix(2)) == ["GET /mobile/sessions", "GET /mobile/projects"])
    }

    private static func intentWaitsForItsFollowUp() async throws {
        let (service, server, screen, _) = try await setUp(server: "design")
        await server.edit {
            $0.failNextRead = "/mobile/projects"
            $0.laterSwitch = "writing"
        }
        try await service.runIntent { try await $0.switchProject(id: "research", scope: scope) }
        let log = await server.log
        let state = await screen.state
        precondition(log.count == 5 && state.projectName == "Writing" && SessionStore.lastError == nil)
    }

    private static func intentLeavesNoRefreshInFlight() async throws {
        let (service, server, _, _) = try await setUp(server: "design")
        await server.edit {
            $0.failNextRead = "/mobile/projects"
            $0.projects = snapshot("research")
            $0.delay = .seconds(1)
        }
        try await service.runIntent({ try await $0.setPaused(true, sessionID: "s") }, within: .milliseconds(100))
        // Only the next foreground refresh should finish reading the new project.
        precondition(SessionStore.projects?.activeProjectId == "design" && SessionStore.lastError == nil)
        await server.edit { $0.delay = .zero }
        let before = ContinuousClock.now
        try await service.refresh()
        precondition(ContinuousClock.now - before < .milliseconds(500))
        precondition(SessionStore.projects?.activeProjectId == "research" && SessionStore.lastError == nil)
    }

    private static func startUploadsItsToken() async throws {
        let (service, server, screen, _) = try await setUp(server: "research", running: false)
        try await service.runIntent { try await $0.start() }
        let state = await screen.state
        let uploads = await server.uploads
        precondition(state.projectName == "Research" && uploads.count == 1)
        precondition(uploads[0] == ["shiftId": state.current!.id, "token": "c0ffee", "environment": "sandbox"])
        // An activity that was already running, with or without a token, adds no wait.
        let before = ContinuousClock.now
        try await service.runIntent { try await $0.setPaused(true, sessionID: state.current!.id) }
        precondition(ContinuousClock.now - before < .seconds(1))
    }

    private static func startReturnsBeforeItsTokenUpload() async throws {
        let (service, server, screen, _) = try await setUp(server: "research", running: false)
        let sending = try await service.perform { try await $0.start() }
        let state = await screen.state
        var uploads = await server.uploads
        // The fake issues the push token 150 ms after the activity starts.
        precondition(state.current != nil && uploads.isEmpty && sending != nil)
        await sending!.value
        uploads = await server.uploads
        precondition(uploads.count == 1 && uploads[0]["shiftId"] == state.current!.id)
        // Nothing was started this time, so there is nothing to wait for.
        let none = try await service.perform { try await $0.setPaused(true, sessionID: state.current!.id) }
        precondition(none == nil)

        // A failed refetch leaves a follow-up, which the caller waits for in the same way.
        await server.edit { $0.failNextRead = "/mobile/projects" }
        let retry = try await service.perform { try await $0.setPaused(false, sessionID: state.current!.id) }
        precondition(retry != nil)
        await retry!.value
        let log = await server.log
        precondition(Set(log.suffix(2)) == ["GET /mobile/sessions", "GET /mobile/projects"])
    }

    private static func refreshesOverlap() async throws {
        let (service, server, _, _) = try await setUp(server: "research")
        await server.edit { $0.delay = .milliseconds(200) }
        let first = Task { try await service.refresh() }
        try await until { await server.log.count == 2 }
        // The first refresh has already read Research.
        await server.edit { $0.projects = snapshot("writing") }
        let others = (0..<3).map { _ in Task { try await service.refresh() } }
        _ = try await first.value
        for other in others { _ = try await other.value }
        let count = await server.log.count
        precondition(count == 4 && SessionStore.projects?.activeProjectId == "writing")
    }

    private static func widgetReloads() async throws {
        let (service, server, screen, _) = try await setUp(server: "design")
        try await service.refresh()
        var reloads = await screen.reloads
        precondition(reloads == 1)
        try await service.refresh()
        reloads = await screen.reloads
        let history = await screen.history
        precondition(reloads == 1 && history == ["Design", "Design"])

        // Opening the app repairs a widget that missed a reload. Staying open does not repeat it.
        await service.cameToFront()
        for _ in 0..<2 {
            try await service.refresh()
            reloads = await screen.reloads
            precondition(reloads == 2)
        }

        await server.edit { $0.sessions[0].pausedMs = $0.sessions[0].startMs + 60_000 }
        try await service.refresh()
        reloads = await screen.reloads
        precondition(reloads == 3 && SessionStore.active(at: .now)?.paused == true)

        await server.edit { $0.projects = snapshot("research") }
        try await service.refresh()
        reloads = await screen.reloads
        precondition(reloads == 4)

        await server.edit { $0.failReads = true }
        do {
            try await service.refresh()
            fatalError("Expected the refresh to fail")
        } catch ClockError.unavailable {}
        reloads = await screen.reloads
        precondition(reloads == 5 && SessionStore.lastError != nil)
        await server.edit { $0.failReads = false }
        try await service.refresh()
        reloads = await screen.reloads
        precondition(reloads == 6 && SessionStore.lastError == nil)
    }

    private static func backgroundRefreshes() async throws {
        let (service, server, screen, _) = try await setUp(server: "design")
        // Nothing changed, so not even the repair of a fresh process reloads the widgets.
        var changed = await service.refreshInBackground()
        var reloads = await screen.reloads
        precondition(!changed && reloads == 0)
        await server.edit { $0.projects = snapshot("research") }
        changed = await service.refreshInBackground()
        reloads = await screen.reloads
        let state = await screen.state
        precondition(changed && reloads == 1 && state.projectName == "Research")

        // Being offline is not worth an error on the widget, and a refresh cannot outlive its time.
        await server.edit { $0.failReads = true }
        changed = await service.refreshInBackground()
        reloads = await screen.reloads
        precondition(!changed && reloads == 1 && SessionStore.lastError == nil)
        await server.edit {
            $0.failReads = false
            $0.projects = snapshot("writing")
            $0.delay = .seconds(5)
        }
        let began = ContinuousClock.now
        changed = await service.refreshInBackground(within: .milliseconds(100))
        precondition(!changed && ContinuousClock.now - began < .seconds(2))
        // iOS ends an app refresh early by cancelling it.
        let run = Task { await service.refreshInBackground() }
        try await Task.sleep(for: .milliseconds(50))
        run.cancel()
        changed = await run.value
        precondition(!changed && ContinuousClock.now - began < .seconds(2))
        await server.edit { $0.delay = .zero }
        try await service.refresh()
        reloads = await screen.reloads
        precondition(reloads == 2 && SessionStore.projects?.activeProjectId == "writing")

        // iOS starts a Live Activity only for an open app or a button.
        do {
            let (service, server, screen, _) = try await setUp(server: "design", running: false)
            await server.edit { $0.sessions = [session()] }
            let changed = await service.refreshInBackground()
            var shown = await screen.shown()
            precondition(changed && shown.isEmpty && SessionStore.active(at: .now) != nil && SessionStore.lastError == nil)
            try await service.refresh()
            shown = await screen.shown()
            precondition(shown.count == 1)
        }
        // A foreground refresh that joins a queued background one is still a foreground refresh.
        for failing in [false, true] {
            let (service, server, screen, _) = try await setUp(server: "design", running: false)
            await server.edit { $0.delay = .milliseconds(200) }
            let first = Task { await service.refreshInBackground() }
            try await until { await server.log.count == 2 }
            let second = Task { await service.refreshInBackground() }
            // Time for the second to queue behind the first.
            try await Task.sleep(for: .milliseconds(50))
            await server.edit {
                $0.sessions = failing ? [] : [session()]
                $0.failReads = failing
            }
            await service.cameToFront()
            let opened = try? await service.refresh()
            _ = await first.value
            _ = await second.value
            let shown = await screen.shown()
            let reloads = await screen.reloads
            let count = await server.log.count
            precondition(count == 4 && reloads == 1)
            if failing {
                precondition(opened == nil && SessionStore.lastError != nil)
            } else {
                precondition(opened == true && shown.count == 1)
            }
        }
        // Opening the app repairs the widgets even when the refresh it joins was queued in the background.
        do {
            let (service, server, screen, _) = try await setUp(server: "design")
            await server.edit { $0.delay = .milliseconds(200) }
            let first = Task { await service.refreshInBackground() }
            try await until { await server.log.count == 2 }
            let second = Task { await service.refreshInBackground() }
            try await Task.sleep(for: .milliseconds(50))
            await service.cameToFront()
            try await service.refresh()
            _ = await first.value
            _ = await second.value
            let reloads = await screen.reloads
            precondition(reloads == 1)
        }
        // A phone revoked on the web signs out without being opened.
        do {
            let (service, server, screen, _) = try await setUp(server: "design")
            await server.edit { $0.revoked = true }
            let changed = await service.refreshInBackground()
            let reloads = await screen.reloads
            precondition(changed && !SessionStore.isConnected && reloads == 1)
            let again = await service.refreshInBackground()
            precondition(!again)
        }
    }

    private static func failedFirstPollReloadsOnce() async throws {
        for revoked in [false, true] {
            let (service, server, screen, _) = try await setUp(server: "design")
            await server.edit {
                $0.revoked = revoked
                $0.failReads = !revoked
            }
            let expected: ClockError = revoked ? .unauthorized : .unavailable
            do {
                try await service.refresh()
                fatalError("Expected the refresh to fail")
            } catch let error as ClockError {
                precondition(error == expected)
            }
            let reloads = await screen.reloads
            precondition(reloads == 1 && SessionStore.lastError == expected.localizedDescription)
        }
    }

    private static func actionOvertakesRefresh() async throws {
        let (service, server, screen, _) = try await setUp(server: "design")
        await server.edit { $0.delay = .milliseconds(200) }
        let refresh = Task { try await service.refresh() }
        try await until { await server.log.count == 2 }
        try await service.switchProject(id: "research", scope: scope)
        var state = await screen.state
        precondition(state.projectName == "Research")
        _ = try await refresh.value
        state = await screen.state
        let history = await screen.history
        precondition(state.projectName == "Research" && !history.contains("Design"))
    }

    private static func hintsRefresh() async throws {
        let (service, server, screen, sockets) = try await setUp(server: "research")
        let listening = Task { await service.listen() }
        try await until { await screen.state.projectName == "Research" }
        await server.edit { $0.projects = snapshot("writing") }
        sockets.last.say(#"{"type":"changed","what":["projects"]}"#)
        try await until { await screen.state.projectName == "Writing" }
        listening.cancel()
        await listening.value
        precondition(sockets.last.isClosed && sockets.count == 1)
    }

    private static func startWithoutProjects() async throws {
        let (service, server, screen, _) = try await setUp(server: "research", running: false)
        await server.edit { $0.failReads = true }
        try await service.runIntent { try await $0.start() }
        let state = await screen.state
        precondition(state.current != nil && state.projectName == nil && state.alternateProjectId == nil)
        try await until { await server.log.filter { $0.hasPrefix("GET ") }.count == 4 }
        try await followUpWasQuiet(service, server, screen)
    }

    private static func repeatedPick() async throws {
        let (service, server, _, _) = try await setUp(server: "design")
        let before = Int64(Date().timeIntervalSince1970 * 1000)
        for _ in 0..<2 { try await service.switchProject(id: "design", scope: scope) }
        let picks = await server.picks
        precondition(picks.count == 2 && picks[0].0 != picks[1].0 && picks.allSatisfy { $0.1 >= before && $0.2 >= $0.1 })
    }

    private static func quickPicksKeepTheirOrder() async throws {
        let (service, server, _, _) = try await setUp(server: "design")
        await server.edit { $0.writeDelay = .milliseconds(200) }
        let first = Task { try await service.switchProject(id: "research", scope: scope) }
        try await until { await server.log.count == 1 }
        try await service.switchProject(id: "writing", scope: scope)
        try await first.value
        let picks = await server.picks
        let followed = await server.followed
        let switches = await server.switches
        precondition(switches == ["team/research", "team/writing"])
        precondition(followed == [nil, picks[0].0])
    }

    private static func secondPushWins() async throws {
        let (service, server, screen, _) = try await setUp(server: "design")
        await server.edit { $0.delay = .milliseconds(120) }
        let refresh = Task { try await service.refresh() }
        for (index, name) in ["research", "writing"].enumerated() {
            try await until { await server.log.count >= (index + 1) * 2 }
            await server.edit { $0.projects = snapshot(name) }
            await screen.update("activity", to: .running(session(), scope: snapshot(name).current), staleDate: .now)
        }
        _ = try await refresh.value
        let state = await screen.state
        precondition(state.projectName == "Writing")
    }

    private static func switchAccounts() async throws {
        let (service, server, _, sockets) = try await setUp(server: "design", running: false)
        let listening = Task { await service.listen() }
        defer { listening.cancel() }
        try await until { sockets.count == 1 }
        let original = sockets.last
        try await service.start()
        await server.edit { $0.sessions = [] }
        try await service.exchange(code: "new", verifier: "test")
        try await Task.sleep(for: .milliseconds(300))
        let uploads = await server.uploads
        precondition(uploads.isEmpty && original.isClosed && sockets.count == 2)
        let replacement = sockets.last
        try await service.disconnect()
        try await until { replacement.isClosed }
    }

    private static func pushTokenFollowsTheAccount() async throws {
        let (service, server, _, _) = try await setUp(server: "design")
        await service.receivedPushToken("aa")
        await service.receivedPushToken("aa")
        try await service.refresh()
        var pushes = await server.pushes
        precondition(pushes == ["aa clk_test sandbox"])
        await service.receivedPushToken("bb")
        try await service.exchange(code: "new", verifier: "test")
        try await until { await server.pushes.count == 3 }
        try await service.disconnect()
        pushes = await server.pushes
        precondition(pushes == ["aa clk_test sandbox", "bb clk_test sandbox", "bb new sandbox", "removed new"])
        let log = await server.log
        precondition(log.suffix(2) == ["DELETE /mobile/push", "POST /mobile/disconnect"])
        // Signed out, a new token has nowhere to go.
        await service.receivedPushToken("cc")
        let after = await server.log.count
        precondition(after == log.count)
    }

    private static func pushTokenRetries() async throws {
        // A token that iOS delivered while the Keychain could not be read goes out with the next refresh.
        do {
            let (service, server, _, _) = try await setUp(server: "design")
            try DeviceToken.remove()
            await service.receivedPushToken("aa")
            let early = await server.pushes
            precondition(early.isEmpty)
            try DeviceToken.save("clk_test")
            try await service.refresh()
            try await until { await server.pushes == ["aa clk_test sandbox"] }
        }
        // A server without the route is no error to anyone, and is not asked again at every refresh.
        let (service, server, screen, _) = try await setUp(server: "design")
        await server.edit { $0.hasPush = false }
        await service.receivedPushToken("aa")
        for _ in 0..<3 { try await service.refresh() }
        try await Task.sleep(for: .milliseconds(50))
        let asked = await server.log.filter { $0 == "POST /mobile/push" }.count
        let flagged = await screen.errorReloads
        precondition(asked == 1 && flagged == 0 && SessionStore.lastError == nil)

        await server.edit { $0.hasPush = true }
        let push = PushToken(credential: "clk_test", pause: .milliseconds(100)) { token in
            let current = await server.hasPush
            guard current else { throw ClockError.unavailable }
            await server.edit { $0.pushes.append(token ?? "removed") }
        }
        await server.edit { $0.hasPush = false }
        await push.received("aa")
        await server.edit { $0.hasPush = true }
        await push.retry()
        var pushes = await server.pushes
        precondition(pushes.isEmpty)
        try await Task.sleep(for: .milliseconds(150))
        await push.retry()
        await push.retry()
        // A new token does not wait for the old one's pause.
        await server.edit { $0.hasPush = false }
        await push.received("bb")
        await server.edit { $0.hasPush = true }
        await push.received("cc")
        await push.remove()
        await push.received("dd")
        pushes = await server.pushes
        precondition(pushes == ["aa", "cc", "removed"])
        precondition(Data([0, 171, 255]).hex == "00abff")
    }

    private static func unauthorizedWritesAndHours() async throws {
        let (service, server, _, _) = try await setUp(server: "design")
        await server.edit { $0.revoked = true }
        do {
            try await service.archiveProject(id: "design")
            fatalError("Expected an unauthorized project request")
        } catch ClockError.unauthorized {}
        let log = await server.log
        precondition(log == ["PATCH /mobile/projects/design"])
        precondition(SessionStore.isConnected && SessionStore.lastError == nil)

        for read in [true, false] {
            let (service, server, _, _) = try await setUp(server: "design")
            await server.edit { $0.revoked = true }
            do {
                if read { _ = try await service.hours(period: nil, work: nil) }
                else { try await service.deleteEntry(id: "x", work: "") }
                fatalError("Expected an unauthorized timesheet request")
            } catch ClockError.unauthorized {}
            let log = await server.log
            precondition(log.count == 3 && !SessionStore.isConnected)
            precondition(Set(log.dropFirst()) == ["GET /mobile/sessions", "GET /mobile/projects"])
        }
    }

    private static func revokedTokenSignsOut() async throws {
        let (service, server, screen, _) = try await setUp(server: "research")
        await server.edit { $0.revoked = true }
        do {
            try await service.refresh()
            fatalError("Expected the refresh to fail")
        } catch ClockError.unauthorized {}
        let shown = await screen.shown()
        precondition(shown.isEmpty && !SessionStore.isConnected && SessionStore.projects == nil)
        let again = try await service.refresh()
        precondition(!again)
    }
}

private actor FakeServer {
    var sessions: [PhoneSession]
    var projects: ProjectSnapshot
    var picks: [(String, Int64, Int64)] = []
    var followed: [String?] = []
    var failReads = false
    var failNextRead: String?
    var afterProjectRead: (@Sendable (isolated FakeServer) async -> Void)?
    var failWrites = false
    var writeDelay: Duration = .zero
    var revoked = false
    var revokeAfterWrite = false
    var delay: Duration = .zero
    var laterSwitch: String?
    var hasPush = true
    var pushes: [String] = []
    private(set) var log: [String] = []
    private(set) var switches: [String] = []
    private(set) var uploads: [[String: String]] = []

    init(sessions: [PhoneSession], projects: ProjectSnapshot) {
        self.sessions = sessions
        self.projects = projects
    }

    func edit(_ change: @Sendable (isolated FakeServer) -> Void) { change(self) }

    func reply(to request: URLRequest) async throws -> (Data, URLResponse) {
        let method = request.httpMethod ?? "GET"
        let path = request.url!.path
        log.append(method + " " + path)
        func answer(_ data: Data, _ status: Int = 200) -> (Data, URLResponse) {
            (data, HTTPURLResponse(url: request.url!, statusCode: status, httpVersion: nil, headerFields: nil)!)
        }
        if path == "/mobile/exchange" { return answer(Data(#"{"token":"new","email":"test@example.invalid"}"#.utf8)) }
        if path == "/mobile/disconnect" { return answer(Data(), 204) }
        if revoked { return answer(Data(), 401) }
        if path == "/mobile/push" {
            guard hasPush else { return answer(Data(), 404) }
            let device = request.value(forHTTPHeaderField: "Authorization")!.replacingOccurrences(of: "Bearer ", with: "")
            let sent = try request.httpBody.map { try JSONDecoder().decode([String: String].self, from: $0) }
            pushes.append(sent.map { $0["token"]! + " " + device + " " + $0["environment"]! } ?? "removed " + device)
            return answer(Data(#"{"ok":true}"#.utf8))
        }
        if method == "GET" {
            if failReads { throw URLError(.timedOut) }
            if failNextRead == path {
                failNextRead = nil
                throw URLError(.timedOut)
            }
            // Read before the delay, so a slow reply is an old one.
            let data = path == "/mobile/projects" ? try JSONEncoder().encode(projects)
                : try JSONEncoder().encode(SessionList(sessions: sessions))
            if path == "/mobile/projects" { await afterProjectRead?(self) }
            if delay > .zero { try await Task.sleep(for: delay) }
            return answer(data)
        }
        if failWrites { throw URLError(.timedOut) }
        if writeDelay > .zero { try await Task.sleep(for: writeDelay) }
        let body = try JSONSerialization.jsonObject(with: request.httpBody ?? Data()) as! [String: Any]
        if revokeAfterWrite { revoked = true }
        switch path {
        case "/mobile/sessions":
            change(body["action"] as! String, body["id"] as! String)
            return answer(try JSONEncoder().encode(SessionList(sessions: sessions)))
        case "/mobile/projects/switch":
            let id = body["projectId"] as! String
            let scope = body["scope"] as! String
            picks.append((body["id"] as! String, body["atMs"] as? Int64 ?? 0, body["sentAtMs"] as? Int64 ?? 0))
            followed.append(body["afterId"] as? String)
            switches.append(scope + "/" + id)
            projects.apply(scope: scope, project: nil, activeId: id)
            let data = try JSONSerialization.data(withJSONObject: ["ok": true, "activeProjectId": id])
            if let laterSwitch { projects.apply(scope: scope, project: nil, activeId: laterSwitch) }
            return answer(data)
        case "/mobile/activity":
            if method == "POST" { uploads.append(body as! [String: String]) }
            return answer(Data("{}".utf8))
        default: return answer(Data(), 404)
        }
    }

    private func change(_ action: String, _ id: String) {
        let now = Int64(Date().timeIntervalSince1970 * 1000)
        if action == "start" {
            sessions.append(PhoneSession(id: id, startMs: now, endMs: nil, needsReview: false))
        }
        guard let index = sessions.firstIndex(where: { $0.id == id && $0.endMs == nil }) else { return }
        let old = sessions[index]
        switch action {
        case "pause": sessions[index].pausedMs = now
        case "stop", "resume":
            sessions[index] = PhoneSession(id: id, startMs: old.startMs, endMs: old.pausedMs ?? now,
                                           needsReview: false, shiftId: old.shiftId)
            if action == "resume" {
                let worked = (old.workedMs ?? 0) + (old.pausedMs ?? now) - old.startMs
                sessions.append(PhoneSession(id: id == "s" ? "resumed" : id + "-resumed", startMs: now, endMs: nil, needsReview: false,
                                             shiftId: old.shiftId ?? old.id, shiftStartMs: old.shiftStartMs ?? old.startMs,
                                             workedMs: worked))
            }
        default: break
        }
    }
}

private actor FakeLockScreen: LockScreen {
    private var activities: [ShownActivity]
    private var watching: Set<String>
    /// Every project drawn, in order.
    private(set) var history: [String] = []
    private(set) var reloads = 0
    private(set) var errorReloads = 0

    init(_ activities: [ShownActivity]) {
        self.activities = activities
        // These were started without a push token.
        watching = Set(activities.map(\.id))
    }

    var state: ClockAttributes.ContentState { activities[0].state }
    func shown() -> [ShownActivity] { activities }

    func update(_ id: String, to state: ClockAttributes.ContentState, staleDate: Date) {
        guard let index = activities.firstIndex(where: { $0.id == id }) else { return }
        activities[index].state = state
        history.append(state.projectName ?? "")
    }

    func end(_ id: String, with state: ClockAttributes.ContentState) {
        activities.removeAll { $0.id == id }
    }

    func start(_ attributes: ClockAttributes, state: ClockAttributes.ContentState) -> Bool {
        activities.append(ShownActivity(id: UUID().uuidString, sessionID: attributes.sessionID, state: state))
        return true
    }

    func watch(_ tokens: ActivityTokens) {
        for activity in activities where watching.insert(activity.id).inserted {
            Task {
                await tokens.began(activity.id, shift: activity.sessionID)
                try? await Task.sleep(for: .milliseconds(150))
                await tokens.received("c0ffee", for: activity.id)
            }
        }
    }

    func reloadWidgets() {
        reloads += 1
        if SessionStore.lastError != nil { errorReloads += 1 }
    }
}
