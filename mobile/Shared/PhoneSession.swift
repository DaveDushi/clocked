import Foundation

struct PhoneSession: Codable, Hashable, Sendable, Identifiable {
    let id: String
    let startMs: Int64
    let endMs: Int64?
    let needsReview: Bool

    var pausedMs: Int64?
    var shiftId: String?
    var shiftStartMs: Int64?
    var workedMs: Int64?

    var paused: Bool { pausedMs != nil }
    var pausedAt: Date? { pausedMs.map { Date(timeIntervalSince1970: Double($0) / 1000) } }
    var shiftStart: Date { Date(timeIntervalSince1970: Double(shiftStartMs ?? startMs) / 1000) }
    var timerStart: Date { start.addingTimeInterval(-Double(workedMs ?? 0) / 1000) }
    func elapsed(at date: Date) -> TimeInterval {
        max(0, (pausedAt ?? min(date, deadline)).timeIntervalSince(timerStart))
    }

    var start: Date { Date(timeIntervalSince1970: Double(startMs) / 1000) }
    var deadline: Date { shiftStart.addingTimeInterval(8 * 3600) }
    var end: Date? { endMs.map { Date(timeIntervalSince1970: Double($0) / 1000) } }

    func resolved(at date: Date) -> Self {
        guard endMs == nil, date >= deadline else { return self }
        return Self(id: id, startMs: startMs, endMs: pausedMs ?? ((shiftStartMs ?? startMs) + 28_800_000),
                    needsReview: !paused, shiftId: shiftId, shiftStartMs: shiftStartMs, workedMs: workedMs)
    }

    /// What the server will return for a pause or resume, except that it gives a resumed session a new id.
    func onBreak(_ pause: Bool, atMs: Int64) -> Self {
        guard endMs == nil, paused != pause, atMs < (shiftStartMs ?? startMs) + 28_800_000 else { return self }
        guard let pausedMs else {
            var session = self
            session.pausedMs = max(startMs, atMs)
            return session
        }
        return Self(id: id, startMs: max(pausedMs, atMs), endMs: nil, needsReview: needsReview,
                    shiftId: shiftId ?? id, shiftStartMs: shiftStartMs ?? startMs,
                    workedMs: (workedMs ?? 0) + pausedMs - startMs)
    }
}

struct SessionList: Codable, Sendable {
    let sessions: [PhoneSession]

    func onBreak(_ pause: Bool, atMs: Int64) -> Self {
        Self(sessions: sessions.map { $0.onBreak(pause, atMs: atMs) })
    }

    func resolved(at date: Date) -> [PhoneSession] {
        sessions.map { $0.resolved(at: date) }.sorted { $0.startMs > $1.startMs }
    }
}
