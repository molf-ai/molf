package molf.app

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import molf.core.Core
import molf.core.CoreException
import molf.core.HostInfo
import molf.core.Listener
import molf.core.SessionRow
import molf.core.Storage

/// Which screen is in front. One stack of at most two: the computers, and
/// what was opened from them.
sealed interface Screen {
    data object Hosts : Screen
    data class Sessions(val host: String) : Screen
    data object Pair : Screen
}

enum class PairError { NotALink, Unreachable, Refused, Failed }

/// Everything the interface draws, as one value: the core's snapshots and
/// where the person is.
data class AppState(
    val hosts: List<HostInfo> = emptyList(),
    val sessions: Map<String, List<SessionRow>> = emptyMap(),
    val screen: Screen = Screen.Hosts,
    val pairing: Boolean = false,
    val pairError: PairError? = null,
)

/// The core and the state it feeds. The core calls back on its own
/// threads; a StateFlow takes that, and Compose reads it on the main one.
class CoreBridge(storage: Storage, deviceName: String) {
    private val _state = MutableStateFlow(AppState())
    val state: StateFlow<AppState> = _state
    private val scope = CoreScope

    private val listener = object : Listener {
        override fun hostsChanged() {
            _state.update { it.copy(hosts = core.hosts()) }
        }

        override fun sessionsChanged(host: String) {
            _state.update { it.copy(sessions = it.sessions + (host to core.sessions(host)), hosts = core.hosts()) }
        }
    }

    val core: Core = Core(storage, listener, deviceName).also { it.initLogging() }

    fun start() = core.start()
    fun stop() = core.stop()

    fun show(screen: Screen) = _state.update { it.copy(screen = screen, pairError = null) }

    fun back(): Boolean {
        val screen = _state.value.screen
        if (screen == Screen.Hosts) return false
        show(Screen.Hosts)
        return true
    }

    fun open(host: String) {
        _state.update { it.copy(screen = Screen.Sessions(host), sessions = it.sessions + (host to core.sessions(host))) }
    }

    fun forget(host: String) {
        scope.launch { core.forget(host) }
    }

    /// A link scanned, pasted or opened from outside. Blocking in the
    /// core, so off the main thread; the screen shows "Pairing…" meanwhile.
    fun pair(link: String) {
        _state.update { it.copy(pairing = true, pairError = null) }
        scope.launch {
            val outcome = try {
                Result.success(core.pair(link))
            } catch (e: CoreException) {
                Result.failure(e)
            }
            _state.update { state ->
                outcome.fold(
                    onSuccess = { host ->
                        state.copy(pairing = false, screen = Screen.Sessions(host), sessions = state.sessions + (host to core.sessions(host)))
                    },
                    onFailure = { error ->
                        val kind = when (error) {
                            is CoreException.NotAPairingLink -> PairError.NotALink
                            is CoreException.Unreachable -> PairError.Unreachable
                            is CoreException.PairingRefused -> PairError.Refused
                            else -> PairError.Failed
                        }
                        state.copy(pairing = false, screen = Screen.Pair, pairError = kind)
                    },
                )
            }
        }
    }

    private companion object {
        val CoreScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    }
}
