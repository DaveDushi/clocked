/// Keeps the server's push token for each Live Activity up to date. Whatever fails to send is
/// tried again on `retry`.
actor ActivityTokens {
    /// A nil token removes the server's row.
    struct Upload: Equatable, Sendable {
        let shiftId: String
        let token: String?
    }

    private struct Entry {
        let id: String
        let shift: String
        var token: String?
    }

    private let send: @Sendable (Upload) async throws -> Void
    // A replacement activity can begin before its dismissed predecessor is reported ended.
    private var entries: [Entry] = []
    private var gone: Set<String> = []
    private var confirmed: [String: String] = [:]
    private var account = 0
    private var sending = false

    init(send: @escaping @Sendable (Upload) async throws -> Void) {
        self.send = send
    }

    func began(_ id: String, shift: String) {
        guard !entries.contains(where: { $0.id == id }) else { return }
        entries.append(Entry(id: id, shift: shift))
        gone.remove(shift)
    }

    func received(_ token: String, for id: String) async {
        guard let index = entries.firstIndex(where: { $0.id == id }) else { return }
        entries[index].token = token
        await retry()
    }

    func ended(_ id: String) async {
        guard let index = entries.firstIndex(where: { $0.id == id }) else { return }
        let shift = entries.remove(at: index).shift
        if !entries.contains(where: { $0.shift == shift }) { gone.insert(shift) }
        await retry()
    }

    /// The server drops a device's rows when it is signed out.
    func reset() {
        account += 1
        entries = []
        gone = []
        confirmed = [:]
    }

    /// Sends one at a time, so a removal can never overtake a newer token for the same shift.
    func retry() async {
        guard !sending else { return }
        sending = true
        defer { sending = false }
        var failed: [Upload] = []
        while let upload = next(skipping: failed) {
            let sender = account
            do {
                try await send(upload)
                guard sender == account else { continue }
                confirmed[upload.shiftId] = upload.token
                if upload.token == nil { gone.remove(upload.shiftId) }
            } catch {
                failed.append(upload)
            }
        }
    }

    func uploaded(_ shift: String, within limit: Duration) async -> Bool {
        let deadline = ContinuousClock.now + limit
        while !isUploaded(shift) {
            guard ContinuousClock.now < deadline, !Task.isCancelled else { return false }
            try? await Task.sleep(for: .milliseconds(50))
        }
        return true
    }

    private func isUploaded(_ shift: String) -> Bool {
        guard let token = entries.last(where: { $0.shift == shift })?.token else { return false }
        return confirmed[shift] == token
    }

    private func next(skipping failed: [Upload]) -> Upload? {
        var latest: [String: String] = [:]
        for entry in entries {
            if let token = entry.token { latest[entry.shift] = token }
        }
        var uploads = gone.map { Upload(shiftId: $0, token: nil) }
        for (shift, token) in latest where confirmed[shift] != token {
            uploads.append(Upload(shiftId: shift, token: token))
        }
        return uploads.first { !failed.contains($0) }
    }
}
