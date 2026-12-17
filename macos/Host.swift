import AppKit
import WidgetKit

@main
struct Host {
    static func main() {
        if CommandLine.arguments.dropFirst().first == "--refresh" {
            WidgetCenter.shared.reloadAllTimelines()
        } else {
            NSWorkspace.shared.open(URL(string: "http://127.0.0.1:7742")!)
        }
    }
}
