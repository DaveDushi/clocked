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
        print("Phone session tests passed")
        try ProjectTests.run()
        try HoursTests.run()
        try await LiveTests.run()
        try await SyncTests.run()
    }
}
