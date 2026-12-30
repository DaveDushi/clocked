import AuthenticationServices
import Combine
import SwiftUI

@main
struct ClockedApp: App {
    @UIApplicationDelegateAdaptor(AppDelegate.self) private var delegate

    init() {
        Task { await ClockService.shared.watchActivities() }
    }

    var body: some Scene {
        WindowGroup {
            ClockScreen()
                .preferredColorScheme(.dark)
                .tint(Color.clockAmber)
        }
        .backgroundTask(.appRefresh(BackgroundRefresh.id)) { await BackgroundRefresh.run() }
    }
}

private struct ClockScreen: View {
    @Environment(\.scenePhase) private var phase
    /// iOS can also create this screen while it wakes the app in the background.
    @State private var opened = false
    @State private var connected = SessionStore.isConnected
    @State private var sessions = SessionStore.sessions(at: .now)
    @State private var list = SessionStore.list
    @State private var projects = SessionStore.projects
    @State private var showingProjects = false
    @State private var message = SessionStore.lastError
    @State private var busy = false
    @State private var editing: PhoneSession?
    @Environment(\.webAuthenticationSession) private var webAuthenticationSession
    @State private var settings = false
    #if DEBUG && targetEnvironment(simulator)
    @State private var token = ""
    #endif

    private var active: PhoneSession? { sessions.first { $0.end == nil } }

    var body: some View {
        Group {
            if connected {
                TabView {
                    Tab("Clock", systemImage: "clock") { clock }
                    Tab("Timesheet", systemImage: "calendar") { HoursScreen(hasRunningSession: active != nil) }
                }
            } else {
                welcome.background(Color.clockInk.ignoresSafeArea())
            }
        }
        .sheet(isPresented: $settings) {
            AccountSheet(running: active != nil) {
                settings = false
                perform { try await ClockService.shared.disconnect() }
            }
        }
        .sheet(item: $editing) { session in
            EditClockOut(session: session)
        }
        .onReceive(NotificationCenter.default.publisher(for: .clockedChanged)) { _ in
            readCache()
        }
        .task(id: phase) {
            switch phase {
            case .active:
                opened = true
                readCache()
                await ClockService.shared.cameToFront()
                await refresh()
            case .background:
                guard opened else { return }
                BackgroundRefresh.schedule()
                await ClockService.shared.cancelRefresh()
            default: break
            }
        }
        .onChange(of: connected) { BackgroundRefresh.connected() }
        .task(id: phase == .active && connected) {
            guard phase == .active, connected else { return }
            await ClockService.shared.listen()
        }
        .task(id: active?.deadline) {
            guard let deadline = active?.deadline else { return }
            try? await Task.sleep(for: .seconds(max(0, deadline.timeIntervalSinceNow)))
            guard !Task.isCancelled else { return }
            readCache()
        }
    }

    private var clock: some View {
        ScrollView {
            VStack(spacing: 30) {
                header
                feedback
                timer
                history
            }
            .padding(22)
            .frame(maxWidth: 480)
            .frame(maxWidth: .infinity)
        }
        // The floating tab bar covers the end of the scroll view.
        .contentMargins(.bottom, 64, for: .scrollContent)
        .refreshable { await refresh() }
        .background(Color.clockInk.ignoresSafeArea())
    }

    private var header: some View {
        HStack(spacing: 9) {
            Image(systemName: "clock").foregroundStyle(Color.clockAmber)
            Text("Clocked").accessibilityAddTraits(.isHeader)
            Spacer()
            #if DEBUG && targetEnvironment(simulator)
            Text("Local").font(.caption).foregroundStyle(.secondary)
            #endif
            Button("Account", systemImage: "person.crop.circle") { settings = true }
                .labelStyle(.iconOnly)
                .foregroundStyle(.white)
                .frame(width: 44, height: 44)
                .disabled(busy)
        }
        .font(.title2.bold())
    }

    @ViewBuilder private var feedback: some View {
        if let message {
            Label(message, systemImage: "exclamationmark.circle")
                .font(.callout)
                .foregroundStyle(Color.clockAmber)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding()
                .background(Color.clockAmber.opacity(0.09), in: RoundedRectangle(cornerRadius: 16))
        }
    }

