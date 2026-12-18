import SwiftUI
import WidgetKit

struct Tool: Codable, Identifiable {
    let id: String
    let name: String
    let cost: Double
    var tokens: Double?
    var unavailable: Bool?
    var partial: Bool?
    var overflow: Int?

    func value(_ useTokens: Bool) -> Double { useTokens ? tokens ?? 0 : cost }
}

struct PeriodUsage: Codable {
    let tools: [Tool]
    let partial: Bool
    var warning: String?
}

struct Usage: Codable {
    let date: Date
    let tools: [Tool]
    let partial: Bool
    var warning: String?
    var period: String?
    var showTokens: Bool?
    var dashboardURL: String?
    var periods: [String: PeriodUsage]?

    var catalog: [String: String]?

    // Keep recent IDs for older snapshots and tools no longer registered.
    var toolNames: [String: String] {
        var names = [String: String]()
        for group in (periods ?? [:]).values {
            for tool in group.tools { names[tool.id] = tool.name }
        }
        for tool in tools { names[tool.id] = tool.name }
        return names.merging(catalog ?? [:]) { _, canonical in canonical }
    }

    func selected(period override: String?, tokens: Bool?, toolIDs: Set<String> = []) -> Usage {
        let key = override ?? period ?? "30d"
        let metric = tokens ?? useTokens
        let result: PeriodUsage
        if key == (period ?? "30d") {
            result = PeriodUsage(tools: tools, partial: partial, warning: warning)
        } else if let stored = periods?[key] {
            result = stored
        } else {
            return .empty
        }
        let rows = result.tools.filter { toolIDs.isEmpty || toolIDs.contains($0.id) }
        let incomplete = toolIDs.isEmpty ? result.partial : rows.contains {
            $0.unavailable == true || ($0.partial ?? result.partial)
        }
        return Usage(date: date, tools: rows.sorted { $0.value(metric) > $1.value(metric) },
                     partial: incomplete, warning: result.warning, period: key,
                     showTokens: metric, dashboardURL: dashboardURL)
    }

    var localDashboard: URL? {
        guard let url = URL(string: dashboardURL ?? "http://127.0.0.1:7742"),
              url.scheme == "http", ["localhost", "127.0.0.1", "::1", "[::1]"].contains(url.host ?? ""),
              url.user == nil, url.password == nil, url.query == nil, url.fragment == nil,
              url.path.isEmpty || url.path == "/" else { return nil }
        return url
    }

    var useTokens: Bool { showTokens == true }

    var periodName: String {
        switch period {
        case "today": return "Today"
        case "month": return "This month"
        case "7d": return "Last 7 days"
        default: return "Last 30 days"
        }
    }

    var measure: String {
        if useTokens { return "Tokens" }
        return partial ? "Partial estimate" : "API estimate"
    }

    var notice: String? {
        if date != .distantPast && date.timeIntervalSinceNow < -3600 { return "Update overdue" }
        return warning
    }

    static let empty = Usage(date: .distantPast, tools: [], partial: false)
}

struct SizedUsage: TimelineEntry {
    let usage: Usage
    let displaySize: CGSize
    var date: Date { usage.date }
}

struct Provider {
    func read() -> Usage {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .secondsSince1970
        guard let file = snapshotURL, let data = try? Data(contentsOf: file),
              let entry = try? decoder.decode(Usage.self, from: data) else { return .empty }
        return entry
    }

}

#if WIDGET
import AppIntents

enum WidgetPeriod: String, AppEnum {
    case automatic, today, week = "7d", thirtyDays = "30d", month
    static let typeDisplayRepresentation: TypeDisplayRepresentation = "Period"
    static let caseDisplayRepresentations: [Self: DisplayRepresentation] = [
        .automatic: "Use App Setting", .today: "Today", .week: "Last 7 days",
        .thirtyDays: "Last 30 days", .month: "This month"
    ]
}

enum WidgetMeasure: String, AppEnum {
    case automatic, dollars, tokens
    static let typeDisplayRepresentation: TypeDisplayRepresentation = "Measure"
    static let caseDisplayRepresentations: [Self: DisplayRepresentation] = [
        .automatic: "Use App Setting", .dollars: "API estimate (USD)", .tokens: "Tokens"
    ]
}

