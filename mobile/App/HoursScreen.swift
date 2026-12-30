import SwiftUI

struct HoursScreen: View {
    let hasRunningSession: Bool

    private struct Query: Hashable {
        /// nil is the current month in the timesheet's time zone.
        var period: String?
        /// nil is every hour, "" is personal time, otherwise a team id.
        var work: String?
    }

    private struct Trigger: Equatable {
        let query: Query
        let active: Bool
    }

    /// An open form keeps its team even if the hours behind it refresh.
    private struct Editing: Identifiable {
        let draft: EntryDraft
        let work: String
        var id: UUID { draft.id }
    }

    @Environment(\.scenePhase) private var phase
    @State private var query = Query()
    @State private var loaded: Query?
    @State private var hours: Hours?
    /// Months loaded in this run of the app, drawn while a fresh copy loads. Memory only.
    @State private var cache: [Query: Hours] = [:]
    @State private var teams: [Hours.Team] = []
    @State private var current: String?
    @State private var message: String?
    @State private var path: [String] = []
    @State private var editing: Editing?
    @State private var notice: String?
    /// A change was saved, but these hours were loaded before it.
    @State private var outdated = false
    @State private var loads = 0
    /// Loads up to this one began before the hours on screen, or before a saved change.
    @State private var settled = 0
    @State private var visible = false

    private var isCombined: Bool { query.work == nil && !teams.isEmpty }
    private var shown: Hours? { loaded == query ? hours : cache[query] }
    /// The hours on screen are an earlier copy and the fresh one has not arrived.
    private var stale: Bool { loaded != query && cache[query] != nil }
    /// What the day screen and the entry form read. It differs from `hours` only while a kept copy is shown.
    private var front: Hours? { shown ?? hours }
    private var currentPeriod: String {
        if let current { return current }
        let now = Calendar(identifier: .gregorian).dateComponents([.year, .month], from: .now)
        return Hours.shift("\(now.year!)-\(now.month!)", by: 0)
    }
    private var period: String { query.period ?? shown?.period ?? currentPeriod }

