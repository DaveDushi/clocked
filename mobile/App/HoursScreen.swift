import SwiftUI

struct HoursScreen: View {
    let hasRunningSession: Bool

    private struct Query: Equatable {
        /// nil is the current month in the timesheet's time zone.
        var period: String?
        /// nil is every hour, "" is personal time, otherwise a team id.
        var work: String?
    }

    private struct Trigger: Equatable {
        let query: Query
        let active: Bool
    }

    @Environment(\.scenePhase) private var phase
    @State private var query = Query()
    @State private var loaded: Query?
    @State private var hours: Hours?
    @State private var teams: [Hours.Team] = []
    @State private var current: String?
    @State private var message: String?

    private var shown: Hours? { loaded == query ? hours : nil }
    private var currentPeriod: String {
        if let current { return current }
        let now = Calendar(identifier: .gregorian).dateComponents([.year, .month], from: .now)
        return Hours.shift("\(now.year!)-\(now.month!)", by: 0)
    }
    private var period: String { query.period ?? shown?.period ?? currentPeriod }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 32) {
                    header
                    if let message { failure(message) }
                    if let hours = shown {
                        summary(hours)
                        month(hours)
                    } else if message == nil {
                        ProgressView().accessibilityLabel("Loading hours")
                            .frame(maxWidth: .infinity).padding(.top, 80)
                    }
                }
                .padding(22)
                .frame(maxWidth: 480)
                .frame(maxWidth: .infinity)
            }
            .background(Color.clockInk.ignoresSafeArea())
            .navigationTitle("Timesheet")
            .toolbar(.hidden, for: .navigationBar)
            .refreshable { await load() }
            .navigationDestination(for: Hours.Day.self) { day in
                if let hours { DayScreen(day: day, hours: hours) }
            }
        }
        .task(id: Trigger(query: query, active: phase == .active)) {
            if phase == .active { await load() }
        }
    }

    private var header: some View {
        HStack(spacing: 4) {
            VStack(alignment: .leading, spacing: 2) {
                Text(dateText(period + "-01", .dateTime.month(.wide)))
                    .font(.largeTitle.bold())
                    .lineLimit(1)
                    .minimumScaleFactor(0.5)
                Text(dateText(period + "-01", .dateTime.year())).foregroundStyle(.secondary)
            }
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(.isHeader)
            Spacer()
            step("Previous month", "chevron.left", -1)
            step("Next month", "chevron.right", 1).disabled(period >= currentPeriod)
        }
    }

    private func step(_ title: String, _ image: String, _ months: Int) -> some View {
        Button {
            let next = Hours.shift(period, by: months)
            message = nil
            query.period = next >= currentPeriod ? nil : next
        } label: {
            Image(systemName: image)
                .font(.system(size: 18, weight: .semibold))
                .frame(width: 44, height: 44)
                .contentShape(Rectangle())
        }
        .accessibilityLabel(title)
    }

    private func failure(_ text: String) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Label(text, systemImage: "exclamationmark.circle").foregroundStyle(Color.clockAmber)
            Button("Try again") { Task { await load() } }
        }
        .font(.callout)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding()
        .background(Color.clockAmber.opacity(0.09), in: RoundedRectangle(cornerRadius: 16))
    }

    private func summary(_ hours: Hours) -> some View {
        let days = hours.recordedDays.count
        return VStack(alignment: .leading, spacing: 6) {
            BigDuration(minutes: hours.totalMinutes)
            if days > 0 {
                Text("\(days) \(days == 1 ? "day" : "days"), \(Hours.duration(hours.totalMinutes / days)) on average")
                    .foregroundStyle(.secondary)
            }
            if let overtime = hours.overtimeMinutes, overtime > 0 {
                Text("Includes \(Hours.duration(overtime)) overtime").foregroundStyle(.secondary)
            }
            if hours.isCurrent, hasRunningSession {
                Text("Your running session is added when you clock out.").foregroundStyle(.secondary)
            }
            if !teams.isEmpty { teamMenu.padding(.top, 10) }
        }
        .font(.subheadline)
    }

    private var teamMenu: some View {
        Menu {
            Picker("Hours", selection: $query.work) {
                Text("All my hours").tag(String?.none)
                ForEach(teams) { Text($0.name).tag(String?.some($0.id)) }
                Text("Personal").tag(String?.some(""))
            }
        } label: {
            HStack(spacing: 6) {
                Text(query.work.map { work in teams.first { $0.id == work }?.name ?? "Personal" } ?? "All my hours")
                    .lineLimit(1)
                Image(systemName: "chevron.down").font(.caption.bold())
            }
            .font(.subheadline.weight(.medium))
            .foregroundStyle(.white)
            .padding(.horizontal, 14)
            .frame(minHeight: 44)
            .background(.white.opacity(0.08), in: Capsule())
        }
        .accessibilityLabel("Filter by team")
    }

    @ViewBuilder private func month(_ hours: Hours) -> some View {
        let weeks = hours.weeks
        if weeks.isEmpty {
            Text("No time recorded in this month.").foregroundStyle(.secondary)
        } else {
            let scale = hours.scale(for: hours.recordedDays)
            LazyVStack(alignment: .leading, spacing: 28) {
                ForEach(weeks) { week in
                    let isThisWeek = week.start == Hours.weekStart(hours.today)
                    VStack(spacing: 4) {
                        HStack(alignment: .firstTextBaseline) {
                            Text(isThisWeek ? "This week" : weekTitle(week.start, in: hours.period)).font(.headline)
                            Spacer()
                            // The current week can begin in the previous month.
                            Text(Hours.duration(isThisWeek ? hours.weekMinutes ?? week.minutes : week.minutes))
                                .font(.subheadline).monospacedDigit().foregroundStyle(.secondary)
                        }
                        .accessibilityElement(children: .combine)
                        .accessibilityAddTraits(.isHeader)
                        .padding(.bottom, 4)
                        ForEach(week.rows) { row in
                            if let day = row.day {
                                NavigationLink(value: day) {
                                    DayRow(row: row, isToday: row.date == hours.today,
                                           spans: hours.spans(on: day), scale: scale)
                                }
                                .buttonStyle(.plain)
                            } else {
                                DayRow(row: row, isToday: false, spans: [], scale: scale)
                            }
                        }
                    }
                }
            }
        }
    }

    /// The week's dates within the month, because its total only counts those.
    private func weekTitle(_ start: String, in period: String) -> String {
        let first = max(start, period + "-01")
        let last = min(Hours.day(start, adding: 6), Hours.day(Hours.shift(period, by: 1) + "-01", adding: -1))
        guard let from = Hours.date(first), let to = Hours.date(last), from < to else {
            return dateText(first, .dateTime.month().day())
        }
        return (from..<to).formatted(Date.IntervalFormatStyle(timeZone: .gmt).month().day())
    }

    private func load() async {
        let request = query
        do {
            let result = try await ClockService.shared.hours(period: request.period, work: request.work)
            guard !Task.isCancelled, request == query else { return }
            hours = result
            teams = result.teams
            current = String(result.today.prefix(7))
            loaded = request
            message = nil
        } catch {
            guard !Task.isCancelled, request == query else { return }
            message = error.localizedDescription
        }
    }
}

