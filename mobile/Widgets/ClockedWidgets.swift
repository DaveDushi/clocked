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

extension Color {
    static let clockAmber = Color(red: 0.96, green: 0.65, blue: 0.24)
    static let clockInk = Color(red: 0.04, green: 0.045, blue: 0.065)
}

struct ElapsedTime: View {
    let start: Date
    let deadline: Date

    var body: some View {
        Text(timerInterval: start...deadline, countsDown: false)
            .monospacedDigit()
            .lineLimit(1)
            .minimumScaleFactor(0.65)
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
}

private struct ClockProvider: TimelineProvider {
    func placeholder(in context: Context) -> ClockEntry {
        ClockEntry(date: .now, connected: true, session: nil, hasError: false)
    }

    private func entry(at date: Date) -> ClockEntry {
        let session = SessionStore.active(at: date)
        return ClockEntry(date: date, connected: SessionStore.isConnected,
                          session: session, hasError: SessionStore.lastError != nil,
                          project: SessionStore.projects?.current?.selected,
                          today: SessionStore.list?.todayLabel(at: date, beside: session))
    }

    func getSnapshot(in context: Context, completion: @escaping (ClockEntry) -> Void) {
        completion(context.isPreview ? placeholder(in: context) : entry(at: .now))
    }

    func getTimeline(in context: Context, completion: @escaping (Timeline<ClockEntry>) -> Void) {
        let current = entry(at: .now)
        var entries = [current]
        // The day total is plain text, so it needs an entry whenever it changes: each minute
        // of running work, at the 8-hour limit and at midnight.
        var changes: [Date] = []
        if let session = current.session, session.deadline > current.date {
            if !session.paused {
                changes += stride(from: current.date.addingTimeInterval(60), to: session.deadline, by: 60)
            }
            changes.append(session.deadline)
        }
        if let midnight = Calendar.current.date(byAdding: .day, value: 1,
                                                to: Calendar.current.startOfDay(for: current.date)) {
            changes.append(midnight)
        }
        entries += changes.sorted().map(entry(at:))
        completion(Timeline(entries: entries, policy: .never))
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
            if entry.project != nil || entry.today != nil {
                HStack(spacing: 5) {
                    if let project = entry.project {
                        Circle().fill(Color.project(project.color)).frame(width: 7, height: 7)
                        Text(project.name)
                    }
                    if let today = entry.today {
                        if entry.project != nil { Spacer(minLength: 0) }
                        Text(today).fixedSize().layoutPriority(1)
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
