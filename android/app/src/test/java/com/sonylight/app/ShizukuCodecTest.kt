package com.sonylight.app

import android.bluetooth.BluetoothLeAudioCodecConfig
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ShizukuCodecTest {
    @Test
    fun snapshot_isReady_requires_all_gates() {
        val base = ShizukuCodec.Snapshot(
            supported = true,
            userEnabled = true,
            installed = true,
            binderAlive = true,
            permissionGranted = true,
            xm4Codec75ms = true,
            xm4Live75ms = true
        )
        assertTrue(base.isReady)
        assertEquals("1|1|1|1|1|1|1", base.encode())

        assertFalse(base.copy(supported = false).isReady)
        assertFalse(base.copy(userEnabled = false).isReady)
        assertFalse(base.copy(binderAlive = false).isReady)
        assertFalse(base.copy(permissionGranted = false).isReady)
        assertEquals("1|0|1|1|0|0|0", base.copy(
            userEnabled = false,
            permissionGranted = false,
            xm4Codec75ms = false,
            xm4Live75ms = false
        ).encode())
    }

    @Test
    fun enabling75msRequiresKeeperButResetCanRecoverWithoutIt() {
        val ready = ShizukuCodec.Snapshot(
            supported = true, installed = true, userEnabled = true,
            binderAlive = true, permissionGranted = true
        )
        assertFalse(ready.canWriteCodec(enable75ms = true, keeperRunning = false))
        assertTrue(ready.canWriteCodec(enable75ms = true, keeperRunning = true))
        assertTrue(ready.canWriteCodec(enable75ms = false, keeperRunning = false))
    }

    @Test
    fun losingShizukuBlocksBothCodecWritesEvenWithKeeper() {
        val ready = ShizukuCodec.Snapshot(
            supported = true, installed = true, userEnabled = true,
            binderAlive = true, permissionGranted = true
        )
        for (state in listOf(ready.copy(binderAlive = false), ready.copy(userEnabled = false),
            ready.copy(permissionGranted = false))) {
            assertFalse(state.canWriteCodec(enable75ms = true, keeperRunning = true))
            assertFalse(state.canWriteCodec(enable75ms = false, keeperRunning = true))
        }
    }

    @Test
    fun detects_48khz_75ms_90b_output_config() {
        assertTrue(
            ShizukuCodec.is48k75msOutput(
                BluetoothLeAudioCodecConfig.SAMPLE_RATE_48000,
                BluetoothLeAudioCodecConfig.FRAME_DURATION_7500,
                90
            )
        )
        assertFalse(
            ShizukuCodec.is48k75msOutput(
                BluetoothLeAudioCodecConfig.SAMPLE_RATE_48000,
                BluetoothLeAudioCodecConfig.FRAME_DURATION_10000,
                100
            )
        )
        assertFalse(
            ShizukuCodec.is48k75msOutput(
                BluetoothLeAudioCodecConfig.SAMPLE_RATE_16000,
                BluetoothLeAudioCodecConfig.FRAME_DURATION_7500,
                30
            )
        )
    }

    @Test
    fun maps_shizuku_uid_to_attribution_package() {
        assertEquals("root", ShizukuCodec.attributionPackageForUid(0))
        assertEquals("com.android.shell", ShizukuCodec.attributionPackageForUid(2000))
    }
}
