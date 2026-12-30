import Foundation

enum LoginCallback {
    static func code(from url: URL, state: String, scheme: String) -> String? {
        guard url.scheme == scheme, url.host() == "signin",
              let items = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems,
              items.filter({ $0.name == "state" }).map(\.value) == [state],
              items.filter({ $0.name == "code" }).count == 1,
              let code = items.first(where: { $0.name == "code" })?.value, !code.isEmpty
        else { return nil }
        return code
    }
}