struct WidgetTool: AppEntity {
    static let typeDisplayRepresentation: TypeDisplayRepresentation = "Tool"
    static let defaultQuery = Query()
    let id: String
    let name: String
    var displayRepresentation: DisplayRepresentation { DisplayRepresentation(title: "\(name)") }

    struct Query: EntityQuery {
        func entities(for identifiers: [String]) async throws -> [WidgetTool] {
            // Keep saved IDs resolvable when a tool ages out of every window.
            let names = Provider().read().toolNames
            return identifiers.map { id in
                WidgetTool(id: id, name: names[id] ?? id.replacingOccurrences(of: "_", with: " ").capitalized)
            }
        }

        func suggestedEntities() async throws -> [WidgetTool] {
            Provider().read().toolNames.map { WidgetTool(id: $0.key, name: $0.value) }
                .sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
        }
    }
}

struct UsageIntent: WidgetConfigurationIntent {
    static let title: LocalizedStringResource = "Tokonomi"
    @Parameter(title: "Period", default: .automatic) var period: WidgetPeriod
    @Parameter(title: "Show", default: .automatic) var measure: WidgetMeasure
    @Parameter(title: "Tools", description: "Leave empty to show all tools.")
    var tools: [WidgetTool]?
}

extension Provider: AppIntentTimelineProvider {
    func placeholder(in context: Context) -> SizedUsage {
        let sample = [("claude_code", "Claude Code", 84.25), ("codex", "Codex", 54.30),
                      ("antigravity", "Antigravity", 16.45)]
        let usage = Usage(date: .now, tools: sample.map { id, name, cost in
            Tool(id: id, name: name, cost: cost)
        }, partial: false)
        return SizedUsage(usage: usage, displaySize: context.displaySize)
    }

    func snapshot(for configuration: UsageIntent, in context: Context) async -> SizedUsage {
        if context.isPreview { return placeholder(in: context) }
        let usage = read().selected(
            period: configuration.period == .automatic ? nil : configuration.period.rawValue,
            tokens: configuration.measure == .automatic ? nil : configuration.measure == .tokens,
            toolIDs: Set((configuration.tools ?? []).map(\.id))
        )
        return SizedUsage(usage: usage, displaySize: context.displaySize)
    }

    func timeline(for configuration: UsageIntent, in context: Context) async -> Timeline<SizedUsage> {
        let entry = await snapshot(for: configuration, in: context)
        return Timeline(entries: [entry], policy: .after(Date().addingTimeInterval(1800)))
    }
}
#endif

private extension Tool {
    func spokenAmount(tokens: Bool) -> String {
        if tokens { return "\(value(true).formatted()) tokens" }
        return unavailable == true ? "Price unavailable" : cost.formatted(.currency(code: "USD"))
    }

    var shortName: String {
        switch id {
        case "claude_code": return "Claude"
        case "codex": return "Codex"
        case "copilot_cli": return "Copilot"
        case "gemini_cli": return "Gemini"
        case "kimi_code": return "Kimi"
        case "hermes": return "Hermes"
        default: return name
        }
    }

    var color: Color {
        switch id {
        case "claude_code": return Color(red: 0.94, green: 0.49, blue: 0.33)
        case "codex": return Color(red: 0.38, green: 0.49, blue: 1)
        case "antigravity": return Color(red: 0.12, green: 0.76, blue: 0.58)
        case "warp": return .indigo
        case "copilot_cli": return .orange
        default:
            let palette: [Color] = [.pink, .purple, .teal, .yellow, .cyan]
            let index = id.utf8.reduce(0) { ($0 + Int($1)) % palette.count }
            return palette[index]
        }
    }
}

