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
        usage.dashboardURL = "http://[::1]:9000"
        precondition(usage.localDashboard?.port == 9000)
        usage.dashboardURL = "http://localhost@invalid.example"
        precondition(usage.localDashboard == nil)
    }
}
