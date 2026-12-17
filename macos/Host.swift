import SwiftUI
import WidgetKit

@main
struct Host {
    @MainActor static func main() {
        if CommandLine.arguments.dropFirst().first == "--refresh" {
            WidgetCenter.shared.reloadTimelines(ofKind: "TokonomiUsage")
        } else {
            TokonomiApp.main()
        }
    }
}

private struct TokonomiApp: App {
    var body: some Scene {
        Window("Tokonomi", id: "usage") {
            CompactUsage()
                .background(WindowSurface())
                .ignoresSafeArea()
                .frame(width: 356, height: 170)
        }
        .windowStyle(.hiddenTitleBar)
        .windowResizability(.contentSize)
    }
}

// Keep the native traffic lights, window shadow and dragging behavior.
private struct WindowSurface: NSViewRepresentable {
    final class Surface: NSView {
        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            window?.isOpaque = false
            window?.backgroundColor = .clear
            window?.isMovableByWindowBackground = true
        }
    }

    func makeNSView(context: Context) -> Surface { Surface() }
    func updateNSView(_ view: Surface, context: Context) {}
}

private struct CompactUsage: View {
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.openURL) private var openURL

    private var dashboard: some View {
        Button {
            openURL(URL(string: "http://127.0.0.1:7742")!)
        } label: {
            Image(systemName: "arrow.up.right").font(.system(size: 12, weight: .semibold))
                .frame(width: 18, height: 18)
        }
        .accessibilityLabel("Open dashboard")
        .help("Open the Tokonomi dashboard")
        .keyboardShortcut("o")
        .buttonBorderShape(.circle)
    }

    @ViewBuilder
    private func timestamp(_ date: Date) -> some View {
        if Calendar.current.isDateInToday(date) {
            Text("Updated \(date, style: .time)")
        } else {
            Text("Updated \(date, style: .date)")
        }
    }

    var body: some View {
        TimelineView(.periodic(from: .now, by: 60)) { _ in
            let entry = Provider().read()
            VStack(spacing: 0) {
                HStack(spacing: 10) {
                    Text("Tokonomi").font(.headline)
                    Spacer()
                    if entry.date != .distantPast {
                        timestamp(entry.date)
                            .font(.caption).foregroundStyle(.secondary)
                            .help(entry.date.formatted())
                    }
                    if #available(macOS 26, *) {
                        dashboard.buttonStyle(.glass)
                    } else {
                        dashboard.buttonStyle(.bordered)
                    }
                }
                .padding(.leading, 82).padding(.trailing, 10)
                .frame(height: 36).padding(.bottom, 6)
                Spending(family: .systemMedium, entry: entry)
                    .padding(.horizontal, 20).padding(.bottom, 16)
            }
        }
        // Fill the title bar inset too. NSWindow owns the only rounded edge.
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background {
            if reduceTransparency {
                Color(nsColor: .windowBackgroundColor)
            } else if #available(macOS 26, *) {
                Rectangle()
                    .fill(Color(nsColor: .windowBackgroundColor).opacity(0.48))
                    .glassEffect(.regular, in: .rect)
            } else {
                Rectangle().fill(.regularMaterial)
            }
        }
    }
}
