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
        let phone = SessionList(sessions: [running]).moments(from: now, everyMinute: true, calendar: utc)
        precondition(phone.map(\.date) == [now, running.deadline, at(48)])
        precondition(phone.map(\.today) == [nil, "4h 0m today", nil])
        precondition(phone[0].session == running && phone[0].today == nil && phone[1].session == nil)

        // At midnight the day total disappears until the running session ends.
        let small = list.moments(from: now, everyMinute: true, calendar: utc)
        precondition(small.map(\.date) == [now, now.addingTimeInterval(60), now.addingTimeInterval(120),
                                           at(24), running.deadline, at(48)])
        precondition(small.map(\.today) == ["8h 57m today", "8h 58m today", "8h 59m today", nil, "4h 0m today", nil])
        let accessory = list.moments(from: now, everyMinute: false, calendar: utc)
        precondition(accessory.map(\.date) == [now, at(24), running.deadline, at(48)])
        let onPause = SessionList(sessions: [paused], today: list.today).moments(from: now, everyMinute: true, calendar: utc)
        precondition(onPause.map(\.date) == [now, at(24), running.deadline])

        let earlier = PhoneSession(id: "early", startMs: ms(14), endMs: nil, needsReview: false)
        let day = SessionList(sessions: [earlier], today: list.today)
        let end = day.moments(from: earlier.deadline.addingTimeInterval(-120), everyMinute: true, calendar: utc)
        precondition(end.map(\.today) == ["12h 58m today", "12h 59m today", "13h 0m today", nil])
    }
}
