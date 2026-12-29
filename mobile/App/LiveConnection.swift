import Foundation

/// What a server hint says has changed. Anything this version does not know counts as everything.
struct LiveHint: OptionSet, Sendable {
    let rawValue: Int
    static let projects = LiveHint(rawValue: 1)
    static let sessions = LiveHint(rawValue: 2)
    static let policy = LiveHint(rawValue: 4)
    static let all: LiveHint = [.projects, .sessions, .policy]
}

extension LiveHint {
    init(message: String) {
        struct Body: Decodable {
            let type: String
            let what: [String]
        }
        guard let body = try? JSONDecoder().decode(Body.self, from: Data(message.utf8)),
              body.type == "changed", !body.what.isEmpty else {
            self = .all
            return
        }
        var parts: LiveHint = []
        for name in body.what {
            switch name {
            case "projects": parts.insert(.projects)
            case "sessions": parts.insert(.sessions)
            case "policy": parts.insert(.policy)
            default: parts = .all
            }
        }
        self = parts
    }
}

/// Seconds to wait before reconnecting. A random start keeps phones from returning together after a deploy.
struct LiveBackoff: Sendable {
    private var last: Double?

    mutating func next(first: Double = .random(in: 1...10)) -> Double {
        let delay = last.map { min($0 * 2, 60) } ?? first
        last = delay
        return delay
    }

    mutating func reset() { last = nil }
}

/// What to do after a connection ends, by the HTTP status of its upgrade request.
enum LiveRetry: Equatable, Sendable {
    case backoff
    /// Not approved yet. A successful refresh means that has changed.
    case hourlyOrRefresh
    /// The server has no live updates.
    case hourly
    /// The token is no longer valid. A new sign-in starts a new connection.
    case never

    init(status: Int?) {
        switch status {
        case 401: self = .never
        case 403: self = .hourlyOrRefresh
        case 404, 426: self = .hourly
        default: self = .backoff
        }
    }
}

protocol LiveSocket: Sendable {
    /// The HTTP status of the upgrade request, once known.
    var status: Int? { get }
    func ping()
    func receive() async throws -> String
    func close()
}

final class WebSocket: LiveSocket {
    // Idle time is judged by the ping in LiveConnection, so URLSession's own limit must be longer.
    static let timeout: TimeInterval = 300
    private static let session: URLSession = {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.timeoutIntervalForRequest = timeout
        return URLSession(configuration: configuration)
    }()
    private let task: URLSessionWebSocketTask

    init(_ request: URLRequest) {
        task = Self.session.webSocketTask(with: request)
        task.resume()
    }

    var status: Int? { (task.response as? HTTPURLResponse)?.statusCode }

    // A failed send also fails the pending receive.
    func ping() { task.send(.string("ping")) { _ in } }

    func receive() async throws -> String {
        switch try await task.receive() {
        case .string(let text): return text
        case .data: return ""
        @unknown default: return ""
        }
    }

    func close() { task.cancel(with: .goingAway, reason: nil) }
}

