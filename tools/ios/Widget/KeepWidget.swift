import ActivityKit
import SwiftUI
import WidgetKit

@main
struct KeepWidget: Widget {
  var body: some WidgetConfiguration {
    ActivityConfiguration(for: KeepActivity.self) { context in
      VStack {
        HStack {
          Label("Blood Terminal", systemImage: "terminal")
          Spacer()
          if context.isStale {
            Text("Open to refresh")
          } else {
            Text("\(context.state.total) active · \(context.state.blocked) waiting")
          }
        }
        choices(context)
      }
      .font(.callout.weight(.medium)).padding()
      .activityBackgroundTint(.black)
      .foregroundStyle(.mint)
    } dynamicIsland: { context in
      DynamicIsland {
        DynamicIslandExpandedRegion(.leading) { Label("Sessions", systemImage: "terminal") }
        DynamicIslandExpandedRegion(.trailing) { Text("\(context.state.total)") }
        DynamicIslandExpandedRegion(.bottom) {
          choices(context)
          Text(context.isStale ? "Open to refresh" : "\(context.state.blocked) waiting for input")
        }
      } compactLeading: {
        Image(systemName: "terminal")
      } compactTrailing: {
        Text(context.isStale ? "?" : "\(context.state.blocked)")
      } minimal: {
        Image(systemName: context.state.blocked > 0 ? "bell.fill" : "terminal")
      }
    }
  }

  @ViewBuilder
  private func choices(_ context: ActivityViewContext<KeepActivity>) -> some View {
    if !context.isStale, let name = context.state.name, let prompt = context.state.prompt {
      HStack {
        Text(name).lineLimit(1)
        Spacer()
        ForEach(["allow", "deny"], id: \.self) { action in
          if let url = URL(string: "bloodterminal://prompt/\(name)/\(prompt)/\(action)") {
            Link(action.capitalized, destination: url)
              .padding(8).background(.thinMaterial, in: Capsule())
          }
        }
      }
    }
  }
}
