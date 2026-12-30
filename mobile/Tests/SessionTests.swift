import Foundation

@main
struct SessionTests {
    static func main() async throws {
        let response = """
        {"sessions":[
          {"id":"old","startMs":1000,"endMs":2500,"needsReview":false},
          {"id":"current","startMs":3000,"endMs":null,"needsReview":false}
        ]}
        """
        let list = try JSONDecoder().decode(SessionList.self, from: Data(response.utf8))
        let deadline = Date(timeIntervalSince1970: 28_803)
        let before = list.resolved(at: deadline.addingTimeInterval(-0.001))
        precondition(before.first?.id == "current" && before.first?.end == nil)
        let capped = list.resolved(at: deadline)
        precondition(capped[0].needsReview && capped[0].end == deadline)
        precondition(capped[1].end == Date(timeIntervalSince1970: 2.5) && !capped[1].needsReview)
        precondition(list.resolved(at: deadline.addingTimeInterval(600)) == capped)
        let data = try JSONEncoder().encode(list)
        let decoded = try JSONDecoder().decode(SessionList.self, from: data)
        precondition(decoded.sessions == list.sessions)
        var running = before[0]
        running.shiftStartMs = 1000
        running.workedMs = 1000
        running.pausedMs = 5000
        precondition(running.elapsed(at: deadline) == 3)
        let stopped = running.resolved(at: deadline)
        precondition(stopped.endMs == 5000 && !stopped.needsReview)
        running.pausedMs = nil
        precondition(running.elapsed(at: Date(timeIntervalSince1970: 6)) == 4)
        precondition(running.resolved(at: deadline).endMs == 28_801_000)
        let first = before[0]
        let onBreak = first.onBreak(true, atMs: 7000)
        precondition(onBreak.pausedMs == 7000 && onBreak.onBreak(true, atMs: 9000) == onBreak)
        let resumed = onBreak.onBreak(false, atMs: 10_000)
        precondition(resumed.shiftStart == first.start && resumed.deadline == first.deadline && !resumed.paused)
        precondition(resumed.elapsed(at: Date(timeIntervalSince1970: 11)) == 5)
        precondition(resumed.onBreak(true, atMs: 12_000).elapsed(at: deadline) == 6)
        precondition(list.sessions[0].onBreak(true, atMs: 7000) == list.sessions[0])
        try dayTotal()
        timelinesStayShort()
        damagedStartsAreHarmless()
        print("Phone session tests passed")
        LoginTests.run()
        try ProjectTests.run()
        try HoursTests.run()
        try await ClockAPITests.run()
        try await LiveTests.run()
        try await SyncTests.run()
    }

    /// 2 September 2026 in UTC. A laptop worked from 23:00 the evening before until 01:00 and from
    /// 09:00 to 12:00. The phone worked 11:00 to 13:00 and has been running since 20:00.
    static func dayTotal() throws {
        var utc = Calendar(identifier: .gregorian)
        utc.timeZone = TimeZone(identifier: "UTC")!
        let midnight: Int64 = 1788307200
        func ms(_ hours: Double) -> Int64 { (midnight + Int64(hours * 3600)) * 1000 }
        func at(_ hours: Double) -> Date { Date(timeIntervalSince1970: Double(ms(hours)) / 1000) }
        let running = PhoneSession(id: "now", startMs: ms(20), endMs: nil, needsReview: false)
        let list = SessionList(sessions: [
            running, PhoneSession(id: "done", startMs: ms(11), endMs: ms(13), needsReview: false),
        ], today: [[ms(0), ms(1)], [ms(9), ms(13)]])
        precondition(list.workedToday(at: at(20.5), calendar: utc) == 5.5 * 3600)
        precondition(list.todayLabel(at: at(20.5), beside: running, calendar: utc) == "5h 30m today")
        // The reply is from yesterday once the day changes, and only the running session is left.
        precondition(list.workedToday(at: at(24.25), calendar: utc) == 900)
        precondition(list.todayLabel(at: at(24.25), beside: running, calendar: utc) == nil)
        // An older server sends no day, so the phone's own sessions are all it knows.
        let alone = SessionList(sessions: list.sessions)
        precondition(alone.workedToday(at: at(20.5), calendar: utc) == 2.5 * 3600)
        var paused = running
        paused.pausedMs = ms(20.25)
        let onBreak = SessionList(sessions: [paused], today: list.today).onBreak(false, atMs: ms(21))
        precondition(onBreak.today?.count == 2 && onBreak.workedToday(at: at(21.5), calendar: utc) == 5.5 * 3600)
        precondition(SessionList(sessions: []).todayLabel(at: at(12), beside: nil, calendar: utc) == nil)

        let now = at(24).addingTimeInterval(-180)
        let phone = SessionList(sessions: [running]).moments(from: now, calendar: utc)
        precondition(phone.map(\.date) == [now, running.deadline, at(48)])
        precondition(phone.map(\.today) == [nil, "4h 0m today", nil])
        precondition(phone[0].session == running && phone[1].session == nil && phone.allSatisfy { $0.totalSince == nil })

        // At midnight the day total disappears until the running session ends.
        let small = list.moments(from: now, calendar: utc)
        precondition(small.map(\.date) == [now, at(24), running.deadline, at(48)])
        precondition(small.map(\.today) == [nil, nil, "4h 0m today", nil])
        // 8 hours 57 minutes by now, and one minute more each minute until midnight.
        precondition(small.map(\.totalSince) == [now.addingTimeInterval(-(8 * 3600 + 57 * 60)), nil, nil, nil])
        for later in [60.0, 179] {
            let total = list.workedToday(at: now.addingTimeInterval(later), calendar: utc)
            precondition(total == now.addingTimeInterval(later).timeIntervalSince(small[0].totalSince!))
        }
        let onPause = SessionList(sessions: [paused], today: list.today).moments(from: now, calendar: utc)
        precondition(onPause.map(\.date) == [now, at(24), running.deadline])
        precondition(onPause[0].today == "5h 15m today" && onPause.allSatisfy { $0.totalSince == nil })

        let earlier = PhoneSession(id: "early", startMs: ms(14), endMs: nil, needsReview: false)
        let day = SessionList(sessions: [earlier], today: list.today)
        let end = day.moments(from: earlier.deadline.addingTimeInterval(-120), calendar: utc)
        precondition(end.map(\.today) == [nil, "13h 0m today", nil])
        precondition(end[0].totalSince == earlier.deadline.addingTimeInterval(-13 * 3600))
        // Under a minute of other time is not worth a second number.
        let close = SessionList(sessions: [earlier], today: [[ms(9), ms(9) + 59_000]])
        precondition(close.moments(from: at(15), calendar: utc)[0].totalSince == nil)

        // A phone whose clock is two minutes slow resumes after a break. The start is still ahead
        // of its clock, and that is not other time today.
        let morning = PhoneSession(id: "morning", startMs: ms(9), endMs: ms(11), needsReview: false)
        let back = PhoneSession(id: "back", startMs: ms(11.5), endMs: nil, needsReview: false,
                                shiftId: "morning", shiftStartMs: ms(9), workedMs: 7_200_000)
        let slow = SessionList(sessions: [back, morning]).moments(from: at(11.5).addingTimeInterval(-119), calendar: utc)
        precondition(slow[0].session == back && slow[0].totalSince == nil && slow[0].today == nil)
        // An earlier session that is not part of this one still counts.
        let again = PhoneSession(id: "again", startMs: ms(11.5), endMs: nil, needsReview: false)
        let other = SessionList(sessions: [again, morning]).moments(from: at(11.5).addingTimeInterval(-119), calendar: utc)
        precondition(other[0].totalSince == at(11.5).addingTimeInterval(-119 - 7200))
    }

