import Foundation

enum LiveTests {
    static func run() async throws {
        try payloads()
        rules()
        try await queue()
        try await foregroundAfterCancellation()
        try await uploads()
        try await connection()
        try await repeatedDrops()
        print("Live sync tests passed")
    }

    /// The exact bodies the Worker sends to Apple. ActivityKit decodes `content-state` with a plain JSONDecoder.
    private static func payloads() throws {
        struct Push: Decodable {
            struct Body: Decodable {
                let timestamp: Int
                let event: String
                let state: ClockAttributes.ContentState
                let stale: Int?
                let dismissal: Int?
                enum CodingKeys: String, CodingKey {
                    case timestamp, event
                    case state = "content-state", stale = "stale-date", dismissal = "dismissal-date"
                }
            }
            let aps: Body
        }
        let update = """
        {"aps":{"timestamp":1798542000,"event":"update","stale-date":1798570800,"content-state":{
          "current":{"id":"second","startMs":1798545600000,"endMs":null,"needsReview":false,"pausedMs":1798549200000,
            "shiftId":"first","shiftStartMs":1798542000000,"workedMs":1800000},
          "projectName":"Research","projectColor":"#66b7d4",
          "alternateProjectId":"design","alternateProjectName":"Design","scope":"team"}}}
        """
        let running = try JSONDecoder().decode(Push.self, from: Data(update.utf8)).aps
        precondition(running.event == "update" && running.stale == 1_798_570_800 && running.dismissal == nil)
        precondition(running.state.endedAt == nil && running.state.scope == "team")
        precondition(running.state.projectName == "Research" && running.state.projectColor == "#66b7d4")
        precondition(running.state.alternateProjectId == "design" && running.state.alternateProjectName == "Design")
        let session = running.state.current!
        precondition(session.id == "second" && session.shiftId == "first" && session.paused)
        precondition(session.deadline == Date(timeIntervalSince1970: 1_798_570_800))
        precondition(session.elapsed(at: session.deadline) == 5400)

        // 820234800 seconds after 1 January 2001 is 1798542000 seconds after 1970.
        let end = """
        {"aps":{"timestamp":1798542001,"event":"end","dismissal-date":1798542001,"content-state":{
          "endedAt":820234800,
          "current":{"id":"first","startMs":1798538400000,"endMs":1798542000000,"needsReview":false},
          "projectName":null,"projectColor":null,"alternateProjectId":null,"alternateProjectName":null,"scope":""}}}
        """
        let ended = try JSONDecoder().decode(Push.self, from: Data(end.utf8)).aps
        precondition(ended.event == "end" && ended.stale == nil && ended.dismissal == ended.timestamp)
        precondition(ended.state.endedAt == Date(timeIntervalSince1970: 1_798_542_000))
        precondition(ended.state.current?.end == ended.state.endedAt && ended.state.projectName == nil)
    }

