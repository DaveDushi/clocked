import SwiftUI

struct EditClockOut: View {
    @Environment(\.dismiss) private var dismiss
    let session: PhoneSession
    @State private var end: Date
    @State private var saving = false
    @State private var errorMessage: String?

    init(session: PhoneSession) {
        self.session = session
        _end = State(initialValue: session.end ?? session.deadline)
    }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    LabeledContent("Clocked in") {
                        Text(session.start, format: .dateTime.month().day().hour().minute().second())
                    }
                    DatePicker("Clock out", selection: $end,
                               in: session.start...max(session.start, min(.now, session.deadline)),
                               displayedComponents: [.date, .hourAndMinute])
                } header: {
                    Text(Duration.seconds(max(0, end.timeIntervalSince(session.start))),
                         format: .time(pattern: .hourMinuteSecond))
                        .font(.system(.largeTitle, design: .rounded, weight: .medium))
                        .monospacedDigit()
                        .foregroundStyle(Color.clockAmber)
                        .frame(maxWidth: .infinity)
                        .padding(.bottom, 18)
                        .accessibilityHint("Session duration")
                } footer: {
                    if session.needsReview {
                        Text("This session reached the 8-hour limit. Confirm when you finished, then tap Save.")
                    } else {
                        Text("A phone session can last up to 8 hours.")
                    }
                }
                if end <= session.start {
                    Text("Choose a time after you clocked in.").foregroundStyle(Color.clockAmber)
                }
                if let errorMessage {
                    Text(errorMessage).foregroundStyle(Color.clockAmber)
                }
            }
            .scrollContentBackground(.hidden)
            .background(Color.clockInk)
            .disabled(saving)
            .navigationTitle(session.needsReview ? "Review session" : "Edit clock-out")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }.disabled(saving)
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Save") {
                        saving = true
                        errorMessage = nil
                        Task {
                            defer { saving = false }
                            do {
                                try await ClockService.shared.edit(sessionID: session.id, end: end)
                                dismiss()
                            } catch {
                                errorMessage = error.localizedDescription
                            }
                        }
                    }
                    .disabled(saving || end <= session.start || end > session.deadline)
                }
            }
        }
        .interactiveDismissDisabled(saving)
    }
}