    private var welcome: some View {
        ScrollView {
            VStack(spacing: 24) {
                Spacer(minLength: 22)
                ClockMark()
                VStack(spacing: 12) {
                    Text("Clocked")
                        .font(.system(.largeTitle, design: .rounded, weight: .bold))
                        .accessibilityAddTraits(.isHeader)
                    Text("Track work away from your desk. Your phone and computer share one timesheet.")
                        .font(.body)
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                        .frame(maxWidth: 320)
                }
                Spacer(minLength: 20)
                feedback
                Button {
                    perform { try await PhoneLogin.signIn(using: webAuthenticationSession) }
                } label: {
                    if busy {
                        ProgressView().tint(Color.clockInk).accessibilityLabel("Signing in")
                    } else {
                        Text("Sign in to Clocked")
                    }
                }
                .buttonStyle(ClockButtonStyle())
                .disabled(busy)
                Text("Continue in your browser with your Clocked account.")
                    .font(.footnote)
                    .multilineTextAlignment(.center)
                    .foregroundStyle(.secondary)
                #if DEBUG && targetEnvironment(simulator)
                DisclosureGroup("Local simulator") {
                    SecureField("Local test token", text: $token)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .textFieldStyle(.roundedBorder)
                    Button("Connect test account") {
                        let value = token
                        perform { try await ClockService.shared.connect(token: value) }
                        token = ""
                    }
                    .disabled(busy || token.isEmpty)
                }
                .font(.footnote)
                .foregroundStyle(.secondary)
                #endif
            }
            .padding(26)
            .frame(maxWidth: 480)
            .frame(maxWidth: .infinity)
        }
        .defaultScrollAnchor(.center, for: .alignment)
        .scrollDismissesKeyboard(.interactively)
    }

    private var timer: some View {
        let current = active
        return VStack(spacing: 28) {
            SessionDial(session: current)
            // Each minute, so time on this phone and the change of day both show.
            if list?.todayLabel(at: .now, beside: current) != nil {
                TimelineView(.everyMinute) { context in
                    Text(list?.todayLabel(at: context.date, beside: current).map { $0 + " on all your devices" } ?? "")
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                }
            }
            if let projects, let scope = projects.current, projects.enabled || !scope.available.isEmpty {
                ProjectCard(scope: scope, session: current, showAll: { showingProjects = true }) { id in
                    selectProject(id, scope: scope.scope)
                }
                .disabled(busy)
                .sheet(isPresented: $showingProjects) {
                    ProjectSheet(scope: scope, busy: busy, message: message,
                                 select: { selectProject($0, scope: scope.scope) },
                                 create: { name in
                        perform {
                            try await ClockService.shared.createProject(name: name, scope: scope.scope, activate: true)
                            showingProjects = false
                            if current == nil { try await ClockService.shared.start() }
                        }
                    }, finish: { id in
                        perform { try await ClockService.shared.archiveProject(id: id) }
                    })
                    .presentationDetents([.medium, .large])
                }
            }
            if let current {
                Button {
                    setPaused(!current.paused, sessionID: current.id)
                } label: {
                    Label(current.paused ? "Resume" : "Pause", systemImage: current.paused ? "play.fill" : "pause.fill")
                        .font(.headline)
                        .frame(maxWidth: .infinity, minHeight: 36)
                }
                .buttonStyle(.bordered)
                .disabled(busy)
            }
            Button {
                perform {
                    if let current {
                        try await ClockService.shared.stop(sessionID: current.id)
                    } else {
                        try await ClockService.shared.start()
                    }
                }
            } label: {
                if busy {
                    ProgressView().tint(Color.clockInk).accessibilityLabel("Syncing")
                } else {
                    Label(current == nil ? "Clock In" : "Clock Out",
                          systemImage: current == nil ? "play.fill" : "stop.fill")
                }
            }
            .buttonStyle(ClockButtonStyle())
            .disabled(busy)
        }
    }

    @ViewBuilder private var history: some View {
        let completed = sessions.filter { $0.end != nil }
        let flagged = completed.filter(\.needsReview)
        let recent = completed.filter { !$0.needsReview }
        if !flagged.isEmpty {
            sessionList("Needs review", rows: flagged)
        }
        if !recent.isEmpty {
            sessionList("Recent phone sessions", rows: recent)
        } else if completed.isEmpty {
            Text("Completed phone sessions will appear here.")
                .font(.subheadline)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
        }
    }