    private static func rules() {
        precondition(LiveHint(message: #"{"type":"changed","what":["projects"]}"#) == .projects)
        precondition(LiveHint(message: #"{"type":"changed","what":["sessions","policy"]}"#) == [.sessions, .policy])
        for unknown in [#"{"type":"changed","what":["projects","billing"]}"#, #"{"type":"changed","what":[]}"#,
                        #"{"type":"other","what":["projects"]}"#, #"{"type":"changed"}"#, "", "hello"] {
            precondition(LiveHint(message: unknown) == .all)
        }
        var backoff = LiveBackoff()
        precondition((0..<5).map { _ in backoff.next(first: 7) } == [7, 14, 28, 56, 60])
        precondition(backoff.next() == 60)
        backoff.reset()
        precondition((1...10).contains(backoff.next()))
        precondition(LiveRetry(status: nil) == .backoff && LiveRetry(status: 101) == .backoff)
        precondition(LiveRetry(status: 401) == .never && LiveRetry(status: 403) == .hourlyOrRefresh)
        precondition(LiveRetry(status: 404) == .hourly && LiveRetry(status: 426) == .hourly)
    }

    private static func queue() async throws {
        let queue = RefreshQueue()
        let runs = Counter()
        let work: @Sendable () async throws -> Bool = {
            await runs.add()
            try await Task.sleep(for: .milliseconds(200))
            return true
        }
        let first = Task { try await queue.run(work) }
        try await until { await runs.count == 1 }
        let others = (0..<4).map { _ in Task { try await queue.run(work) } }
        _ = try await first.value
        for other in others { _ = try await other.value }
        let total = await runs.count
        precondition(total == 2)
        _ = try await queue.run(work)
        let later = await runs.count
        precondition(later == 3)

        // A failure neither reaches the next caller nor blocks it.
        let failing = Task { try await queue.run { try await Task.sleep(for: .milliseconds(100)); throw URLError(.timedOut) } }
        try await Task.sleep(for: .milliseconds(30))
        let next = try await queue.run(work)
        precondition(next)
        let failure = await failing.result
        if case .success = failure { fatalError("Expected the first run to fail") }
    }

    private static func foregroundAfterCancellation() async throws {
        let queue = RefreshQueue()
        let (gate, release) = AsyncStream.makeStream(of: Void.self)
        let runs = Counter()
        let first = Task {
            try await queue.run {
                await runs.add()
                let blocker = Task { for await _ in gate {} }
                await blocker.value
                return false
            }
        }
        try await until { await runs.count == 1 }
        let trailing = Task { try await queue.run { false } }
        try await Task.sleep(for: .milliseconds(50))
        await queue.cancel()
        let resume = Task { try await queue.run { true } }
        try await Task.sleep(for: .milliseconds(50))
        release.finish()
        _ = await first.result
        _ = await trailing.result
        let refreshed = try await resume.value
        precondition(refreshed)
    }

    private static func uploads() async throws {
        let sent = Sent()
        let tokens = ActivityTokens { try await sent.take($0) }
        await tokens.began("old", shift: "a")
        await tokens.retry()
        var log = await sent.log
        precondition(log.isEmpty)  // Started without push, so there is no token to send.

        await tokens.began("one", shift: "b")
        await sent.fail(true)
        await tokens.received("t1", for: "one")
        await sent.fail(false)
        let early = await tokens.uploaded("b", within: .zero)
        precondition(!early)
        await tokens.retry()
        await tokens.retry()
        let uploaded = await tokens.uploaded("b", within: .zero)
        precondition(uploaded)
        await tokens.received("t2", for: "one")
        // The replacement begins before the dismissed activity is reported ended.
        await tokens.began("two", shift: "b")
        let replacementReady = await tokens.uploaded("b", within: .zero)
        precondition(!replacementReady)
        await tokens.ended("one")
        await tokens.received("t3", for: "two")
        await tokens.ended("two")
        log = await sent.log
        precondition(log == [.init(shiftId: "b", token: "t1"), .init(shiftId: "b", token: "t2"),
                             .init(shiftId: "b", token: "t3"), .init(shiftId: "b", token: nil)])

        await tokens.began("three", shift: "c")
        await tokens.reset()
        await tokens.received("late", for: "three")
        await tokens.ended("three")
        let count = await sent.log.count
        precondition(count == 4)
    }

    /// Each socket answers its first ping and refreshes successfully, then drops before the next ping.
    private static func repeatedDrops() async throws {
        let sockets = Sockets()
        let hints = Hints()
        let live = LiveConnection(timing: .init(burst: 0.01, firstRetry: { 0.1 }),
                                  dial: { sockets.open() }, changed: { await hints.take($0) })
        let running = Task { await live.run() }
        defer { running.cancel() }
        for (index, delay) in [100, 200, 400].enumerated() {
            try await until { await hints.log.count == index + 1 }
            // ClockService also reports the successful refresh directly to the connection.
            await live.refreshed()
            let dropped = ContinuousClock.now
            sockets.last.close()
            try await until { sockets.count == index + 2 }
            precondition(dropped.duration(to: .now) >= .milliseconds(delay), "Retry delay reset after first pong")
        }
    }

    private static func connection() async throws {
        let refused = Sockets(answering: false)
        let waiting = LiveConnection(timing: .init(ping: 1, reply: 0.05), dial: {
            refused.open(status: 403)
        }, changed: { _ in false })
        let listen = Task { await waiting.run() }
        try await until { refused.count == 1 && refused.last.isClosed }
        try await Task.sleep(for: .milliseconds(50))
        await waiting.refreshed()
        try await until { refused.count == 2 }
        listen.cancel()
        await listen.value

        let timing = LiveConnection.Timing(ping: 0.2, reply: 0.1, burst: 0.05, poll: 0.2, retry: 0.05, hour: 60)
        let hints = Hints()
        let sockets = Sockets()
        let live = LiveConnection(timing: timing, dial: { sockets.open() }, changed: { await hints.take($0) })
        let running = Task { await live.run() }
        try await until { await hints.log == [.all] }

        // One refresh for a burst, and pongs are not hints.
        sockets.last.say(#"{"type":"changed","what":["projects"]}"#)
        sockets.last.say(#"{"type":"changed","what":["sessions"]}"#)
        try await until { await hints.log.count == 2 }
        try await Task.sleep(for: .milliseconds(500))
        var log = await hints.log
        precondition(log == [.all, [.projects, .sessions]] && sockets.count == 1)

        // A failed refresh keeps its hint.
        await hints.fail(1)
        sockets.last.say(#"{"type":"changed","what":["projects"]}"#)
        try await until { await hints.log.count == 4 }
        log = await hints.log
        precondition(log.suffix(2) == [.projects, .projects])

        running.cancel()
        await running.value
        precondition(sockets.last.isClosed && sockets.count == 1)

        // No pong: the socket is closed and the phone polls until it can reconnect.
        let quiet = Hints()
        let silent = Sockets(answering: false)
        let polling = LiveConnection(timing: timing, dial: { silent.open() }, changed: { await quiet.take($0) })
        let task = Task { await polling.run() }
        try await until { await quiet.log.count >= 2 }
        precondition(silent.last.isClosed && silent.count == 1)
        task.cancel()
        await task.value
    }
}

func until(_ condition: @Sendable () async -> Bool, line: UInt = #line) async throws {
    for _ in 0..<500 {
        if await condition() { return }
        try await Task.sleep(for: .milliseconds(10))
    }
    fatalError("Timed out", line: line)
}

private actor Counter {
    private(set) var count = 0
    func add() { count += 1 }
}

private actor Sent {
    private(set) var log: [ActivityTokens.Upload] = []
    private var failing = false
    func fail(_ value: Bool) { failing = value }
    func take(_ upload: ActivityTokens.Upload) throws {
        if failing { throw URLError(.timedOut) }
        log.append(upload)
    }
}

private actor Hints {
    private(set) var log: [LiveHint] = []
    private var failures = 0
    func fail(_ count: Int) { failures = count }
    func take(_ hint: LiveHint) -> Bool {
        log.append(hint)
        failures -= 1
        return failures < 0
    }
}

/// Every socket opened so far.
final class Sockets: @unchecked Sendable {
    private let lock = NSLock()
    private let answering: Bool
    private var all: [FakeSocket] = []

    init(answering: Bool = true) { self.answering = answering }

    var count: Int { lock.withLock { all.count } }
    var last: FakeSocket { lock.withLock { all.last! } }

    func open(status: Int? = nil) -> any LiveSocket {
        let socket = FakeSocket(answering: answering, status: status)
        lock.withLock { all.append(socket) }
        return socket
    }
}

final class FakeSocket: LiveSocket, @unchecked Sendable {
    private let lock = NSLock()
    private let answering: Bool
    private let messages: AsyncStream<String>
    private let incoming: AsyncStream<String>.Continuation
    private var closed = false

    init(answering: Bool, status: Int?) {
        self.status = status
        self.answering = answering
        (messages, incoming) = AsyncStream.makeStream(of: String.self)
    }

    let status: Int?
    var isClosed: Bool { lock.withLock { closed } }
    func say(_ text: String) { incoming.yield(text) }
    func ping() { if answering { say("pong") } }

    func receive() async throws -> String {
        for await text in messages { return text }
        throw URLError(.networkConnectionLost)
    }

    func close() {
        lock.withLock { closed = true }
        incoming.finish()
    }
}
