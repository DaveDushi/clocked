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

    /// When the eight hours are up. Nil if a damaged start is too large to add them to.
    private var capMs: Int64? {
        let (cap, overflow) = (shiftStartMs ?? startMs).addingReportingOverflow(28_800_000)
        return overflow ? nil : cap
    }

    func resolved(at date: Date) -> Self {
        guard endMs == nil, date >= deadline, let capMs else { return self }
        return Self(id: id, startMs: startMs, endMs: pausedMs ?? capMs,
                    needsReview: !paused, shiftId: shiftId, shiftStartMs: shiftStartMs, workedMs: workedMs)
    }

    /// What the server will return for a pause or resume, except that it gives a resumed session a new id.
    func onBreak(_ pause: Bool, atMs: Int64) -> Self {
        guard endMs == nil, paused != pause, atMs < capMs ?? .max else { return self }
        guard let pausedMs else {
            var session = self
            session.pausedMs = max(startMs, atMs)
            return session
        }
        return Self(id: id, startMs: max(pausedMs, atMs), endMs: nil, needsReview: needsReview,
                    shiftId: shiftId ?? id, shiftStartMs: shiftStartMs ?? startMs,
                    workedMs: (workedMs ?? 0) + (pausedMs - startMs))
    }
}

struct SessionList: Codable, Equatable, Sendable {
    let sessions: [PhoneSession]
    /// Time worked since this phone's midnight on every device, merged, as start and end
    /// in milliseconds. Missing from servers that do not send it.
    var today: [[Int64]]?

    func onBreak(_ pause: Bool, atMs: Int64) -> Self {
        Self(sessions: sessions.map { $0.onBreak(pause, atMs: atMs) }, today: today)
    }

    /// Seconds worked in the day containing `date` on every device, each moment once.
    /// Other devices count as of the last refresh, this phone's session as it runs.
    func workedToday(at date: Date, calendar: Calendar = .current) -> TimeInterval {
        var spans: [(start: Double, end: Double)] = (today ?? []).filter { $0.count == 2 }
            .map { (Double($0[0]) / 1000, Double($0[1]) / 1000) }
        for session in resolved(at: date) {
            spans.append((session.start.timeIntervalSince1970,
                          (session.end ?? session.pausedAt ?? date).timeIntervalSince1970))
        }
        var total = 0.0
        var counted = calendar.startOfDay(for: date).timeIntervalSince1970
        for span in spans.sorted(by: { $0.start < $1.start }) {
            let start = max(span.start, counted)
            let end = min(span.end, date.timeIntervalSince1970)
            guard end > start else { continue }
            total += end - start
            counted = end
        }
        return total
    }

    /// The day total to show beside `session`, or nil when it would only repeat the session's own time.
    func todayLabel(at date: Date, beside session: PhoneSession?, calendar: Calendar = .current) -> String? {
        let minutes = Int(workedToday(at: date, calendar: calendar) / 60)
        guard minutes > 0, minutes > Int((session?.elapsed(at: date) ?? 0) / 60) else { return nil }
        return (minutes < 60 ? "\(minutes)m" : "\(minutes / 60)h \(minutes % 60)m") + " today"
    }

    struct Moment {
        let date: Date
        let session: PhoneSession?
        /// Set while no timer runs, so the day total stands still.
        var today: String?
        /// Set while a session runs beside other time today. The day total counts up from here, so
        /// the widget can keep it current without an entry for every minute.
        var totalSince: Date?
    }

    /// The dates at which what the widget shows changes in a way it cannot count by itself.
    /// Apple asks for entries at least five minutes apart, and hundreds may leave only the placeholder, so keep it a handful.
    func moments(from now: Date, calendar: Calendar = .current) -> [Moment] {
        func moment(_ date: Date) -> Moment {
            let session = resolved(at: date).first { $0.end == nil }
            guard let session, !session.paused else {
                return Moment(date: date, session: session, today: todayLabel(at: date, beside: session, calendar: calendar))
            }
            let total = workedToday(at: date, calendar: calendar)
            // Both grow together, so what holds now holds until midnight or the deadline.
            // A start still ahead of this phone's clock is not in the total yet, so leave it out here too.
            guard total - session.elapsed(at: max(date, session.start)) >= 60 else { return Moment(date: date, session: session) }
            return Moment(date: date, session: session, totalSince: date.addingTimeInterval(-total))
        }

        var last = moment(now)
        var dates: [Date] = []
        // A deadline more than a day away comes from a damaged start.
        let deadline = last.session.map(\.deadline).flatMap { $0 > now && $0 < now.addingTimeInterval(86_400) ? $0 : nil }
        if let deadline { dates.append(deadline) }
        // A day total left by a session that ran past midnight ends with the day of its deadline.
        for day in [now, deadline ?? now] {
            if let midnight = calendar.date(byAdding: .day, value: 1, to: calendar.startOfDay(for: day)) {
                dates.append(midnight)
            }
        }

        var result = [last]
        for date in dates.sorted() {
            let next = moment(date)
            guard next.session != last.session || next.today != last.today
                    || (next.totalSince == nil) != (last.totalSince == nil) else { continue }
            result.append(next)
            last = next
        }
        return result
    }

    /// When the widget should ask again by itself, in case a load failed or the app never ran.
    /// WidgetKit allows a widget that is looked at often 40 to 70 reloads a day. An eight-hour
    /// session and the hours around it take about 32, which leaves room for real changes.
    static func reload(after now: Date, idle: Bool) -> Date {
        now.addingTimeInterval(idle ? 3600 : 1800)
    }

    func resolved(at date: Date) -> [PhoneSession] {
        sessions.map { $0.resolved(at: date) }.sorted { $0.startMs > $1.startMs }
    }
}