    var body: some View {
        NavigationStack(path: $path) {
            ScrollView {
                VStack(alignment: .leading, spacing: 32) {
                    header
                    if let message {
                        FailureNote(text: message, retry: load)
                        if shown == nil, !teams.isEmpty { teamMenu }
                    }
                    if let hours = shown {
                        summary(hours)
                        corrections(hours)
                        if let projects = hours.projects, !projects.isEmpty {
                            projectSummary(projects)
                        }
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
            .navigationDestination(for: String.self) { date in
                if let hours = front {
                    DayScreen(date: date, hours: hours, isCombined: isCombined, message: message,
                              notice: notice, outdated: outdated || stale, retry: load, open: open)
                }
            }
        }
        .sheet(item: $editing) { editing in
            if let hours = front {
                EntryEditor(draft: editing.draft, hours: hours, work: editing.work, onSaved: saved,
                            onUncertain: {
                                cache.removeAll()
                                Task { await load() }
                            })
            }
        }
        .onChange(of: query.work) { notice = nil }
        .task(id: Trigger(query: query, active: phase == .active)) {
            if phase == .active { await load() }
        }
        .onAppear { visible = true }
        .onDisappear { visible = false }
        .onReceive(NotificationCenter.default.publisher(for: .clockedTimesheetChanged)) { _ in
            // Opening the tab or the app loads it anyway.
            if visible, phase == .active { Task { await load() } }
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
            notice = nil
            query.period = next >= currentPeriod ? nil : next
        } label: {
            Image(systemName: image)
                .font(.system(size: 18, weight: .semibold))
                .frame(width: 44, height: 44)
                .contentShape(Rectangle())
        }
        .accessibilityLabel(title)
    }

    @ViewBuilder private func corrections(_ hours: Hours) -> some View {
        let hint = hours.correctionHint(isCombined: isCombined)
        if hours.canAdd || hint != nil || notice != nil {
            VStack(alignment: .leading, spacing: 10) {
                if let notice { Text(notice) }
                if hours.canAdd {
                    Button("Add time", systemImage: "plus") {
                        open(EntryDraft(date: hours.isCurrent ? hours.today : hours.period + "-01"))
                    }
                    .fontWeight(.medium)
                    .frame(minHeight: 44)
                    .disabled(outdated || stale)
                }
                if let hint { Text(hint).foregroundStyle(.secondary) }
            }
            .font(.subheadline)
        }
    }

    private func open(_ entry: EntryDraft) {
        guard let work = front?.editWork else { return }
        notice = nil
        editing = Editing(draft: entry, work: work)
    }

    private func saved(month: String, text: String) {
        cache.removeAll()
        notice = text
        outdated = true
        settled = loads
        if month == period {
            Task { await load() }
        } else {
            // Changing the month loads it.
            path = []
            message = nil
            query.period = month >= currentPeriod ? nil : month
        }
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

    private func projectSummary(_ projects: [Hours.Project]) -> some View {
        // The Worker allocates recorded minutes across projects, excluding payroll adjustments.
        let worked = projects.reduce(0) { $0 + $1.minutes }
        return VStack(alignment: .leading, spacing: 14) {
            HStack {
                Text("By project").font(.headline).accessibilityAddTraits(.isHeader)
                Spacer()
                Text(Hours.duration(worked)).monospacedDigit().foregroundStyle(Color.clockAmber)
            }
            ForEach(projects) { project in
                VStack(spacing: 6) {
                    HStack {
                        Text(project.name)
                        Spacer()
                        Text(Hours.duration(project.minutes)).monospacedDigit().foregroundStyle(.secondary)
                    }
                    ProgressView(value: Double(project.minutes), total: Double(max(1, worked)))
                        .tint(Color.project(project.color))
                        .accessibilityHidden(true)
                }
                .accessibilityElement(children: .combine)
            }
        }
        .font(.subheadline)
        .padding()
        .background(.white.opacity(0.055), in: RoundedRectangle(cornerRadius: 20))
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
                            if row.day != nil || hours.canAdd {
                                NavigationLink(value: row.date) {
                                    DayRow(row: row, isToday: row.date == hours.today,
                                           spans: row.day.map { hours.spans(on: $0) } ?? [], scale: scale)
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
        loads += 1
        let version = loads
        do {
            let result = try await ClockService.shared.hours(period: request.period, work: request.work)
            guard !Task.isCancelled, request == query, version > settled else { return }
            settled = version
            hours = result
            if cache.count >= 12 { cache.removeAll() }
            cache[request] = result
            teams = result.teams
            current = String(result.today.prefix(7))
            loaded = request
            outdated = false
            message = nil
        } catch {
            guard !Task.isCancelled, request == query, version == loads else { return }
            message = outdated ? "Saved, but the refresh failed. These hours may be out of date."
                : error.localizedDescription
        }
    }
}

private extension Hours {
    /// Why some or all corrections are unavailable. `isCombined` shows every team's hours, which are read-only.
    func correctionHint(isCombined: Bool) -> String? {
        if isCombined { return "Choose a team or Personal to correct your hours." }
        if canEdit { return nil }
        return canAdd ? "You can add missing time. Ask your team manager to change existing sessions."
            : "Your team manager handles corrections to your timesheet."
    }
}

private struct FailureNote: View {
    let text: String
    let retry: () async -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Label(text, systemImage: "exclamationmark.circle").foregroundStyle(Color.clockAmber)
            Button("Try again") { Task { await retry() } }
        }
        .font(.callout)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding()
        .background(Color.clockAmber.opacity(0.09), in: RoundedRectangle(cornerRadius: 16))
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
    let date: String
    let hours: Hours
    let isCombined: Bool
    let message: String?
    let notice: String?
    let outdated: Bool
    let retry: () async -> Void
    let open: (EntryDraft) -> Void

    private var day: Hours.Day? { hours.recordedDays.first { $0.date == date } }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 32) {
                if let message { FailureNote(text: message, retry: retry) }
                if let day { recorded(day) } else { empty }
                corrections
            }
            .padding(22)
            .frame(maxWidth: 480)
            .frame(maxWidth: .infinity)
        }
        .background(Color.clockInk.ignoresSafeArea())
        .navigationTitle(dateText(date, .dateTime.weekday(.wide).month().day()))
        .navigationBarTitleDisplayMode(.inline)
    }

    private var corrections: some View {
        VStack(alignment: .leading, spacing: 10) {
            if let notice { Text(notice) }
            if hours.canAdd {
                Button("Add time on this day", systemImage: "plus") { open(EntryDraft(date: date)) }
                    .fontWeight(.medium)
                    .frame(minHeight: 44)
                    .disabled(outdated)
            }
            if let hint = hours.correctionHint(isCombined: isCombined) {
                // The team filter is on the previous screen.
                Text(isCombined ? "To correct this day, go back and choose a team or Personal." : hint)
                    .foregroundStyle(.secondary)
            }
        }
        .font(.subheadline)
    }

    private var empty: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("No time recorded on this day.")
            if hours.tzav8?.contains(date) == true {
                Text("Tzav 8")
            } else if date != hours.today, hours.vacation.contains(date) {
                Text("The timesheet lists it as Vacation.")
            }
        }
        .foregroundStyle(.secondary)
    }

