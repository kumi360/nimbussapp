import Foundation
import Testing
@testable import CodyncKit

struct AppEnvironmentTests {
    @Test func developmentWidgetsAndDataStaySeparateFromProduction() {
        #expect(AppEnvironment.main.appGroup == "group.app.nimbus.client")
        #expect(AppEnvironment.main.urlScheme == "nimbus")
        #expect(AppEnvironment.main.link("computers").absoluteString == "nimbus://computers")
        #expect(AppEnvironment.main.acceptedPairingSchemes == ["nimbus", "codync"])
        #expect(AppEnvironment.dev.appGroup != AppEnvironment.main.appGroup)
        #expect(AppEnvironment.dev.link("computers").absoluteString == "nimbus-dev://computers")
        #expect(AppEnvironment.dev.link("usage").scheme != AppEnvironment.main.link("usage").scheme)
        #expect(SharedStore.relayURL.isEmpty)
        #expect(!SharedStore.isPushRelayConfigured)
    }

    @Test func appStoreLookupIsDisabledInNimbusC1() async throws {
        #expect(try await AppStoreRelease.latestVersion() == nil)
    }
}
