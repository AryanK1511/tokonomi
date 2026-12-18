import Foundation

@main
struct CompanionChecks {
    static func main() {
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
        usage.dashboardURL = "http://[::1]:9000"
        precondition(usage.localDashboard?.port == 9000)
        usage.dashboardURL = "http://localhost@invalid.example"
        precondition(usage.localDashboard == nil)
    }
}
