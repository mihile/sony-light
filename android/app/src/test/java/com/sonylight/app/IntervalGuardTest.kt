package com.sonylight.app

import org.junit.Assert.*
import org.junit.Test

class IntervalGuardTest {
    private val left = "AA:BB:CC:DD:00:02"
    private val right = "AA:BB:CC:DD:00:01"
    private val both = setOf(left, right)

    @Test fun schedulesConnectPassAndSinglePostGmsFollowUpOnly() {
        val guard = IntervalGuard()
        assertNull(guard.onLinksChanged(setOf(left)))

        val first = guard.onLinksChanged(both)
        assertNotNull(first)
        assertEquals(listOf(right, left), first!!.targets)
        assertEquals(IntervalGuard.CONNECT_DELAY_MS, first.delayMs)
        assertEquals("connect", first.reason)

        // Repeated observations of the same pair do not reschedule.
        assertNull(guard.onLinksChanged(both))

        val followUp = guard.nextFollowUp(both)
        assertNotNull(followUp)
        assertEquals(IntervalGuard.FOLLOW_UP_DELAY_MS, followUp!!.delayMs)
        assertEquals("post_gms", followUp.reason)

        // Bounded to two passes per connection epoch.
        assertNull(guard.nextFollowUp(both))
        assertNull(guard.onLinksChanged(both))
    }

    @Test fun reArmsAfterPairDisconnectsOrResets() {
        val guard = IntervalGuard()
        assertNotNull(guard.onLinksChanged(both))
        assertNotNull(guard.nextFollowUp(both))

        assertNull(guard.onLinksChanged(setOf(right)))
        val again = guard.onLinksChanged(both)
        assertNotNull(again)
        assertEquals("connect", again!!.reason)

        guard.reset()
        assertNotNull(guard.onLinksChanged(both))
    }

    @Test fun singleAclReconnectTargetsOnlyReturningBudWhenPairConnected() {
        val guard = IntervalGuard()
        assertNull(guard.onSingleAcl(left, setOf(left)))
        assertNull(guard.onSingleAcl("AA:BB:CC:DD:EE:FF", both))

        val plan = guard.onSingleAcl(left, both)
        assertNotNull(plan)
        assertEquals(listOf(left), plan!!.targets)
        assertEquals(IntervalGuard.ACL_RECONNECT_DELAY_MS, plan.delayMs)
        assertEquals("acl", plan.reason)
    }

    @Test fun respectsCooldownAndSafetyGuards() {
        val guard = IntervalGuard()
        assertTrue(guard.shouldSend(left, 10_000L, enabled = true, busy = false, charging = false,
            rejoining = false, unavailableServices = null, syncFailure = null))
        assertFalse(guard.shouldSend(left, 10_000L, enabled = false, busy = false, charging = false,
            rejoining = false, unavailableServices = null, syncFailure = null))
        assertFalse(guard.shouldSend(left, 10_000L, enabled = true, busy = true, charging = false,
            rejoining = false, unavailableServices = null, syncFailure = null))
        assertFalse(guard.shouldSend(left, 10_000L, enabled = true, busy = false, charging = true,
            rejoining = false, unavailableServices = null, syncFailure = null))
        assertFalse(guard.shouldSend(left, 10_000L, enabled = true, busy = false, charging = false,
            rejoining = true, unavailableServices = null, syncFailure = null))
        // Returning bud after 0x08 (reason="acl") is allowed to unlock 45ms -> 50ms even while rejoining.
        assertTrue(guard.shouldSend(left, 10_000L, enabled = true, busy = false, charging = false,
            rejoining = true, unavailableServices = null, syncFailure = null, reason = "acl"))
        assertFalse(guard.shouldSend(left, 10_000L, enabled = true, busy = false, charging = false,
            rejoining = false, unavailableServices = right, syncFailure = null))
        assertFalse(guard.shouldSend(left, 10_000L, enabled = true, busy = false, charging = false,
            rejoining = false, unavailableServices = null, syncFailure = left.lowercase()))
        // Peer sync failure does not block the healthy bud.
        assertTrue(guard.shouldSend(right, 10_000L, enabled = true, busy = false, charging = false,
            rejoining = false, unavailableServices = null, syncFailure = left))

        guard.markSent(left, 10_000L)
        assertFalse(guard.shouldSend(left, 17_999L, enabled = true, busy = false, charging = false,
            rejoining = false, unavailableServices = null, syncFailure = null))
        assertTrue(guard.shouldSend(left, 18_000L, enabled = true, busy = false, charging = false,
            rejoining = false, unavailableServices = null, syncFailure = null))
        // Drift reasons enforce a 60s cooldown so unrelated BLE devices cannot cause a loop.
        assertFalse(guard.shouldSend(left, 69_999L, enabled = true, busy = false, charging = false,
            rejoining = false, unavailableServices = null, syncFailure = null, reason = "param_drift"))
        assertTrue(guard.shouldSend(left, 70_000L, enabled = true, busy = false, charging = false,
            rejoining = false, unavailableServices = null, syncFailure = null, reason = "param_drift"))
    }

    @Test fun reactiveDriftTriggersOnlyAfterInitialEnforcementAndDeduplicates() {
        val guard = IntervalGuard()
        // Never fires before initial enforcement sets the floor.
        assertNull(guard.observeDrift(both, "2026-12-30 14:20:00.000", mapOf(right to "2026-12-30 14:20:00.000")))

        guard.markEnforced("2026-12-30 14:21:45.000")
        // Pre-enforcement events still sitting in the dump ring are ignored.
        assertNull(guard.observeDrift(both, "2026-12-30 14:21:44.999", mapOf(right to "2026-12-30 14:21:44.000")))

        // Late GMS connect on right targets only right once.
        val gmsPlan = guard.observeDrift(both, "2026-12-30 14:25:01.000", mapOf(right to "2026-12-30 14:25:00.500"))
        assertNotNull(gmsPlan)
        assertEquals(listOf(right), gmsPlan!!.targets)
        assertEquals("gms_drift", gmsPlan.reason)
        assertEquals(IntervalGuard.GMS_DRIFT_DELAY_MS, gmsPlan.delayMs)

        // Same GMS timestamp is not re-triggered; harmonic param then triggers once for both buds.
        val paramPlan = guard.observeDrift(both, "2026-12-30 14:25:01.000", mapOf(right to "2026-12-30 14:25:00.500"))
        assertNotNull(paramPlan)
        assertEquals(listOf(right, left), paramPlan!!.targets)
        assertEquals("param_drift", paramPlan.reason)
        assertEquals(IntervalGuard.PARAM_DRIFT_DELAY_MS, paramPlan.delayMs)

        // Same timestamps are completely quiet on subsequent reads.
        assertNull(guard.observeDrift(both, "2026-12-30 14:25:01.000", mapOf(right to "2026-12-30 14:25:00.500")))
    }
}
