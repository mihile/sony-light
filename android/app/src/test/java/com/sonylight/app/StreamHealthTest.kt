package com.sonylight.app

import org.junit.Assert.*
import org.junit.Test

class StreamHealthTest {
    private val left = Bud("00:12:34:56:AA:01", 7, true)
    private val right = Bud("00:12:34:56:AA:02", 7, true)
    private val pair = listOf(right, left)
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
    @Test fun staleHistoryWrongDeviceOrGroup() {
        assertNull(parse(dump().replace("Active Groups:", "History:")))
        assertNull(parse(dump().replace("aa:01", "ab:01")))
        assertNull(parse(dump().replace("gID): 7", "gID): 8")))
        assertNull(StreamHealth.parse(dump().lineSequence(), listOf(left, right.copy(connected=false))))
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

    @Test fun parseCis0OwnerMatchesLeftOrRightOrNone() {
        val sampleLeftFirst = """
            == Active Groups:
            ■ Group (gID): 1, Enabled, Active (confirmed)
            Current state: STREAMING (0x04), target state: STREAMING (0x04), cig state: CREATED
              == CISes (2):
                cis id: 0, type: 1, conn_handle: 18, addr: xx:xx:xx:xx:aa:01
                cis id: 1, type: 1, conn_handle: 19, addr: xx:xx:xx:xx:aa:02
              ● Device [xx:xx:xx:xx:aa:02]: CONNECTED (0x01), Encrypted
              ● PACS [xx:xx:xx:xx:aa:02]:
        """.lineSequence()
        assertEquals("L", StreamHealth.parseCis0Owner(sampleLeftFirst, left.address, right.address))

        val sampleRightFirst = """
            == Active Groups:
            ■ Group (gID): 1, Enabled, Active (confirmed)
            Current state: STREAMING (0x04), target state: STREAMING (0x04), cig state: CREATED
              == CISes (2):
                cis id: 0, type: 1, conn_handle: 13, addr: xx:xx:xx:xx:aa:02
                cis id: 1, type: 1, conn_handle: 14, addr: xx:xx:xx:xx:aa:01
              ● Device [xx:xx:xx:xx:aa:02]: CONNECTED (0x01), Encrypted
              ● PACS [xx:xx:xx:xx:aa:02]:
        """.lineSequence()
        assertEquals("R", StreamHealth.parseCis0Owner(sampleRightFirst, left.address, right.address))

        val sampleEmpty = """
            == Active Groups:
            ■ Group (gID): 1, Enabled, Active (confirmed)
            Current state: STREAMING (0x04), target state: STREAMING (0x04), cig state: CREATED
              == CISes (0):
              ● Device [xx:xx:xx:xx:aa:01]: CONNECTED (0x01), Encrypted
              ● PACS [xx:xx:xx:xx:aa:01]:
        """.lineSequence()
        assertNull(StreamHealth.parseCis0Owner(sampleEmpty, left.address, right.address))

        val sampleWrongBuds = """
            == Active Groups:
            ■ Group (gID): 2, Enabled, Active (confirmed)
            Current state: STREAMING (0x04), target state: STREAMING (0x04), cig state: CREATED
              == CISes (2):
                cis id: 0, type: 1, conn_handle: 3, addr: xx:xx:xx:xx:bb:01
                cis id: 1, type: 1, conn_handle: 6, addr: xx:xx:xx:xx:bb:02
        """.lineSequence()
        assertNull(StreamHealth.parseCis0Owner(sampleWrongBuds, left.address, right.address))
    }

    @Test fun cisVerificationRejectsInactiveStaleAndPartialStreams() {
        val table = """
            == CISes (2):
            cis id: 0, type: 1, conn_handle: 2, addr: xx:xx:xx:xx:aa:01
            cis id: 1, type: 1, conn_handle: 3, addr: xx:xx:xx:xx:aa:02
        """
        val stereo = dump(on.replace("1 / 3", "0 / 2"), on).replace("Configuration context type: MEDIA", table)
        fun owner(text: String, both: Boolean = true) =
            StreamHealth.parseCis0Owner(text.lineSequence(), left.address, right.address, both)
        assertEquals("L", owner(stereo))
        assertNull(owner(stereo.replace("Active (confirmed)", "Inactive (not confirmed)")))
        assertNull(owner(stereo.replace("Current state: STREAMING", "Current state: CODEC_CONFIGURED")))
        assertNull(owner(stereo.replace("aa:02", "bb:02")))
        assertNull(owner(stereo.replace("cis id: 1,", "cis id: 0,")))
        assertNull(owner(stereo.replace(table, "") + table))
        assertNull(owner(stereo.replace("0 / 2", "1 / 3")))
        assertNull(owner(stereo.replace("aa:01]: CONNECTED", "aa:01]: DISCONNECTED")))
        val leftOnly = stereo.replace(on, off)
        assertEquals("L", owner(leftOnly, both = false))
        assertNull(owner(leftOnly))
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
