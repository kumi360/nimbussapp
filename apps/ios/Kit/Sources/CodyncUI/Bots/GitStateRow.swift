import CodyncKit
import SwiftUI

/// Under a bot's folder in Settings: what the folder is to git, and the manual's page on working folders and git
/// (what agents working at once do with and without it, and how to install it).
struct GitStateRow: View {
    let state: Bot.GitState

    var body: some View {
        HStack(spacing: 8) {
            Text(L10n.tr(state.line))
                .font(.caption)
                .foregroundStyle(Palette.secondary)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .accessibilityIdentifier("git-state")
    }
}
