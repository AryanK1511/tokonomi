import Foundation
import WidgetKit

@main
struct CompanionChecks {
    @MainActor static func main() {
        for family in [WidgetFamily.systemSmall, .systemMedium] {
            let limit = family == .systemSmall ? 6 : 9
            for count in Array(0...19) + [100, 1_000] {
                let tools = (0..<count).map { index in
                    Tool(id: "tool_\(index)", name: "Tool \(index)", cost: Double(count - index),
                         tokens: Double(index + 1), unavailable: index >= limit - 1)
                }
                let slots = Spending.slots(tools, family: family)
                precondition(slots.count == min(count, limit))
                for metric in [false, true] {
                    let total = tools.reduce(0) { $0 + $1.value(metric) }
                    precondition(slots.reduce(0) { $0 + $1.value(metric) } == total)
                }
                if count > limit {
                    precondition(slots.last?.overflow == count - limit + 1)
                    precondition(slots.last?.unavailable == true)
                    precondition(slots.dropLast().map(\.id) == tools.prefix(limit - 1).map(\.id))
                } else {
                    precondition(slots.map(\.id) == tools.map(\.id))
                }
            }
        }
        var usage = Usage(date: Date(timeIntervalSinceNow: -3601), tools: [], partial: true)
        precondition(usage.notice == "Update overdue")
        precondition(usage.measure == "Partial estimate")
        precondition(usage.periodName == "Last 30 days")
        usage.period = "7d"
        usage.showTokens = true
        precondition(usage.periodName == "Last 7 days" && usage.measure == "Tokens")
        // An older snapshot must never show the app's totals under another period.
        precondition(usage.selected(period: "today", tokens: nil).date == .distantPast)
        let items = [Tool(id: "a", name: "A", cost: 3, tokens: 2),
                     Tool(id: "b", name: "B", cost: 1, tokens: 8)]
        usage.periods = ["today": PeriodUsage(tools: items, partial: false)]
        let first = usage.selected(period: "today", tokens: nil)
        let second = usage.selected(period: "today", tokens: false)
        precondition(first.periodName == "Today" && first.tools.first?.id == "b")
        precondition(second.measure == "API estimate" && second.tools.first?.id == "a")
        precondition(usage.selected(period: nil, tokens: false).measure == "Partial estimate")
        let inherited = usage.selected(period: nil, tokens: nil)
        precondition(inherited.periodName == "Last 7 days" && inherited.useTokens)
        let mixed = [
            Tool(id: "a", name: "A", cost: 3, tokens: 2, partial: false),
            Tool(id: "b", name: "B", cost: 1, tokens: 8, partial: false),
            Tool(id: "c", name: "C", cost: 20, tokens: 99, partial: true),
            Tool(id: "d", name: "D", cost: 0, tokens: 50, unavailable: true)
        ]
        usage.periods = ["month": PeriodUsage(tools: mixed, partial: true)]
        precondition(usage.toolNames.count == 4)
        usage.catalog = ["a": "Canonical A", "idle": "Idle Tool"]
        precondition(usage.toolNames["a"] == "Canonical A")
        precondition(usage.toolNames["idle"] == "Idle Tool" && usage.toolNames.count == 5)
        precondition(usage.selected(period: "month", tokens: false, toolIDs: ["idle"]).tools.isEmpty)
        precondition(usage.selected(period: "month", tokens: false, toolIDs: ["idle", "a"]).tools.count == 1)
        let subset = usage.selected(period: "month", tokens: false, toolIDs: ["a", "b"])
        precondition(subset.tools.map(\.id) == ["a", "b"] && !subset.partial)
        precondition(subset.tools.reduce(0) { $0 + $1.cost } == 4)
        let tokens = usage.selected(period: "month", tokens: true, toolIDs: ["a", "b"])
        precondition(tokens.tools.map(\.id) == ["b", "a"])
        precondition(tokens.tools.reduce(0) { $0 + $1.value(true) } == 10)
        for id in ["c", "d"] {
            precondition(usage.selected(period: "month", tokens: false, toolIDs: [id]).partial)
        }
        precondition(usage.selected(period: "month", tokens: nil, toolIDs: []).tools.count == 4)
        let absent = usage.selected(period: "month", tokens: nil, toolIDs: ["missing"])
        precondition(absent.tools.isEmpty && absent.date == usage.date)
        usage.dashboardURL = "http://[::1]:9000"
        precondition(usage.localDashboard?.port == 9000)
        usage.dashboardURL = "http://localhost@invalid.example"
        precondition(usage.localDashboard == nil)
    }
}
