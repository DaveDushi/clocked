import AuthenticationServices
import CryptoKit
import Foundation
import SwiftUI

enum PhoneLogin {
    static let scheme = "com.easytomanage.clocked"

    private static func base64URL(_ bytes: Data) -> String {
        bytes.base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }

    private static func nonce() -> String {
        SymmetricKey(size: .bits256).withUnsafeBytes { base64URL(Data($0)) }
    }

    @MainActor
    static func signIn(using session: WebAuthenticationSession) async throws {
        let state = nonce()
        let verifier = nonce()
        let challenge = base64URL(Data(SHA256.hash(data: Data(verifier.utf8))))
        let url = ClockService.serverURL.appending(path: "").appending(queryItems: [
            URLQueryItem(name: "iphone", value: "1"),
            URLQueryItem(name: "state", value: state),
            URLQueryItem(name: "challenge", value: challenge)
        ])
        let callback: URL
        do {
            callback = try await session.authenticate(using: url, callbackURLScheme: scheme)
        } catch ASWebAuthenticationSessionError.canceledLogin {
            return
        }
        guard callback.scheme == scheme, callback.host() == "signin",
              let items = URLComponents(url: callback, resolvingAgainstBaseURL: false)?.queryItems,
              items.filter({ $0.name == "state" }).map(\.value) == [state],
              items.filter({ $0.name == "code" }).count == 1,
              let code = items.first(where: { $0.name == "code" })?.value, !code.isEmpty
        else { throw ClockError.signIn }
        try await ClockService.shared.exchange(code: code, verifier: verifier)
    }
}
