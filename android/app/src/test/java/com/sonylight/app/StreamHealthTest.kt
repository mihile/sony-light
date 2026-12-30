package com.sonylight.app

import org.junit.Assert.*
import org.junit.Test

class StreamHealthTest {
    private val left = Bud("00:12:34:56:AA:01", 7, true)
    private val right = Bud("00:12:34:56:AA:02", 7, true)
    private val pair = listOf(right, left)

    @Test fun onlyTouchAnEncryptedReturningAclWithLivePeer() {
        val returning = dump().replace("2 (2 connected)", "2 (1 connected)")
            .replace("aa:01]: CONNECTED (0x01), Encrypted",
                "aa:01]: CONNECTED_AUTOCONNECT_GETTING_READY (0x08), Encrypted, conn_id: 232, acl_handle: 19, mtu: 512")
        fun accepts(body: String) = StreamHealth.rejoiningLink(body.lines(), pair, left.address)
        assertTrue(accepts(returning))
        assertTrue(accepts(returning.replace("(0x08)", "(0x80)")))
        assertFalse(accepts(returning.replace("acl_handle: 19", "acl_handle: 65535")))
        assertFalse(accepts(returning.replace(", Encrypted", "")))
        assertFalse(accepts(returning.replace("conn_id: 232", "conn_id: -1")))
        assertFalse(accepts(returning.replace("MEDIA", "CONVERSATIONAL")))
        assertFalse(accepts(returning.replace(on, off)))
        assertFalse(accepts(returning.replace("gID): 7", "gID): 2")))
        assertFalse(accepts(dump(on, on)))
        assertFalse(StreamHealth.rejoiningLink(returning.lines(), pair, right.address))
    }
    private val off = "false sink 255 / 65535 0 0 0 IDLE (0x00) IDLE (0x00) IDLE (0x00)"
    private val on = "true sink 1 / 3 120 20 5 STREAMING (0x04) CONNECTED (0x02) CONFIGURED (0x02)"
    private fun ear(side: String, suffix: String, state: String) = """
        ● Device [xx:xx:xx:xx:aa:$suffix]: CONNECTED (0x01), Encrypted
        Audio Locations: Sink= $side, Source= $side
        == ASEs (3):
        id | active | dir | state | cis_state | data_path_state
        1 $state
        2 $off
        3 false source 255 / 65535 0 0 0 IDLE (0x00) IDLE (0x00) IDLE (0x00)
    """
    private fun dump(l: String = off, r: String = on) = """
        ASE_NOTIF STREAMING
        == Active Groups:
        ■ Group (gID): 7, Enabled, Active (confirmed)
        Current state: STREAMING (0x04), target state: STREAMING (0x04), cig state: CREATED
        Num of devices: 2 (2 connected)
        Configuration context type: MEDIA
        ${ear("right", "02", r)}
        ${ear("left", "01", l)}
        ● PACS [xx:xx:xx:xx:aa:02]:
    """
    private fun parse(s: String) = StreamHealth.parse(s.lineSequence(), pair)

    @Test fun bothConnectedOneStream() {
        assertEquals(left.address, parse(dump())?.missing)
        assertEquals(right.address, parse(dump(on, off))?.missing)
        assertTrue(parse(dump(on,on))!!.stereo)
        assertNull(parse(dump(off,off))?.missing)
    }
    @Test fun earlyDumpGetsBoundedReadOnlyRechecks() {
        val policy = StreamPolicy()
        assertTrue(policy.recheckSetup(null))
        assertTrue(policy.recheckSetup(parse(dump().replace("MEDIA", "UNSPEC"))))
        assertFalse(policy.recheckSetup(null))
        assertFalse(policy.recheckSetup(null))
        assertFalse(policy.recheckSetup(parse(dump(on, on))))
        assertTrue(policy.recheckSetup(null))
        assertTrue(policy.recheckSetup(null))
        assertFalse(policy.recheckSetup(null))
        policy.endPlayback()
        assertTrue(policy.recheckSetup(null))
    }
    @Test fun staleJavaConnectedRequiresMissingNativeHandleAndLivePeer() {
        val one = dump(on, off).replace("2 connected", "1 connected")
            .replace("aa:02]: CONNECTED (0x01), Encrypted",
                "aa:02]: CONNECTING_AUTOCONNECT (0x07), Unecrypted, conn_id: -1, acl_handle: 65535, mtu: 0")
        val health = parse(one)!!
        assertEquals(right.address, health.absentLink)
        assertEquals(right.address, health.missing)
        assertNull(parse(one.replace("65535, mtu", "14, mtu")))
        assertNull(parse(one.replace("MEDIA", "CONVERSATIONAL")))
        assertNull(parse(one.replace(on, off)))
        assertNull(parse(one.replace("1 connected", "2 connected")))
        val policy = StreamPolicy()
        assertNull(policy.observe(0, parse(dump(on,off))))
        assertNull(policy.observe(4000, health))
        assertNull(policy.observe(8000, health))
        assertNull(policy.observe(12000, health))
        assertNull(policy.observe(13000, parse(dump(on,off))))
        assertEquals(right.address, policy.observe(17000, parse(dump(on,off))))
    }
    @Test fun staleHistoryWrongDeviceOrGroup() {
        assertNull(parse(dump().replace("Active Groups:", "History:")))
        assertNull(parse(dump().replace("aa:01", "ab:01")))
        assertNull(parse(dump().replace("gID): 7", "gID): 8")))
        assertNull(StreamHealth.parse(dump().lineSequence(), listOf(left, right.copy(connected=false))))
    }
    @Test fun javaConnectedButNativeProfileRejectedWithAclStillPresent() {
        val broken = dump(on, off).replace("2 connected", "1 connected")
            .replace("aa:02]: CONNECTED (0x01), Encrypted",
                "aa:02]: DISCONNECTED (0x00), Unecrypted, conn_id: -1, acl_handle: 5, mtu: 0")
        val h = parse(broken)!!
        assertEquals(right.address, h.detachedProfile)
        assertEquals("오른쪽", h.missingSide)
        assertNull(h.absentLink)
        val policy = StreamPolicy()
        for (t in 0L..12000L step 2000L) assertNull(policy.observe(t, h))
        assertNull(parse(broken.replace("handle: 5", "handle: 65535")))
        assertNull(parse(broken.replace("1 connected", "2 connected")))
        assertNull(parse(broken.replace("conn_id: -1", "conn_id: 42")))
        assertNull(parse(broken.replace(on, off)))
        assertNull(parse(broken.replace("MEDIA", "CONVERSATIONAL")))
    }
    @Test fun serviceDiscoveryMustIncludeAscsAndPacs() {
        fun uuid(id: String) = java.util.UUID.fromString("0000$id-0000-1000-8000-00805f9b34fb")
        assertFalse(hasLeAudioServices(setOf(uuid("180f"), uuid("184e"))))
        assertFalse(hasLeAudioServices(setOf(uuid("1850"))))
        assertTrue(hasLeAudioServices(setOf(uuid("184e"), uuid("1850"))))
    }
    @Test fun missingRowAndUnknownStateFailClosed() {
        assertNull(parse(dump().substringBeforeLast("3 false")))
        assertNull(parse(dump().replace("== ASEs (3)", "== ASEs (4)")))
        assertNull(parse(dump().replace("CONFIGURED", "UNKNOWN")))
        assertNull(parse(dump().replace("IDLE", "ENABLING")))
    }
    @Test fun callsStopsAndReleasesNeverTrigger() {
        assertNull(parse(dump().replace("MEDIA", "CONVERSATIONAL"))?.missing)
        assertNull(parse(dump().replace("target state: STREAMING", "target state: IDLE"))?.missing)
        assertNull(parse(dump().replace("2 connected", "1 connected"))?.missing)
    }

