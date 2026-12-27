package com.sonylight.app

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class Xm4AutoReconnectTest {
    private fun check(
        sdkInt: Int = 37,
        btEnabled: Boolean = true,
        hasBtConnect: Boolean = true,
        bothBudsBonded: Boolean = true,
        bothBudsAssociated: Boolean = true,
        classicPreferred: Boolean = false,
        classicConnected: Boolean = false,
        xm4LeConnected: Boolean = false,
        xm6Connected: Boolean = false,
        nowMs: Long = 20_000L,
        lastAttemptMs: Long = 0L
    ) = Xm4AutoReconnect.shouldAttemptReconnect(
        sdkInt = sdkInt,
        btEnabled = btEnabled,
        hasBtConnect = hasBtConnect,
        bothBudsBonded = bothBudsBonded,
        bothBudsAssociated = bothBudsAssociated,
        classicPreferred = classicPreferred,
        classicConnected = classicConnected,
        xm4LeConnected = xm4LeConnected,
        xm6Connected = xm6Connected,
        nowMs = nowMs,
        lastAttemptMs = lastAttemptMs
    )

    @Test fun allowsReconnectWhenIdleAndBonded() {
        assertTrue(check())
        assertTrue(check(nowMs = 35_000L, lastAttemptMs = 20_000L))
        // Clock reset (reboot) must not suppress forever.
        assertTrue(check(nowMs = 1_000L, lastAttemptMs = 50_000L))
    }

    @Test fun blocksWhenClassicXm4Xm6OrCooldownActive() {
        assertFalse(check(sdkInt = 36))
        assertFalse(check(btEnabled = false))
        assertFalse(check(hasBtConnect = false))
        assertFalse(check(bothBudsBonded = false))
        assertFalse(check(bothBudsAssociated = false))
        assertFalse(check(classicPreferred = true))
        assertFalse(check(classicConnected = true))
        assertFalse(check(xm4LeConnected = true))
        assertFalse(check(xm6Connected = true))
        assertFalse(check(nowMs = 34_999L, lastAttemptMs = 20_000L))
    }

    @Test fun skipsPeerFollowUpWhenPeerAlreadyDroppedOrInitialBudLost() {
        assertTrue(Xm4AutoReconnect.shouldFollowUpPeer(initialBudStillAlive = true, peerConnected = false, peerWasConnected = false))
        assertFalse(Xm4AutoReconnect.shouldFollowUpPeer(initialBudStillAlive = true, peerConnected = true, peerWasConnected = true))
        assertFalse(Xm4AutoReconnect.shouldFollowUpPeer(initialBudStillAlive = true, peerConnected = false, peerWasConnected = true))
        assertFalse(Xm4AutoReconnect.shouldFollowUpPeer(initialBudStillAlive = false, peerConnected = false, peerWasConnected = false))
    }
}
