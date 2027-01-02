// Gives the widgets what they show. The Rust side calls this by name (src/widget.rs),
// as only Swift can ask for widgets to be drawn again.

import Foundation
import WidgetKit

@objc(CompanionWidgets)
final class CompanionWidgets: NSObject {
    /// Have the widgets show `tasks`, or nothing if it's empty. False if it couldn't be kept.
    @objc static func show(_ tasks: String) -> Bool {
        let data = Data(tasks.utf8)
        if data == WidgetStore.load() ?? Data() { return true }
        guard WidgetStore.save(data) else { return false }
        WidgetCenter.shared.reloadAllTimelines()
        return true
    }
}
