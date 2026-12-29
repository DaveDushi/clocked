import SwiftUI

struct ProjectCard: View {
    let scope: ProjectScope
    let session: PhoneSession?
    let showAll: () -> Void
    let select: (String) -> Void

    private var chips: [ClockProject] {
        let others = scope.available.filter { $0.id != scope.activeProjectId }
        return Array(([scope.selected].compactMap { $0 } + others).prefix(4))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text(session == nil ? "Start on" : session?.paused == true ? "Next project" : "Working on")
                    .font(.subheadline.bold()).accessibilityAddTraits(.isHeader)
                Spacer()
                Text(scope.name).font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
            HStack(spacing: 8) {
                if chips.isEmpty {
                    Text("No project").foregroundStyle(.secondary)
                    Spacer()
                } else {
                    let fade: CGFloat = 32
                    ScrollView(.horizontal) {
                        HStack(spacing: 8) {
                            ForEach(chips) { project in
                                let selected = project.id == scope.activeProjectId
                                Button { select(project.id) } label: {
                                    HStack(spacing: 6) {
                                        Circle().fill(Color.project(project.color)).frame(width: 8, height: 8)
                                        Text(project.name).lineLimit(1).frame(maxWidth: 150)
                                        if selected { Image(systemName: "checkmark").foregroundStyle(Color.clockAmber) }
                                    }
                                    .padding(.horizontal, 12).frame(minHeight: 34)
                                    .background(selected ? Color.clockAmber.opacity(0.16) : .white.opacity(0.08), in: Capsule())
                                    .frame(minHeight: 44).contentShape(Rectangle())
                                }
                                .accessibilityAddTraits(selected ? .isSelected : [])
                            }
                        }
                    }
                    .scrollIndicators(.hidden)
                    // The margin lets the last chip scroll clear of the fade.
                    .contentMargins(.trailing, fade, for: .scrollContent)
                    .mask {
                        HStack(spacing: 0) {
                            Rectangle()
                            LinearGradient(colors: [.black, .clear], startPoint: .leading, endPoint: .trailing)
                                .frame(width: fade)
                        }
                    }
                    .id(scope.activeProjectId)
                }
                Button(chips.isEmpty && scope.canCreate ? "+ New" : "All", action: showAll)
                    .foregroundStyle(Color.clockAmber)
                    .padding(.horizontal, 12).frame(minHeight: 34)
                    .background(Color.clockAmber.opacity(0.09), in: Capsule())
                    .frame(minHeight: 44)
            }
            .font(.subheadline.weight(.medium))
            .buttonStyle(.plain)
        }
        .padding(.horizontal, 14).padding(.vertical, 10)
        .background(.white.opacity(0.055), in: RoundedRectangle(cornerRadius: 18))
    }
}

struct ProjectSheet: View {
    @Environment(\.dismiss) private var dismiss
    @State private var search = ""
    @State private var name = ""
    @State private var finishing: ClockProject?
    let scope: ProjectScope
    let busy: Bool
    let message: String?
    let select: (String?) -> Void
    let create: (String) -> Void
    let finish: (String) -> Void

    private var trimmed: String { name.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var valid: Bool { !trimmed.isEmpty && trimmed.utf16.count <= 128 }

    var body: some View {
        NavigationStack {
            List {
                if let message { Text(message).foregroundStyle(Color.clockAmber) }
                if scope.canCreate {
                    HStack {
                        TextField("New project", text: $name)
                            .submitLabel(.done)
                            .onSubmit { if valid && !busy { create(trimmed) } }
                        Button("Add and select", systemImage: "plus.circle.fill") { create(trimmed) }
                            .labelStyle(.iconOnly).buttonStyle(.borderless).disabled(!valid)
                    }
                }
                Section(scope.name) {
                    row(nil)
                    ForEach(scope.available.filter { search.isEmpty || $0.name.localizedCaseInsensitiveContains(search) }) { project in
                        row(project)
                            .swipeActions(allowsFullSwipe: false) {
                                if scope.canArchive {
                                    Button("Finish") { finishing = project }.tint(.orange)
                                }
                            }
                    }
                }
            }
            .disabled(busy)
            .scrollContentBackground(.hidden)
            .background(Color.clockInk)
            .navigationTitle("All Projects")
            .navigationBarTitleDisplayMode(.inline)
            .searchable(text: $search, placement: .navigationBarDrawer(displayMode: .always))
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    if busy { ProgressView() } else { Button("Done") { dismiss() } }
                }
            }
            .confirmationDialog("Finish project?", isPresented: Binding(
                get: { finishing != nil }, set: { if !$0 { finishing = nil } }
            ), titleVisibility: .visible, presenting: finishing) { project in
                Button("Finish " + project.name, role: .destructive) { finish(project.id) }
            } message: { project in
                Text(project.id == scope.activeProjectId
                     ? "This clears your selection. Your timer and recorded time stay unchanged."
                     : "Recorded time stays on this project.")
            }
        }
        .interactiveDismissDisabled(busy)
    }

    private func row(_ project: ClockProject?) -> some View {
        Button { select(project?.id) } label: {
            HStack {
                Circle().fill(project.map { Color.project($0.color) } ?? Color.secondary).frame(width: 9, height: 9)
                Text(project?.name ?? "No project")
                Spacer()
                if project?.id == scope.activeProjectId {
                    Image(systemName: "checkmark").foregroundStyle(Color.clockAmber)
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}