private struct ToolLogo: View {
    let tool: Tool
    let size: CGFloat
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        Group {
            if tool.id.range(of: "^[a-z0-9_-]+$", options: .regularExpression) != nil,
               let url = Bundle.main.url(forResource: tool.id, withExtension: "png", subdirectory: "ToolLogos"),
               let image = NSImage(contentsOf: url) {
                let monochrome = ["cline", "copilot_cli", "goose", "grok_build", "hermes",
                                  "kilo_code", "opencode", "pi", "roo_code"].contains(tool.id)
                let logo = Image(nsImage: image).renderingMode(monochrome ? .template : .original).resizable()
                if #available(macOS 15, *) {
                    logo.widgetAccentedRenderingMode(.desaturated).scaledToFit()
                } else {
                    logo.scaledToFit()
                }
            } else {
                Text(String(tool.name.prefix(2)).uppercased())
                    .font(.system(size: size * 0.45, weight: .bold, design: .rounded))
                    .lineLimit(1).minimumScaleFactor(0.6)
                    .frame(width: size, height: size)
                    .background(tool.color.opacity(0.22), in: RoundedRectangle(cornerRadius: size * 0.24))
            }
        }
        .foregroundStyle(.primary)
        .padding(scheme == .dark && tool.id == "kimi_code" ? size * 0.09 : 0)
        .frame(width: size, height: size)
        .background {
            if scheme == .dark && tool.id == "kimi_code" {
                RoundedRectangle(cornerRadius: size * 0.22).fill(.white)
            }
        }
        .accessibilityHidden(true)
    }
}

private struct Amount: View {
    let value: Double
    let size: CGFloat
    let tokens: Bool
    var unavailable = false
    var compact = false

    var body: some View {
        Group {
            if unavailable && !tokens {
                Text("—").accessibilityLabel("Price unavailable")
            } else if tokens {
                Text(value, format: .number.notation(.compactName).precision(.significantDigits(1...(compact ? 3 : 4))))
                    .accessibilityLabel(Text("\(value.formatted(.number)) tokens"))
            } else if value >= (compact ? 1_000 : 100_000) {
                let amount = value.formatted(.number.notation(.compactName)
                    .precision(.significantDigits(1...(compact ? 3 : 4))))
                Text(verbatim: "$" + amount)
                    .accessibilityLabel(Text(value, format: .currency(code: "USD")))
            } else {
                Text(value, format: .currency(code: "USD").presentation(.narrow))
            }
        }
            .font(.system(size: size, weight: .semibold, design: .rounded))
            .foregroundStyle(.primary).monospacedDigit().lineLimit(1).minimumScaleFactor(0.62)
    }
}

private struct AllocationRing: View {
    let tools: [Tool]
    let total: Double
    let diameter: CGFloat
    let useTokens: Bool
    @Environment(\.widgetRenderingMode) private var mode

    private var segmentColors: [Color] {
        let palette: [Color] = [.indigo, .orange, .mint, .pink, .cyan, .yellow, .purple, .brown, .teal]
        var used: [Color] = []
        for tool in tools {
            let preferred = tool.overflow == nil ? tool.color : Color.secondary
            let alternate = palette.first { !used.contains($0) && $0 != preferred }
            used.append(used.contains(preferred) ? alternate ?? preferred : preferred)
        }
        return used
    }

    var body: some View {
        let colors = segmentColors
        let width = diameter * 0.09
        ZStack {
            if total <= 0 {
                Circle().stroke(.quaternary, lineWidth: width)
            } else {
                ForEach(tools.indices, id: \.self) { i in
                    let start = tools.prefix(i).reduce(0) { $0 + $1.value(useTokens) } / total
                    let share = tools[i].value(useTokens) / total
                    let gap = share >= 1 ? 0 : min(share / 5, 0.0035)
                    if share > 0 {
                        let arc = Circle().trim(from: start + gap, to: start + share - gap)
                        if mode == .fullColor {
                            arc.stroke(colors[i].gradient, lineWidth: width)
                        } else {
                            arc.stroke(.primary, lineWidth: width)
                                .opacity(1 - 0.27 * Double(i % 3))
                        }
                    }
                }
            }
        }
        .padding(width / 2).rotationEffect(.degrees(-90))
        .accessibilityHidden(true)
    }
}

