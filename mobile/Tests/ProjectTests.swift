import Foundation

enum ProjectTests {
    static func run() throws {
        defer { UserDefaults.standard.removePersistentDomain(forName: SessionStore.testGroup) }
        let response = """
        {"enabled":false,"activeScope":"team","activeProjectId":"b","scopes":[
          {"scope":"","name":"Personal","canCreate":true,"canArchive":true,"activeProjectId":null,"projects":[]},
          {"scope":"team","name":"Studio","canCreate":true,"canArchive":false,"activeProjectId":"b","projects":[
            {"id":"old","name":"Finished","color":"#aaaaaa","archivedAt":1700000000000},
            {"id":"a","name":"Design","color":"#f5a63c","archivedAt":null},
            {"id":"b","name":"Research","color":"#66b7d4","archivedAt":null}]}]}
        """
        let decoder = JSONDecoder()
        var snapshot = try decoder.decode(ProjectSnapshot.self, from: Data(response.utf8))
        precondition(!snapshot.enabled && snapshot.current?.canArchive == false)
        precondition(snapshot.current?.available.count == 2 && snapshot.current?.selected?.id == "b")
        let legacy = """
        {"endedAt":null,"current":{"id":"s","startMs":1000,"needsReview":false,"pausedMs":2000}}
        """
        let state = try decoder.decode(ClockAttributes.ContentState.self, from: Data(legacy.utf8))
        precondition(state.projectName == nil && state.projectColor == nil)
        precondition(state.alternateProjectId == nil && state.alternateProjectName == nil && state.scope == nil)
        let paused = state.current!
        try SessionStore.save(SessionList(sessions: [paused]))
        try SessionStore.saveProjects(snapshot)
        precondition(SessionStore.projects == snapshot)
        let live = ClockAttributes.ContentState.running(paused, scope: snapshot.current)
        precondition(live.projectName == "Research" && live.projectColor == "#66b7d4")
        precondition(live.alternateProjectId == "a" && live.alternateProjectName == "Design")
        snapshot.apply(scope: "team", project: nil, activeId: "a")
        try SessionStore.saveProjects(snapshot)
        precondition(SessionStore.projects?.current?.selected?.id == "a")
        precondition(SessionStore.active(at: Date(timeIntervalSince1970: 3)) == paused)
        let finished = ClockProject(id: "a", name: "Design", color: "#f5a63c", archivedAt: 4000)
        snapshot.apply(scope: "team", project: finished, activeId: nil)
        precondition(snapshot.activeProjectId == nil && snapshot.current?.activeProjectId == nil)
        precondition(snapshot.current?.available.count == 1)
        let clear = ProjectSwitch(projectId: nil, scope: "", atMs: nil)
        let data = try JSONEncoder().encode(clear)
        let json = try JSONSerialization.jsonObject(with: data) as! [String: Any]
        precondition(json["projectId"] is NSNull && json["scope"] as? String == "")
        precondition(json["atMs"] == nil && UUID(uuidString: clear.id) != nil)
        try SessionStore.save(nil)
        precondition(SessionStore.projects == nil)
        print("Project tests passed")
    }
}
