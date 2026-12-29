import Foundation
import Darwin

// A sandboxed extension's homeDirectoryForCurrentUser points at its container.
var snapshotURL: URL? {
    guard let home = getpwuid(getuid())?.pointee.pw_dir else { return nil }
    return URL(fileURLWithPath: String(cString: home))
        .appendingPathComponent(".local/share/tokonomi-widget/usage.json")
}