/// Holds a socket open for as long as `run` is running, and refreshes on a timer while there is none.
/// Cancelling the task that called `run` closes the socket.
actor LiveConnection {
    struct Timing: Sendable {
        var ping = 60.0
        var reply = 15.0
        var burst = 0.3
        var poll = 60.0
        var retry = 10.0
        var hour = 3600.0
        var firstRetry: @Sendable () -> Double = { .random(in: 1...10) }
    }

    private let timing: Timing
    private let dial: @Sendable () throws -> any LiveSocket
    private let changed: @Sendable (LiveHint) async -> Bool
    private var backoff = LiveBackoff()
    private var pending: LiveHint = []
    private var pongs = 0
    private var connecting = false
    private var approvalWait: Task<Void, Error>?
    private var lastPoll = ContinuousClock.now

    /// `changed` returns whether the refresh it made reached the server.
    init(timing: Timing = Timing(), dial: @escaping @Sendable () throws -> any LiveSocket,
         changed: @escaping @Sendable (LiveHint) async -> Bool) {
        self.timing = timing
        self.dial = dial
        self.changed = changed
    }

    /// A manual refresh or action can confirm approval before the next poll.
    /// Opening a socket also refreshes, which must not hide that sockets keep dropping.
    func refreshed() {
        guard !connecting else { return }
        backoff.reset()
        approvalWait?.cancel()
    }

    func run() async {
        lastPoll = .now
        while !Task.isCancelled {
            let status = await connect()
            guard !Task.isCancelled else { return }
            if pongs > 0 { lastPoll = .now }
            await wait(LiveRetry(status: status))
        }
    }

    /// Returns when the connection has ended.
    private func connect() async -> Int? {
        pongs = 0
        pending = []
        connecting = true
        defer { connecting = false }
        let socket: any LiveSocket
        do { socket = try dial() } catch { return nil }
        let (wake, signal) = AsyncStream.makeStream(of: Void.self, bufferingPolicy: .bufferingNewest(1))
        await withTaskCancellationHandler {
            await withTaskGroup(of: Void.self) { group in
                group.addTask { await self.read(socket, signal) }
                group.addTask { await self.keepAlive(socket) }
                group.addTask { await self.deliver(wake) }
                _ = await group.next()
                group.cancelAll()
                socket.close()
            }
        } onCancel: {
            socket.close()
        }
        return socket.status
    }

    private func read(_ socket: any LiveSocket, _ signal: AsyncStream<Void>.Continuation) async {
        while let text = try? await socket.receive() {
            if text == "pong" {
                pongs += 1
                // Changes made before the server knew about this socket were not announced to it.
                guard pongs == 1 else { continue }
                pending = .all
            } else {
                pending.formUnion(LiveHint(message: text))
            }
            signal.yield()
        }
    }

    private func keepAlive(_ socket: any LiveSocket) async {
        while !Task.isCancelled {
            let seen = pongs
            socket.ping()
            guard await sleep(timing.reply), pongs > seen else { return }
            guard await sleep(timing.ping - timing.reply) else { return }
            backoff.reset()
        }
    }

    private func deliver(_ wake: AsyncStream<Void>) async {
        for await _ in wake {
            guard await sleep(timing.burst) else { return }
            // Hints that arrive during a failed refresh join it for the next attempt.
            while !pending.isEmpty {
                let what = pending
                pending = []
                if await !changed(what) {
                    pending.formUnion(what)
                    guard await sleep(timing.retry) else { return }
                }
            }
        }
    }

    private func wait(_ retry: LiveRetry) async {
        let deadline: ContinuousClock.Instant?
        switch retry {
        case .backoff: deadline = ContinuousClock.now + .seconds(backoff.next(first: timing.firstRetry()))
        case .hourly, .hourlyOrRefresh: deadline = ContinuousClock.now + .seconds(timing.hour)
        case .never:
            deadline = nil
            // This refresh gets the same answer and signs the phone out.
            lastPoll = ContinuousClock.now - .seconds(timing.poll)
        }
        while !Task.isCancelled {
            let poll = lastPoll + .seconds(timing.poll)
            let wake = min(deadline ?? poll, poll)
            if retry == .hourlyOrRefresh {
                let timer = Task { try await Task.sleep(until: wake, clock: .continuous) }
                approvalWait = timer
                await withTaskCancellationHandler { _ = await timer.result } onCancel: { timer.cancel() }
                approvalWait = nil
                if timer.isCancelled { return }
            } else {
                try? await Task.sleep(until: wake, clock: .continuous)
            }
            guard !Task.isCancelled else { return }
            if let deadline, deadline < poll, ContinuousClock.now >= deadline { return }
            guard ContinuousClock.now >= poll else { continue }
            let refreshed = await changed(.all)
            lastPoll = .now
            if refreshed {
                backoff.reset()
                if retry == .hourlyOrRefresh { return }
            }
        }
    }

    /// False when cancelled.
    private func sleep(_ seconds: Double) async -> Bool {
        do {
            try await Task.sleep(for: .seconds(seconds))
            return true
        } catch {
            return false
        }
    }
}
