package com.sonylight.app

import org.junit.Assert.*
import org.junit.Test

class StereoRecoveryTest {
    private val policy = StereoRecovery()
    private val l = Bud("L", 1, true)
    private val r = Bud("R", 1, true)
    private val healthy = listOf(l, r)

    @Test fun speakerFallbackRequiresTwoDistinctConnectedBudsAndNormalSpeakerOutput() {
        assertTrue(speakerFallback(healthy, true, true, false))
        assertFalse(speakerFallback(healthy, false, true, false))
        assertFalse(speakerFallback(healthy, true, false, false))
        assertFalse(speakerFallback(healthy, true, true, true))
        for (pair in listOf(leftOut, rightOut, listOf(l), listOf(l, l),
            listOf(l, r.copy(group = 2)), listOf(l, r.copy(connected = null)),
            healthy.map { it.copy(group = -1) })) {
            assertFalse(speakerFallback(pair, true, true, false))
        }
    }
    private val leftOut = listOf(l.copy(connected = false), r)
    private val rightOut = listOf(l, r.copy(connected = false))
    private fun tick(t: Long, pair: List<Bud>, phone: Boolean = true) =
        policy.observe(t, pair, phone)

    @Test fun leftMissingAfterCase() {
        assertEquals(4000L, tick(0, leftOut).checkAfterMs)
        assertNull(tick(3999, leftOut.reversed()).target)
        assertEquals("L", tick(4000, leftOut).target)
    }

    @Test fun rightMissingAfterCase() {
        tick(0, rightOut)
        assertEquals("R", tick(4000, rightOut.reversed()).target)
    }

    @Test fun transientLossAndLateSecondBud() {
        tick(0, leftOut)
        tick(1751, healthy)
        assertNull(tick(4000, healthy).target)
        assertNull(tick(5000, leftOut).target)
    }

    @Test fun noCrossGroupUnknownOrConnectingTarget() {
        val invalid = listOf(emptyList(), listOf(l), leftOut + r, listOf(l, l.copy(connected = false)),
            listOf(l.copy(group = 4), rightOut.last()), rightOut.map { it.copy(group = -1) },
            listOf(l.copy(connected = null), rightOut.last()), listOf(l, r.copy(connected = null)),
            listOf(leftOut.first(), rightOut.last()))
        for (buds in invalid) {
            val isolated = StereoRecovery()
            assertNull(isolated.observe(0, buds, true).checkAfterMs)
            assertNull(isolated.observe(6000, buds, true).target)
        }
    }

    @Test fun pausePcRouteOrCallCancelsPendingRequest() {
        tick(0, rightOut)
        assertNull(tick(4000, rightOut, false).target)
        assertNull(tick(40000, rightOut, false).target)
        assertNull(tick(40100, rightOut).target)
        assertEquals("R", tick(44100, rightOut).target)
    }

    @Test fun chargingEitherBudCancelsEvenDuringPlayback() {
        tick(0, leftOut)
        assertNull(policy.observe(4000, leftOut, true, charging = true).target)
        assertNull(policy.observe(20000, rightOut, true, charging = true).checkAfterMs)
        assertNull(tick(21000, rightOut).target)
        assertEquals("R", tick(25000, rightOut).target)
    }

    @Test fun changedSideRestartsTimer() {
        tick(0, rightOut)
        assertNull(tick(4000, leftOut).target)
        assertEquals("L", tick(8000, leftOut).target)
        assertNull(tick(8100, rightOut).target)
        assertEquals("R", tick(12100, rightOut).target)
    }

    @Test fun singleEarSessionDoesNotLoopEvenAfterPause() {
        tick(0, leftOut)
        assertEquals("L", tick(4000, leftOut).target)
        tick(8000, leftOut, false)
        tick(9000, healthy)
        tick(9300, leftOut)
        assertNull(tick(100000, leftOut).target)
    }

    @Test fun stableRecoveryRearmsWithCooldown() {
        tick(0, leftOut)
        tick(4000, leftOut)
        tick(5000, healthy)
        tick(7000, healthy)
        tick(8000, leftOut)
        assertEquals(22000L, tick(12000, leftOut).checkAfterMs)
        assertEquals("L", tick(34000, leftOut).target)
    }
}
