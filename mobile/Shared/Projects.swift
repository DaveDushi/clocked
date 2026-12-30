import Foundation

struct ClockProject: Codable, Identifiable, Equatable, Sendable {
    let id: String
    let name: String
    let color: String
    let archivedAt: Int64?
}

struct ProjectScope: Codable, Equatable, Sendable {
    let scope: String
    let name: String
    let canCreate: Bool
    let canArchive: Bool
    var activeProjectId: String?
    var projects: [ClockProject]

    var available: [ClockProject] { projects.filter { $0.archivedAt == nil } }
    var selected: ClockProject? { available.first { $0.id == activeProjectId } }
    var alternate: ClockProject? { available.first { $0.id != activeProjectId } }
}

struct ProjectSnapshot: Codable, Equatable, Sendable {
    var enabled: Bool
    let activeScope: String
    var activeProjectId: String?
    var scopes: [ProjectScope]

    var current: ProjectScope? { scopes.first { $0.scope == activeScope } }

    mutating func apply(scope: String, project: ClockProject?, activeId: String?) {
        guard let index = scopes.firstIndex(where: { $0.scope == scope }) else { return }
        if let project {
            scopes[index].projects.removeAll { $0.id == project.id }
            if project.archivedAt == nil {
                scopes[index].projects.append(project)
                scopes[index].projects.sort { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
                if scope.isEmpty { enabled = true }
            }
        }
        scopes[index].activeProjectId = activeId
        if scope == activeScope { activeProjectId = activeId }
    }
}

struct ProjectSwitch: Encodable {
    let id = UUID().uuidString.lowercased()
    let projectId: String?
    let scope: String?
    let atMs: Int64?
    /// The switch this phone made just before, which this one must follow however slow each upload was.
    var afterId: String? = nil

    private enum CodingKeys: CodingKey { case id, projectId, scope, atMs, sentAtMs, afterId }

    func encode(to encoder: Encoder) throws {
        var values = encoder.container(keyedBy: CodingKeys.self)
        try values.encode(id, forKey: .id)
        // A clear must send JSON null. Missing projectId is an invalid switch.
        try values.encode(projectId, forKey: .projectId)
        try values.encodeIfPresent(scope, forKey: .scope)
        try values.encodeIfPresent(atMs, forKey: .atMs)
        try values.encodeIfPresent(afterId, forKey: .afterId)
        // The server compares this with atMs to learn how long ago the switch was, so encode when sending.
        try values.encode(Int64(Date().timeIntervalSince1970 * 1000), forKey: .sentAtMs)
    }
}
