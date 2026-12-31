import SwiftUI

struct ChatView: View {
  let transcript: ChatTranscript
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  @State private var following = true

  var body: some View {
    if transcript.messages.isEmpty {
      ContentUnavailableView("Ready for a message", systemImage: "bubble.left.and.text.bubble.right",
        description: Text("Type your message below. Press Enter to submit it on your computer."))
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    } else {
      ScrollViewReader { reader in
        ScrollView {
          LazyVStack(alignment: .leading, spacing: 18) {
            ForEach(transcript.messages) { message in
              ChatMessageView(message: message)
            }
            Color.clear.frame(height: 1).id("tail")
              .onAppear { following = true }
              .onDisappear { following = false }
          }
          .padding(.horizontal, 16).padding(.vertical, 12)
        }
        .defaultScrollAnchor(.bottom)
        .scrollDismissesKeyboard(.interactively)
        .onChange(of: transcript) {
          if following { reader.scrollTo("tail", anchor: .bottom) }
        }
        .overlay(alignment: .bottomTrailing) {
          if !following {
            Button {
              withAnimation(reduceMotion ? nil : .easeOut(duration: 0.18)) {
                reader.scrollTo("tail", anchor: .bottom)
              }
            } label: {
              Image(systemName: "arrow.down").frame(width: 44, height: 44)
                .background(.regularMaterial, in: Circle())
            }.accessibilityLabel("Jump to latest message").padding(10)
          }
        }
      }
    }
  }
}

private struct ChatMessageView: View {
  let message: ChatTranscript.Message
  @Environment(\.accessibilityDifferentiateWithoutColor) private var differentiate

  var body: some View {
    let mine = message.role == .user
    VStack(alignment: mine ? .trailing : .leading, spacing: 5) {
      if message.role == .tool {
        Label("Tool", systemImage: "wrench.and.screwdriver").font(.caption.bold())
      } else if message.role == .error {
        Label("Error", systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
      } else {
        Text(message.author).font(.caption.bold()).foregroundStyle(.secondary)
      }
      Text(verbatim: message.text)
        .font(message.role == .tool ? .system(.callout, design: .monospaced) : .body)
        .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
    }
    .padding(mine || message.role == .tool ? 12 : 0)
    .background(mine ? Color.mint.opacity(0.14) : message.role == .tool
      ? Color.secondary.opacity(0.13) : Color.clear, in: RoundedRectangle(cornerRadius: 18))
    .overlay {
      if differentiate && mine { RoundedRectangle(cornerRadius: 18).stroke(.secondary) }
    }
    .accessibilityElement(children: .combine)
    .contextMenu {
      Button("Copy message", systemImage: "doc.on.doc") { UIPasteboard.general.string = message.text }
    }
    .frame(maxWidth: .infinity, alignment: mine ? .trailing : .leading)
    .padding(mine ? .leading : .trailing, 24)
  }
}
