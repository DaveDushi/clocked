import Foundation

enum HoursTests {
    static func run() throws {
        let response = """
        {"period":"2026-09","tz":"UTC","today":"2026-09-04","totalMinutes":300,"weekMinutes":360,"sent":null,
         "tzav8":["2026-09-02"],"vacation":["2026-09-03","2026-09-04"],"documents":[],
         "recordedDays":[{"date":"2026-09-01","minutes":300,"start":"09:00","end":"15:00","breakMinutes":60,
           "breaks":[{"start":"12:00","end":"13:00","minutes":60,"cause":"lock"}]}],
         "sessions":[
           {"id":"s2","date":"2026-09-01","start":"13:00","end":"15:00","minutes":120,"startMin":780,"startMs":2,
            "start_reason":"phone","entry":null},
           {"id":"s1","date":"2026-09-01","start":"09:00","end":"12:00","minutes":180,"startMin":540,"startMs":1,
            "start_reason":null,"entry":"added"}],
         "teams":[]}
        """
        let hours = try JSONDecoder().decode(Hours.self, from: Data(response.utf8))
        precondition(hours.isCurrent && hours.weekMinutes == 360 && hours.overtimeMinutes == nil)
        // Today is not a missed day yet.
        precondition(hours.rows.map(\.date) == ["2026-09-03", "2026-09-02", "2026-09-01"])
        precondition(hours.rows[1].duty && hours.rows[1].day == nil && !hours.rows[0].duty)
        let kinds = hours.entries(on: hours.recordedDays[0]).map { entry in
            switch entry {
            case .session(let session): session.id
            case .pause: "break"
            }
        }
        precondition(kinds == ["s1", "break", "s2"])
        let day = hours.recordedDays[0]
        precondition(hours.spans(on: day) == [540..<720, 780..<900])
        precondition(hours.scale(for: [day]) == 540..<900 && hours.scale(for: []) == 540..<1020)
        // A session that covers a break is split around it, including after midnight.
        let night = """
        {"period":"2026-09","today":"2026-10-04","totalMinutes":420,"vacation":[],
         "recordedDays":[{"date":"2026-09-07","minutes":420,"start":"20:00","end":"04:00","breakMinutes":60,
           "breaks":[{"start":"00:30","end":"01:30","minutes":60,"cause":"lock"}]}],
         "sessions":[{"id":"n","date":"2026-09-07","start":"20:00","end":"04:00","minutes":420,"startMin":1200,"startMs":1}],
         "teams":[]}
        """
        let late = try JSONDecoder().decode(Hours.self, from: Data(night.utf8))
        precondition(late.spans(on: late.recordedDays[0]) == [1200..<1470, 1530..<1680])
        precondition(late.scale(for: late.recordedDays) == 1200..<1680)
        // Weeks start on Monday, like the dashboard's.
        precondition(Hours.weekStart("2026-09-06") == "2026-08-31" && Hours.weekStart("2026-09-07") == "2026-09-07")
        precondition(hours.weeks.map(\.start) == ["2026-08-31"] && hours.weeks[0].minutes == 300)
        precondition(Hours.day("2026-12-28", adding: 6) == "2027-01-03")
        precondition(Hours.shift("2026-01", by: -1) == "2025-12" && Hours.shift("2026-12", by: 1) == "2027-01")
        precondition(Hours.shift("2026-11", by: -1) == "2026-10")
        precondition(Hours.duration(45) == "45m" && Hours.duration(450) == "7h 30m")
        precondition(Hours.date("1970-01-02")?.timeIntervalSince1970 == 86_400)
        print("Hours tests passed")
    }
}
