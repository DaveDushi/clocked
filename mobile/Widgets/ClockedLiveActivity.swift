import ActivityKit
import AppIntents
import SwiftUI
import WidgetKit

struct ClockedLiveActivity: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: ClockAttributes.self) { context in
            let display = SessionDisplay(context: context)
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 12) {
                    VStack(alignment: .leading, spacing: 4) {
                        display.heading
                        display.time.font(.system(size: 32, weight: .medium, design: .rounded))
                        display.started
                    }
                    Spacer(minLength: 0)
                    display.action
                }
                if context.state.projectName != nil || context.state.alternateProjectId != nil {
                    HStack {
                        display.project
                        Spacer(minLength: 0)
                        display.swap
                    }
                }
            }
            .padding(.horizontal, 18)
            .padding(.vertical, 14)
            .foregroundStyle(.white)
            .activityBackgroundTint(Color.clockInk)
            .activitySystemActionForegroundColor(Color.clockAmber)
        } dynamicIsland: { context in
            let display = SessionDisplay(context: context)
            return DynamicIsland {
                DynamicIslandExpandedRegion(.leading) {
                    VStack(alignment: .leading, spacing: 3) {
                        display.heading
                        display.project
                    }
                }
                DynamicIslandExpandedRegion(.trailing) {
                    display.started
                }
                DynamicIslandExpandedRegion(.bottom) {
                    HStack(spacing: 8) {
                        display.time.font(.system(size: 30, weight: .medium, design: .rounded))
                        Spacer(minLength: 0)
                        display.action
                    }
                    .padding(.horizontal, 6)
                }
            } compactLeading: {
                display.compactProject
            } compactTrailing: {
                display.time.font(.caption.bold()).frame(width: 56)
            } minimal: {
                display.icon
            }
            .keylineTint(Color.clockAmber)
        }
    }
}

private struct SessionDisplay {
    let context: ActivityViewContext<ClockAttributes>

    private var session: ClockAttributes { context.attributes }
    private var current: PhoneSession? { context.state.current }
    private var paused: Bool { current?.paused == true }
    private var ended: Bool { context.state.endedAt != nil }
    private var capped: Bool {
        if let end = context.state.endedAt { return end >= session.deadline }
        return context.isStale || Date.now >= session.deadline
    }

    private var status: String {
        if capped { return paused ? "Clocked out" : "8h limit" }
        if ended { return "Clocked out" }
        return paused ? "On break" : "Clocked in"
    }

    var icon: some View {
        Image(systemName: capped && !paused ? "exclamationmark.circle" : ended || capped ? "checkmark.circle" : paused ? "pause.circle" : "clock")
            .foregroundStyle(Color.clockAmber)
            .accessibilityLabel(status)
    }

    var heading: some View {
        HStack(spacing: 5) {
            icon.accessibilityHidden(true)
            Text(status)
        }
        .font(.subheadline.bold())
        .foregroundStyle(Color.clockAmber)
    }

    @ViewBuilder var project: some View {
        if let name = context.state.projectName {
            HStack(spacing: 5) {
                Circle().fill(Color.project(context.state.projectColor)).frame(width: 8, height: 8)
                Text(name).font(.subheadline.weight(.medium)).lineLimit(1)
            }
        }
    }

    /// The Dynamic Island grows to fit its text, so a long name is cut short.
    @ViewBuilder var compactProject: some View {
        if let name = context.state.projectName {
            HStack(spacing: 4) {
                if paused || ended || capped {
                    icon
                } else {
                    Circle().fill(Color.project(context.state.projectColor)).frame(width: 8, height: 8)
                }
                Text(name.count > 9 ? String(name.prefix(8)) + "…" : name)
                    .font(.caption.bold()).lineLimit(1)
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(status + ", " + name)
        } else {
            icon
        }
    }

    @ViewBuilder var swap: some View {
        if !ended, !capped, let id = context.state.alternateProjectId,
           let name = context.state.alternateProjectName {
            Button(intent: SwitchProjectIntent(projectId: id, projectName: name, scope: context.state.scope)) {
                Text("⇄ " + name).font(.subheadline.bold()).lineLimit(1)
                    .foregroundStyle(Color.clockAmber)
                    .padding(.horizontal, 12).frame(minHeight: 34)
                    .background(Color.clockAmber.opacity(0.14), in: Capsule())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Switch to " + name)
        }
    }

    var started: some View {
        Text("Since \(session.start, style: .time)")
            .font(.caption)
            .foregroundStyle(.secondary)
    }

    @ViewBuilder var time: some View {
        if capped || ended || paused {
            let end = context.state.endedAt ?? session.deadline
            Text(Duration.seconds(current?.elapsed(at: end) ?? max(0, end.timeIntervalSince(session.start))),
                 format: .time(pattern: .hourMinuteSecond))
                .monospacedDigit()
        } else {
            ElapsedTime(start: current?.timerStart ?? session.start, deadline: session.deadline)
        }
    }

    @ViewBuilder var action: some View {
        if capped && !paused {
            Text("Review in Clocked").font(.subheadline.bold()).foregroundStyle(Color.clockAmber)
        } else if !ended && !capped {
            HStack(spacing: 8) {
                if let current {
                    Button(intent: BreakIntent(current)) {
                        Label(paused ? "Resume" : "Pause", systemImage: paused ? "play.fill" : "pause.fill")
                            .frame(width: 44, height: 44)
                            .background(Color.clockAmber, in: Circle())
                            .foregroundStyle(Color.clockInk)
                    }
                }
                Button(intent: ClockOutIntent(sessionID: current?.id ?? session.sessionID)) {
                    Label("Clock Out", systemImage: "stop.fill")
                        .frame(width: 44, height: 44)
                        .background(.white.opacity(0.16), in: Circle())
                }
            }
            .font(.headline)
            .labelStyle(.iconOnly)
            .buttonStyle(.plain)
            .layoutPriority(1)
        }
    }
}