/// One day of the month: the date, a bar showing when it was worked, and its total.
private struct DayRow: View {
    @Environment(\.dynamicTypeSize) private var typeSize
    @ScaledMetric(relativeTo: .body) private var dateWidth = 66
    @ScaledMetric(relativeTo: .body) private var totalWidth = 68
    let row: Hours.Row
    let isToday: Bool
    let spans: [Range<Int>]
    let scale: Range<Int>

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if typeSize.isAccessibilitySize {
                HStack {
                    date
                    Spacer()
                    total
                }
                if row.day != nil { WorkBar(spans: spans, scale: scale).frame(height: 8) }
            } else {
                HStack(spacing: 10) {
                    date.frame(width: dateWidth, alignment: .leading)
                    if row.day != nil {
                        WorkBar(spans: spans, scale: scale).frame(height: 8)
                    } else {
                        Spacer()
                    }
                    total.frame(minWidth: totalWidth, alignment: .trailing)
                }
            }
            if let long = row.day?.longSessionMinutes {
                Text("Check this \(Hours.duration(long)) session").font(.footnote).foregroundStyle(Color.clockAmber)
            }
            if row.day != nil, row.duty {
                Text("Tzav 8").font(.footnote).foregroundStyle(.secondary)
            }
        }
        .padding(.vertical, typeSize.isAccessibilitySize ? 8 : 0)
        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }

    private var date: some View {
        HStack(spacing: 6) {
            Text(dateText(row.date, .dateTime.day(.twoDigits)))
                .fontWeight(.semibold).monospacedDigit()
                .foregroundStyle(isToday ? Color.clockAmber : row.day == nil ? .secondary : .primary)
            Text(dateText(row.date, .dateTime.weekday())).font(.subheadline).foregroundStyle(.secondary)
        }
        .lineLimit(1)
    }

    @ViewBuilder private var total: some View {
        if let day = row.day {
            Text(Hours.duration(day.minutes)).monospacedDigit().lineLimit(1)
        } else {
            Text(row.duty ? "Tzav 8" : "Vacation").font(.subheadline).foregroundStyle(.secondary)
        }
    }
}

/// Worked time drawn on a shared clock scale. Gaps are breaks.
private struct WorkBar: View {
    let spans: [Range<Int>]
    let scale: Range<Int>

    var body: some View {
        Canvas { context, size in
            let radius = min(size.height / 2, 5)
            context.fill(Path(roundedRect: CGRect(origin: .zero, size: size), cornerRadius: radius),
                         with: .color(.white.opacity(0.07)))
            let point = size.width / Double(scale.count)
            for span in spans {
                let rect = CGRect(x: Double(span.lowerBound - scale.lowerBound) * point, y: 0,
                                  width: max(2, Double(span.count) * point), height: size.height)
                context.fill(Path(roundedRect: rect, cornerRadius: min(radius, rect.width / 2)),
                             with: .color(.clockAmber))
            }
        }
        .accessibilityHidden(true)
    }
}