struct Spending: View {
    let family: WidgetFamily
    let entry: Usage
    var contentSize: CGSize?

    static func slots(_ tools: [Tool], family: WidgetFamily) -> [Tool] {
        let limit = family == .systemSmall ? 6 : 9
        guard tools.count > limit else { return tools }
        let rest = tools.dropFirst(limit - 1)
        let other = Tool(id: "+overflow", name: String(localized: "\(rest.count) more tools"),
                         cost: rest.reduce(0) { $0 + $1.cost },
                         tokens: rest.reduce(0) { $0 + ($1.tokens ?? 0) },
                         unavailable: rest.allSatisfy { $0.unavailable == true }, overflow: rest.count)
        return Array(tools.prefix(limit - 1)) + [other]
    }

    private func grid(_ tools: [Tool], size: CGSize) -> some View {
        let small = family == .systemSmall
        let columns = small || tools.count <= 6 ? 2 : 3
        let rows = (tools.count + columns - 1) / columns
        let width = size.width / CGFloat(columns)
        let height = size.height / CGFloat(rows)
        let icon = max(1, small ? min(height * 0.68, width * 0.31) : min(height - 17, 32))
        return VStack(spacing: 0) {
            ForEach(0..<rows, id: \.self) { row in
                HStack(spacing: 0) {
                    ForEach(0..<columns, id: \.self) { column in
                        let index = row * columns + column
                        if index < tools.count {
                            let tool = tools[index]
                            let layout = small ? AnyLayout(HStackLayout(spacing: 3)) : AnyLayout(VStackLayout(spacing: 1))
                            layout {
                                if let count = tool.overflow {
                                    Text("+\(count)").font(.system(size: icon * 0.54, weight: .bold, design: .rounded))
                                        .lineLimit(1).minimumScaleFactor(0.55)
                                        .frame(width: icon, height: icon)
                                        .background(.quaternary, in: RoundedRectangle(cornerRadius: icon * 0.28))
                                } else {
                                    ToolLogo(tool: tool, size: icon)
                                }
                                Amount(value: tool.value(entry.useTokens), size: small ? 11 : 12,
                                       tokens: entry.useTokens, unavailable: tool.unavailable == true, compact: true)
                            }
                            .frame(width: width - 4, height: height, alignment: small ? .leading : .center)
                            .padding(.horizontal, 2)
                            .accessibilityElement(children: .combine)
                            .accessibilityLabel(Text(tool.name))
                            .accessibilityValue(Text(tool.spokenAmount(tokens: entry.useTokens)))
                            .help(tool.name)
                        }
                    }
                }
            }
        }.frame(width: size.width, height: size.height)
    }

