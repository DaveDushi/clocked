import AppIntents
import SwiftUI
import WidgetKit

@main
struct ClockedWidgets: WidgetBundle {
    var body: some Widget {
        ClockedWidget()
        ClockedControl()
        BreakControl()
        ClockedLiveActivity()
    }
}

struct ElapsedTime: View {
    let start: Date
    let deadline: Date

    var body: some View {
        // A range that ends before it starts would crash the widget.
        Text(timerInterval: start...max(start, deadline), countsDown: false)
            .monospacedDigit()
            .lineLimit(1)
            .minimumScaleFactor(0.65)
    }
}

/// "3h 11m today", kept current by the system. It redraws an archived copy of the widget and cannot
/// load a format style defined here, so this uses only Apple's own.
private struct DayTotal: View {
    let since: Date
    let date: Date
    let trailing: Bool

    private static let style = Date.ComponentsFormatStyle(style: .narrow, fields: [.hour, .minute])

    private var ticking: Text {
        let worked: TimeDataSource<Range<Date>> = .dateRange(startingAt: since)
        return Text("\(worked, format: Self.style) today")
    }

    /// The most the total can read in the next hour, by when the widget has asked for a new timeline.
    private var widest: String {
        let hours = max(0, (date.timeIntervalSince(since) / 3600).rounded(.down)) + 1
        return Self.style.format(since..<since.addingTimeInterval(hours * 3600 + 59 * 60)) + " today"
    }

    var body: some View {
        // In a widget the ticking text fills whatever width it is given, so a hidden copy sizes it.
        Text(widest)
            .fixedSize()
            .hidden()
            .overlay(alignment: trailing ? .trailing : .leading) {
                ticking.multilineTextAlignment(trailing ? .trailing : .leading)
            }
    }
}

private struct WorkTime: View {
    let session: PhoneSession

    var body: some View {
        if session.paused {
            Text(Duration.seconds(session.elapsed(at: .now)), format: .time(pattern: .hourMinuteSecond))
                .monospacedDigit()
        } else {
            ElapsedTime(start: session.timerStart, deadline: session.deadline)
        }
    }
}

struct ClockedControl: ControlWidget {
    struct Provider: ControlValueProvider {
        var previewValue: Bool { false }

        func currentValue() async throws -> Bool {
            SessionStore.active(at: .now) != nil
        }
    }

    var body: some ControlWidgetConfiguration {
        StaticControlConfiguration(kind: "ClockedControl", provider: Provider()) { running in
            ControlWidgetButton(action: ToggleClockIntent()) {
                Label(running ? "Clock Out" : "Clock In", systemImage: running ? "stop.fill" : "clock")
            }
            .tint(Color.clockAmber)
        }
        .displayName("Clocked")
        .description("Start or stop your iPhone session.")
    }
}

struct BreakControl: ControlWidget {
    struct Provider: ControlValueProvider {
        var previewValue: PhoneSession? {
            PhoneSession(id: "preview", startMs: 0, endMs: nil, needsReview: false)
        }

        func currentValue() async throws -> PhoneSession? {
            SessionStore.active(at: .now)
        }
    }

    var body: some ControlWidgetConfiguration {
        StaticControlConfiguration(kind: "BreakControl", provider: Provider()) { session in
            ControlWidgetButton(action: BreakIntent(session)) {
                Label(session == nil ? "Clock In" : session?.paused == true ? "Resume" : "Pause",
                      systemImage: session == nil ? "clock" : session?.paused == true ? "play.fill" : "pause.fill")
            }
            .tint(Color.clockAmber)
        }
        .displayName("Pause or Resume")
        .description("Clock in, take a break or resume working.")
    }
}

private struct ClockEntry: TimelineEntry {
    let date: Date
    let connected: Bool
    let session: PhoneSession?
    let hasError: Bool
    var project: ClockProject?
    /// The day's time on every device, when it is more than this session's.
    var today: String?
    /// Where that time counts up from while the session runs. `today` is then nil.
    var totalSince: Date?
}

private struct ClockProvider: TimelineProvider {
    func placeholder(in context: Context) -> ClockEntry {
        ClockEntry(date: .now, connected: true, session: nil, hasError: false)
    }

    /// Never empty. A store that cannot be read gives one entry that asks to open Clocked.
    private func entries(from now: Date) -> [ClockEntry] {
        let connected = SessionStore.isConnected
        let list = SessionStore.list
        // Signed in without a readable list says nothing about whether a session is running.
        let hasError = SessionStore.lastError != nil || (connected && list == nil)
        let project = SessionStore.projects?.current?.selected
        let moments = list?.moments(from: now) ?? [SessionList.Moment(date: now, session: nil)]
        return moments.map { moment in
            ClockEntry(date: moment.date, connected: connected, session: moment.session, hasError: hasError,
                       project: project, today: moment.today, totalSince: moment.totalSince)
        }
    }

    func getSnapshot(in context: Context, completion: @escaping (ClockEntry) -> Void) {
        let shown = context.isPreview ? nil : entries(from: .now).first
        completion(shown ?? placeholder(in: context))
    }

    func getTimeline(in context: Context, completion: @escaping (Timeline<ClockEntry>) -> Void) {
        let now = Date.now
        let timeline = entries(from: now)
        let idle = timeline.allSatisfy { $0.connected && !$0.hasError && $0.session == nil }
        completion(Timeline(entries: timeline, policy: .after(SessionList.reload(after: now, idle: idle))))
    }
}