private struct BigDuration: View {
    @ScaledMetric(relativeTo: .largeTitle) private var size = 60
    let minutes: Int

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 3) {
            if minutes >= 60 {
                Text("\(minutes / 60)").foregroundStyle(.white)
                unit("h").padding(.trailing, 7)
            }
            Text("\(minutes % 60)").foregroundStyle(.white)
            unit("m")
        }
        .font(.system(size: min(size, 84), weight: .semibold, design: .rounded))
        .lineLimit(1)
        .minimumScaleFactor(0.5)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Hours.duration(minutes))
    }

    private func unit(_ text: String) -> some View {
        Text(text).font(.system(size: min(size, 84) * 0.45, weight: .semibold, design: .rounded))
            .foregroundStyle(Color.secondary)
    }
}

private struct DayScreen: View {
    let day: Hours.Day
    let hours: Hours

    private var scale: Range<Int> { hours.scale(for: [day]) }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 32) {
                VStack(alignment: .leading, spacing: 6) {
                    BigDuration(minutes: day.minutes)
                    Text(clockRange(day.start, day.end))
                    if day.breakMinutes > 0 { Text("\(Hours.duration(day.breakMinutes)) of breaks") }
                    if let lunch = day.paidLunchMinutes, lunch > 0 {
                        Text("Includes \(Hours.duration(lunch)) paid lunch")
                    }
                    if let overtime = day.overtimeMinutes, overtime > 0 {
                        Text("Includes \(Hours.duration(overtime)) overtime")
                    }
                    if let long = day.longSessionMinutes {
                        Text("Check this \(Hours.duration(long)) session").foregroundStyle(Color.clockAmber)
                    }
                }
                .font(.subheadline)
                .foregroundStyle(.secondary)

                VStack(spacing: 8) {
                    WorkBar(spans: hours.spans(on: day), scale: scale).frame(height: 36)
                    HStack {
                        Text(hourText(scale.lowerBound))
                        Spacer()
                        Text(hourText(scale.upperBound))
                    }
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .accessibilityHidden(true)
                }

                VStack(spacing: 18) {
                    ForEach(Array(hours.entries(on: day).enumerated()), id: \.offset) { _, entry in
                        switch entry {
                        case .session(let session):
                            line(clockRange(session.start, session.end), source(session), session.minutes, worked: true)
                        case .pause(let pause):
                            line(pause.lunch == true ? "Lunch" : "Break", nil, pause.minutes, worked: false)
                        }
                    }
                }

                Link("Correct this day on the web", destination: ClockService.serverURL)
                    .font(.subheadline)
                    .frame(minHeight: 44)
            }
            .padding(22)
            .frame(maxWidth: 480)
            .frame(maxWidth: .infinity)
        }
        .background(Color.clockInk.ignoresSafeArea())
        .navigationTitle(dateText(day.date, .dateTime.weekday(.wide).month().day()))
        .navigationBarTitleDisplayMode(.inline)
    }

    /// Ordinary computer time needs no label.
    private func source(_ session: Hours.Session) -> String? {
        switch session.entry {
        case "added": "Added by hand"
        case "edited": "Edited"
        default: session.start_reason == "phone" ? "iPhone" : nil
        }
    }

    private func line(_ title: String, _ detail: String?, _ minutes: Int, worked: Bool) -> some View {
        HStack(spacing: 14) {
            Capsule().fill(worked ? Color.clockAmber : .white.opacity(0.15)).frame(width: 4)
            VStack(alignment: .leading, spacing: 3) {
                Text(title)
                if let detail { Text(detail).font(.footnote).foregroundStyle(.secondary) }
            }
            .padding(.vertical, worked ? 8 : 0)
            Spacer()
            Text(Hours.duration(minutes)).monospacedDigit()
        }
        .font(worked ? .body : .subheadline)
        .foregroundStyle(worked ? .primary : .secondary)
        .fixedSize(horizontal: false, vertical: true)
        .accessibilityElement(children: .combine)
    }
}

private func dateText(_ value: String, _ style: Date.FormatStyle) -> String {
    guard let date = Hours.date(value) else { return value }
    var style = style
    style.timeZone = .gmt
    return date.formatted(style)
}

private func hourText(_ minutes: Int) -> String {
    var style = Date.FormatStyle.dateTime.hour()
    style.timeZone = .gmt
    return Date(timeIntervalSince1970: Double(minutes * 60)).formatted(style)
}

/// Server clock times are already local to where the work happened.
private func clockRange(_ start: String, _ end: String) -> String {
    var style = Date.FormatStyle(date: .omitted, time: .shortened)
    style.timeZone = .gmt
    let text = [start, end].map { Date(timeIntervalSince1970: Double(Hours.minutes(of: $0) * 60)).formatted(style) }
    return text[0] + " – " + text[1]
}
