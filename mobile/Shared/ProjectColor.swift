import SwiftUI

extension Color {
    static let clockAmber = Color(red: 0.96, green: 0.65, blue: 0.235)
    static let clockInk = Color(red: 0.04, green: 0.043, blue: 0.063)

    static func project(_ hex: String?) -> Color {
        guard let hex, hex.count == 7, hex.first == "#",
              let rgb = UInt32(hex.dropFirst(), radix: 16) else { return .clockAmber }
        return Color(red: Double(rgb >> 16) / 255, green: Double((rgb >> 8) & 255) / 255,
                     blue: Double(rgb & 255) / 255)
    }
}
