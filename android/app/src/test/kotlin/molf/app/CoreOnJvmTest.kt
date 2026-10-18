package molf.app

import androidx.test.ext.junit.runners.AndroidJUnit4
import java.net.ServerSocket
import molf.core.AgentDot
import molf.core.Core
import molf.core.CoreException
import molf.core.HostInfo
import molf.core.Listener
import molf.core.Notice
import molf.core.Over
import molf.core.ShownRow
import molf.core.Slot
import molf.core.carry
import molf.core.defaultExtraKeys
import molf.core.Storage
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config

/// Layer 2, the other half: the core itself on the JVM, through JNA and
/// the host's `.so` — the way the screenshots load it, and the same
/// boundary the phone crosses. No daemon: what is checked is that calls,
/// exceptions, storage and callbacks make it across in both directions,
/// and that the bridge's defaults wire the real core in.
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35])
class CoreOnJvmTest {
    @Test
    fun aFreshCoreKnowsNoHostAndMakesItsIdentityOnFirstNeed() {
        val storage = SavedStorage()
        val core = Core(storage, RecordingListener(), "jvm")
        assertEquals(emptyList<HostInfo>(), core.hosts())
        assertNull(core.fingerprint())
        assertEquals(0, storage.saves)

        // The first pairing needs a key: it is made, kept, and survives a
        // new core built on the same bytes.
        try {
            core.pair(linkTo(closedPort()))
            fail("nothing listens there")
        } catch (e: CoreException.Unreachable) {
        }
        val fingerprint = core.fingerprint()
        assertNotNull(fingerprint)
        assertTrue(fingerprint!!.length == 64 && fingerprint.all { it in "0123456789abcdef" })
        assertEquals(1, storage.saves)
        assertEquals(fingerprint, Core(SavedStorage(storage.bytes), RecordingListener(), "jvm").fingerprint())
    }

    @Test
    fun callbacksComeBackAcrossTheBoundary() {
        val listener = RecordingListener()
        val core = Core(SavedStorage(), listener, "jvm")
        // Forgetting is idempotent and always tells the interface: the
        // cheapest way to see the core call Kotlin.
        core.forget("ab".repeat(32))
        assertEquals(listOf("hostsChanged"), listener.calls)
    }

    /// The core's answers about hosts and rows, across the boundary:
    /// nothing paired is nothing shown and nowhere to open; a host
    /// never reached has daemon.jsonc's rows (MB6).
    @Test
    fun theCoreDecidesWhatThePhoneShows() {
        val core = Core(SavedStorage(), RecordingListener(), "jvm")
        assertNull(core.current(null))
        assertEquals(emptyList<String>(), core.spawnTargets())
        assertNull(core.stopOf("ab".repeat(32), 1u))
        val rows = core.extraKeys("ab".repeat(32))
        assertEquals(defaultExtraKeys(), rows)
        assertEquals("ESC", rows[0].keys[0].key)
    }

    /// The place of a carried row (S3) is the core's rule, called from the
    /// gesture: before a pinned row is pinned, across the line is at it.
    @Test
    fun aCarriedRowIsPlacedByTheCore() {
        val rows = listOf(ShownRow(1u, true), ShownRow(2u, false), ShownRow(3u, false))
        assertEquals(Slot(0u, true), carry(rows, 3u, Over.Row(1u, false)))
        assertEquals(Slot(1u, true), carry(rows, 3u, Over.Line(false)))
        assertNull(carry(rows, 3u, Over.Line(true)))
        assertEquals(Slot(0u, true), carry(rows, 2u, Over.Top))
    }

    @Test
    fun theBridgeWiresTheRealCoreByDefault() {
        val bridge = CoreBridge(SavedStorage(), "jvm", inlineScope())
        bridge.show(Screen.Pair)
        bridge.pair("nonsense")
        assertEquals(PairError.NotALink, bridge.state.value.pairError)
        bridge.pair(linkTo(closedPort()))
        assertEquals(PairError.Unreachable, bridge.state.value.pairError)
        assertEquals(Screen.Pair, bridge.state.value.screen)
    }

    /// A port nothing listens on: taken and released, so the connection is
    /// refused at once rather than waited out.
    private fun closedPort(): Int = ServerSocket(0).use { it.localPort }

    private fun linkTo(port: Int) = "molf://pair?addr=127.0.0.1:$port&fp=${"ab".repeat(32)}&secret=${"cd".repeat(16)}&name=jvm"

    private class SavedStorage(var bytes: ByteArray? = null) : Storage {
        var saves = 0
        override fun load(): ByteArray? = bytes
        override fun save(bytes: ByteArray) {
            this.bytes = bytes
            saves += 1
        }
    }

    private class RecordingListener : Listener {
        val calls = mutableListOf<String>()
        override fun hostsChanged() { calls += "hostsChanged" }
        override fun sessionsChanged(host: String) { calls += "sessionsChanged $host" }
        override fun screenChanged(host: String, session: ULong) { calls += "screenChanged $host $session" }
        override fun chatChanged(host: String, session: ULong) { calls += "chatChanged $host $session" }
        override fun settingsChanged(host: String) { calls += "settingsChanged $host" }
        override fun accountsChanged(host: String) { calls += "accountsChanged $host" }
        override fun notice(host: String, notice: Notice) { calls += "notice $host $notice" }
        override fun attention(host: String, session: ULong, name: String, state: AgentDot) { calls += "attention $host $session" }
        override fun attentionGone(host: String, session: ULong) { calls += "attentionGone $host $session" }
        override fun dictationDone(host: String, session: ULong, text: String, delivered: Boolean, notice: Notice?, daemonOn: String?) { calls += "dictationDone $host $session" }
    }
}
