import SwiftUI

private struct DialFace: View {
    let hours: Int

    var body: some View {
        ZStack {
            Circle()
                .fill(LinearGradient(colors: [.white.opacity(0.075), .white.opacity(0.014)],
                                     startPoint: .top, endPoint: .bottom))
                .overlay(Circle().stroke(.white.opacity(0.13), lineWidth: 1))
            ForEach(0..<48, id: \.self) { tick in
                let major = tick.isMultiple(of: 48 / hours)
                Capsule()
                    .fill(major ? Color.clockAmber : .white.opacity(0.22))
                    .frame(width: major ? 2 : 1, height: major ? 10 : 5)
                    .frame(maxHeight: .infinity, alignment: .top)
                    .padding(11)
                    .rotationEffect(.degrees(Double(tick) * 7.5))
            }
        }
        .accessibilityHidden(true)
    }
}

struct ClockMark: View {
    var body: some View {
        ZStack {
            DialFace(hours: 12)
            Capsule().frame(width: 6, height: 46).offset(y: -22)
            Capsule().frame(width: 7, height: 32).offset(y: -15).rotationEffect(.degrees(150))
            Circle().frame(width: 12)
        }
        .foregroundStyle(Color.clockAmber)
        .frame(width: 164, height: 164)
        .background(Circle().fill(Color.clockAmber.opacity(0.1)).blur(radius: 48))
        .accessibilityHidden(true)
    }
}

struct SessionDial: View {
    @Environment(\.dynamicTypeSize) private var textSize
    let session: PhoneSession?

    var body: some View {
        if textSize.isAccessibilitySize {
            elapsed.padding(.vertical, 16)
        } else {
            ZStack {
                DialFace(hours: 8)
                if let session {
                    TimelineView(.everyMinute) { context in
                        let elapsed = session.elapsed(at: context.date)
                        let total = session.deadline.timeIntervalSince(session.shiftStart)
                        Circle()
                            .trim(from: 0, to: max(0.001, min(1, elapsed / total)))
                            .stroke(Color.clockAmber, style: StrokeStyle(lineWidth: 4, lineCap: .round))
                            .rotationEffect(.degrees(-90))
                            .shadow(color: .clockAmber.opacity(0.4), radius: 7)
                    }
                    .accessibilityHidden(true)
                }
                elapsed.padding(.horizontal, 26)
            }
            .aspectRatio(1, contentMode: .fit)
            .frame(maxWidth: 256)
        }
    }

    private var elapsed: some View {
        VStack(spacing: 8) {
            HStack(spacing: 7) {
                Circle().fill(session == nil ? Color.secondary : .clockAmber).frame(width: 7)
                Text(session == nil ? "Clocked out" : session?.paused == true ? "On break" : "Clocked in")
            }
            .font(.subheadline.weight(.semibold))
            .foregroundStyle(session == nil ? Color.secondary : .clockAmber)
            Group {
                if let session {
                    if session.paused {
                        Text(Duration.seconds(session.elapsed(at: .now)), format: .time(pattern: .hourMinuteSecond))
                    } else {
                        Text(timerInterval: session.timerStart...max(session.timerStart, session.deadline), countsDown: false)
                    }
                } else {
                    Text(verbatim: "0:00:00")
                }
            }
            .font(.system(size: 50, weight: .medium, design: .rounded))
            .monospacedDigit()
            .lineLimit(1)
            .minimumScaleFactor(0.45)
            .multilineTextAlignment(.center)
            if let session {
                Text("Since \(session.shiftStart, style: .time)")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
            }
        }
    }
}
