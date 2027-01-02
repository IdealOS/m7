// The Home Screen and Lock Screen widgets: the open to-dos of a list.
//
// They show what the app last gave them (Shared/WidgetTasks.swift), which has the days to
// come too, so Today moves on at midnight without the app. A tap opens the to-do there.

import AppIntents
import SwiftUI
import WidgetKit

@main
struct CompanionWidgetBundle: WidgetBundle {
    var body: some Widget {
        TasksWidget()
    }
}

struct TasksWidget: Widget {
    var body: some WidgetConfiguration {
        AppIntentConfiguration(kind: "tasks", intent: ChooseList.self, provider: Provider()) { entry in
            TasksView(entry: entry)
        }
        .configurationDisplayName("Tasks")
        .description("Your open tasks in Today, Inbox or Anytime.")
        .supportedFamilies([
            .systemSmall, .systemMedium, .systemLarge, .accessoryCircular, .accessoryRectangular, .accessoryInline,
        ])
    }
}

// MARK: - Which list

enum TaskList: String, AppEnum {
    case today, inbox, anytime

    static let typeDisplayRepresentation: TypeDisplayRepresentation = "List"
    static let caseDisplayRepresentations: [TaskList: DisplayRepresentation] = [
        .today: "Today", .inbox: "Inbox", .anytime: "Anytime",
    ]

    var name: String {
        switch self {
        case .today: "Today"
        case .inbox: "Inbox"
        case .anytime: "Anytime"
        }
    }

    var icon: String {
        switch self {
        case .today: "sun.max"
        case .inbox: "tray"
        case .anytime: "square.stack.3d.up"
        }
    }

    var nothing: String {
        switch self {
        case .today: "Nothing left for today"
        case .inbox: "Your inbox is empty"
        case .anytime: "No open tasks"
        }
    }
}

struct ChooseList: WidgetConfigurationIntent {
    static let title: LocalizedStringResource = "Choose a List"

    @Parameter(title: "List", default: .today)
    var list: TaskList
}

// MARK: - What it shows, and when

struct Task: Identifiable {
    var id: String
    var title: String
    var project: String?
    var late = false
}

struct Entry: TimelineEntry {
    var date: Date
    var list: TaskList
    /// Nil if the app has given nothing, as before it's first opened.
    var tasks: (count: Int, first: [Task])?

    var url: URL? { URL(string: "moxon-companion://\(list.rawValue)") }

    func url(of task: Task) -> URL {
        var url = URLComponents()
        (url.scheme, url.host, url.path) = ("moxon-companion", list.rawValue, "/\(task.id)")
        return url.url!
    }

    /// Made up, for the gallery of widgets.
    static func sample(_ list: TaskList) -> Entry {
        let first = [
            Task(id: "1", title: "Water the plants"),
            Task(id: "2", title: "Book the cabin", project: "Summer trip"),
            Task(id: "3", title: "Call the dentist"),
            Task(id: "4", title: "Return library books"),
        ]
        return Entry(date: .now, list: list, tasks: (first.count, first))
    }
}

struct Provider: AppIntentTimelineProvider {
    func placeholder(in context: Context) -> Entry { .sample(.today) }

    func snapshot(for choice: ChooseList, in context: Context) async -> Entry {
        let now = entries(choice.list)[0]
        return context.isPreview && now.tasks?.first.isEmpty != false ? .sample(choice.list) : now
    }

    /// One entry for each day. The app asks for a new timeline when a to-do changes.
    func timeline(for choice: ChooseList, in context: Context) async -> Timeline<Entry> {
        Timeline(entries: entries(choice.list), policy: .never)
    }

    private func entries(_ list: TaskList) -> [Entry] {
        let now = Date.now
        guard let data = WidgetStore.load(), let given = try? JSONDecoder().decode(WidgetTasks.self, from: data)
        else { return [Entry(date: now, list: list)] }
        // Today's is the last that has started: after a week unopened, the last there is.
        let days = given.days.compactMap { day in start(of: day.day).map { (start: $0, day: day) } }
        let current = days.lastIndex { $0.start <= now } ?? 0
        let entries = days.dropFirst(current).map { start, day in
            Entry(date: max(start, now), list: list, tasks: tasks(list, on: day, of: given))
        }
        return entries.isEmpty ? [Entry(date: now, list: list)] : entries
    }

    private func tasks(_ list: TaskList, on day: WidgetTasks.Day, of given: WidgetTasks) -> (Int, [Task]) {
        let listing = switch list {
        case .today: day.today
        case .inbox: day.inbox
        case .anytime: day.anytime
        }
        let first = listing.first.compactMap { id in
            given.todos[id].map { todo in
                Task(id: id, title: todo.title, project: todo.project, late: todo.deadline.map { $0 < day.day } ?? false)
            }
        }
        return (listing.count, first)
    }

