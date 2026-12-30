import Foundation

enum LoginTests {
    static func run() {
        func code(_ callback: String) -> String? {
            LoginCallback.code(from: URL(string: callback)!, state: "expected", scheme: "clocked")
        }
        precondition(code("clocked://signin?state=expected&code=abc") == "abc")
        precondition(code("other://signin?state=expected&code=abc") == nil)
        precondition(code("clocked://other?state=expected&code=abc") == nil)
        precondition(code("clocked://signin?code=abc") == nil)
        precondition(code("clocked://signin?state=expected&state=expected&code=abc") == nil)
        precondition(code("clocked://signin?state=wrong&code=abc") == nil)
        precondition(code("clocked://signin?state=expected") == nil)
        precondition(code("clocked://signin?state=expected&code=abc&code=abc") == nil)
        precondition(code("clocked://signin?state=expected&code=") == nil)
        print("Login tests passed")
    }
}