    @Test fun gameLowLatencyContextRecognizedForXm4() {
        val single = parse(dump().replace("MEDIA", "GAME"))
        assertEquals(left.address, single?.missing)
        val stereo = parse(dump(on, on).replace("MEDIA", "GAME"))
        assertTrue(stereo!!.stereo)
    }
    @Test fun twoConsecutiveSamplesAndAbortOnPause() {
        val policy = StreamPolicy()
        val single = parse(dump())
        assertNull(policy.observe(100, single))
        assertNull(policy.observe(4099, single))
        assertNull(policy.observe(4100, null))
        assertNull(policy.observe(4200, single))
        assertEquals(left.address, policy.observe(8200, single))
        assertNull(policy.observe(8300, parse(dump(on,off))))
        assertNull(policy.observe(40000, single))
    }
    @Test fun failedRepairIsNotRepeatedUntilStereoRecovers() {
        val policy = StreamPolicy()
        val single = parse(dump())
        val stereo = parse(dump(on,on))
        policy.markAttempted(left.address)
        assertNull(policy.observe(1, single))
        assertNull(policy.observe(5000, single))
        policy.observe(6000, stereo)
        policy.observe(12000, stereo)
        policy.observe(15000, single)
        assertEquals(left.address, policy.observe(19000, single))
    }

    @Test fun failedLeftAttemptDoesNotBlockRightOrRepeatLeft() {
        val policy = StreamPolicy()
        policy.markAttempted(left.address)
        val missingRight = parse(dump(on, off))
        assertNull(policy.observe(100000, missingRight))
        assertEquals(right.address, policy.observe(104100, missingRight))
        policy.markAttempted(right.address)
        policy.observe(200000, parse(dump()))
        assertNull(policy.observe(205000, parse(dump())))
    }

    @Test fun isolatedHealthySamplesDoNotRearmAfterAnOutage() {
        val policy = StreamPolicy()
        policy.markAttempted(left.address)
        val healthy = parse(dump(on, on))
        policy.observe(100, healthy)
        policy.observe(30100, healthy)
        assertTrue(policy.verifying)
        policy.observe(34300, healthy)
        assertFalse(policy.verifying)
    }

    @Test fun parsePairSidesResolvesWhenOneBudStuckInGettingReady() {
        val stuckDump = """
            == Active Groups:
            ■ Group (gID): 7, Enabled, Active (confirmed)
              Current state: STREAMING (0x04), target state: STREAMING (0x04), cig state: CREATED (0x02)
              Num of devices: 2 (1 connected)
              ● Device [xx:xx:xx:xx:aa:02]: CONNECTED (0x01), Encrypted, conn_id: 565, acl_handle: 15, mtu: 512
                Audio Locations: Sink= right, Source= right
              ● Device [xx:xx:xx:xx:aa:01]: CONNECTED_AUTOCONNECT_GETTING_READY (0x80), Encrypted, conn_id: 309, acl_handle: 14, mtu: 512
                Audio Locations: Sink= left, Source= left
              ● PACS [xx:xx:xx:xx:aa:02]:
        """.lineSequence()
        val halfPair = listOf(right, left.copy(connected = false))
        assertEquals(left.address to right.address, StreamHealth.parsePairSides(stuckDump, halfPair))
        assertNull(StreamHealth.parse(stuckDump, halfPair))
    }
}
