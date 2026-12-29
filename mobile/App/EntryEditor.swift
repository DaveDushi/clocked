import SwiftUI

/// Adds missing time, or corrects or removes a recorded session.
struct EntryEditor: View {
    @Environment(\.dismiss) private var dismiss
    let hours: Hours
    /// The team whose timesheet changes. "" is personal time.
    let work: String
    /// The month to show next, and what changed.
    let onSaved: (String, String) -> Void
    /// A failed request may still have reached the server.
    let onUncertain: () -> Void

    private let original: EntryDraft
    private let latest: String
    @State private var draft: EntryDraft
    @State private var saving = false
    @State private var failed = false
    @State private var errorMessage: String?
    @State private var clash: Hours.Session?
    @State private var confirmingRemoval = false

    init(draft: EntryDraft, hours: Hours, work: String,
         onSaved: @escaping (String, String) -> Void, onUncertain: @escaping () -> Void) {
        self.hours = hours
        self.work = work
        self.onSaved = onSaved
        self.onUncertain = onUncertain
        original = draft
        // A session recorded in a time zone ahead of this phone can already be on tomorrow's date.
        latest = max(EntryDraft.latestDate(hours.today), draft.sessionID == nil ? "" : draft.dateValue)
        _draft = State(initialValue: draft)
    }

    private var isEditing: Bool { draft.sessionID != nil }

    private var wallCalendar: Calendar {
        var calendar = Calendar.autoupdatingCurrent
        calendar.timeZone = .gmt
        return calendar
    }

    var body: some View {
        NavigationStack {
            Form {
                if draft.isTooLong {
                    Text("This session runs longer than a day, so its times can’t be edited. Remove it and add the correct time instead.")
                        .foregroundStyle(Color.clockAmber)
                } else {
                    times
                }
                if let errorMessage {
                    Label(errorMessage, systemImage: "exclamationmark.circle").foregroundStyle(Color.clockAmber)
                }
                if isEditing { removal }
            }
            .scrollContentBackground(.hidden)
            .background(Color.clockInk)
            .disabled(saving)
            .navigationTitle(isEditing ? "Edit session" : "Add time")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }.disabled(saving)
                }
                ToolbarItem(placement: .confirmationAction) {
                    if saving {
                        ProgressView().accessibilityLabel("Saving")
                    } else {
                        Button(isEditing ? "Save" : "Add") { submit() }.disabled(draft.isTooLong)
                    }
                }
            }
            .alert("Overlaps recorded time", isPresented: Binding(
                get: { clash != nil }, set: { if !$0 { clash = nil } }
            ), presenting: clash) { _ in
                Button(isEditing ? "Save anyway" : "Add anyway") { save() }
                Button("Keep editing", role: .cancel) {}
            } message: { session in
                Text("You already have time from \(clockRange(session.start, session.end)) on \(dayText(session.date)). The overlap is counted once.")
            }
        }
        .interactiveDismissDisabled(saving)
        .onDisappear { if failed { onUncertain() } }
    }

    @ViewBuilder private var times: some View {
        Section {
            DatePicker("Date", selection: $draft.date, in: ...(Hours.date(latest) ?? .now), displayedComponents: .date)
            DatePicker("Started", selection: $draft.start, displayedComponents: .hourAndMinute)
            DatePicker("Finished", selection: $draft.end, displayedComponents: .hourAndMinute)
            Toggle("Finished the next day", isOn: $draft.overnight)
        } header: {
            Text(Hours.duration(draft.minutes))
                .font(.system(.largeTitle, design: .rounded, weight: .medium))
                .monospacedDigit()
                .foregroundStyle(Color.clockAmber)
                .textCase(nil)
                .frame(maxWidth: .infinity)
                .padding(.bottom, 18)
        } footer: {
            Text(footer)
        }
        .environment(\.timeZone, .gmt)
        .environment(\.calendar, wallCalendar)
        if !hours.teams.isEmpty {
            LabeledContent("Timesheet", value: hours.teams.first { $0.id == work }?.name ?? "Personal")
        }
    }

    private var removal: some View {
        Section {
            Button("Remove session", role: .destructive) { confirmingRemoval = true }
                .frame(maxWidth: .infinity)
                .confirmationDialog("Remove this session?", isPresented: $confirmingRemoval, titleVisibility: .visible) {
                    Button("Remove session", role: .destructive) { remove() }
                } message: {
                    Text("Its time is removed from your timesheet. The original recording will not come back.")
                }
        }
    }

    private var footer: String {
        guard isEditing else { return "This is marked as added by hand." }
        let times = clockRange(original.startValue, original.endValue)
        let now = "Currently \(times) on \(dayText(original.dateValue))" + (original.overnight ? ", finishing the next day." : ".")
        let zone = original.timezone.map { " Times are in \($0)." } ?? ""
        return now + zone + " Saving replaces this session and marks it as edited. The original recording will not come back."
    }

    private func dayText(_ date: String) -> String { dateText(date, .dateTime.month().day()) }

    private func submit() {
        errorMessage = draft.problem(latest: latest)
        if let errorMessage { return announce(errorMessage) }
        clash = draft.overlap(in: hours.sessions)
        if clash == nil { save() }
    }

    private func save() {
        let entry = draft
        let times = clockRange(entry.startValue, entry.endValue)
        send(month: String(entry.dateValue.prefix(7)),
             done: "\(isEditing ? "Saved" : "Added") \(times) on \(dayText(entry.dateValue)).") {
            try await ClockService.shared.saveEntry(id: entry.sessionID, date: entry.dateValue, start: entry.startValue,
                                                    end: entry.endValue, overnight: entry.overnight, work: work)
        }
    }

    private func remove() {
        guard let id = draft.sessionID else { return }
        send(month: hours.period, done: "Session removed.") {
            try await ClockService.shared.deleteEntry(id: id, work: work)
        }
    }

    private func send(month: String, done: String, _ request: @escaping () async throws -> Void) {
        guard !saving else { return }
        saving = true
        errorMessage = nil
        Task {
            defer { saving = false }
            do {
                try await request()
                failed = false
                onSaved(month, done)
                announce(done)
                dismiss()
            } catch {
                failed = true
                let text = error.localizedDescription
                errorMessage = text
                announce(text)
            }
        }
    }

    private func announce(_ text: String) {
        AccessibilityNotification.Announcement(text).post()
    }
}
