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

private struct DisplayOptions: Codable, Equatable {
    var period = "30d"
    var showTokens = false

    static var file: URL? {
        snapshotURL?.deletingLastPathComponent().appendingPathComponent("preferences/display.json")
    }

    static func read() -> Self {
        guard let file, let bytes = try? Data(contentsOf: file),
              let options = try? JSONDecoder().decode(Self.self, from: bytes) else { return Self() }
        return options
    }
}

@MainActor
private final class DisplaySettings: ObservableObject {
    @Published var options = DisplayOptions.read()
    @Published var saveFailed = false
    @Published var requestedAt: Date?

    func save() {
        guard options != DisplayOptions.read() else { return }
        do {
            guard let file = DisplayOptions.file else { throw CocoaError(.fileNoSuchFile) }
            try JSONEncoder().encode(options).write(to: file, options: .atomic)
            requestedAt = .now
        } catch {
            options = DisplayOptions.read()
            saveFailed = true
        }
    }

    func waiting(for entry: Usage, at date: Date) -> Bool {
        guard let requestedAt, date.timeIntervalSince(requestedAt) < 60 else { return false }
        return entry.period != options.period || entry.showTokens != options.showTokens
    }
}

private struct CompactUsage: View {
    @StateObject private var settings = DisplaySettings()

    private var displayMenu: some View {
        Menu {
            Picker("Period", selection: $settings.options.period) {
                Text("Today").tag("today")
                Text("Last 7 days").tag("7d")
                Text("Last 30 days").tag("30d")
                Text("This month").tag("month")
            }.pickerStyle(.inline)
            Divider()
            Picker("Show", selection: $settings.options.showTokens) {
                Text("API estimate").tag(false)
                Text("Tokens").tag(true)
            }.pickerStyle(.inline)
        } label: {
            Text("Tokonomi").font(.headline)
        }
        .menuStyle(.borderlessButton)
        .fixedSize()
        .help("Choose the default period and measure for widgets")
        .onChange(of: settings.options) { settings.save() }
        .alert("Couldn’t save widget settings", isPresented: $settings.saveFailed) {
            Button("OK", role: .cancel) {}
        } message: {
            Text("Run the installer again to repair the preferences folder.")
        }
    }

    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.openURL) private var openURL

    private var dashboard: some View {
        Button {
            if let url = Provider().read().localDashboard { openURL(url) }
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
        TimelineView(.periodic(from: .now, by: settings.requestedAt == nil ? 60 : 2)) { context in
            let entry = Provider().read()
            VStack(spacing: 0) {
                HStack(spacing: 10) {
                    displayMenu
                    Spacer()
                    if settings.waiting(for: entry, at: context.date) {
                        Text("Updating…").font(.caption).foregroundStyle(.secondary)
                    } else if entry.date != .distantPast {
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
                    .onChange(of: context.date) {
                        if settings.requestedAt != nil && !settings.waiting(for: entry, at: context.date) {
                            settings.requestedAt = nil
                        }
                    }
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
