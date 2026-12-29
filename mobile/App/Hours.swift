import Foundation

/// One month of the account's timesheet, as calculated by the server for the dashboard.
struct Hours: Decodable, Sendable {
    struct Break: Decodable, Hashable, Sendable {
        let start: String
        let end: String
        let minutes: Int
        let cause: String
        let lunch: Bool?
    }

    struct Day: Decodable, Hashable, Sendable {
        let date: String
        let minutes: Int
        let start: String
        let end: String
        let breakMinutes: Int
        let breaks: [Break]
        let paidLunchMinutes: Int?
        let overtimeMinutes: Int?
        let longSessionMinutes: Int?
    }

    struct Session: Decodable, Hashable, Sendable {
        let id: String
        let date: String
        let start: String
        let end: String
        let minutes: Int
        let startMin: Int
        let startMs: Int64
        let start_reason: String?
        let entry: String?
        let source: String?
        let timezone: String?
        let sessionStartUtc: String?
        let sessionEndUtc: String?
    }

    struct Project: Decodable, Identifiable, Sendable {
        let id: String?
        let name: String
        let color: String
        let minutes: Int
    }

    struct Team: Decodable, Hashable, Sendable, Identifiable {
        let id: String
        let name: String
    }

    /// A line in the month list. `day` is nil when nothing was recorded.
    struct Row: Hashable, Sendable, Identifiable {
        let date: String
        let day: Day?
        let duty: Bool
        var id: String { date }
    }

    /// A Monday to Sunday week of the month list, matching the dashboard's weeks.
    struct Week: Hashable, Sendable, Identifiable {
        let start: String
        let rows: [Row]
        var id: String { start }
        var minutes: Int { rows.reduce(0) { $0 + ($1.day?.minutes ?? 0) } }
    }

    enum Entry: Hashable, Sendable {
        case session(Session)
        case pause(Break)
    }

    let period: String
    let today: String
    let totalMinutes: Int
    let weekMinutes: Int?
    let overtimeMinutes: Int?
    let tzav8: [String]?
    let vacation: [String]
    let recordedDays: [Day]
    let sessions: [Session]
    let teams: [Team]
    let editWork: String?
    private let editPermission: String?

    var canEdit: Bool { editWork != nil && editPermission == "full" }
    var canAdd: Bool { canEdit || (editWork != nil && editPermission == "add_only") }
    let projects: [Project]?

    var isCurrent: Bool { today.hasPrefix(period) }

    /// Newest first, including reserve duty and weekdays the timesheet lists as vacation.
    var rows: [Row] {
        let duty = Set(tzav8 ?? [])
        let days = Dictionary(recordedDays.map { ($0.date, $0) }, uniquingKeysWith: { first, _ in first })
        let dates = Set(days.keys).union(duty).union(vacation.filter { $0 != today })
        return dates.sorted(by: >).map { Row(date: $0, day: days[$0], duty: duty.contains($0)) }
    }

    var weeks: [Week] {
        Dictionary(grouping: rows) { Self.weekStart($0.date) }
            .map { Week(start: $0.key, rows: $0.value) }
            .sorted { $0.start > $1.start }
    }

    /// When the day was worked, in minutes after its midnight, with breaks cut out.
    func spans(on day: Day) -> [Range<Int>] {
        let opened = Self.minutes(of: day.start)
        let breaks = day.breaks.map { pause in
            let start = Self.minutes(of: pause.start)
            return Self.span(start < opened ? start + 1440 : start, pause.end)
        }
        return sessions.filter { $0.date == day.date }
            .map { Self.span(Self.minutes(of: $0.start), $0.end) }
            .flatMap { session in
                breaks.reduce([session]) { parts, pause in
                    parts.flatMap { part in
                        [part.lowerBound..<max(part.lowerBound, min(part.upperBound, pause.lowerBound)),
                         min(part.upperBound, max(part.lowerBound, pause.upperBound))..<part.upperBound]
                    }.filter { !$0.isEmpty }
                }
            }
            .sorted { $0.lowerBound < $1.lowerBound }
    }

    /// Whole hours covering every given day, so their bars share one scale.
    func scale(for days: [Day]) -> Range<Int> {
        let spans = days.map { Self.span(Self.minutes(of: $0.start), $0.end) }
        guard let first = spans.map(\.lowerBound).min(), let last = spans.map(\.upperBound).max() else {
            return 540..<1020
        }
        let start = first / 60 * 60
        return start..<max(start + 60, (last + 59) / 60 * 60)
    }

    /// An end before the start is on the following day.
    private static func span(_ start: Int, _ end: String) -> Range<Int> {
        var end = minutes(of: end)
        while end < start { end += 1440 }
        return start..<end
    }

    /// The day's sessions and breaks in time order. Breaks come from the server,
    /// which merges overlapping devices.
    func entries(on day: Day) -> [Entry] {
        let recorded = sessions.filter { $0.date == day.date }
            .sorted { $0.startMs < $1.startMs }
            .map { (at: $0.startMin, entry: Entry.session($0)) }
        let breaks = day.breaks.map { (at: Self.minutes(of: $0.start), entry: Entry.pause($0)) }
        return (recorded + breaks).enumerated()
            .sorted { ($0.element.at, $0.offset) < ($1.element.at, $1.offset) }
            .map(\.element.entry)
    }

    static func minutes(of clock: String) -> Int {
        let parts = clock.split(separator: ":").compactMap { Int($0) }
        return parts.count == 2 ? parts[0] * 60 + parts[1] : 0
    }

    /// 450 becomes "7h 30m", 45 becomes "45m".
    static func duration(_ minutes: Int) -> String {
        let total = max(0, minutes)
        return total < 60 ? "\(total)m" : "\(total / 60)h \(total % 60)m"
    }

    static func shift(_ period: String, by months: Int) -> String {
        let parts = period.split(separator: "-").compactMap { Int($0) }
        guard parts.count == 2 else { return period }
        let index = parts[0] * 12 + parts[1] - 1 + months
        let month = index % 12 + 1
        return "\(index / 12)-" + (month < 10 ? "0" : "") + "\(month)"
    }

    static func weekStart(_ value: String) -> String {
        guard let date = date(value) else { return value }
        // 1970-01-01 was a Thursday, three days after its Monday.
        let days = Int(date.timeIntervalSince1970 / 86_400)
        return Self.day(value, adding: -((days + 3) % 7))
    }

    static func day(_ value: String, adding days: Int) -> String {
        guard let date = date(value) else { return value }
        return date.addingTimeInterval(Double(days) * 86_400)
            .formatted(.iso8601.year().month().day())
    }

    /// Midnight UTC of a "YYYY-MM-DD" date. Format it in GMT to keep the same day.
    static func date(_ value: String) -> Date? {
        let parts = value.split(separator: "-").compactMap { Int($0) }
        guard parts.count == 3 else { return nil }
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(secondsFromGMT: 0)!
        return calendar.date(from: DateComponents(year: parts[0], month: parts[1], day: parts[2]))
    }
}
