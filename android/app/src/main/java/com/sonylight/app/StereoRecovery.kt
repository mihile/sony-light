package com.sonylight.app

/** One observation per LE Audio endpoint, never inferred from the active MDR socket. */
internal data class Bud(val address: String, val group: Int, val connected: Boolean?)

internal fun speakerFallback(pair: List<Bud>, speakerOnly: Boolean, normal: Boolean, charging: Boolean) =
    normal && !charging && speakerOnly && pair.size == 2 && pair[0].group >= 0 &&
        !pair[0].address.equals(pair[1].address, true) &&
        pair.all { it.group == pair[0].group && it.connected == true }

/** Monotonic time. A phone can legitimately be using just one earbud for hours. */
internal class StereoRecovery {
    data class Decision(val target: String? = null, val checkAfterMs: Long? = null)

    private var candidate: String? = null
    private var since = 0L
    private var attempted: String? = null
    private var stableSince: Long? = null
    private val lastRequest = mutableMapOf<String, Long>()

    fun observe(now: Long, pair: List<Bud>, phonePlaying: Boolean, charging: Boolean = false): Decision {
        val valid = pair.size == 2 && pair[0].address != pair[1].address &&
            pair[0].group >= 0 && pair[0].group == pair[1].group &&
            pair.all { it.connected != null }
        if (!valid || pair[0].connected == pair[1].connected) {
            candidate = null
            if (!valid || attempted == null) {
                stableSince = null
                return Decision()
            }
            // Do not rearm on a short-lived "both connected" or "both off" transition.
            val from = stableSince ?: now.also { stableSince = it }
            if (now - from < 2000) return Decision(checkAfterMs = 2000 - (now - from))
            attempted = null
            stableSince = null
            return Decision()
        }
        stableSince = null
        val missing = pair.single { it.connected == false }.address
        if (!phonePlaying || charging || attempted == missing) {
            candidate = null
            return Decision()
        }
        if (candidate != missing) {
            candidate = missing
            since = now
        }
        val ready = maxOf(since + 4000, (lastRequest[missing] ?: -30000L) + 30000)
        if (now < ready) return Decision(checkAfterMs = ready - now)
        lastRequest[missing] = now
        attempted = missing
        candidate = null
        return Decision(target = missing)
    }
}
