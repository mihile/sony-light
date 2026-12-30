package com.sonylight.app

/**
 * Schedules bounded preventive exact 50.0 ms (40 * 1.25 ms, latency=0,
 * supervision=5000 ms) LE connection parameter updates once both LE Audio
 * earbuds are connected, and reacts if the OS or Google Play Services later
 * pulls an active link back to a harmonic interval (30 ms / 45 ms) or latency=5.
 *
 * Android LE Audio locks both buds to 30-30 ms shortly after connect, which is
 * an exact harmonic of Windows LE Audio's 15 ms CIS interval (30 = 2x15, 45 = 3x15).
 * Requesting exact 50 ms with latency=0 on both buds breaks harmonic phase-lock
 * (50 mod 15 = 5 ms, LCM = 150 ms) without disconnecting or touching GATT services.
 */
internal class IntervalGuard {
    data class Plan(val targets: List<String>, val delayMs: Long, val reason: String)

    private var activePair: Set<String> = emptySet()
    private var passCount = 0
    private val lastSentAt = mutableMapOf<String, Long>()
    private var enforcedAfterStamp: String? = null
    private var lastHandledHarmonic: String? = null
    private val lastHandledGms = mutableMapOf<String, String>()

    fun reset() {
        activePair = emptySet()
        passCount = 0
        lastSentAt.clear()
        enforcedAfterStamp = null
        lastHandledHarmonic = null
        lastHandledGms.clear()
    }

    fun onLinksChanged(connected: Set<String>): Plan? {
        val normalized = connected.map { it.uppercase() }.toSet()
        if (normalized.size != 2) {
            activePair = emptySet()
            passCount = 0
            enforcedAfterStamp = null
            return null
        }
        if (normalized == activePair) return null
        activePair = normalized
        passCount = 1
        return Plan(connected.sortedBy { it.uppercase() }, CONNECT_DELAY_MS, "connect")
    }

    fun nextFollowUp(connected: Set<String>): Plan? {
        val normalized = connected.map { it.uppercase() }.toSet()
        if (normalized.size != 2 || normalized != activePair || passCount != 1) return null
        passCount = 2
        return Plan(connected.sortedBy { it.uppercase() }, FOLLOW_UP_DELAY_MS, "post_gms")
    }

    fun onSingleAcl(address: String, connected: Set<String>): Plan? {
        val normalized = connected.map { it.uppercase() }.toSet()
        val key = address.uppercase()
        if (normalized.size != 2 || key !in normalized) return null
        return Plan(listOf(address), ACL_RECONNECT_DELAY_MS, "acl")
    }

    fun markEnforced(wallStamp: String) {
        val prev = enforcedAfterStamp
        if (prev == null || wallStamp > prev) enforcedAfterStamp = wallStamp
    }

    fun observeDrift(
        connected: Set<String>,
        latestHarmonicParam: String?,
        latestGmsConnect: Map<String, String>
    ): Plan? {
        val normalized = connected.associateBy { it.uppercase() }
        val floor = enforcedAfterStamp ?: return null
        if (normalized.size != 2) return null

        val gmsTargets = mutableListOf<String>()
        for ((addr, stamp) in latestGmsConnect) {
            val key = addr.uppercase()
            val live = normalized[key] ?: continue
            val prev = lastHandledGms[key]
            if (stamp > floor && (prev == null || stamp > prev)) {
                lastHandledGms[key] = stamp
                gmsTargets.add(live)
            }
        }
        if (gmsTargets.isNotEmpty()) {
            return Plan(gmsTargets.sortedBy { it.uppercase() }, GMS_DRIFT_DELAY_MS, "gms_drift")
        }

        if (latestHarmonicParam != null && latestHarmonicParam > floor &&
            (lastHandledHarmonic == null || latestHarmonicParam > lastHandledHarmonic!!)) {
            lastHandledHarmonic = latestHarmonicParam
            return Plan(connected.sortedBy { it.uppercase() }, PARAM_DRIFT_DELAY_MS, "param_drift")
        }
        return null
    }

    fun shouldSend(
        address: String,
        nowMs: Long,
        enabled: Boolean,
        busy: Boolean,
        charging: Boolean,
        rejoining: Boolean,
        unavailableServices: String?,
        syncFailure: String?,
        reason: String = "connect"
    ): Boolean {
        if (!enabled || busy || charging || unavailableServices != null) return false
        if (rejoining && reason != "acl") return false
        if (address.equals(syncFailure, true)) return false
        val prev = lastSentAt[address.uppercase()] ?: return true
        val cooldown = if (reason.endsWith("_drift")) DRIFT_COOLDOWN_MS else COOLDOWN_MS
        return nowMs - prev >= cooldown
    }

    fun markSent(address: String, nowMs: Long) {
        lastSentAt[address.uppercase()] = nowMs
    }

    companion object {
        const val CONNECT_DELAY_MS = 2000L
        const val FOLLOW_UP_DELAY_MS = 9000L
        const val ACL_RECONNECT_DELAY_MS = 2500L
        const val GMS_DRIFT_DELAY_MS = 2500L
        const val PARAM_DRIFT_DELAY_MS = 500L
        const val COOLDOWN_MS = 8000L
        const val DRIFT_COOLDOWN_MS = 60_000L
    }
}
