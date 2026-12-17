import SwiftUI
import WidgetKit

@main
@MainActor struct Host {
    static func main() {
        if CommandLine.arguments.dropFirst().first == "--refresh" {
            WidgetCenter.shared.reloadAllTimelines()
            return
        }
        let app = NSApplication.shared
        app.setActivationPolicy(.regular)
        let panel = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 360, height: 215),
                             styleMask: [.titled, .closable, .miniaturizable],
                             backing: .buffered, defer: false)
        panel.title = "Tokonomi"
        panel.isReleasedWhenClosed = false
        panel.contentView = NSHostingView(rootView: CompactUsage())
        panel.center()
        panel.makeKeyAndOrderFront(nil)
        app.activate(ignoringOtherApps: true)
        app.run()
    }
}

struct CompactUsage: View {
    var body: some View {
        TimelineView(.periodic(from: .now, by: 60)) { _ in
            VStack(spacing: 12) {
                Spending(family: .systemMedium, entry: Provider().read())
                Link("Open dashboard", destination: URL(string: "http://127.0.0.1:7742")!)
            }.padding().frame(width: 360, height: 215)
        }
    }
}