    private func sessionList(_ title: String, rows: [PhoneSession]) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(title).font(.title3.bold()).accessibilityAddTraits(.isHeader)
                .padding(.bottom, 8)
            VStack(spacing: 0) {
                ForEach(rows) { session in
                    if let end = session.end {
                        if session.id != rows.first?.id { Divider() }
                        Button {
                            editing = session
                        } label: {
                            HStack(spacing: 12) {
                                VStack(alignment: .leading, spacing: 4) {
                                    Text(Calendar.current.isDateInToday(session.start) ? "Today" :
                                         Calendar.current.isDateInYesterday(session.start) ? "Yesterday" :
                                         session.start.formatted(.dateTime.weekday().month().day()))
                                        .font(.body.weight(.medium))
                                    Text(timeRange(from: session.start, to: end))
                                        .font(.footnote)
                                        .foregroundStyle(.secondary)
                                    if session.needsReview {
                                        Text("Reached the 8-hour limit")
                                            .font(.footnote).foregroundStyle(Color.clockAmber)
                                    }
                                }
                                Spacer()
                                Text(Duration.seconds(end.timeIntervalSince(session.start)),
                                     format: .units(allowed: [.hours, .minutes, .seconds], width: .abbreviated,
                                                    maximumUnitCount: 2))
                                    .monospacedDigit()
                                Image(systemName: "chevron.right").font(.caption).foregroundStyle(.secondary)
                            }
                            .padding(.vertical, 14)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .disabled(busy)
                        .accessibilityHint("Edit clock-out time")
                    }
                }
            }
            .padding(.horizontal, 16)
            .background(.white.opacity(0.055), in: RoundedRectangle(cornerRadius: 20))
        }
    }

    private func timeRange(from start: Date, to end: Date) -> String {
        let crossesMidnight = !Calendar.current.isDate(start, inSameDayAs: end)
        let precision: Date.FormatStyle.TimeStyle = end.timeIntervalSince(start) < 60 ? .standard : .shortened
        let from = start.formatted(date: .omitted, time: precision)
        let to = end.formatted(date: .omitted, time: precision)
        return crossesMidnight ? "\(from) – \(to) (+1 day)" : "\(from) – \(to)"
    }

    private func selectProject(_ id: String?, scope: String) {
        let atMs = Int64(Date().timeIntervalSince1970 * 1000)
        let start = active == nil && id != nil
        perform {
            try await ClockService.shared.switchProject(id: id, scope: scope, atMs: atMs)
            showingProjects = false
            if start { try await ClockService.shared.start() }
        }
    }

    private func readCache() {
        projects = SessionStore.projects
        connected = SessionStore.isConnected
        sessions = SessionStore.sessions(at: .now)
        list = SessionStore.list
        message = SessionStore.lastError
    }

    private func refresh() async {
        guard connected else { return }
        do {
            try await ClockService.shared.refresh()
            readCache()
        } catch {
            if !Task.isCancelled && connected { message = error.localizedDescription }
        }
    }

    /// Unlike `perform`, leaves the buttons enabled. The change is on screen before the server answers.
    private func setPaused(_ paused: Bool, sessionID: String) {
        message = nil
        Task {
            do {
                try await ClockService.changeBreak(paused: paused, sessionID: sessionID).value
            } catch {
                readCache()
                message = error.localizedDescription
            }
        }
    }

    private func perform(_ action: @escaping @MainActor () async throws -> Void) {
        guard !busy else { return }
        busy = true
        message = nil
        Task {
            defer { busy = false }
            do {
                try await action()
                readCache()
            } catch {
                readCache()
                if error is CancellationError { return }
                message = error.localizedDescription
            }
        }
    }
}

private struct AccountSheet: View {
    @Environment(\.dismiss) private var dismiss
    @State private var confirming = false
    let running: Bool
    let disconnect: () -> Void

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    if let email = SessionStore.accountEmail {
                        Label(email, systemImage: "person.crop.circle").privacySensitive()
                    }
                    LabeledContent("Server", value: ClockService.serverURL.absoluteString)
                        .font(.subheadline)
                    Link("Open Clocked on the web", destination: ClockService.serverURL)
                }
                Section {
                    Button("Sign out", role: .destructive) { confirming = true }
                        .confirmationDialog("Sign out of Clocked?", isPresented: $confirming, titleVisibility: .visible) {
                            Button("Sign out", role: .destructive, action: disconnect)
                        } message: {
                            if running {
                                Text("Your session will keep running until you clock out or reach the 8-hour limit.")
                            } else {
                                Text("Your synced sessions will stay in Clocked.")
                            }
                        }
                }
            }
            .scrollContentBackground(.hidden)
            .background(Color.clockInk)
            .navigationTitle("Account")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
            }
        }
        .presentationDetents([.medium, .large])
    }
}

private struct ClockButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.title3.bold())
            .frame(maxWidth: .infinity, minHeight: 58)
            .foregroundStyle(Color.clockInk)
            .background(Color.clockAmber, in: Capsule())
            .opacity(isEnabled ? (configuration.isPressed ? 0.72 : 1) : 0.5)
    }
}

