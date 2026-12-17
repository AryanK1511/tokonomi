import SwiftUI
import WidgetKit
import Charts

struct Tool: Codable, Identifiable {
    let id: String
    let name: String
    let cost: Double
    let icon: Data?
}

struct Usage: TimelineEntry, Codable {
    let date: Date
    let tools: [Tool]
    let partial: Bool

    static let empty = Usage(date: .now, tools: [], partial: false)
}

struct Provider: TimelineProvider {
    func placeholder(in context: Context) -> Usage {
        Usage(date: .now, tools: [
            Tool(id: "claude_code", name: "Claude Code", cost: 86, icon: nil),
            Tool(id: "codex", name: "Codex", cost: 64, icon: nil)
        ], partial: false)
    }

    func read() -> Usage {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .secondsSince1970
        guard let file = snapshotURL, let data = try? Data(contentsOf: file),
              let entry = try? decoder.decode(Usage.self, from: data) else { return .empty }
        return entry
    }

    func getSnapshot(in context: Context, completion: @escaping (Usage) -> Void) {
        completion(context.isPreview ? placeholder(in: context) : read())
    }

    func getTimeline(in context: Context, completion: @escaping (Timeline<Usage>) -> Void) {
        completion(Timeline(entries: [read()], policy: .after(Date().addingTimeInterval(1800))))
    }
}

struct Spending: View {
    let family: WidgetFamily
    let entry: Usage
    let palette: [Color] = [.orange, .teal, .blue, .purple, .pink, .yellow]
    var body: some View {
        let total = entry.tools.reduce(0) { $0 + $1.cost }
        let medium = family == .systemMedium
        VStack(alignment: .leading, spacing: 5) {
            HStack {
                Text("30d · API est.").font(.caption.bold())
                Spacer()
                if entry.partial { Text("Partial").font(.caption2) }
            }
            if entry.tools.isEmpty {
                Text("Refresh Tokonomi").font(.caption)
            } else {
                HStack {
                    if medium && total > 0 {
                        Chart(Array(entry.tools.enumerated()), id: \.element.id) { i, tool in
                            SectorMark(angle: .value("USD", tool.cost), innerRadius: .ratio(0.68),
                                       angularInset: 1)
                                .foregroundStyle(palette[i % palette.count])
                                .accessibilityLabel(tool.name)
                        }.frame(width: 98, height: 98)
                    }
                    VStack(alignment: .leading, spacing: 4) {
                        Text(total, format: .currency(code: "USD")).font(.title2.bold())
                        ForEach(Array(entry.tools.prefix(3).enumerated()), id: \.element.id) { i, tool in
                            HStack(spacing: 4) {
                                Circle().fill(palette[i]).frame(width: 6, height: 6)
                                if let data = tool.icon, let icon = NSImage(data: data) {
                                    Image(nsImage: icon).resizable().scaledToFit().frame(width: 14, height: 14)
                                }
                                Text(tool.name).lineLimit(1)
                                Spacer(minLength: 1)
                                Text(tool.cost, format: .currency(code: "USD")).layoutPriority(1)
                            }.font(.caption2)
                        }
                    }.monospacedDigit().minimumScaleFactor(0.7)
                }
                Text(entry.date, style: .relative).font(.caption2).foregroundStyle(.secondary)
            }
        }
    }
}

#if WIDGET
struct WidgetContent: View {
    @Environment(\.widgetFamily) var family
    let entry: Usage
    var body: some View {
        Spending(family: family, entry: entry).containerBackground(.background, for: .widget)
    }
}

@main
struct TokonomiWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: "TokonomiUsage", provider: Provider()) { entry in
            WidgetContent(entry: entry)
        }
        .configurationDisplayName("Tokonomi")
        .description("Estimated API value by tool over the last 30 days.")
        .supportedFamilies([.systemSmall, .systemMedium])
    }
}
#endif
