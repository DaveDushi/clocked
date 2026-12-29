import Foundation

/// Times being added to the timesheet or replacing a session. Dates and clock times
/// are held as GMT wall time, because the server decides which time zone they belong to.
struct EntryDraft: Identifiable, Sendable {
    let id = UUID()
    /// nil adds missing time.
    let sessionID: String?
    /// The time zone an existing session is shown in.
    let timezone: String?
    /// Longer than a day, so it can only be removed.
    let isTooLong: Bool
    var date: Date
    var start: Date
    var end: Date
    var overnight: Bool

    init(date: String, start: String = "09:00", end: String = "17:00") {
        sessionID = nil
        timezone = nil
        isTooLong = false
        self.date = Hours.date(date) ?? Self.day(of: .now)
        self.start = Self.clock(Hours.minutes(of: start))
        self.end = Self.clock(Hours.minutes(of: end))
        overnight = Hours.minutes(of: end) < Hours.minutes(of: start)
    }

    /// Worked time in place of a break. A break earlier than the day's start is after midnight.
    init(filling pause: Hours.Break, on day: Hours.Day) {
        let isNextDay = Hours.minutes(of: pause.start) < Hours.minutes(of: day.start)
        self.init(date: isNextDay ? Hours.day(day.date, adding: 1) : day.date, start: pause.start, end: pause.end)
    }

    /// Uses the whole stored session, not the part of it shown on one day.
    init?(editing session: Hours.Session) {
        guard let bounds = session.bounds, let name = session.timezone,
              let zone = TimeZone(identifier: name) else { return nil }
        let from = Self.wall(bounds.start, in: zone), to = Self.wall(bounds.end, in: zone)
        let firstDay = Self.day(of: from), lastDay = Self.day(of: to)
        sessionID = session.id
        timezone = name
        date = firstDay
        start = Self.clock(Self.minutes(of: from))
        end = Self.clock(Self.minutes(of: to))
        overnight = lastDay != firstDay
        isTooLong = lastDay > firstDay.addingTimeInterval(86_400) || bounds.end.timeIntervalSince(bounds.start) > 86_400
    }

    var dateValue: String { date.formatted(.iso8601.year().month().day()) }
    var startValue: String { Self.text(start) }
    var endValue: String { Self.text(end) }
    var minutes: Int { max(0, Self.minutes(of: end) - Self.minutes(of: start) + (overnight ? 1440 : 0)) }

    /// Why these times cannot be saved, using the dashboard's rules.
    func problem(latest: String) -> String? {
        if isTooLong { return "This session runs longer than a day. Remove it and add the correct time instead." }
        if dateValue > latest { return "Choose today or an earlier date." }
        let from = Self.minutes(of: start), to = Self.minutes(of: end)
        if !overnight, to <= from {
            return "The finish time must be after the start time. If you finished after midnight, turn on Finished the next day."
        }
        if overnight, to >= from { return "A session can be at most 24 hours long." }
        return nil
    }

    /// Recorded time these times would cover twice. The server counts it once.
    func overlap(in sessions: [Hours.Session]) -> Hours.Session? {
        let from = Self.minutes(of: start), to = Self.minutes(of: end)
        let nextDay = Hours.day(dateValue, adding: 1)
        return sessions.first { session in
            guard session.id != sessionID else { return false }
            // A part that ends at midnight reads "00:00".
            let closes = Hours.minutes(of: session.end)
            let sessionEnd = closes < session.startMin || (closes == 0 && session.minutes > 0)
                ? 1440 : max(closes, session.startMin + 1)
            func hits(_ day: String, _ from: Int, _ to: Int) -> Bool {
                session.date == day && session.startMin < to && from < sessionEnd
            }
            return hits(dateValue, from, overnight ? 1440 : to) || (overnight && hits(nextDay, 0, to))
        }
    }

    /// Today in the timesheet or on this phone, whichever is later.
    static func latestDate(_ today: String) -> String {
        max(today, day(of: wall(.now, in: .current)).formatted(.iso8601.year().month().day()))
    }

    private static func wall(_ date: Date, in zone: TimeZone) -> Date {
        date.addingTimeInterval(Double(zone.secondsFromGMT(for: date)))
    }

    private static func day(of date: Date) -> Date {
        Date(timeIntervalSince1970: (date.timeIntervalSince1970 / 86_400).rounded(.down) * 86_400)
    }

    private static func clock(_ minutes: Int) -> Date { Date(timeIntervalSince1970: Double(minutes * 60)) }

    private static func minutes(of date: Date) -> Int {
        Int(date.timeIntervalSince(day(of: date)) / 60)
    }

    private static func text(_ date: Date) -> String {
        let value = minutes(of: date)
        return String(format: "%02d:%02d", value / 60, value % 60)
    }
}

extension Hours.Session {
    /// The whole stored session. nil when the server did not send it.
    var bounds: (start: Date, end: Date)? {
        guard let start = Self.instant(sessionStartUtc), let end = Self.instant(sessionEndUtc) else { return nil }
        return (start, end)
    }

    var startedPreviousDay: Bool {
        guard let bounds else { return false }
        return startMin == 0 && bounds.start.timeIntervalSince1970 < Double(startMs) / 1000
    }

    var continuesAfterMidnight: Bool {
        guard let bounds, Hours.minutes(of: end) == 0 else { return false }
        return bounds.end.timeIntervalSince1970 - Double(startMs) / 1000 - Double(minutes * 60) >= 60
    }

    private static func instant(_ value: String?) -> Date? {
        guard let value else { return nil }
        return (try? Date(value, strategy: Date.ISO8601FormatStyle(includingFractionalSeconds: true)))
            ?? (try? Date(value, strategy: .iso8601))
    }
}