    /// The widget was seen as a bare placeholder when its timeline had about 400 entries.
    static func timelinesStayShort() {
        var utc = Calendar(identifier: .gregorian)
        utc.timeZone = TimeZone(identifier: "UTC")!
        let midnight = 1_788_307_200.0
        func ms(_ hours: Double) -> Int64 { Int64((midnight + hours * 3600) * 1000) }
        let days: [[[Int64]]?] = [nil, [], [[ms(0), ms(1)], [ms(9), ms(13)]], (0..<48).map { [ms(Double($0) / 2), ms(Double($0) / 2 + 0.25)] }]
        for hour in stride(from: 0.0, through: 24, by: 0.25) {
            let now = Date(timeIntervalSince1970: midnight + hour * 3600)
            var lists = [SessionList(sessions: [])]
            // Clocked in up to nine hours ago, so also yesterday and past the deadline.
            for age in [0.0, 1.0 / 60, 1.25, 5, 7.99, 8, 9] {
                var session = PhoneSession(id: "s", startMs: ms(hour - age), endMs: nil, needsReview: false)
                lists.append(SessionList(sessions: [session]))
                session.pausedMs = ms(hour - age / 2)
                lists.append(SessionList(sessions: [session]))
                lists.append(SessionList(sessions: [session.onBreak(false, atMs: ms(hour - age / 4))]))
                lists.append(SessionList(sessions: [
                    PhoneSession(id: "s", startMs: ms(hour - age), endMs: ms(hour), needsReview: false)]))
            }
            for list in lists {
                // The timer is drawn as a range from one to the other, which must not run backwards.
                for open in list.resolved(at: now) where open.end == nil {
                    precondition(open.timerStart <= open.deadline)
                }
                for today in days {
                    let moments = SessionList(sessions: list.sessions, today: today).moments(from: now, calendar: utc)
                    precondition((1...6).contains(moments.count) && moments[0].date == now)
                    precondition(zip(moments, moments.dropFirst()).allSatisfy { $0.date < $1.date })
                    precondition(moments.allSatisfy { $0.totalSince == nil || ($0.today == nil && $0.totalSince! < $0.date) })
                }
            }
            precondition(SessionList.reload(after: now, idle: false) == now.addingTimeInterval(1800))
            precondition(SessionList.reload(after: now, idle: true) == now.addingTimeInterval(3600))
        }
    }

    /// The server never sends such a start, but a stored one must not stop the widget from drawing.
    static func damagedStartsAreHarmless() {
        let far = Int64.max - 1000
        for shift in [nil, far, 0] {
            var session = PhoneSession(id: "far", startMs: far, endMs: nil, needsReview: false)
            session.shiftStartMs = shift
            session.workedMs = 60_000
            let paused = session.onBreak(true, atMs: far)
            let resumed = paused.onBreak(false, atMs: far)
            // At shift 0 the eight hours are long over, so neither is drawn.
            precondition(shift == 0 ? paused == session && resumed == session
                         : paused.pausedMs == far && !resumed.paused && resumed.shiftId == "far" && resumed.workedMs == 60_000)
            for session in [session, paused, resumed] {
                let list = SessionList(sessions: [session], today: [[0, .max]])
                for date in [Date.now, session.deadline, .distantFuture] {
                    precondition(list.resolved(at: date).count == 1)
                    precondition((1...6).contains(list.moments(from: date).count))
                }
            }
        }
    }
}