private struct ClockedWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: "ClockedWidget", provider: ClockProvider()) { entry in
            ClockFace(entry: entry)
                .containerBackground(for: .widget) { Color.clockInk }
        }
        .configurationDisplayName("Clocked")
        .description("Clock in or out, take a break and see your running time.")
        .supportedFamilies([.systemSmall, .accessoryRectangular, .accessoryCircular])
    }
}

private struct ClockFace: View {
    @Environment(\.widgetFamily) private var family
    let entry: ClockEntry

    private var title: String { entry.session == nil ? "Clock In" : "Clock Out" }
    private var symbol: String { entry.session == nil ? "play.fill" : "stop.fill" }

    var body: some View {
        if !entry.connected {
            if family == .accessoryCircular {
                Image(systemName: "link").accessibilityLabel("Connect Clocked")
            } else {
                Label("Open Clocked to connect", systemImage: "link").font(.headline)
                    .foregroundStyle(family == .systemSmall ? Color.white : Color.primary)
            }
        } else if let session = entry.session {
            if family == .accessoryRectangular {
                HStack(spacing: 4) {
                    Button(intent: BreakIntent(session)) {
                        VStack(alignment: .leading, spacing: 2) {
                            Label(session.paused ? "Resume" : "Pause", systemImage: session.paused ? "play.fill" : "pause.fill")
                            if entry.hasError {
                                Text("Check Clocked").font(.caption)
                            } else {
                                WorkTime(session: session)
                            }
                        }
                        .font(.subheadline.bold())
                        .lineLimit(1)
                        .minimumScaleFactor(0.75)
                        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                        .contentShape(Rectangle())
                    }
                    Button(intent: ClockOutIntent(sessionID: session.id)) {
                        Label("Clock Out", systemImage: "stop.fill").labelStyle(.iconOnly)
                            .frame(width: 44, height: 44)
                            .background(.primary.opacity(0.15), in: Circle())
                    }
                }
                .buttonStyle(.plain)
            } else if family == .systemSmall {
                VStack(alignment: .leading, spacing: 4) {
                    summary
                    HStack(spacing: 8) {
                        Button(intent: BreakIntent(session)) {
                            Label(session.paused ? "Resume" : "Pause",
                                  systemImage: session.paused ? "play.fill" : "pause.fill")
                                .labelStyle(.iconOnly)
                                .font(.headline)
                                .frame(maxWidth: .infinity, minHeight: 40)
                                .foregroundStyle(Color.clockInk)
                                .background(Color.clockAmber, in: Capsule())
                        }
                        Button(intent: ClockOutIntent(sessionID: session.id)) {
                            Label("Clock Out", systemImage: "stop.fill").labelStyle(.iconOnly)
                                .font(.subheadline.bold())
                                .frame(width: 40, height: 40)
                                .background(.white.opacity(0.16), in: Circle())
                        }
                    }
                    .buttonStyle(.plain)
                }
                .lineLimit(1)
                .minimumScaleFactor(0.75)
                .foregroundStyle(.white)
            } else {
                Button(intent: ClockOutIntent(sessionID: session.id)) { face }.buttonStyle(.plain)
            }
        } else {
            Button(intent: ClockInIntent()) { face }.buttonStyle(.plain)
        }
    }

    @ViewBuilder private var summary: some View {
        Label(entry.hasError ? "Check Clocked" : entry.session?.paused == true ? "On break" : "Clocked",
              systemImage: entry.hasError ? "exclamationmark.triangle" : "clock")
            .font(.subheadline.bold()).foregroundStyle(Color.clockAmber)
        Spacer(minLength: 0)
        if let session = entry.session {
            if entry.project != nil || entry.today != nil || entry.totalSince != nil {
                HStack(spacing: 5) {
                    if let project = entry.project {
                        Circle().fill(Color.project(project.color)).frame(width: 7, height: 7)
                        Text(project.name)
                    }
                    if entry.today != nil || entry.totalSince != nil {
                        if entry.project != nil { Spacer(minLength: 0) }
                        if let since = entry.totalSince {
                            DayTotal(since: since, date: entry.date, trailing: entry.project != nil).layoutPriority(1)
                        } else if let today = entry.today {
                            Text(today).fixedSize().layoutPriority(1)
                        }
                    }
                }
                .font(.caption)
            }
            WorkTime(session: session)
                .font(.system(size: 30, weight: .medium, design: .rounded))
        } else {
            Text("Off the clock").font(.headline)
            if let today = entry.today { Text(today).font(.caption) }
        }
        Spacer(minLength: 0)
    }

    @ViewBuilder private var face: some View {
        switch family {
        case .accessoryCircular:
            ZStack {
                AccessoryWidgetBackground()
                Image(systemName: symbol)
                    .font(.title3)
            }
            .accessibilityLabel(title)
        case .accessoryRectangular:
            VStack(alignment: .leading, spacing: 2) {
                Label(title, systemImage: symbol).font(.headline)
                if entry.hasError {
                    Text("Check Clocked").font(.caption)
                } else {
                    Text(entry.today ?? "Clocked").font(.caption)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
            .contentShape(Rectangle())
        default:
            VStack(alignment: .leading, spacing: 4) {
                summary
                Label(title, systemImage: symbol)
                    .font(.subheadline.bold())
                    .frame(maxWidth: .infinity, minHeight: 36)
                    .foregroundStyle(Color.clockInk)
                    .background(Color.clockAmber, in: Capsule())
            }
            .lineLimit(1)
            .minimumScaleFactor(0.75)
            .foregroundStyle(.white)
            .contentShape(Rectangle())
        }
    }
}