    var body: some View {
        if entry.tools.isEmpty {
            VStack(spacing: 6) {
                Image(systemName: "chart.pie").font(.title2).foregroundStyle(.secondary)
                if entry.date == .distantPast {
                    Text("Usage unavailable").font(.headline)
                    Text("Open the dashboard to check usage.").font(.caption)
                } else {
                    Text(entry.notice ?? "No usage · \(entry.periodName)").font(.headline)
                }
            }.multilineTextAlignment(.center).frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if let contentSize {
            breakdown(size: contentSize)
        } else {
            GeometryReader { proxy in
                breakdown(size: proxy.size)
            }
            .help(Text("\(entry.measure). Updated \(entry.date.formatted())."))
        }
    }

    private func breakdown(size: CGSize) -> some View {
        let tools = Self.slots(entry.tools, family: family)
        let tokens = entry.useTokens
        let total = tools.reduce(0) { $0 + $1.value(tokens) }
        let unavailable = tools.allSatisfy { $0.unavailable == true }
        return Group {
            if family == .systemSmall {
                VStack(alignment: .leading, spacing: 0) {
                    let label = size.width < 140 && entry.partial && !tokens ? "Partial USD" : entry.measure
                    Text(entry.notice ?? "\(entry.periodName) · \(label)")
                        .font(.system(size: 11, weight: .medium)).foregroundStyle(.secondary)
                        .lineLimit(1).minimumScaleFactor(0.8)
                    Amount(value: total, size: 25, tokens: tokens, unavailable: unavailable).widgetAccentable()
                    Spacer(minLength: 2)
                    if tools.count > 3 {
                        grid(tools, size: CGSize(width: size.width, height: size.height - 46))
                    } else {
                        ForEach(tools) { tool in
                            HStack(spacing: 3) {
                                ToolLogo(tool: tool, size: min(24, size.height * 0.17))
                                Text(tool.shortName).accessibilityLabel(Text(tool.name))
                                    .font(.system(size: 11, weight: .medium))
                                    .lineLimit(1).minimumScaleFactor(0.8)
                                Spacer(minLength: 0)
                                Amount(value: tool.value(tokens), size: 12, tokens: tokens, unavailable: tool.unavailable == true)
                                    .frame(maxWidth: !tokens && tool.cost >= 1000 ? size.width * 0.44 : nil, alignment: .trailing)
                                    .layoutPriority(1)
                            }
                            .frame(maxHeight: (size.height - 44) / 3)
                            .accessibilityElement(children: .combine)
                        }
                    }
                    if tools.count < 3 { Spacer(minLength: 0) }
                }.frame(width: size.width, height: size.height)
            } else {
                let diameter = min(size.height, size.width * 0.46)
                HStack(spacing: size.width * 0.077) {
                    ZStack {
                        AllocationRing(tools: tools, total: total, diameter: diameter, useTokens: tokens)
                        VStack(spacing: 2) {
                            Text(entry.notice ?? entry.periodName).lineLimit(1).minimumScaleFactor(0.75)
                            Amount(value: total, size: diameter * 0.175, tokens: tokens, unavailable: unavailable).widgetAccentable()
                            Text(entry.measure)
                                .lineLimit(1).minimumScaleFactor(0.85)
                        }
                        .font(.system(size: diameter * 0.083, weight: .medium))
                        .foregroundStyle(.secondary)
                        .frame(width: diameter * 0.70)
                        .accessibilityElement(children: .combine)
                    }.frame(width: diameter, height: diameter)
                    if tools.count > 3 {
                        grid(tools, size: CGSize(width: size.width - diameter - size.width * 0.077, height: size.height))
                    } else {
                        VStack(spacing: 0) {
                            ForEach(tools) { tool in
                                HStack(spacing: 10) {
                                    ToolLogo(tool: tool, size: diameter * 0.26)
                                    VStack(alignment: .leading, spacing: 0) {
                                        Text(tool.name).font(.system(size: 12, weight: .medium)).minimumScaleFactor(0.85)
                                            .foregroundStyle(.secondary).lineLimit(1)
                                        Amount(value: tool.value(tokens), size: diameter * 0.123, tokens: tokens, unavailable: tool.unavailable == true)
                                    }
                                }
                                .frame(maxWidth: .infinity, maxHeight: diameter / 3, alignment: .leading)
                                .accessibilityElement(children: .combine)
                            }
                        }
                    }
                }.frame(width: size.width, height: size.height)
            }
        }
    }
}

#if WIDGET
struct WidgetContent: View {
    @Environment(\.widgetFamily) var family
    let entry: SizedUsage

    var body: some View {
        // Lay out both desktop appearances at the size supplied by WidgetKit.
        let inset: CGFloat = family == .systemSmall ? 12 : 14
        let size = CGRect(origin: .zero, size: entry.displaySize).insetBy(dx: inset, dy: inset).size
        Spending(family: family, entry: entry.usage, contentSize: size)
            .padding(inset)
            .containerBackground(.fill.tertiary, for: .widget)
    }
}

@main
struct TokonomiWidget: Widget {
    var body: some WidgetConfiguration {
        AppIntentConfiguration(kind: "TokonomiUsage", intent: UsageIntent.self, provider: Provider()) { entry in
            WidgetContent(entry: entry)
        }
        .contentMarginsDisabled()
        .configurationDisplayName("Tokonomi")
        .description("See tokens or API estimates by tool. Edit each widget to choose tools, period and measure.")
        .supportedFamilies([.systemSmall, .systemMedium])
    }
}
#endif