    @ViewBuilder private func recorded(_ day: Hours.Day) -> some View {
        let scale = hours.scale(for: [day])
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
                Text("Check this \(Hours.duration(long)) session. Recording may have been left on.")
                    .foregroundStyle(Color.clockAmber)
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

        VStack(alignment: .leading, spacing: 18) {
            ForEach(Array(hours.entries(on: day).enumerated()), id: \.offset) { _, entry in
                switch entry {
                case .session(let session): sessionLine(session)
                case .pause(let pause): breakLine(pause, on: day)
                }
            }
        }
    }

    @ViewBuilder private func sessionLine(_ session: Hours.Session) -> some View {
        if hours.canEdit, let draft = EntryDraft(editing: session) {
            Button { open(draft) } label: {
                line(clockRange(session.start, session.end), detail(session), session.minutes, worked: true, editable: true)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(outdated)
            .accessibilityHint("Edit or remove this session")
        } else {
            line(clockRange(session.start, session.end), detail(session), session.minutes, worked: true)
        }
    }

    private func breakLine(_ pause: Hours.Break, on day: Hours.Day) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            line(pause.lunch == true ? "Lunch" : "Break", nil, pause.minutes, worked: false)
            if hours.canAdd {
                Button("I was working") { open(EntryDraft(filling: pause, on: day)) }
                    .font(.subheadline)
                    .frame(minHeight: 44)
                    .padding(.leading, 18)
                    .disabled(outdated)
                    .accessibilityLabel("I was working, \(clockRange(pause.start, pause.end))")
            }
        }
    }

    private func detail(_ session: Hours.Session) -> String? {
        let notes = [source(session),
                     session.startedPreviousDay ? "Started the previous day" : nil,
                     session.continuesAfterMidnight ? "Continues after midnight" : nil].compactMap { $0 }
        return notes.isEmpty ? nil : notes.joined(separator: ". ")
    }

    /// Ordinary computer time needs no label.
    private func source(_ session: Hours.Session) -> String? {
        switch session.entry {
        case "added": "Added by hand"
        case "edited": "Edited"
        default: session.start_reason == "phone" ? "iPhone" : session.source == "manual" ? "Started by hand" : nil
        }
    }

    private func line(_ title: String, _ detail: String?, _ minutes: Int, worked: Bool,
                      editable: Bool = false) -> some View {
        HStack(spacing: 14) {
            Capsule().fill(worked ? Color.clockAmber : .white.opacity(0.15)).frame(width: 4)
            VStack(alignment: .leading, spacing: 3) {
                Text(title)
                if let detail { Text(detail).font(.footnote).foregroundStyle(.secondary) }
            }
            .padding(.vertical, worked ? 8 : 0)
            Spacer()
            Text(Hours.duration(minutes)).monospacedDigit()
            if editable {
                Image(systemName: "pencil").foregroundStyle(Color.clockAmber).accessibilityHidden(true)
            }
        }
        .font(worked ? .body : .subheadline)
        .foregroundStyle(worked ? .primary : .secondary)
        .fixedSize(horizontal: false, vertical: true)
        .accessibilityElement(children: .combine)
    }
}

func dateText(_ value: String, _ style: Date.FormatStyle) -> String {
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
func clockRange(_ start: String, _ end: String) -> String {
    var style = Date.FormatStyle(date: .omitted, time: .shortened)
    style.timeZone = .gmt
    let text = [start, end].map { Date(timeIntervalSince1970: Double(Hours.minutes(of: $0) * 60)).formatted(style) }
    return text[0] + " – " + text[1]
}