    /// When day "2027-01-02" starts here.
    private func start(of day: String) -> Date? {
        let parts = day.split(separator: "-").compactMap { Int($0) }
        guard parts.count == 3 else { return nil }
        return Calendar(identifier: .gregorian)
            .date(from: DateComponents(year: parts[0], month: parts[1], day: parts[2]))
    }
}

// MARK: - How it looks

struct TasksView: View {
    @Environment(\.widgetFamily) private var family
    var entry: Entry

    var body: some View {
        Group {
            switch family {
            case .accessoryCircular: RoundCount(entry: entry)
            case .accessoryInline: Line(entry: entry)
            case .accessoryRectangular: LockScreenList(entry: entry)
            case .systemSmall: HomeScreenList(entry: entry, rows: 4, small: true)
            case .systemMedium: HomeScreenList(entry: entry, rows: 4)
            default: HomeScreenList(entry: entry, rows: 10)
            }
        }
        .widgetURL(entry.url)
        .containerBackground(.background, for: .widget)
    }
}

/// How many there are, which says nothing about them.
private struct RoundCount: View {
    var entry: Entry

    var body: some View {
        ZStack {
            AccessoryWidgetBackground()
            VStack(spacing: 0) {
                Image(systemName: entry.list.icon).font(.caption)
                Text(entry.tasks.map { "\($0.count)" } ?? "–")
                    .font(.title2.weight(.semibold))
                    .minimumScaleFactor(0.6)
            }
            .widgetAccentable()
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(entry.list.name): \(entry.tasks.map { "\($0.count) tasks" } ?? "not known")")
    }
}

private struct Line: View {
    var entry: Entry

    var body: some View {
        Label(entry.tasks.map { "\(entry.list.name): \($0.count)" } ?? "Open Companion", systemImage: entry.list.icon)
    }
}

private struct LockScreenList: View {
    var entry: Entry

    var body: some View {
        VStack(alignment: .leading, spacing: 1) {
            HStack(spacing: 4) {
                Label(entry.list.name, systemImage: entry.list.icon).widgetAccentable()
                Spacer(minLength: 0)
                if let count = entry.tasks?.count, count > 0 { Text("\(count)") }
            }
            .font(.headline)
            if let tasks = entry.tasks, !tasks.first.isEmpty {
                ForEach(tasks.first.prefix(2)) { Text($0.title).privacySensitive() }
            } else {
                Text(entry.tasks == nil ? "Open Companion once" : entry.list.nothing).foregroundStyle(.secondary)
            }
            Spacer(minLength: 0)
        }
        .lineLimit(1)
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

private struct HomeScreenList: View {
    var entry: Entry
    var rows: Int
    /// The whole of a small one is a single thing to tap.
    var small = false

    private static let accent = Color("WidgetAccent")

    var body: some View {
        VStack(alignment: .leading, spacing: 7) {
            HStack(spacing: 5) {
                Image(systemName: entry.list.icon)
                Text(entry.list.name)
                Spacer(minLength: 0)
                if let count = entry.tasks?.count, count > 0 {
                    Text("\(count)").foregroundStyle(.secondary)
                }
            }
            .font(.subheadline.weight(.semibold))
            .foregroundStyle(Self.accent)
            .widgetAccentable()
            if let tasks = entry.tasks, !tasks.first.isEmpty {
                ForEach(tasks.first.prefix(rows)) { task in
                    if small { row(task) } else { Link(destination: entry.url(of: task)) { row(task) } }
                }
                Spacer(minLength: 0)
            } else {
                Spacer(minLength: 0)
                Text(entry.tasks == nil ? "Open Companion to see your tasks here." : entry.list.nothing)
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: .infinity)
                Spacer(minLength: 0)
            }
        }
        .dynamicTypeSize(...DynamicTypeSize.large)
    }

    private func row(_ task: Task) -> some View {
        HStack(spacing: 7) {
            Circle().fill(task.late ? AnyShapeStyle(.red) : AnyShapeStyle(.tertiary)).frame(width: 6, height: 6)
            Text(task.title).foregroundStyle(task.late ? AnyShapeStyle(.red) : AnyShapeStyle(.primary)).privacySensitive()
            if !small, let project = task.project {
                Spacer(minLength: 4)
                Text(project).font(.caption).foregroundStyle(.secondary).privacySensitive().layoutPriority(-1)
            }
        }
        .font(small ? .footnote : .subheadline)
        .lineLimit(1)
        .accessibilityElement(children: .combine)
        .accessibilityHint(task.late ? "Late" : "")
    }
}
