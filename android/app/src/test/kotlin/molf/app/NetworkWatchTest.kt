package molf.app

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/// MB7: which network callbacks restart the connections.
class NetworkWatchTest {
    /// The first network is where the phone is; another is a change.
    @Test
    fun anotherNetworkIsAChange() {
        val watch = NetworkWatch<String>()
        assertFalse(watch.available("wifi"))
        assertFalse(watch.available("wifi"))
        assertTrue(watch.available("mobile"))
    }

    /// No network at all, then one — the same or another — is a change:
    /// the tries that gave up while there was none start again.
    @Test
    fun aNetworkAfterNoneIsAChange() {
        val watch = NetworkWatch<String>()
        watch.available("wifi")
        watch.lost("wifi")
        assertTrue(watch.available("wifi"))
        watch.lost("wifi")
        assertTrue(watch.available("mobile"))
        assertFalse(watch.available("mobile"))
    }

    /// A network that was not the default going away changes nothing.
    @Test
    fun losingAnotherNetworkIsNoChange() {
        val watch = NetworkWatch<String>()
        watch.available("wifi")
        watch.lost("vpn")
        assertFalse(watch.available("wifi"))
    }
}
