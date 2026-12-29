/// Runs one refresh at a time. Any number of requests made during a run share a single later run,
/// because that run cannot have seen what they are asking about.
actor RefreshQueue {
    private var current: Task<Bool, Error>?
    private var next: Task<Bool, Error>?

    func run(_ work: @escaping @Sendable () async throws -> Bool) async throws -> Bool {
        // A foreground request must not join a trailing run cancelled in the background.
        while let next, next.isCancelled { _ = await next.result }
        if let next { return try await next.value }
        let running = current
        let task = Task<Bool, Error> {
            if let running {
                _ = await running.result
                self.promote()
            }
            defer { self.finish() }
            return try await work()
        }
        if running == nil { current = task } else { next = task }
        return try await task.value
    }

    func cancel() {
        current?.cancel()
        next?.cancel()
    }

    private func promote() {
        current = next
        next = nil
    }

    private func finish() {
        if next == nil { current = nil }
    }
}
