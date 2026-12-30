import Foundation

extension Data {
    var hex: String { map { String(format: "%02x", $0) }.joined() }
}

/// Tells the server which push token wakes this phone while the app is closed, for one signed-in
/// account. Nothing is stored on the phone, because iOS hands the token over at every launch.
/// Whatever fails to send is tried again on a later `retry`.
actor PushToken {
    let credential: String
    private let send: @Sendable (String?) async throws -> Void
    /// A server without this route refuses every time, so failures are not repeated with each refresh.
    private let pause: Duration
    private var token: String?
    private var confirmed: String?
    private var waitUntil: ContinuousClock.Instant?
    private var sending = false
    private var removed = false

    /// `send` with nil removes the server's row.
    init(credential: String, pause: Duration = .seconds(600), send: @escaping @Sendable (String?) async throws -> Void) {
        self.credential = credential
        self.pause = pause
        self.send = send
    }

    func received(_ token: String) async {
        if token != self.token { waitUntil = nil }
        self.token = token
        await retry()
    }

    func retry() async {
        guard !sending else { return }
        sending = true
        defer { sending = false }
        while !removed, let token, token != confirmed {
            if let waitUntil, ContinuousClock.now < waitUntil { return }
            do {
                try await send(token)
                confirmed = token
                waitUntil = nil
            } catch {
                // A token that arrived meanwhile has not been tried yet.
                if token == self.token { waitUntil = ContinuousClock.now + pause }
            }
        }
    }

    /// For signing out. Revoking the device removes the row as well, so a failure here is harmless.
    func remove() async {
        removed = true
        guard token != nil else { return }
        try? await send(nil)
    }
}
